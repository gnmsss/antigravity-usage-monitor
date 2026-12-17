// Self-contained responsive Light/Dark Web Dashboard & Admin Panel for Group Hub.
// Zero external scripts, zero CDN requests, works identically on Cloudflare Workers & Docker VPS.

export function renderDashboardHtml({ runtime, version }) {
  const runtimeLabel = runtime === 'cloudflare-d1' ? 'Cloudflare Workers + D1' : 'Docker / VPS + SQLite';
  return `<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>Antigravity Usage Monitor — 私有群组看板</title>
<style>
  :root {
    --bg: #0f1117; --card: #171a23; --sub: #1f2430; --border: #2a3142;
    --text: #eef1f7; --muted: #98a2b3; --accent: #5b8cff;
    --green: #32d583; --amber: #fdb022; --red: #f97066;
  }
  @media (prefers-color-scheme: light) {
    :root {
      --bg: #f5f7fb; --card: #ffffff; --sub: #eef2f8; --border: #d8e0ec;
      --text: #141925; --muted: #5c667a; --accent: #2f6bff;
      --green: #12b76a; --amber: #dc6803; --red: #d92d20;
    }
  }
  * { box-sizing: border-box; }
  body { margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", sans-serif; background: var(--bg); color: var(--text); }
  .wrap { max-width: 1040px; margin: 0 auto; padding: 24px 16px 64px; }
  header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; margin-bottom: 20px; }
  .brand { display: flex; align-items: center; gap: 10px; }
  .star { color: var(--accent); font-size: 22px; }
  h1 { margin: 0; font-size: 19px; font-weight: 650; }
  .badge { display: inline-flex; align-items: center; gap: 5px; font-size: 11px; padding: 3px 9px; border-radius: 999px; background: var(--sub); border: 1px solid var(--border); color: var(--muted); }
  .badge.accent { color: var(--accent); border-color: color-mix(in srgb, var(--accent) 45%, transparent); }
  .badge.green { color: var(--green); }
  .badge.red { color: var(--red); }
  .card { background: var(--card); border: 1px solid var(--border); border-radius: 14px; padding: 18px; margin-bottom: 16px; }
  .row { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
  .between { justify-content: space-between; }
  input, select, button { font: inherit; font-size: 13px; border-radius: 8px; border: 1px solid var(--border); background: var(--sub); color: var(--text); padding: 8px 12px; }
  input, select { min-width: 180px; }
  button { cursor: pointer; font-weight: 500; }
  button.primary { background: var(--accent); color: #fff; border-color: var(--accent); }
  button.danger { color: var(--red); }
  button:hover { opacity: 0.9; }
  .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 12px; margin-top: 12px; }
  .stat { background: var(--sub); border: 1px solid var(--border); border-radius: 10px; padding: 12px 14px; }
  .stat .k { font-size: 11.5px; color: var(--muted); margin-bottom: 4px; }
  .stat .v { font-size: 20px; font-weight: 700; }
  .bar-track { height: 7px; border-radius: 999px; background: var(--border); overflow: hidden; margin-top: 6px; }
  .bar-fill { height: 100%; border-radius: 999px; background: var(--accent); }
  .bar-fill.green { background: var(--green); }
  .bar-fill.amber { background: var(--amber); }
  .bar-fill.red { background: var(--red); }
  table { width: 100%; border-collapse: collapse; margin-top: 12px; font-size: 13px; }
  th, td { text-align: left; padding: 10px 8px; border-bottom: 1px solid var(--border); vertical-align: middle; }
  th { color: var(--muted); font-size: 11.5px; font-weight: 600; }
  .mono { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 12px; }
  .invite-box { margin-top: 12px; padding: 12px; border-radius: 10px; background: var(--sub); border: 1px dashed var(--accent); word-break: break-all; }
  .toast { margin-bottom: 14px; padding: 10px 14px; border-radius: 10px; font-size: 13px; border: 1px solid var(--border); background: var(--sub); }
  .toast.ok { border-color: color-mix(in srgb, var(--green) 55%, transparent); color: var(--green); }
  .toast.err { border-color: color-mix(in srgb, var(--red) 55%, transparent); color: var(--red); }
  .field-group { display: inline-flex; align-items: center; gap: 5px; font-size: 12px; color: var(--muted); }
  .field-group input[type="number"] { width: 72px; min-width: 72px; padding: 7px 8px; }
  .check-label { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; color: var(--muted); cursor: pointer; user-select: none; }
  .check-label input[type="checkbox"] { min-width: auto; width: 15px; height: 15px; padding: 0; margin: 0; }
  .muted { color: var(--muted); font-size: 12px; }
  .hidden { display: none !important; }
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div class="brand">
      <span class="star">✦</span>
      <div>
        <h1>Antigravity Usage Monitor · 私有群组看板</h1>
        <div class="muted">纯数值汇总 · 绝不上传对话正文或 Google 凭据 · ${runtimeLabel} · v${version}</div>
      </div>
    </div>
    <div class="row">
      <span class="badge accent" id="runtimeBadge">${runtimeLabel}</span>
      <button id="logoutBtn" class="hidden" onclick="logout()">退出登录</button>
    </div>
  </header>

  <div id="toastBox" class="toast hidden"></div>

  <div id="loginCard" class="card">
    <h2 style="margin:0 0 10px;font-size:15px;">访问你的私有看板</h2>
    <div class="row">
      <select id="authType">
        <option value="admin">管理员密钥（AGY_HUB_ADMIN_KEY）</option>
        <option value="member">成员 Token（aum_...）</option>
      </select>
      <input id="authSecret" type="password" placeholder="粘贴管理员密钥或成员 Token" style="flex:1;" onkeydown="if(event.key==='Enter')login()" />
      <button class="primary" onclick="login()">进入看板</button>
    </div>
    <div id="loginErr" class="muted" style="color:var(--red);margin-top:8px;"></div>
  </div>

  <div id="adminControls" class="card hidden">
    <div class="row between" style="margin-bottom:12px;">
      <strong>群组管理（同时支持「家庭共享池」与「多账号/多设备独立池」）</strong>
      <button onclick="loadData()">刷新</button>
    </div>
    <div class="row">
      <input id="newGroupName" placeholder="新建群组名称（如：家庭车队 / 我的多设备）" style="flex:1;" />
      <select id="newGroupMode">
        <option value="shared_pool">共享池模式（家庭组拼车分摊）</option>
        <option value="independent_pool">独立池模式（多账号 / 多设备汇总）</option>
      </select>
      <button class="primary" onclick="createGroup()">创建群组</button>
    </div>
    <div id="inviteBox" class="invite-box hidden">
      <div class="row between">
        <strong>成员邀请码（复制后在桌面客户端「设置 › 群组同步」一键粘贴加入）：</strong>
        <button onclick="copyInvite()">复制邀请码</button>
      </div>
      <div id="inviteText" class="mono" style="margin-top:6px;"></div>
    </div>
  </div>

  <div id="groupsRoot"></div>
</div>

<script>
const STORAGE_KEY = 'aum_hub_auth_v1';
let auth = null;
let lastInviteCode = '';

function loadSavedAuth() {
  try {
    const raw = sessionStorage.getItem(STORAGE_KEY);
    if (raw) auth = JSON.parse(raw);
  } catch {}
}

function logout() {
  auth = null;
  sessionStorage.removeItem(STORAGE_KEY);
  document.getElementById('loginCard').classList.remove('hidden');
  document.getElementById('adminControls').classList.add('hidden');
  document.getElementById('logoutBtn').classList.add('hidden');
  document.getElementById('groupsRoot').innerHTML = '';
}

async function api(path, opts = {}) {
  const headers = Object.assign({ 'content-type': 'application/json' }, opts.headers || {});
  if (auth?.type === 'admin') headers['x-admin-key'] = auth.secret;
  if (auth?.type === 'member') headers['authorization'] = 'Bearer ' + auth.secret;
  const res = await fetch(path, Object.assign({}, opts, { headers }));
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || ('HTTP ' + res.status));
  return data;
}

async function login() {
  const type = document.getElementById('authType').value;
  const secret = document.getElementById('authSecret').value.trim();
  const errEl = document.getElementById('loginErr');
  errEl.textContent = '';
  if (!secret) { errEl.textContent = '请输入密钥'; return; }
  auth = { type, secret };
  try {
    await loadData();
    sessionStorage.setItem(STORAGE_KEY, JSON.stringify(auth));
    document.getElementById('loginCard').classList.add('hidden');
    document.getElementById('logoutBtn').classList.remove('hidden');
  } catch (e) {
    auth = null;
    errEl.textContent = e.message;
  }
}

function barColor(pct) {
  if (pct >= 95) return 'red';
  if (pct >= 75) return 'amber';
  return 'green';
}

function esc(s) {
  return String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
}

function fmtUsd(v) { return '$' + Number(v || 0).toFixed(2); }
function fmtAge(ms) {
  if (!ms) return '尚未同步';
  const sec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (sec < 60) return sec + ' 秒前';
  if (sec < 3600) return Math.floor(sec / 60) + ' 分钟前';
  if (sec < 86400) return Math.floor(sec / 3600) + ' 小时前';
  return Math.floor(sec / 86400) + ' 天前';
}

function renderGroupCard(snap, isAdmin, meta = {}) {
  const g = snap.group;
  const isShared = g.mode === 'shared_pool';
  const modeBadge = isShared
    ? '<span class="badge accent">共享池 · 家庭拼车</span>'
    : '<span class="badge green">独立池 · 多账号/多设备</span>';
  const policyLabels = { notify: '策略：仅提醒', manual_lock: '策略：手动锁定', auto_lock: '策略：超额自动拦截' };
  const policyBadge = isShared
    ? '<span class="badge">' + esc(policyLabels[g.overQuotaPolicy] || g.overQuotaPolicy) + '</span>'
    : '';

  let quotaBanner = '';
  if (isShared && snap.sharedOfficialQuota?.hasSnapshot) {
    const q = snap.sharedOfficialQuota;
    const g5 = q.gemini5hUsedPct ?? 0;
    const gw = q.geminiWeeklyUsedPct ?? 0;
    const t5 = q.thirdParty5hUsedPct ?? 0;
    const tw = q.thirdPartyWeeklyUsedPct ?? 0;
    quotaBanner = '<div class="grid">' +
      '<div class="stat"><div class="k">共享池 · Gemini 5h</div><div class="v">' + g5.toFixed(1) + '%</div><div class="bar-track"><div class="bar-fill ' + barColor(g5) + '" style="width:' + Math.min(100, g5) + '%"></div></div></div>' +
      '<div class="stat"><div class="k">共享池 · Gemini 周池</div><div class="v">' + gw.toFixed(1) + '%</div><div class="bar-track"><div class="bar-fill ' + barColor(gw) + '" style="width:' + Math.min(100, gw) + '%"></div></div></div>' +
      '<div class="stat"><div class="k">共享池 · 3P / Claude 5h</div><div class="v">' + t5.toFixed(1) + '%</div><div class="bar-track"><div class="bar-fill ' + barColor(t5) + '" style="width:' + Math.min(100, t5) + '%"></div></div></div>' +
      '<div class="stat"><div class="k">共享池 · 3P / Claude 周池</div><div class="v">' + tw.toFixed(1) + '%</div><div class="bar-track"><div class="bar-fill ' + barColor(tw) + '" style="width:' + Math.min(100, tw) + '%"></div></div></div>' +
    '</div>';
  }

  const rows = (snap.members || []).map((m) => {
    let statusCol = '';
    if (isShared) {
      const gCls = m.geminiOverQuota ? 'red' : barColor(m.geminiQuotaUsagePct);
      const tCls = m.thirdPartyOverQuota ? 'red' : barColor(m.thirdPartyQuotaUsagePct);
      statusCol =
        '<td>' +
          '<div>Gemini: <b>' + m.geminiShareOfPoolPct.toFixed(1) + '%</b> / ' + m.quotaGeminiPct + '% <span class="muted">(' + m.geminiQuotaUsagePct.toFixed(0) + '%)</span></div>' +
          '<div class="bar-track"><div class="bar-fill ' + gCls + '" style="width:' + Math.min(100, m.geminiQuotaUsagePct) + '%"></div></div>' +
          '<div style="margin-top:4px;">3P: <b>' + m.thirdPartyShareOfPoolPct.toFixed(1) + '%</b> / ' + m.quotaThirdPartyPct + '% <span class="muted">(' + m.thirdPartyQuotaUsagePct.toFixed(0) + '%)</span></div>' +
          '<div class="bar-track"><div class="bar-fill ' + tCls + '" style="width:' + Math.min(100, m.thirdPartyQuotaUsagePct) + '%"></div></div>' +
        '</td>';
    } else {
      const iq = m.independentQuota;
      statusCol = iq && iq.hasSnapshot
        ? '<td><div>Gemini 5h: <b>' + (iq.gemini5hUsedPct ?? 0).toFixed(0) + '%</b> · 周: <b>' + (iq.geminiWeeklyUsedPct ?? 0).toFixed(0) + '%</b></div><div class="muted">3P 5h: ' + (iq.thirdParty5hUsedPct ?? 0).toFixed(0) + '% · 周: ' + (iq.thirdPartyWeeklyUsedPct ?? 0).toFixed(0) + '%</div></td>'
        : '<td class="muted">等待官方配额快照</td>';
    }

    const actions = isAdmin
      ? '<td><div class="row">' +
          '<button onclick="rotateMember(\\'' + esc(m.id) + '\\')">重发邀请码</button>' +
          '<button onclick="toggleLock(\\'' + esc(m.id) + '\\',' + (!m.locked) + ')">' + (m.locked ? '解锁' : '锁定') + '</button>' +
          '<button class="danger" onclick="deleteMember(\\'' + esc(m.id) + '\\')">移除</button>' +
        '</div></td>'
      : '';

    return '<tr>' +
      '<td><strong>' + esc(m.name) + '</strong>' + (m.isAdmin ? ' <span class="badge">管理员</span>' : '') + (m.locked ? ' <span class="badge red">已锁定</span>' : '') + '<div class="muted">' + esc(m.boundEmail || '不限邮箱') + ' · ' + m.deviceCount + ' 台设备</div></td>' +
      statusCol +
      '<td class="mono">今日 ' + fmtUsd(m.todayCostUsd) + '<br/>7日 ' + fmtUsd(m.weekCostUsd) + '</td>' +
      '<td class="muted">' + fmtAge(m.lastSyncAtMs) + '</td>' +
      actions +
    '</tr>';
  }).join('');

  const addMemberForm = isAdmin
    ? '<div class="row" style="margin-top:14px;padding-top:14px;border-top:1px solid var(--border);">' +
        '<input id="memName_' + esc(g.id) + '" placeholder="成员 / 账号名称" style="min-width:150px;flex:0 1 160px;" />' +
        '<input id="memEmail_' + esc(g.id) + '" placeholder="绑定邮箱（可选，防切号混算）" style="min-width:225px;flex:1 1 225px;" />' +
        (isShared
          ? '<label class="field-group">Gemini%<input id="memQGem_' + esc(g.id) + '" type="number" min="0" max="100" value="20" /></label>' +
            '<label class="field-group">3P%<input id="memQTp_' + esc(g.id) + '" type="number" min="0" max="100" value="20" /></label>' +
            '<label class="check-label"><input id="memAdmin_' + esc(g.id) + '" type="checkbox" />管理员</label>'
          : '') +
        '<button class="primary" onclick="addMember(\\'' + esc(g.id) + '\\',' + isShared + ')">添加并生成邀请码</button>' +
      '</div>'
    : '';

  const rulesSection = isAdmin
    ? '<div style="margin-top:14px;padding-top:14px;border-top:1px solid var(--border);">' +
        '<div class="row" style="margin-bottom:8px;">' +
          (isShared
            ? '<select id="grpPolicy_' + esc(g.id) + '">' +
                '<option value="notify"' + (g.overQuotaPolicy === 'notify' ? ' selected' : '') + '>超额仅提醒（不拦截）</option>' +
                '<option value="manual_lock"' + (g.overQuotaPolicy === 'manual_lock' ? ' selected' : '') + '>仅手动锁定</option>' +
                '<option value="auto_lock"' + (g.overQuotaPolicy === 'auto_lock' ? ' selected' : '') + '>超额 0-Token 自动拦截（按池放行）</option>' +
              '</select>'
            : '') +
          '<input id="grpWebhook_' + esc(g.id) + '" value="' + esc(meta.webhookUrl || '') + '" placeholder="Webhook URL（支持飞书 / 钉钉 / 企微 / Discord / telegram://token/chatId）" style="flex:1;min-width:240px;" />' +
          '<button class="primary" onclick="saveGroupRules(\\'' + esc(g.id) + '\\',' + isShared + ')">保存规则</button>' +
          '<button onclick="testWebhook(\\'' + esc(g.id) + '\\')">测试告警</button>' +
          '<button onclick="loadAudit(\\'' + esc(g.id) + '\\')">审计日志</button>' +
          '<button class="danger" onclick="deleteGroup(\\'' + esc(g.id) + '\\',\\'' + esc(g.name) + '\\')">删除群组</button>' +
        '</div>' +
        '<div id="auditBox_' + esc(g.id) + '" class="muted"></div>' +
      '</div>'
    : '';

  return '<div class="card">' +
    '<div class="row between">' +
      '<div class="row"><strong style="font-size:16px;">' + esc(g.name) + '</strong>' + modeBadge + policyBadge + '</div>' +
      '<div class="row">' +
        '<span class="badge">今日 ' + fmtUsd(snap.totals.todayCostUsd) + ' · 7日 ' + fmtUsd(snap.totals.weekCostUsd) + '</span>' +
        '<span class="badge">' + snap.totals.memberCount + ' 成员 · ' + snap.totals.activeDevices + ' 设备</span>' +
        (snap.auditSummary.highWatermarkProtections > 0 ? '<span class="badge red">防删保护触发 ' + snap.auditSummary.highWatermarkProtections + ' 次</span>' : '') +
      '</div>' +
    '</div>' +
    quotaBanner +
    '<table><thead><tr><th>成员 / 账号</th><th>' + (isShared ? '双池份额进度' : '独立官方额度') + '</th><th>参考费用</th><th>最近同步</th>' + (isAdmin ? '<th>操作</th>' : '') + '</tr></thead><tbody>' +
    (rows || '<tr><td colspan="5" class="muted">暂无成员，请在下方添加并发送邀请码。</td></tr>') +
    '</tbody></table>' +
    addMemberForm +
    rulesSection +
  '</div>';
}

async function loadData() {
  const root = document.getElementById('groupsRoot');
  if (auth.type === 'admin') {
    const data = await api('/api/v1/admin/groups');
    document.getElementById('adminControls').classList.remove('hidden');
    if (!data.groups.length) {
      root.innerHTML = '<div class="card muted">还没有群组，请在上方创建一个「共享池」或「独立池」群组。</div>';
      return;
    }
    root.innerHTML = data.groups.map((g) => renderGroupCard(g.snapshot, true, { webhookUrl: g.webhookUrl })).join('');
  } else {
    const data = await api('/api/v1/member/me');
    document.getElementById('adminControls').classList.add('hidden');
    root.innerHTML = renderGroupCard(data.snapshot, false);
  }
}

let toastTimer = null;
function showToast(msg, isError = false) {
  const el = document.getElementById('toastBox');
  if (!el) return;
  el.textContent = msg;
  el.className = 'toast ' + (isError ? 'err' : 'ok');
  if (toastTimer) clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.classList.add('hidden'); }, 5000);
}

async function createGroup() {
  const name = document.getElementById('newGroupName').value.trim();
  const mode = document.getElementById('newGroupMode').value;
  if (!name) return showToast('请填写群组名称', true);
  try {
    await api('/api/v1/admin/groups', { method: 'POST', body: JSON.stringify({ name, mode }) });
    document.getElementById('newGroupName').value = '';
    showToast('群组「' + name + '」已创建');
    await loadData();
  } catch (e) {
    showToast('创建群组失败：' + e.message, true);
  }
}

async function deleteGroup(groupId, groupName) {
  if (!confirm('确定删除群组「' + groupName + '」及其下所有成员统计吗？此操作不可撤销。')) return;
  try {
    await api('/api/v1/admin/groups/' + groupId, { method: 'DELETE' });
    showToast('已删除群组「' + groupName + '」');
    await loadData();
  } catch (e) {
    showToast('删除群组失败：' + e.message, true);
  }
}

async function addMember(groupId, isShared) {
  const name = document.getElementById('memName_' + groupId).value.trim();
  const boundEmail = document.getElementById('memEmail_' + groupId).value.trim();
  const quotaGeminiPct = isShared ? Number(document.getElementById('memQGem_' + groupId).value || 20) : 100;
  const quotaThirdPartyPct = isShared ? Number(document.getElementById('memQTp_' + groupId).value || 20) : 100;
  const isAdminFlag = isShared ? Boolean(document.getElementById('memAdmin_' + groupId)?.checked) : false;
  if (!name) return showToast('请填写成员名称', true);
  try {
    const res = await api('/api/v1/admin/groups/' + groupId + '/members', {
      method: 'POST',
      body: JSON.stringify({ name, boundEmail, quotaGeminiPct, quotaThirdPartyPct, isAdmin: isAdminFlag }),
    });
    showInvite(res.inviteCode);
    showToast('已添加成员「' + name + '」，邀请码已显示在上方');
    await loadData();
  } catch (e) {
    showToast('添加成员失败：' + e.message, true);
  }
}

async function rotateMember(memberId) {
  try {
    const res = await api('/api/v1/admin/members/' + memberId + '/rotate-token', { method: 'POST' });
    showInvite(res.inviteCode);
    showToast('已重发邀请码，旧 Token 立即失效');
  } catch (e) {
    showToast('重发邀请码失败：' + e.message, true);
  }
}

async function toggleLock(memberId, locked) {
  try {
    await api('/api/v1/admin/members/' + memberId, { method: 'PATCH', body: JSON.stringify({ locked }) });
    showToast(locked ? '已锁定该成员（0-Token 钩子将在 15 秒内生效）' : '已解锁该成员（下一条消息即时恢复放行）');
    await loadData();
  } catch (e) {
    showToast('切换锁定状态失败：' + e.message, true);
  }
}

async function deleteMember(memberId) {
  if (!confirm('确定移除该成员及其上报统计吗？')) return;
  try {
    await api('/api/v1/admin/members/' + memberId, { method: 'DELETE' });
    showToast('已移除该成员');
    await loadData();
  } catch (e) {
    showToast('移除成员失败：' + e.message, true);
  }
}

async function saveGroupRules(groupId, isShared) {
  const webhookUrl = document.getElementById('grpWebhook_' + groupId).value.trim();
  const payload = { webhookUrl };
  if (isShared) {
    payload.overQuotaPolicy = document.getElementById('grpPolicy_' + groupId).value;
  }
  try {
    await api('/api/v1/admin/groups/' + groupId, { method: 'PATCH', body: JSON.stringify(payload) });
    showToast('群组规则与 Webhook 已保存');
    await loadData();
  } catch (e) {
    showToast('保存规则失败：' + e.message, true);
  }
}

async function testWebhook(groupId) {
  const webhookUrl = document.getElementById('grpWebhook_' + groupId).value.trim();
  try {
    await api('/api/v1/admin/groups/' + groupId + '/test-webhook', {
      method: 'POST',
      body: JSON.stringify({ webhookUrl }),
    });
    showToast('测试告警已发送成功！');
  } catch (e) {
    showToast('测试告警发送失败：' + e.message, true);
  }
}

async function loadAudit(groupId) {
  const box = document.getElementById('auditBox_' + groupId);
  try {
    const res = await api('/api/v1/admin/groups/' + groupId + '/audit');
    if (!res.events || !res.events.length) {
      box.textContent = '暂无异常或审计事件记录。';
      return;
    }
    box.innerHTML = res.events.slice(0, 15).map((ev) =>
      '<div style="padding:4px 0;border-bottom:1px dashed var(--border);">' +
      '<span class="badge">' + esc(ev.kind) + '</span> ' +
      esc(ev.detail) + ' <span class="muted">(' + fmtAge(ev.createdAtMs) + ')</span></div>'
    ).join('');
  } catch (e) {
    showToast('加载审计日志失败：' + e.message, true);
  }
}

function showInvite(code) {
  lastInviteCode = code;
  document.getElementById('inviteText').textContent = code;
  document.getElementById('inviteBox').classList.remove('hidden');
}

async function copyInvite() {
  if (!lastInviteCode) return;
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(lastInviteCode);
      showToast('已复制邀请码到剪贴板！');
      return;
    }
  } catch {}
  try {
    const ta = document.createElement('textarea');
    ta.value = lastInviteCode;
    ta.style.position = 'fixed';
    ta.style.opacity = '0';
    document.body.appendChild(ta);
    ta.select();
    document.execCommand('copy');
    document.body.removeChild(ta);
    showToast('已复制邀请码到剪贴板！');
  } catch {
    showToast('请手动选中上方邀请码复制', true);
  }
}

loadSavedAuth();
if (auth) {
  loadData().then(() => {
    document.getElementById('loginCard').classList.add('hidden');
    document.getElementById('logoutBtn').classList.remove('hidden');
  }).catch(() => logout());
}
</script>
</body>
</html>`;
}
