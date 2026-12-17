import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { createHubHttpServer, openSqliteHubDb } from '../src/server.mjs';
import { buildWebhookRequest, sendWebhookAlert } from '../src/webhooks.mjs';
import worker from '../src/worker.mjs';

async function startTestHub(adminKey = 'test-admin-secret-12345') {
  const db = openSqliteHubDb(':memory:');
  const server = createHubHttpServer({ db, adminKey });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  const baseUrl = `http://127.0.0.1:${port}`;
  return {
    baseUrl,
    adminKey,
    async close() {
      await new Promise((resolve) => server.close(resolve));
      db.close();
    },
  };
}

async function reqJson(baseUrl, path, { method = 'GET', headers = {}, body } = {}) {
  const res = await fetch(`${baseUrl}${path}`, {
    method,
    headers: { 'content-type': 'application/json', ...headers },
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
  const json = await res.json();
  return { status: res.status, json };
}

test('Shared Pool mode: dual-pool share math, high-watermark protection, email isolation & invite code', async () => {
  const hub = await startTestHub();
  try {
    const adminHeaders = { 'x-admin-key': hub.adminKey };

    // Health check & HTML UI check
    const health = await reqJson(hub.baseUrl, '/api/v1/health');
    assert.equal(health.status, 200);
    assert.equal(health.json.ok, true);
    assert.equal(health.json.runtime, 'node-sqlite');

    const htmlRes = await fetch(`${hub.baseUrl}/`);
    assert.equal(htmlRes.status, 200);
    const htmlText = await htmlRes.text();
    assert.ok(htmlText.includes('私有群组看板'));

    // Unauthorized admin request rejected
    const unauth = await reqJson(hub.baseUrl, '/api/v1/admin/groups');
    assert.equal(unauth.status, 401);

    // Create shared_pool family group
    const created = await reqJson(hub.baseUrl, '/api/v1/admin/groups', {
      method: 'POST',
      headers: adminHeaders,
      body: { name: '家庭车队', mode: 'shared_pool' },
    });
    assert.equal(created.status, 201);
    const groupId = created.json.id;

    // Add Alice (20% Gemini / 20% 3P) and Bob (30% Gemini / 30% 3P)
    const aliceRes = await reqJson(hub.baseUrl, `/api/v1/admin/groups/${groupId}/members`, {
      method: 'POST',
      headers: adminHeaders,
      body: {
        name: 'Alice',
        boundEmail: 'alice@gmail.com',
        quotaGeminiPct: 20,
        quotaThirdPartyPct: 20,
        isAdmin: true,
      },
    });
    assert.equal(aliceRes.status, 201);
    assert.ok(aliceRes.json.inviteCode.startsWith('aum-hub://join?d='));

    // Verify invite code payload decodes cleanly
    const encoded = aliceRes.json.inviteCode.split('?d=')[1];
    const decodedInvite = JSON.parse(Buffer.from(encoded, 'base64url').toString('utf8'));
    assert.equal(decodedInvite.groupId, groupId);
    assert.equal(decodedInvite.mode, 'shared_pool');
    assert.equal(decodedInvite.boundEmail, 'alice@gmail.com');
    assert.equal(decodedInvite.token, aliceRes.json.token);

    const bobRes = await reqJson(hub.baseUrl, `/api/v1/admin/groups/${groupId}/members`, {
      method: 'POST',
      headers: adminHeaders,
      body: {
        name: 'Bob',
        boundEmail: 'bob@gmail.com',
        quotaGeminiPct: 30,
        quotaThirdPartyPct: 30,
      },
    });
    assert.equal(bobRes.status, 201);

    const today = new Date().toISOString().slice(0, 10);

    // Alice syncs $6 Gemini + $2 3P, with shared official pool at 50% Gemini weekly & 20% 3P weekly
    const syncAlice = await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${aliceRes.json.token}` },
      body: {
        deviceId: 'dev_alice_win',
        deviceLabel: 'Windows-x64',
        appVersion: '0.8.0',
        accountEmail: 'alice@gmail.com',
        buckets: [
          { dayKey: today, pool: 'gemini', inputTokens: 100000, outputTokens: 20000, costUsd: 6.0, requests: 12 },
          { dayKey: today, pool: 'third_party', inputTokens: 20000, outputTokens: 5000, costUsd: 2.0, requests: 3 },
        ],
        officialQuota: {
          hasSnapshot: true,
          capturedAtMs: Date.now(),
          planTier: 'Google AI Ultra',
          gemini5hUsedPct: 40,
          geminiWeeklyUsedPct: 50,
          thirdParty5hUsedPct: 10,
          thirdPartyWeeklyUsedPct: 20,
        },
      },
    });
    assert.equal(syncAlice.status, 200);
    assert.equal(syncAlice.json.syncStatus.accepted, true);

    // Bob syncs $4 Gemini
    const syncBob = await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${bobRes.json.token}` },
      body: {
        deviceId: 'dev_bob_mac',
        deviceLabel: 'macOS-arm64',
        appVersion: '0.8.0',
        accountEmail: 'bob@gmail.com',
        buckets: [
          { dayKey: today, pool: 'gemini', inputTokens: 80000, outputTokens: 10000, costUsd: 4.0, requests: 8 },
        ],
      },
    });
    assert.equal(syncBob.status, 200);

    // Total Gemini spend = $10 -> Alice = 60% of 50% weekly pool = 30% pool share (> 20% quota => overQuota!)
    // Bob = 40% of 50% weekly pool = 20% pool share (< 30% quota => ok!)
    const aliceSnap = syncBob.json.members.find((m) => m.name === 'Alice');
    const bobSnap = syncBob.json.members.find((m) => m.name === 'Bob');
    assert.equal(aliceSnap.geminiShareOfPoolPct, 30);
    assert.equal(aliceSnap.geminiOverQuota, true);
    assert.equal(bobSnap.geminiShareOfPoolPct, 20);
    assert.equal(bobSnap.geminiOverQuota, false);

    // Email isolation: Bob switches to personal account -> sync skipped cleanly
    const syncBobPersonal = await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${bobRes.json.token}` },
      body: {
        deviceId: 'dev_bob_mac',
        accountEmail: 'bob-personal@gmail.com',
        buckets: [
          { dayKey: today, pool: 'gemini', inputTokens: 999999, outputTokens: 999999, costUsd: 99.0, requests: 50 },
        ],
      },
    });
    assert.equal(syncBobPersonal.status, 200);
    assert.equal(syncBobPersonal.json.syncStatus.emailSkipped, true);
    assert.equal(syncBobPersonal.json.members.find((m) => m.name === 'Bob').weekCostUsd, 4.0);

    // High-watermark protection: Bob deletes local logs and reports $1 instead of $4 -> $4 preserved + audit logged!
    const syncBobLower = await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${bobRes.json.token}` },
      body: {
        deviceId: 'dev_bob_mac',
        accountEmail: 'bob@gmail.com',
        buckets: [
          { dayKey: today, pool: 'gemini', inputTokens: 1000, outputTokens: 200, costUsd: 1.0, requests: 1 },
        ],
      },
    });
    assert.equal(syncBobLower.status, 200);
    assert.equal(syncBobLower.json.syncStatus.highWatermarkTriggered, 1);
    assert.equal(syncBobLower.json.members.find((m) => m.name === 'Bob').weekCostUsd, 4.0);
    assert.equal(syncBobLower.json.auditSummary.highWatermarkProtections, 1);
  } finally {
    await hub.close();
  }
});

test('Independent Pool mode: multi-device aggregation and independent official quotas', async () => {
  const hub = await startTestHub();
  try {
    const adminHeaders = { 'x-admin-key': hub.adminKey };

    const created = await reqJson(hub.baseUrl, '/api/v1/admin/groups', {
      method: 'POST',
      headers: adminHeaders,
      body: { name: '我的多账号与多设备', mode: 'independent_pool' },
    });
    assert.equal(created.status, 201);
    const groupId = created.json.id;

    const mainAcc = await reqJson(hub.baseUrl, `/api/v1/admin/groups/${groupId}/members`, {
      method: 'POST',
      headers: adminHeaders,
      body: { name: '主账号（公司+家里）', boundEmail: 'me@gmail.com' },
    });
    const altAcc = await reqJson(hub.baseUrl, `/api/v1/admin/groups/${groupId}/members`, {
      method: 'POST',
      headers: adminHeaders,
      body: { name: '备用独享号', boundEmail: 'alt@gmail.com' },
    });

    const today = new Date().toISOString().slice(0, 10);

    // Same member syncs from TWO devices (Windows desktop + MacBook)
    await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${mainAcc.json.token}` },
      body: {
        deviceId: 'dev_win_office',
        deviceLabel: 'Windows-x64',
        accountEmail: 'me@gmail.com',
        buckets: [{ dayKey: today, pool: 'gemini', inputTokens: 50000, outputTokens: 10000, costUsd: 3.5, requests: 5 }],
        officialQuota: { hasSnapshot: true, capturedAtMs: Date.now() - 60000, gemini5hUsedPct: 35, geminiWeeklyUsedPct: 22 },
      },
    });
    await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${mainAcc.json.token}` },
      body: {
        deviceId: 'dev_mac_home',
        deviceLabel: 'macOS-arm64',
        accountEmail: 'me@gmail.com',
        buckets: [{ dayKey: today, pool: 'gemini', inputTokens: 30000, outputTokens: 8000, costUsd: 2.0, requests: 4 }],
        officialQuota: { hasSnapshot: true, capturedAtMs: Date.now(), gemini5hUsedPct: 48, geminiWeeklyUsedPct: 29 },
      },
    });

    // Second independent account syncs its OWN independent quota
    const altSync = await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${altAcc.json.token}` },
      body: {
        deviceId: 'dev_linux_vps',
        deviceLabel: 'Linux-x86_64',
        accountEmail: 'alt@gmail.com',
        buckets: [{ dayKey: today, pool: 'third_party', inputTokens: 40000, outputTokens: 12000, costUsd: 5.0, requests: 7 }],
        officialQuota: { hasSnapshot: true, capturedAtMs: Date.now(), gemini5hUsedPct: 5, geminiWeeklyUsedPct: 3, thirdParty5hUsedPct: 60, thirdPartyWeeklyUsedPct: 45 },
      },
    });

    assert.equal(altSync.status, 200);
    assert.equal(altSync.json.group.mode, 'independent_pool');
    assert.equal(altSync.json.sharedOfficialQuota, null);

    const mainSnap = altSync.json.members.find((m) => m.name === '主账号（公司+家里）');
    const altSnap = altSync.json.members.find((m) => m.name === '备用独享号');
    assert.equal(mainSnap.deviceCount, 2);
    assert.equal(mainSnap.weekCostUsd, 5.5); // $3.5 + $2.0 aggregated across 2 devices!
    assert.equal(mainSnap.independentQuota.gemini5hUsedPct, 48); // freshest device snapshot
    assert.equal(altSnap.deviceCount, 1);
    assert.equal(altSnap.independentQuota.gemini5hUsedPct, 5); // independent pool!
    assert.equal(altSnap.independentQuota.thirdParty5hUsedPct, 60);
    assert.equal(altSync.json.totals.activeDevices, 3);
    assert.equal(altSync.json.totals.weekCostUsd, 10.5);
  } finally {
    await hub.close();
  }
});

test('Phase 2: auto_lock dual-pool guardPolicy, admin exemption & deduplicated webhook alerts', async () => {
  const receivedWebhooks = [];
  const webhookServer = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    receivedWebhooks.push(JSON.parse(Buffer.concat(chunks).toString('utf8')));
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end('{"ok":true}');
  });
  await new Promise((resolve) => webhookServer.listen(0, '127.0.0.1', resolve));
  const whUrl = `http://127.0.0.1:${webhookServer.address().port}/hook`;

  const hub = await startTestHub();
  try {
    // Verify multi-platform payload builders
    assert.equal(
      buildWebhookRequest('https://open.feishu.cn/open-apis/bot/v2/hook/abc', {
        title: 'T',
        text: 'B',
      }).body.msg_type,
      'text'
    );
    assert.equal(
      buildWebhookRequest('https://oapi.dingtalk.com/robot/send?access_token=x', {
        title: 'T',
        text: 'B',
      }).body.msgtype,
      'text'
    );
    assert.equal(
      buildWebhookRequest('https://discord.com/api/webhooks/1/2', {
        title: 'T',
        text: 'B',
      }).body.content,
      'T\nB'
    );
    assert.equal(
      buildWebhookRequest('telegram://123456:ABC_def-789/-100999', { title: 'T', text: 'B' }).url,
      'https://api.telegram.org/bot123456:ABC_def-789/sendMessage'
    );

    const adminHeaders = { 'x-admin-key': hub.adminKey };
    const created = await reqJson(hub.baseUrl, '/api/v1/admin/groups', {
      method: 'POST',
      headers: adminHeaders,
      body: {
        name: '家庭管控组',
        mode: 'shared_pool',
        overQuotaPolicy: 'auto_lock',
        webhookUrl: whUrl,
      },
    });
    const groupId = created.json.id;

    // Test admin webhook test endpoint
    const whTest = await reqJson(hub.baseUrl, `/api/v1/admin/groups/${groupId}/test-webhook`, {
      method: 'POST',
      headers: adminHeaders,
      body: {},
    });
    assert.equal(whTest.status, 200);
    assert.equal(receivedWebhooks.length, 1);
    assert.equal(receivedWebhooks[0].event, 'test');

    // Add Admin (exempt from auto_lock, 60% quota) and Member Bob (20% Gemini / 20% 3P)
    const adminMem = await reqJson(hub.baseUrl, `/api/v1/admin/groups/${groupId}/members`, {
      method: 'POST',
      headers: adminHeaders,
      body: { name: 'Owner', quotaGeminiPct: 60, quotaThirdPartyPct: 60, isAdmin: true },
    });
    const bobMem = await reqJson(hub.baseUrl, `/api/v1/admin/groups/${groupId}/members`, {
      method: 'POST',
      headers: adminHeaders,
      body: { name: 'Bob', quotaGeminiPct: 20, quotaThirdPartyPct: 20, isAdmin: false },
    });

    const today = new Date().toISOString().slice(0, 10);

    // Owner syncs small baseline ($2 Gemini, $10 3P) + official weekly pool (60% Gemini, 20% 3P)
    const ownerSync = await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${adminMem.json.token}` },
      body: {
        deviceId: 'dev_owner',
        buckets: [
          { dayKey: today, pool: 'gemini', inputTokens: 10000, outputTokens: 2000, costUsd: 2.0, requests: 2 },
          { dayKey: today, pool: 'third_party', inputTokens: 50000, outputTokens: 10000, costUsd: 10.0, requests: 5 },
        ],
        officialQuota: {
          hasSnapshot: true,
          capturedAtMs: Date.now(),
          gemini5hUsedPct: 40,
          geminiWeeklyUsedPct: 60,
          thirdParty5hUsedPct: 10,
          thirdPartyWeeklyUsedPct: 20,
        },
      },
    });
    assert.equal(ownerSync.json.guardPolicy.isAdminExempt, true);
    assert.equal(ownerSync.json.guardPolicy.blockGemini, false);

    // Bob syncs heavy Gemini ($8 -> 80% of 60% = 48% > 20% quota => OVER!) but tiny 3P ($1 -> 9% of 20% = 1.8% < 20% => OK!)
    const bobSync = await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${bobMem.json.token}` },
      body: {
        deviceId: 'dev_bob',
        buckets: [
          { dayKey: today, pool: 'gemini', inputTokens: 80000, outputTokens: 20000, costUsd: 8.0, requests: 10 },
          { dayKey: today, pool: 'third_party', inputTokens: 5000, outputTokens: 1000, costUsd: 1.0, requests: 1 },
        ],
      },
    });
    assert.equal(bobSync.status, 200);
    assert.equal(bobSync.json.guardPolicy.blockGemini, true);
    assert.equal(bobSync.json.guardPolicy.blockThirdParty, false); // Dual-pool independent allow!
    assert.equal(receivedWebhooks.length, 2); // Over-quota Gemini alert delivered!
    assert.equal(receivedWebhooks[1].event, 'over_quota_gemini');

    // Second sync within 4h cooldown must NOT duplicate webhook
    await reqJson(hub.baseUrl, '/api/v1/sync', {
      method: 'POST',
      headers: { authorization: `Bearer ${bobMem.json.token}` },
      body: {
        deviceId: 'dev_bob',
        buckets: [
          { dayKey: today, pool: 'gemini', inputTokens: 85000, outputTokens: 21000, costUsd: 8.5, requests: 11 },
        ],
      },
    });
    assert.equal(receivedWebhooks.length, 2); // Deduplicated!

    // Fast POST /api/v1/guard endpoint reflects exact state
    const guardCheck = await reqJson(hub.baseUrl, '/api/v1/guard', {
      method: 'POST',
      headers: { authorization: `Bearer ${bobMem.json.token}` },
    });
    assert.equal(guardCheck.status, 200);
    assert.equal(guardCheck.json.guardPolicy.blockGemini, true);
    assert.equal(guardCheck.json.guardPolicy.blockThirdParty, false);

    // Admin manually locks Bob -> BOTH pools blocked immediately + lock webhook delivered
    await reqJson(hub.baseUrl, `/api/v1/admin/members/${bobMem.json.member.id}`, {
      method: 'PATCH',
      headers: adminHeaders,
      body: { locked: true, lockReason: '请先对账' },
    });
    const guardLocked = await reqJson(hub.baseUrl, '/api/v1/guard', {
      method: 'POST',
      headers: { authorization: `Bearer ${bobMem.json.token}` },
    });
    assert.equal(guardLocked.json.guardPolicy.locked, true);
    assert.equal(guardLocked.json.guardPolicy.blockGemini, true);
    assert.equal(guardLocked.json.guardPolicy.blockThirdParty, true);
    assert.equal(receivedWebhooks.length, 3);
    assert.equal(receivedWebhooks[2].event, 'member_locked');
  } finally {
    await hub.close();
    await new Promise((resolve) => webhookServer.close(resolve));
  }
});

test('Cloudflare Workers + strict D1 adapter & schema.sql/wrangler.jsonc compatibility', async () => {
  const hubRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
  const wranglerRaw = fs.readFileSync(path.join(hubRoot, 'wrangler.jsonc'), 'utf8');
  const wranglerObj = JSON.parse(wranglerRaw);
  assert.equal(wranglerObj.main, 'src/worker.mjs');
  assert.equal(wranglerObj.d1_databases?.[0]?.binding, 'DB');

  const schemaSql = fs.readFileSync(path.join(hubRoot, 'schema.sql'), 'utf8');
  assert.ok(
    !/\bPRAGMA\b/i.test(schemaSql),
    'schema.sql must not contain PRAGMA statements for Cloudflare D1 compatibility'
  );

  const sqlite = new DatabaseSync(':memory:');
  sqlite.exec('PRAGMA foreign_keys = ON;');
  const statements = schemaSql
    .split(/;\s*(?:\r?\n|$)/)
    .map((s) => s.trim())
    .filter((s) => s && !s.split('\n').every((l) => !l.trim() || l.trim().startsWith('--')));
  for (const stmtSql of statements) {
    sqlite.exec(stmtSql + ';');
  }

  function validateD1Params(params, sql) {
    for (let i = 0; i < params.length; i++) {
      const v = params[i];
      if (v === undefined) {
        throw new Error(`D1_TYPE_ERROR: undefined bind param #${i} in SQL: ${sql}`);
      }
      if (typeof v === 'boolean') {
        throw new Error(`D1_TYPE_ERROR: boolean bind param #${i} in SQL: ${sql}`);
      }
      if (typeof v === 'number' && !Number.isFinite(v)) {
        throw new Error(`D1_TYPE_ERROR: non-finite number bind param #${i} in SQL: ${sql}`);
      }
      if (v !== null && typeof v !== 'string' && typeof v !== 'number' && !(v instanceof Uint8Array)) {
        throw new Error(`D1_TYPE_ERROR: unsupported ${typeof v} bind param #${i} in SQL: ${sql}`);
      }
    }
  }

  const d1 = {
    prepare(sql) {
      const makeBound = (params) => ({
        bind(...more) {
          validateD1Params(more, sql);
          return makeBound(more);
        },
        async first() {
          return sqlite.prepare(sql).get(...params) ?? null;
        },
        async all() {
          return { results: sqlite.prepare(sql).all(...params), success: true, meta: { duration: 1 } };
        },
        async run() {
          const info = sqlite.prepare(sql).run(...params);
          return { success: true, meta: { changes: info.changes ?? 0 } };
        },
      });
      return makeBound([]);
    },
  };

  const ADMIN_KEY = 'cf-d1-test-admin-secret';
  const env = { DB: d1, AGY_HUB_ADMIN_KEY: ADMIN_KEY, PUBLIC_BASE_URL: 'https://test-hub.example.workers.dev' };
  const waitUntilPromises = [];
  const ctx = {
    waitUntil(p) {
      waitUntilPromises.push(Promise.resolve(p));
    },
  };

  async function callWorker(method, reqPath, { body, headers = {} } = {}) {
    const req = new Request(`https://test-hub.example.workers.dev${reqPath}`, {
      method,
      headers: { 'content-type': 'application/json', ...headers },
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
    const res = await worker.fetch(req, env, ctx);
    const text = await res.text();
    let json = null;
    try {
      json = JSON.parse(text);
    } catch {}
    return { status: res.status, text, json };
  }

  const receivedWebhooks = [];
  const webhookServer = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    receivedWebhooks.push(JSON.parse(Buffer.concat(chunks).toString('utf8')));
    res.writeHead(200, { 'content-type': 'application/json' });
    res.end('{"ok":true}');
  });
  await new Promise((resolve) => webhookServer.listen(0, '127.0.0.1', resolve));
  const whUrl = `http://127.0.0.1:${webhookServer.address().port}/hook`;

  try {
    const noDbRes = await worker.fetch(new Request('https://test-hub.example.workers.dev/api/v1/health'), {}, ctx);
    assert.equal(noDbRes.status, 500);

    const health = await callWorker('GET', '/api/v1/health');
    assert.equal(health.status, 200);
    assert.equal(health.json.runtime, 'cloudflare-d1');
    assert.equal(health.json.deployHint, 'cloudflare');

    const html = await callWorker('GET', '/');
    assert.equal(html.status, 200);
    assert.ok(html.text.includes('Cloudflare Workers + D1'));

    const grp = await callWorker('POST', '/api/v1/admin/groups', {
      headers: { 'x-admin-key': ADMIN_KEY },
      body: { name: 'CF 家庭组', mode: 'shared_pool', overQuotaPolicy: 'auto_lock', webhookUrl: whUrl },
    });
    assert.equal(grp.status, 201);
    const groupId = grp.json.id;

    const owner = await callWorker('POST', `/api/v1/admin/groups/${groupId}/members`, {
      headers: { 'x-admin-key': ADMIN_KEY },
      body: { name: 'Owner', boundEmail: 'owner@fam.test', quotaGeminiPct: 60, quotaThirdPartyPct: 60, isAdmin: true },
    });
    const bob = await callWorker('POST', `/api/v1/admin/groups/${groupId}/members`, {
      headers: { 'x-admin-key': ADMIN_KEY },
      body: { name: 'Bob', boundEmail: 'bob@fam.test', quotaGeminiPct: 20, quotaThirdPartyPct: 20 },
    });
    assert.equal(owner.status, 201);
    assert.equal(bob.status, 201);

    const today = new Date().toISOString().slice(0, 10);
    const s1 = await callWorker('POST', '/api/v1/sync', {
      headers: { authorization: `Bearer ${owner.json.token}` },
      body: {
        deviceId: 'dev_owner',
        accountEmail: 'owner@fam.test',
        buckets: [{ dayKey: today, pool: 'gemini', inputTokens: 10000, outputTokens: 2000, costUsd: 5.0, requests: 10 }],
        officialQuota: { hasSnapshot: true, gemini5hUsedPct: 40, geminiWeeklyUsedPct: 60 },
      },
    });
    assert.equal(s1.status, 200);
    assert.equal(s1.json.guardPolicy.blockGemini, false);

    const s2 = await callWorker('POST', '/api/v1/sync', {
      headers: { authorization: `Bearer ${bob.json.token}` },
      body: {
        deviceId: 'dev_bob',
        accountEmail: 'bob@fam.test',
        buckets: [{ dayKey: today, pool: 'gemini', inputTokens: 10000, outputTokens: 2000, costUsd: 5.0, requests: 10 }],
        officialQuota: { hasSnapshot: false },
      },
    });
    assert.equal(s2.status, 200);
    assert.equal(s2.json.guardPolicy.blockGemini, true);
    assert.equal(s2.json.guardPolicy.blockThirdParty, false);
    assert.equal(receivedWebhooks.length, 1);

    const g1 = await callWorker('POST', '/api/v1/guard', {
      headers: { authorization: `Bearer ${bob.json.token}` },
      body: {},
    });
    assert.equal(g1.status, 200);
    assert.equal(g1.json.guardPolicy.blockGemini, true);

    const delG = await callWorker('DELETE', `/api/v1/admin/groups/${groupId}`, {
      headers: { 'x-admin-key': ADMIN_KEY },
    });
    assert.equal(delG.status, 200);
    await Promise.all(waitUntilPromises);
  } finally {
    await new Promise((resolve) => webhookServer.close(resolve));
    sqlite.close();
  }
});

test('Webhook error detection: HTTP 200 platform errors (Feishu/DingTalk/Telegram) reported as failed', async () => {
  let mode = 'dingtalk_err';
  const mockSrv = http.createServer(async (req, res) => {
    for await (const _ of req) {}
    res.writeHead(200, { 'content-type': 'application/json' });
    if (mode === 'dingtalk_err') res.end(JSON.stringify({ errcode: 310000, errmsg: 'keywords not in content' }));
    else if (mode === 'feishu_err') res.end(JSON.stringify({ code: 19024, msg: 'Key Words Not Found' }));
    else if (mode === 'tg_err') res.end(JSON.stringify({ ok: false, description: 'Bad Request: chat not found' }));
    else res.end(JSON.stringify({ code: 0, msg: 'success' }));
  });
  await new Promise((r) => mockSrv.listen(0, '127.0.0.1', r));
  const url = `http://127.0.0.1:${mockSrv.address().port}/hook`;
  try {
    const r1 = await sendWebhookAlert(url, { event: 'test', title: 'T', text: 'B' });
    assert.equal(r1.sent, false);
    assert.ok(r1.reason.includes('310000'));

    mode = 'feishu_err';
    const r2 = await sendWebhookAlert(url, { event: 'test', title: 'T', text: 'B' });
    assert.equal(r2.sent, false);
    assert.ok(r2.reason.includes('19024'));

    mode = 'tg_err';
    const r3 = await sendWebhookAlert(url, { event: 'test', title: 'T', text: 'B' });
    assert.equal(r3.sent, false);
    assert.ok(r3.reason.includes('chat not found'));

    mode = 'ok';
    const r4 = await sendWebhookAlert(url, { event: 'test', title: 'T', text: 'B' });
    assert.equal(r4.sent, true);
  } finally {
    await new Promise((r) => mockSrv.close(r));
  }
});
