// Antigravity Usage Monitor Group Hub — Shared Core Router & Accounting Engine
// Pure Web-Standard ES Module (0 third-party dependencies). Runs identically on:
//   - Cloudflare Workers + D1 (`src/worker.mjs`)
//   - Docker / VPS Node.js 22+ + built-in node:sqlite (`src/server.mjs`)

import { renderDashboardHtml } from './ui.mjs';
import { maybeDispatchDeduplicatedWebhook, sendWebhookAlert, validateWebhookUrl } from './webhooks.mjs';

export const HUB_VERSION = '0.8.0';
const MAX_BODY_BYTES = 128 * 1024;
const MAX_BUCKETS_PER_SYNC = 90;
const DAY_KEY_RE = /^\d{4}-\d{2}-\d{2}$/;

const textEncoder = new TextEncoder();

export async function sha256Hex(input) {
  const buf = await crypto.subtle.digest('SHA-256', textEncoder.encode(String(input)));
  return Array.from(new Uint8Array(buf))
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
}

export function randomToken(prefix, byteLen = 24) {
  const bytes = new Uint8Array(byteLen);
  crypto.getRandomValues(bytes);
  const hex = Array.from(bytes)
    .map((b) => b.toString(16).padStart(2, '0'))
    .join('');
  return `${prefix}_${hex}`;
}

export function timingSafeEqualHex(a, b) {
  if (typeof a !== 'string' || typeof b !== 'string' || a.length !== b.length) {
    return false;
  }
  let diff = 0;
  for (let i = 0; i < a.length; i++) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

export function base64UrlEncodeUtf8(str) {
  const bytes = textEncoder.encode(str);
  let binary = '';
  for (let i = 0; i < bytes.length; i++) {
    binary += String.fromCharCode(bytes[i]);
  }
  return btoa(binary).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/g, '');
}

export function buildInviteCode({ baseUrl, deployHint, group, member, rawToken }) {
  const payload = {
    v: 1,
    url: String(baseUrl || '').replace(/\/+$/g, ''),
    deployHint: deployHint === 'cloudflare' ? 'cloudflare' : 'vps',
    groupId: group.id,
    groupName: group.name,
    mode: group.mode,
    memberId: member.id,
    memberName: member.name,
    boundEmail: member.bound_email || '',
    token: rawToken,
  };
  return `aum-hub://join?d=${base64UrlEncodeUtf8(JSON.stringify(payload))}`;
}

function jsonResponse(data, status = 200) {
  return new Response(JSON.stringify(data), {
    status,
    headers: {
      'content-type': 'application/json; charset=utf-8',
      'cache-control': 'no-store',
      'x-content-type-options': 'nosniff',
    },
  });
}

function errorResponse(message, status = 400) {
  return jsonResponse({ ok: false, error: message }, status);
}

function formatDayKeyUtc(ms) {
  const d = new Date(ms);
  const y = d.getUTCFullYear();
  const m = String(d.getUTCMonth() + 1).padStart(2, '0');
  const day = String(d.getUTCDate()).padStart(2, '0');
  return `${y}-${m}-${day}`;
}

function shiftDayKeyUtc(nowMs, daysDelta) {
  return formatDayKeyUtc(nowMs + daysDelta * 86_400_000);
}

function safeNonNegInt(v) {
  const n = Number(v);
  if (!Number.isFinite(n) || n < 0) return 0;
  return Math.min(Math.floor(n), Number.MAX_SAFE_INTEGER);
}

function safeNonNegFloat(v) {
  const n = Number(v);
  if (!Number.isFinite(n) || n < 0) return 0;
  return Math.round(n * 1_000_000) / 1_000_000;
}

function safeOptPct(v) {
  if (v === null || v === undefined || v === '') return null;
  const n = Number(v);
  if (!Number.isFinite(n)) return null;
  return Math.max(0, Math.min(100, Math.round(n * 100) / 100));
}

function safeOptInt(v) {
  if (v === null || v === undefined || v === '') return null;
  const n = Number(v);
  if (!Number.isFinite(n) || n <= 0) return null;
  return Math.floor(n);
}

function clampQuotaPct(v, fallback = 20) {
  const n = Number(v);
  if (!Number.isFinite(n)) return fallback;
  return Math.max(0, Math.min(100, Math.round(n * 100) / 100));
}

function sanitizeString(v, maxLen = 120) {
  return String(v ?? '').trim().slice(0, maxLen);
}

function normalizeEmail(v) {
  return sanitizeString(v, 160).toLowerCase();
}

async function readJsonBody(request) {
  const text = await request.text();
  if (textEncoder.encode(text).length > MAX_BODY_BYTES) {
    throw Object.assign(new Error('Request body exceeds 128 KB limit'), { status: 413 });
  }
  if (!text.trim()) return {};
  try {
    const parsed = JSON.parse(text);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw new Error('JSON body must be an object');
    }
    return parsed;
  } catch {
    throw Object.assign(new Error('Invalid JSON request body'), { status: 400 });
  }
}

async function verifyAdmin(request, config) {
  const expected = String(config.adminKey || '').trim();
  if (!expected) {
    return false;
  }
  const provided = String(
    request.headers.get('x-admin-key') ||
      (request.headers.get('authorization') || '').replace(/^Bearer\s+/i, '') ||
      ''
  ).trim();
  if (!provided) return false;
  const [a, b] = await Promise.all([sha256Hex(provided), sha256Hex(expected)]);
  return timingSafeEqualHex(a, b);
}

async function authenticateMember(request, db) {
  const auth = String(request.headers.get('authorization') || '').trim();
  if (!auth.toLowerCase().startsWith('bearer ')) {
    return null;
  }
  const rawToken = auth.slice(7).trim();
  if (!rawToken) return null;
  const hash = await sha256Hex(rawToken);
  const member = await db.first(
    `SELECT m.*, g.name AS group_name, g.mode AS group_mode, g.over_quota_policy AS group_policy, g.updated_at_ms AS group_updated_at_ms
     FROM members m
     JOIN groups g ON g.id = m.group_id
     WHERE m.token_hash = ?`,
    [hash]
  );
  return member || null;
}

function resolvePublicBaseUrl(request, config) {
  if (config.publicBaseUrl && String(config.publicBaseUrl).trim()) {
    return String(config.publicBaseUrl).trim().replace(/\/+$/g, '');
  }
  const url = new URL(request.url);
  return `${url.protocol}//${url.host}`;
}

export async function buildGroupSnapshot(db, groupId, selfMemberId = null, nowMs = Date.now()) {
  const group = await db.first(`SELECT * FROM groups WHERE id = ?`, [groupId]);
  if (!group) return null;

  const members = await db.all(
    `SELECT * FROM members WHERE group_id = ? ORDER BY is_admin DESC, created_at_ms ASC`,
    [groupId]
  );

  const todayKey = formatDayKeyUtc(nowMs);
  const weekStartKey = shiftDayKeyUtc(nowMs, -6);
  const monthStartKey = shiftDayKeyUtc(nowMs, -29);

  const memberIds = members.map((m) => m.id);
  let buckets = [];
  let statuses = [];
  if (memberIds.length > 0) {
    const placeholders = memberIds.map(() => '?').join(',');
    buckets = await db.all(
      `SELECT * FROM usage_buckets
       WHERE member_id IN (${placeholders}) AND day_key >= ?`,
      [...memberIds, monthStartKey]
    );
    statuses = await db.all(
      `SELECT * FROM device_status WHERE member_id IN (${placeholders})`,
      memberIds
    );
  }

  const auditRow = await db.first(
    `SELECT COUNT(*) AS cnt FROM audit_events WHERE group_id = ? AND kind = 'log_decrease_detected' AND created_at_ms >= ?`,
    [groupId, nowMs - 30 * 86_400_000]
  );
  const highWatermarkProtections = Number(auditRow?.cnt || 0);

  // Group statuses by member
  const statusesByMember = new Map();
  for (const st of statuses) {
    const list = statusesByMember.get(st.member_id) || [];
    list.push(st);
    statusesByMember.set(st.member_id, list);
  }

  // Pick freshest official quota snapshot for a list of device_status rows
  const pickFreshestQuota = (rows, preferAdminIds = null) => {
    const valid = rows.filter((r) => Number(r.has_official_quota) === 1);
    if (valid.length === 0) return null;
    valid.sort((a, b) => Number(b.quota_captured_at_ms || 0) - Number(a.quota_captured_at_ms || 0));
    const freshest = valid[0];
    if (preferAdminIds && preferAdminIds.size > 0) {
      const adminSnap = valid.find(
        (r) =>
          preferAdminIds.has(r.member_id) &&
          Number(freshest.quota_captured_at_ms || 0) - Number(r.quota_captured_at_ms || 0) <=
            15 * 60 * 1000
      );
      if (adminSnap) return formatOfficialQuota(adminSnap);
    }
    return formatOfficialQuota(freshest);
  };

  const formatOfficialQuota = (row) => ({
    hasSnapshot: true,
    capturedAtMs: Number(row.quota_captured_at_ms || 0),
    planTier: row.plan_tier || '',
    gemini5hUsedPct: row.gemini_5h_used_pct ?? null,
    gemini5hResetAtMs: row.gemini_5h_reset_at_ms ?? null,
    geminiWeeklyUsedPct: row.gemini_weekly_used_pct ?? null,
    geminiWeeklyResetAtMs: row.gemini_weekly_reset_at_ms ?? null,
    thirdParty5hUsedPct: row.third_party_5h_used_pct ?? null,
    thirdParty5hResetAtMs: row.third_party_5h_reset_at_ms ?? null,
    thirdPartyWeeklyUsedPct: row.third_party_weekly_used_pct ?? null,
    thirdPartyWeeklyResetAtMs: row.third_party_weekly_reset_at_ms ?? null,
  });

  const adminIds = new Set(members.filter((m) => Number(m.is_admin) === 1).map((m) => m.id));
  const sharedOfficialQuota =
    group.mode === 'shared_pool' ? pickFreshestQuota(statuses, adminIds) : null;

  // Aggregate buckets per member
  const aggByMember = new Map();
  for (const m of members) {
    aggByMember.set(m.id, {
      todayCostUsd: 0,
      weekCostUsd: 0,
      monthCostUsd: 0,
      geminiWeekCostUsd: 0,
      thirdPartyWeekCostUsd: 0,
      weekTokens: 0,
      geminiWeekTokens: 0,
      thirdPartyWeekTokens: 0,
      devices: new Set(),
    });
  }

  for (const b of buckets) {
    const acc = aggByMember.get(b.member_id);
    if (!acc) continue;
    acc.devices.add(b.device_id);
    const cost = Number(b.cost_usd || 0);
    const totalTokens =
      Number(b.input_tokens || 0) +
      Number(b.output_tokens || 0) +
      Number(b.cache_read_tokens || 0) +
      Number(b.cache_write_tokens || 0);

    acc.monthCostUsd += cost;
    if (b.day_key >= weekStartKey) {
      acc.weekCostUsd += cost;
      acc.weekTokens += totalTokens;
      if (b.pool === 'third_party') {
        acc.thirdPartyWeekCostUsd += cost;
        acc.thirdPartyWeekTokens += totalTokens;
      } else {
        acc.geminiWeekCostUsd += cost;
        acc.geminiWeekTokens += totalTokens;
      }
    }
    if (b.day_key === todayKey) {
      acc.todayCostUsd += cost;
    }
  }

  let totalTodayCostUsd = 0;
  let totalWeekCostUsd = 0;
  let totalMonthCostUsd = 0;
  let totalGeminiWeekCostUsd = 0;
  let totalThirdPartyWeekCostUsd = 0;
  let totalTokens7d = 0;
  let activeDevices = 0;

  for (const m of members) {
    const acc = aggByMember.get(m.id);
    const stList = statusesByMember.get(m.id) || [];
    for (const s of stList) acc.devices.add(s.device_id);

    totalTodayCostUsd += acc.todayCostUsd;
    totalWeekCostUsd += acc.weekCostUsd;
    totalMonthCostUsd += acc.monthCostUsd;
    totalGeminiWeekCostUsd += acc.geminiWeekCostUsd;
    totalThirdPartyWeekCostUsd += acc.thirdPartyWeekCostUsd;
    totalTokens7d += acc.weekTokens;
    activeDevices += acc.devices.size;
  }

  const sharedGeminiUsedPct = sharedOfficialQuota?.geminiWeeklyUsedPct ?? null;
  const sharedTpUsedPct = sharedOfficialQuota?.thirdPartyWeeklyUsedPct ?? null;

  let staleMembersCount = 0;
  const memberSnapshots = members.map((m) => {
    const acc = aggByMember.get(m.id);
    const stList = statusesByMember.get(m.id) || [];
    const lastSyncAtMs = stList.reduce((mx, s) => Math.max(mx, Number(s.last_sync_at_ms || 0)), 0);
    if (lastSyncAtMs === 0 || nowMs - lastSyncAtMs > 24 * 3600 * 1000) {
      staleMembersCount++;
    }

    const geminiCostShare =
      totalGeminiWeekCostUsd > 0 ? acc.geminiWeekCostUsd / totalGeminiWeekCostUsd : 0;
    const tpCostShare =
      totalThirdPartyWeekCostUsd > 0 ? acc.thirdPartyWeekCostUsd / totalThirdPartyWeekCostUsd : 0;

    const geminiPoolUsedBasis = sharedGeminiUsedPct !== null ? sharedGeminiUsedPct : 100;
    const tpPoolUsedBasis = sharedTpUsedPct !== null ? sharedTpUsedPct : 100;

    const geminiShareOfPoolPct =
      group.mode === 'shared_pool'
        ? Math.round(geminiCostShare * geminiPoolUsedBasis * 100) / 100
        : Math.round(geminiCostShare * 10000) / 100;
    const thirdPartyShareOfPoolPct =
      group.mode === 'shared_pool'
        ? Math.round(tpCostShare * tpPoolUsedBasis * 100) / 100
        : Math.round(tpCostShare * 10000) / 100;

    const qGem = Number(m.quota_gemini_pct || 0);
    const qTp = Number(m.quota_third_party_pct || 0);

    const geminiQuotaUsagePct =
      qGem > 0
        ? Math.round((geminiShareOfPoolPct / qGem) * 1000) / 10
        : acc.geminiWeekCostUsd > 0
          ? 100
          : 0;
    const thirdPartyQuotaUsagePct =
      qTp > 0
        ? Math.round((thirdPartyShareOfPoolPct / qTp) * 1000) / 10
        : acc.thirdPartyWeekCostUsd > 0
          ? 100
          : 0;

    const geminiOverQuota =
      group.mode === 'shared_pool' &&
      ((qGem > 0 && geminiShareOfPoolPct > qGem) || (qGem === 0 && acc.geminiWeekCostUsd > 0.01));
    const thirdPartyOverQuota =
      group.mode === 'shared_pool' &&
      ((qTp > 0 && thirdPartyShareOfPoolPct > qTp) ||
        (qTp === 0 && acc.thirdPartyWeekCostUsd > 0.01));

    const independentQuota =
      group.mode === 'independent_pool' ? pickFreshestQuota(stList, null) : null;

    return {
      id: m.id,
      name: m.name,
      boundEmail: m.bound_email || '',
      isAdmin: Number(m.is_admin) === 1,
      locked: Number(m.locked) === 1,
      lockReason: m.lock_reason || '',
      quotaGeminiPct: qGem,
      quotaThirdPartyPct: qTp,
      todayCostUsd: Math.round(acc.todayCostUsd * 10000) / 10000,
      weekCostUsd: Math.round(acc.weekCostUsd * 10000) / 10000,
      monthCostUsd: Math.round(acc.monthCostUsd * 10000) / 10000,
      geminiWeekCostUsd: Math.round(acc.geminiWeekCostUsd * 10000) / 10000,
      thirdPartyWeekCostUsd: Math.round(acc.thirdPartyWeekCostUsd * 10000) / 10000,
      weekTokens: acc.weekTokens,
      geminiShareOfPoolPct,
      thirdPartyShareOfPoolPct,
      geminiQuotaUsagePct,
      thirdPartyQuotaUsagePct,
      geminiOverQuota,
      thirdPartyOverQuota,
      independentQuota,
      deviceCount: acc.devices.size,
      lastSyncAtMs,
    };
  });

  // Sort members: in shared_pool by weekCostUsd desc; in independent_pool by weekCostUsd desc
  memberSnapshots.sort((a, b) => b.weekCostUsd - a.weekCostUsd || a.name.localeCompare(b.name));

  const selfMember = selfMemberId
    ? memberSnapshots.find((m) => m.id === selfMemberId) || null
    : null;

  const guardPolicy = selfMember
    ? buildMemberGuardPolicy(group, selfMember, sharedOfficialQuota, nowMs)
    : null;

  return {
    ok: true,
    hubVersion: HUB_VERSION,
    group: {
      id: group.id,
      name: group.name,
      mode: group.mode,
      overQuotaPolicy: group.over_quota_policy,
      updatedAtMs: Number(group.updated_at_ms || nowMs),
    },
    selfMember,
    guardPolicy,
    sharedOfficialQuota,
    members: memberSnapshots,
    totals: {
      todayCostUsd: Math.round(totalTodayCostUsd * 10000) / 10000,
      weekCostUsd: Math.round(totalWeekCostUsd * 10000) / 10000,
      monthCostUsd: Math.round(totalMonthCostUsd * 10000) / 10000,
      totalTokens7d,
      activeDevices,
      memberCount: members.length,
    },
    auditSummary: {
      highWatermarkProtections,
      staleMembersCount,
    },
  };
}

export function buildMemberGuardPolicy(group, memberSnap, sharedOfficialQuota, nowMs = Date.now()) {
  const policy = group.over_quota_policy || 'notify';
  const isShared = group.mode === 'shared_pool';
  const isAdminExempt = Boolean(memberSnap.isAdmin);
  const manualLocked = Boolean(memberSnap.locked);

  // Admin is never auto-locked out of their own group; manual lock still applies if explicitly set.
  const autoBlockGemini =
    isShared && policy === 'auto_lock' && !isAdminExempt && Boolean(memberSnap.geminiOverQuota);
  const autoBlockTp =
    isShared && policy === 'auto_lock' && !isAdminExempt && Boolean(memberSnap.thirdPartyOverQuota);

  return {
    policy,
    locked: manualLocked,
    lockReason: memberSnap.lockReason || '',
    blockGemini: manualLocked || autoBlockGemini,
    blockThirdParty: manualLocked || autoBlockTp,
    geminiShareOfPoolPct: memberSnap.geminiShareOfPoolPct,
    quotaGeminiPct: memberSnap.quotaGeminiPct,
    geminiQuotaUsagePct: memberSnap.geminiQuotaUsagePct,
    thirdPartyShareOfPoolPct: memberSnap.thirdPartyShareOfPoolPct,
    quotaThirdPartyPct: memberSnap.quotaThirdPartyPct,
    thirdPartyQuotaUsagePct: memberSnap.thirdPartyQuotaUsagePct,
    geminiResetAtMs: sharedOfficialQuota?.geminiWeeklyResetAtMs ?? null,
    thirdPartyResetAtMs: sharedOfficialQuota?.thirdPartyWeeklyResetAtMs ?? null,
    isAdminExempt,
    evaluatedAtMs: nowMs,
  };
}

export async function handleHubRequest(request, db, config = {}) {
  try {
    const url = new URL(request.url);
    const path = url.pathname.replace(/\/+$/g, '') || '/';
    const method = request.method.toUpperCase();
    const runtime = config.runtime || 'node-sqlite';
    const deployHint = runtime === 'cloudflare-d1' ? 'cloudflare' : 'vps';

    // 1. Built-in Web Dashboard & Admin UI
    if (method === 'GET' && path === '/') {
      const html = renderDashboardHtml({
        runtime,
        version: HUB_VERSION,
      });
      return new Response(html, {
        status: 200,
        headers: {
          'content-type': 'text/html; charset=utf-8',
          'cache-control': 'no-store',
          'content-security-policy':
            "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; img-src 'self' data:;",
        },
      });
    }

    // 2. Health endpoint
    if (method === 'GET' && path === '/api/v1/health') {
      return jsonResponse({
        ok: true,
        runtime,
        deployHint,
        version: HUB_VERSION,
        nowMs: Date.now(),
      });
    }

    // 3. Member profile & manual connect probe (`GET /api/v1/member/me`)
    if (method === 'GET' && path === '/api/v1/member/me') {
      const member = await authenticateMember(request, db);
      if (!member) return errorResponse('Unauthorized member token', 401);
      const snapshot = await buildGroupSnapshot(db, member.group_id, member.id);
      return jsonResponse({
        ok: true,
        runtime,
        deployHint,
        member: {
          id: member.id,
          name: member.name,
          boundEmail: member.bound_email || '',
          quotaGeminiPct: Number(member.quota_gemini_pct || 0),
          quotaThirdPartyPct: Number(member.quota_third_party_pct || 0),
          isAdmin: Number(member.is_admin) === 1,
          locked: Number(member.locked) === 1,
        },
        group: {
          id: member.group_id,
          name: member.group_name,
          mode: member.group_mode,
          overQuotaPolicy: member.group_policy,
        },
        snapshot,
      });
    }

    // 4. Member single-request bidirectional sync (`POST /api/v1/sync`)
    if (method === 'POST' && path === '/api/v1/sync') {
      const member = await authenticateMember(request, db);
      if (!member) return errorResponse('Unauthorized member token', 401);

      const body = await readJsonBody(request);
      const nowMs = Date.now();
      const deviceId = sanitizeString(body.deviceId, 96);
      if (!deviceId) {
        return errorResponse('Missing required deviceId', 400);
      }
      const deviceLabel = sanitizeString(body.deviceLabel || '', 64);
      const appVersion = sanitizeString(body.appVersion || '', 32);
      const accountEmail = normalizeEmail(body.accountEmail || '');

      // Enforce bound email isolation for shared_pool (prevent personal account leakage)
      const boundEmail = normalizeEmail(member.bound_email || '');
      let emailSkipped = false;
      if (boundEmail && accountEmail && boundEmail !== accountEmail) {
        emailSkipped = true;
      }

      const rawBuckets = Array.isArray(body.buckets) ? body.buckets : [];
      if (rawBuckets.length > MAX_BUCKETS_PER_SYNC) {
        return errorResponse(`Too many buckets (max ${MAX_BUCKETS_PER_SYNC})`, 400);
      }

      let highWatermarkTriggered = 0;
      if (!emailSkipped) {
        for (const item of rawBuckets) {
          if (!item || typeof item !== 'object') continue;
          const dayKey = sanitizeString(item.dayKey, 16);
          if (!DAY_KEY_RE.test(dayKey)) continue;
          const pool = item.pool === 'third_party' ? 'third_party' : 'gemini';

          const inTok = safeNonNegInt(item.inputTokens);
          const outTok = safeNonNegInt(item.outputTokens);
          const cacheRead = safeNonNegInt(item.cacheReadTokens);
          const cacheWrite = safeNonNegInt(item.cacheWriteTokens);
          const thinking = safeNonNegInt(item.thinkingTokens);
          const costUsd = safeNonNegFloat(item.costUsd);
          const requests = safeNonNegInt(item.requests);

          const existing = await db.first(
            `SELECT * FROM usage_buckets
             WHERE member_id = ? AND device_id = ? AND day_key = ? AND pool = ?`,
            [member.id, deviceId, dayKey, pool]
          );

          if (existing) {
            const oldTotalTok =
              Number(existing.input_tokens || 0) +
              Number(existing.output_tokens || 0) +
              Number(existing.cache_read_tokens || 0) +
              Number(existing.cache_write_tokens || 0);
            const newTotalTok = inTok + outTok + cacheRead + cacheWrite;
            const oldCost = Number(existing.cost_usd || 0);

            if (
              (oldCost >= 0.05 && costUsd < oldCost * 0.98) ||
              (oldTotalTok >= 1000 && newTotalTok < oldTotalTok * 0.98)
            ) {
              highWatermarkTriggered++;
              await db.run(
                `INSERT INTO audit_events (group_id, member_id, device_id, kind, detail, created_at_ms)
                 VALUES (?, ?, ?, 'log_decrease_detected', ?, ?)`,
                [
                  member.group_id,
                  member.id,
                  deviceId,
                  `${dayKey}/${pool}: cost $${oldCost.toFixed(2)} -> $${costUsd.toFixed(2)}, tokens ${oldTotalTok} -> ${newTotalTok} (high-watermark preserved)`,
                  nowMs,
                ]
              );
            }

            await db.run(
              `UPDATE usage_buckets SET
                 device_label = ?,
                 input_tokens = MAX(input_tokens, ?),
                 output_tokens = MAX(output_tokens, ?),
                 cache_read_tokens = MAX(cache_read_tokens, ?),
                 cache_write_tokens = MAX(cache_write_tokens, ?),
                 thinking_tokens = MAX(thinking_tokens, ?),
                 cost_usd = MAX(cost_usd, ?),
                 requests = MAX(requests, ?),
                 updated_at_ms = ?
               WHERE member_id = ? AND device_id = ? AND day_key = ? AND pool = ?`,
              [
                deviceLabel,
                inTok,
                outTok,
                cacheRead,
                cacheWrite,
                thinking,
                costUsd,
                requests,
                nowMs,
                member.id,
                deviceId,
                dayKey,
                pool,
              ]
            );
          } else {
            await db.run(
              `INSERT INTO usage_buckets (
                 member_id, device_id, device_label, day_key, pool,
                 input_tokens, output_tokens, cache_read_tokens, cache_write_tokens,
                 thinking_tokens, cost_usd, requests, updated_at_ms
               ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
              [
                member.id,
                deviceId,
                deviceLabel,
                dayKey,
                pool,
                inTok,
                outTok,
                cacheRead,
                cacheWrite,
                thinking,
                costUsd,
                requests,
                nowMs,
              ]
            );
          }
        }

        const q = body.officialQuota && typeof body.officialQuota === 'object' ? body.officialQuota : null;
        const hasQuota = q && Boolean(q.hasSnapshot) ? 1 : 0;
        await db.run(
          `INSERT INTO device_status (
             member_id, device_id, device_label, app_version, account_email,
             plan_tier, has_official_quota, quota_captured_at_ms,
             gemini_5h_used_pct, gemini_5h_reset_at_ms,
             gemini_weekly_used_pct, gemini_weekly_reset_at_ms,
             third_party_5h_used_pct, third_party_5h_reset_at_ms,
             third_party_weekly_used_pct, third_party_weekly_reset_at_ms,
             last_sync_at_ms
           ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
           ON CONFLICT(member_id, device_id) DO UPDATE SET
             device_label = excluded.device_label,
             app_version = excluded.app_version,
             account_email = CASE WHEN excluded.account_email != '' THEN excluded.account_email ELSE device_status.account_email END,
             plan_tier = CASE WHEN excluded.has_official_quota = 1 THEN excluded.plan_tier ELSE device_status.plan_tier END,
             has_official_quota = CASE WHEN excluded.has_official_quota = 1 THEN 1 ELSE device_status.has_official_quota END,
             quota_captured_at_ms = CASE WHEN excluded.has_official_quota = 1 THEN excluded.quota_captured_at_ms ELSE device_status.quota_captured_at_ms END,
             gemini_5h_used_pct = CASE WHEN excluded.has_official_quota = 1 THEN excluded.gemini_5h_used_pct ELSE device_status.gemini_5h_used_pct END,
             gemini_5h_reset_at_ms = CASE WHEN excluded.has_official_quota = 1 THEN excluded.gemini_5h_reset_at_ms ELSE device_status.gemini_5h_reset_at_ms END,
             gemini_weekly_used_pct = CASE WHEN excluded.has_official_quota = 1 THEN excluded.gemini_weekly_used_pct ELSE device_status.gemini_weekly_used_pct END,
             gemini_weekly_reset_at_ms = CASE WHEN excluded.has_official_quota = 1 THEN excluded.gemini_weekly_reset_at_ms ELSE device_status.gemini_weekly_reset_at_ms END,
             third_party_5h_used_pct = CASE WHEN excluded.has_official_quota = 1 THEN excluded.third_party_5h_used_pct ELSE device_status.third_party_5h_used_pct END,
             third_party_5h_reset_at_ms = CASE WHEN excluded.has_official_quota = 1 THEN excluded.third_party_5h_reset_at_ms ELSE device_status.third_party_5h_reset_at_ms END,
             third_party_weekly_used_pct = CASE WHEN excluded.has_official_quota = 1 THEN excluded.third_party_weekly_used_pct ELSE device_status.third_party_weekly_used_pct END,
             third_party_weekly_reset_at_ms = CASE WHEN excluded.has_official_quota = 1 THEN excluded.third_party_weekly_reset_at_ms ELSE device_status.third_party_weekly_reset_at_ms END,
             last_sync_at_ms = excluded.last_sync_at_ms`,
          [
            member.id,
            deviceId,
            deviceLabel,
            appVersion,
            accountEmail,
            hasQuota ? sanitizeString(q.planTier || '', 64) : '',
            hasQuota,
            hasQuota ? safeNonNegInt(q.capturedAtMs || nowMs) : 0,
            hasQuota ? safeOptPct(q.gemini5hUsedPct) : null,
            hasQuota ? safeOptInt(q.gemini5hResetAtMs) : null,
            hasQuota ? safeOptPct(q.geminiWeeklyUsedPct) : null,
            hasQuota ? safeOptInt(q.geminiWeeklyResetAtMs) : null,
            hasQuota ? safeOptPct(q.thirdParty5hUsedPct) : null,
            hasQuota ? safeOptInt(q.thirdParty5hResetAtMs) : null,
            hasQuota ? safeOptPct(q.thirdPartyWeeklyUsedPct) : null,
            hasQuota ? safeOptInt(q.thirdPartyWeeklyResetAtMs) : null,
            nowMs,
          ]
        );

        await db.run(`UPDATE groups SET updated_at_ms = ? WHERE id = ?`, [nowMs, member.group_id]);
      }

      const snapshot = await buildGroupSnapshot(db, member.group_id, member.id, nowMs);

      // Best-effort deduplicated Webhook alerts on over-quota or high-watermark decrease
      const groupRow = await db.first(`SELECT name, mode, webhook_url FROM groups WHERE id = ?`, [
        member.group_id,
      ]);
      const webhookUrl = String(groupRow?.webhook_url || '').trim();
      if (webhookUrl && !emailSkipped && snapshot?.selfMember) {
        const self = snapshot.selfMember;
        if (highWatermarkTriggered > 0) {
          await maybeDispatchDeduplicatedWebhook(db, {
            groupId: member.group_id,
            groupName: groupRow.name,
            webhookUrl,
            memberId: member.id,
            memberName: member.name,
            kind: 'log_decrease_detected',
            title: `⚠️ [${groupRow.name}] 触发高水位防删保护`,
            text: `成员「${member.name}」本次上报用量低于历史高水位（${highWatermarkTriggered} 项已自动保留原值防少算）。`,
            cooldownMs: 30 * 60 * 1000,
            nowMs,
          });
        }
        if (groupRow.mode === 'shared_pool' && self.geminiOverQuota) {
          await maybeDispatchDeduplicatedWebhook(db, {
            groupId: member.group_id,
            groupName: groupRow.name,
            webhookUrl,
            memberId: member.id,
            memberName: member.name,
            kind: 'over_quota_gemini',
            title: `🚨 [${groupRow.name}] Gemini 共享池超额提醒`,
            text: `成员「${member.name}」Gemini 共享池占比已达 ${self.geminiShareOfPoolPct.toFixed(1)}%（约定份额 ${self.quotaGeminiPct}%，使用率 ${self.geminiQuotaUsagePct.toFixed(0)}%）。`,
            cooldownMs: 4 * 3600 * 1000,
            nowMs,
          });
        }
        if (groupRow.mode === 'shared_pool' && self.thirdPartyOverQuota) {
          await maybeDispatchDeduplicatedWebhook(db, {
            groupId: member.group_id,
            groupName: groupRow.name,
            webhookUrl,
            memberId: member.id,
            memberName: member.name,
            kind: 'over_quota_third_party',
            title: `🚨 [${groupRow.name}] 3P / Claude 共享池超额提醒`,
            text: `成员「${member.name}」3P 共享池占比已达 ${self.thirdPartyShareOfPoolPct.toFixed(1)}%（约定份额 ${self.quotaThirdPartyPct}%，使用率 ${self.thirdPartyQuotaUsagePct.toFixed(0)}%）。`,
            cooldownMs: 4 * 3600 * 1000,
            nowMs,
          });
        }
      }

      return jsonResponse({
        ...snapshot,
        syncStatus: {
          accepted: !emailSkipped,
          emailSkipped,
          highWatermarkTriggered,
          syncedAtMs: nowMs,
        },
      });
    }

    // 4b. Fast guard policy check (`POST /api/v1/guard`) for live unlock / PreInvocation hook verification
    if ((method === 'POST' || method === 'GET') && path === '/api/v1/guard') {
      const member = await authenticateMember(request, db);
      if (!member) return errorResponse('Unauthorized member token', 401);
      const nowMs = Date.now();
      const snapshot = await buildGroupSnapshot(db, member.group_id, member.id, nowMs);
      return jsonResponse({
        ok: true,
        group: snapshot?.group || null,
        guardPolicy: snapshot?.guardPolicy || null,
      });
    }

    // 5. Admin routes (`/api/v1/admin/...`)
    if (path.startsWith('/api/v1/admin')) {
      const isAdmin = await verifyAdmin(request, config);
      if (!isAdmin) {
        return errorResponse('Unauthorized admin key (set AGY_HUB_ADMIN_KEY)', 401);
      }

      const baseUrl = resolvePublicBaseUrl(request, config);

      // GET /api/v1/admin/groups
      if (method === 'GET' && path === '/api/v1/admin/groups') {
        const rows = await db.all(`SELECT * FROM groups ORDER BY created_at_ms DESC`);
        const groups = [];
        for (const g of rows) {
          const snap = await buildGroupSnapshot(db, g.id);
          groups.push({
            id: g.id,
            name: g.name,
            mode: g.mode,
            overQuotaPolicy: g.over_quota_policy,
            webhookUrl: g.webhook_url || '',
            createdAtMs: Number(g.created_at_ms),
            updatedAtMs: Number(g.updated_at_ms),
            snapshot: snap,
          });
        }
        return jsonResponse({ ok: true, runtime, deployHint, baseUrl, groups });
      }

      // POST /api/v1/admin/groups
      if (method === 'POST' && path === '/api/v1/admin/groups') {
        const body = await readJsonBody(request);
        const name = sanitizeString(body.name, 80);
        if (!name) return errorResponse('Group name is required', 400);
        const mode = body.mode === 'independent_pool' ? 'independent_pool' : 'shared_pool';
        const policy = ['notify', 'manual_lock', 'auto_lock'].includes(body.overQuotaPolicy)
          ? body.overQuotaPolicy
          : 'notify';
        const webhookUrl = validateWebhookUrl(body.webhookUrl || '');
        const nowMs = Date.now();
        const id = randomToken('grp', 8);

        await db.run(
          `INSERT INTO groups (id, name, mode, webhook_url, over_quota_policy, created_at_ms, updated_at_ms)
           VALUES (?, ?, ?, ?, ?, ?, ?)`,
          [id, name, mode, webhookUrl, policy, nowMs, nowMs]
        );
        const snapshot = await buildGroupSnapshot(db, id, null, nowMs);
        return jsonResponse({ ok: true, id, snapshot }, 201);
      }

      // Match /api/v1/admin/groups/:id
      const groupMatch = path.match(/^\/api\/v1\/admin\/groups\/([a-zA-Z0-9_-]+)$/);
      if (groupMatch) {
        const groupId = groupMatch[1];
        if (method === 'GET') {
          const snapshot = await buildGroupSnapshot(db, groupId);
          if (!snapshot) return errorResponse('Group not found', 404);
          return jsonResponse(snapshot);
        }
        if (method === 'PATCH') {
          const body = await readJsonBody(request);
          const existing = await db.first(`SELECT * FROM groups WHERE id = ?`, [groupId]);
          if (!existing) return errorResponse('Group not found', 404);
          const name = body.name !== undefined ? sanitizeString(body.name, 80) : existing.name;
          const mode =
            body.mode === 'shared_pool' || body.mode === 'independent_pool'
              ? body.mode
              : existing.mode;
          const policy = ['notify', 'manual_lock', 'auto_lock'].includes(body.overQuotaPolicy)
            ? body.overQuotaPolicy
            : existing.over_quota_policy;
          const webhookUrl =
            body.webhookUrl !== undefined
              ? validateWebhookUrl(body.webhookUrl)
              : existing.webhook_url;
          const nowMs = Date.now();
          await db.run(
            `UPDATE groups SET name = ?, mode = ?, over_quota_policy = ?, webhook_url = ?, updated_at_ms = ? WHERE id = ?`,
            [name || existing.name, mode, policy, webhookUrl, nowMs, groupId]
          );
          const snapshot = await buildGroupSnapshot(db, groupId, null, nowMs);
          return jsonResponse({ ok: true, snapshot });
        }
        if (method === 'DELETE') {
          await db.run(`DELETE FROM groups WHERE id = ?`, [groupId]);
          return jsonResponse({ ok: true, deleted: groupId });
        }
      }

      // POST /api/v1/admin/groups/:id/members
      const addMemberMatch = path.match(/^\/api\/v1\/admin\/groups\/([a-zA-Z0-9_-]+)\/members$/);
      if (addMemberMatch && method === 'POST') {
        const groupId = addMemberMatch[1];
        const group = await db.first(`SELECT * FROM groups WHERE id = ?`, [groupId]);
        if (!group) return errorResponse('Group not found', 404);

        const body = await readJsonBody(request);
        const name = sanitizeString(body.name, 64);
        if (!name) return errorResponse('Member name is required', 400);
        const boundEmail = normalizeEmail(body.boundEmail || '');
        const quotaGemini = clampQuotaPct(body.quotaGeminiPct ?? body.quotaPct ?? 20, 20);
        const quotaTp = clampQuotaPct(body.quotaThirdPartyPct ?? body.quotaPct ?? quotaGemini, 20);
        const isAdminFlag = body.isAdmin ? 1 : 0;

        const memberId = randomToken('mem', 8);
        const rawToken = randomToken('aum', 24);
        const tokenHash = await sha256Hex(rawToken);
        const nowMs = Date.now();

        await db.run(
          `INSERT INTO members (
             id, group_id, name, bound_email, token_hash,
             quota_gemini_pct, quota_third_party_pct, is_admin, locked, lock_reason,
             created_at_ms, updated_at_ms
           ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, '', ?, ?)`,
          [memberId, groupId, name, boundEmail, tokenHash, quotaGemini, quotaTp, isAdminFlag, nowMs, nowMs]
        );
        await db.run(`UPDATE groups SET updated_at_ms = ? WHERE id = ?`, [nowMs, groupId]);

        const memberRow = { id: memberId, name, bound_email: boundEmail };
        const inviteCode = buildInviteCode({
          baseUrl,
          deployHint,
          group,
          member: memberRow,
          rawToken,
        });

        return jsonResponse(
          {
            ok: true,
            member: {
              id: memberId,
              groupId,
              name,
              boundEmail,
              quotaGeminiPct: quotaGemini,
              quotaThirdPartyPct: quotaTp,
              isAdmin: isAdminFlag === 1,
            },
            token: rawToken,
            inviteCode,
          },
          201
        );
      }

      // GET /api/v1/admin/groups/:id/audit
      const auditMatch = path.match(/^\/api\/v1\/admin\/groups\/([a-zA-Z0-9_-]+)\/audit$/);
      if (auditMatch && method === 'GET') {
        const groupId = auditMatch[1];
        const events = await db.all(
          `SELECT id, member_id AS memberId, device_id AS deviceId, kind, detail, created_at_ms AS createdAtMs
           FROM audit_events WHERE group_id = ? ORDER BY created_at_ms DESC LIMIT 100`,
          [groupId]
        );
        return jsonResponse({ ok: true, events });
      }

      // POST /api/v1/admin/groups/:id/test-webhook
      const testWhMatch = path.match(/^\/api\/v1\/admin\/groups\/([a-zA-Z0-9_-]+)\/test-webhook$/);
      if (testWhMatch && method === 'POST') {
        const groupId = testWhMatch[1];
        const group = await db.first(`SELECT * FROM groups WHERE id = ?`, [groupId]);
        if (!group) return errorResponse('Group not found', 404);
        const body = await readJsonBody(request);
        const targetUrl =
          body.webhookUrl !== undefined
            ? validateWebhookUrl(body.webhookUrl)
            : String(group.webhook_url || '').trim();
        if (!targetUrl) {
          return errorResponse('请先配置 Webhook 地址', 400);
        }
        const outcome = await sendWebhookAlert(targetUrl, {
          event: 'test',
          title: `✦ [${group.name}] Antigravity Group Hub 告警通道测试`,
          text: 'Webhook 连通正常！当成员超出约定份额、触发防删高水位或被管理员锁定时，将自动推送通知至此群组。',
          groupId: group.id,
          groupName: group.name,
        });
        return jsonResponse({ ok: outcome.sent, outcome }, outcome.sent ? 200 : 502);
      }

      // PATCH / DELETE /api/v1/admin/members/:id
      const memberMatch = path.match(/^\/api\/v1\/admin\/members\/([a-zA-Z0-9_-]+)$/);
      if (memberMatch) {
        const memberId = memberMatch[1];
        const existing = await db.first(`SELECT * FROM members WHERE id = ?`, [memberId]);
        if (!existing) return errorResponse('Member not found', 404);

        if (method === 'PATCH') {
          const body = await readJsonBody(request);
          const name = body.name !== undefined ? sanitizeString(body.name, 64) : existing.name;
          const boundEmail =
            body.boundEmail !== undefined
              ? normalizeEmail(body.boundEmail)
              : existing.bound_email;
          const qGem =
            body.quotaGeminiPct !== undefined
              ? clampQuotaPct(body.quotaGeminiPct, existing.quota_gemini_pct)
              : existing.quota_gemini_pct;
          const qTp =
            body.quotaThirdPartyPct !== undefined
              ? clampQuotaPct(body.quotaThirdPartyPct, existing.quota_third_party_pct)
              : existing.quota_third_party_pct;
          const locked = body.locked !== undefined ? (body.locked ? 1 : 0) : existing.locked;
          const lockReason =
            body.lockReason !== undefined
              ? sanitizeString(body.lockReason, 160)
              : existing.lock_reason;
          const nowMs = Date.now();

          await db.run(
            `UPDATE members
             SET name = ?, bound_email = ?, quota_gemini_pct = ?, quota_third_party_pct = ?,
                 locked = ?, lock_reason = ?, updated_at_ms = ?
             WHERE id = ?`,
            [name || existing.name, boundEmail, qGem, qTp, locked, lockReason, nowMs, memberId]
          );
          await db.run(`UPDATE groups SET updated_at_ms = ? WHERE id = ?`, [nowMs, existing.group_id]);

          if (locked !== Number(existing.locked)) {
            const grp = await db.first(`SELECT name, webhook_url FROM groups WHERE id = ?`, [
              existing.group_id,
            ]);
            const kind = locked === 1 ? 'member_locked' : 'member_unlocked';
            const detail =
              locked === 1
                ? `管理员手动锁定成员「${name || existing.name}」${lockReason ? `：${lockReason}` : ''}`
                : `管理员已解锁成员「${name || existing.name}」`;
            await db.run(
              `INSERT INTO audit_events (group_id, member_id, device_id, kind, detail, created_at_ms)
               VALUES (?, ?, '', ?, ?, ?)`,
              [existing.group_id, memberId, kind, detail, nowMs]
            );
            if (grp?.webhook_url) {
              await sendWebhookAlert(grp.webhook_url, {
                event: kind,
                title: locked === 1 ? `🔒 [${grp.name}] 成员已锁定` : `🔓 [${grp.name}] 成员已解锁`,
                text: detail,
                groupId: existing.group_id,
                groupName: grp.name,
                memberName: name || existing.name,
              });
            }
          }
          return jsonResponse({ ok: true, id: memberId });
        }

        if (method === 'DELETE') {
          await db.run(`DELETE FROM members WHERE id = ?`, [memberId]);
          await db.run(`UPDATE groups SET updated_at_ms = ? WHERE id = ?`, [
            Date.now(),
            existing.group_id,
          ]);
          return jsonResponse({ ok: true, deleted: memberId });
        }
      }

      // POST /api/v1/admin/members/:id/rotate-token
      const rotateMatch = path.match(/^\/api\/v1\/admin\/members\/([a-zA-Z0-9_-]+)\/rotate-token$/);
      if (rotateMatch && method === 'POST') {
        const memberId = rotateMatch[1];
        const member = await db.first(`SELECT * FROM members WHERE id = ?`, [memberId]);
        if (!member) return errorResponse('Member not found', 404);
        const group = await db.first(`SELECT * FROM groups WHERE id = ?`, [member.group_id]);
        if (!group) return errorResponse('Group not found', 404);

        const rawToken = randomToken('aum', 24);
        const tokenHash = await sha256Hex(rawToken);
        await db.run(`UPDATE members SET token_hash = ?, updated_at_ms = ? WHERE id = ?`, [
          tokenHash,
          Date.now(),
          memberId,
        ]);
        const inviteCode = buildInviteCode({
          baseUrl,
          deployHint,
          group,
          member,
          rawToken,
        });
        return jsonResponse({ ok: true, token: rawToken, inviteCode });
      }
    }

    return errorResponse('Not found', 404);
  } catch (err) {
    const status = Number(err?.status) || 500;
    const message = err instanceof Error ? err.message : 'Internal error';
    return errorResponse(message, status);
  }
}
