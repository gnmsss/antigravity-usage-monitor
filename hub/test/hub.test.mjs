import assert from 'node:assert/strict';
import test from 'node:test';

import { createHubHttpServer, openSqliteHubDb } from '../src/server.mjs';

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
