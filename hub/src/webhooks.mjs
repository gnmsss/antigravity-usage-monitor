// Multi-channel Webhook alert dispatcher for Antigravity Usage Monitor Group Hub.
// Auto-detects Feishu/Lark, DingTalk, WeCom, Discord, Telegram, or Generic JSON.
// Zero dependencies, pure Web Fetch API (works identically on Cloudflare Workers & Node 22+).

const WEBHOOK_TIMEOUT_MS = 6000;

export function validateWebhookUrl(raw) {
  const trimmed = String(raw ?? '').trim();
  if (!trimmed) return '';
  if (trimmed.startsWith('telegram://')) {
    // Format: telegram://<botToken>/<chatId>
    const rest = trimmed.slice('telegram://'.length);
    const [botToken, chatId] = rest.split('/');
    if (!botToken || !chatId) {
      throw Object.assign(new Error('Telegram webhook must use format telegram://<botToken>/<chatId>'), {
        status: 400,
      });
    }
    return trimmed;
  }
  let parsed;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw Object.assign(new Error('Invalid webhook URL'), { status: 400 });
  }
  const isLoopback =
    parsed.hostname === '127.0.0.1' ||
    parsed.hostname === 'localhost' ||
    parsed.hostname === '::1';
  if (parsed.protocol !== 'https:' && !(parsed.protocol === 'http:' && isLoopback)) {
    throw Object.assign(new Error('Webhook URL must use https://'), { status: 400 });
  }
  return trimmed;
}

export function buildWebhookRequest(webhookUrl, { event, title, text, groupId, groupName, memberName }) {
  const fullText = `${title}\n${text}`;

  if (webhookUrl.startsWith('telegram://')) {
    const rest = webhookUrl.slice('telegram://'.length);
    const slash = rest.indexOf('/');
    const botToken = rest.slice(0, slash);
    const chatId = rest.slice(slash + 1);
    // Preserve ':' in real Telegram bot tokens (e.g. 123456789:ABCdef...) because
    // api.telegram.org rejects '%3A' in the /bot<token>/ path segment with HTTP 404.
    const safeToken = encodeURIComponent(botToken).replace(/%3A/gi, ':');
    return {
      url: `https://api.telegram.org/bot${safeToken}/sendMessage`,
      body: { chat_id: chatId, text: fullText },
    };
  }

  const lower = webhookUrl.toLowerCase();
  if (lower.includes('open.feishu.cn') || lower.includes('open.larksuite.com')) {
    return {
      url: webhookUrl,
      body: { msg_type: 'text', content: { text: fullText } },
    };
  }
  if (lower.includes('oapi.dingtalk.com')) {
    return {
      url: webhookUrl,
      body: { msgtype: 'text', text: { content: fullText } },
    };
  }
  if (lower.includes('qyapi.weixin.qq.com')) {
    return {
      url: webhookUrl,
      body: { msgtype: 'text', text: { content: fullText } },
    };
  }
  if (lower.includes('discord.com/api/webhooks') || lower.includes('discordapp.com/api/webhooks')) {
    return {
      url: webhookUrl,
      body: { content: fullText },
    };
  }
  return {
    url: webhookUrl,
    body: {
      event,
      title,
      text,
      groupId,
      groupName,
      memberName: memberName || '',
      timestamp: new Date().toISOString(),
    },
  };
}

export async function sendWebhookAlert(webhookUrl, payload) {
  const cleanUrl = String(webhookUrl || '').trim();
  if (!cleanUrl) return { sent: false, reason: 'no_webhook_configured' };

  try {
    const reqSpec = buildWebhookRequest(cleanUrl, payload);
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), WEBHOOK_TIMEOUT_MS);
    try {
      const res = await fetch(reqSpec.url, {
        method: 'POST',
        headers: {
          'content-type': 'application/json; charset=utf-8',
          'user-agent': 'AntigravityUsageMonitor-Hub/0.8.0',
        },
        body: JSON.stringify(reqSpec.body),
        signal: controller.signal,
      });
      const rawText = await res.text().catch(() => '');
      let parsed = null;
      if (rawText) {
        try {
          parsed = JSON.parse(rawText);
        } catch {}
      }
      if (!res.ok) {
        const detail = parsed?.errmsg || parsed?.msg || parsed?.description || parsed?.message || '';
        return {
          sent: false,
          status: res.status,
          reason: detail ? `HTTP ${res.status}: ${detail}` : `HTTP ${res.status}`,
        };
      }
      // Feishu (code != 0), DingTalk / WeCom (errcode != 0), and Telegram (ok === false)
      // often return HTTP 200 with a JSON business error (e.g., keyword mismatch).
      if (parsed && typeof parsed === 'object') {
        if (typeof parsed.errcode === 'number' && parsed.errcode !== 0) {
          return {
            sent: false,
            status: res.status,
            reason: `errcode ${parsed.errcode}: ${parsed.errmsg || 'rejected'}`,
          };
        }
        if (typeof parsed.code === 'number' && parsed.code !== 0) {
          return {
            sent: false,
            status: res.status,
            reason: `code ${parsed.code}: ${parsed.msg || 'rejected'}`,
          };
        }
        if (parsed.ok === false) {
          return {
            sent: false,
            status: res.status,
            reason: parsed.description || 'webhook returned ok=false',
          };
        }
      }
      return { sent: true, status: res.status };
    } finally {
      clearTimeout(timer);
    }
  } catch (err) {
    return { sent: false, reason: err instanceof Error ? err.message : String(err) };
  }
}

/**
 * Dispatches a deduplicated webhook alert if no identical (group, member, kind) alert
 * was already recorded within `cooldownMs` (default 4 hours).
 */
export async function maybeDispatchDeduplicatedWebhook(
  db,
  { groupId, groupName, webhookUrl, memberId = '', memberName = '', kind, title, text, cooldownMs = 4 * 3600 * 1000, nowMs = Date.now() }
) {
  const cleanUrl = String(webhookUrl || '').trim();
  if (!cleanUrl) return { sent: false, skipped: true };

  if (cooldownMs > 0) {
    const recent = await db.first(
      `SELECT id FROM audit_events
       WHERE group_id = ? AND member_id = ? AND kind = ? AND created_at_ms >= ?
       LIMIT 1`,
      [groupId, memberId, `webhook:${kind}`, nowMs - cooldownMs]
    );
    if (recent) {
      return { sent: false, deduplicated: true };
    }
  }

  const outcome = await sendWebhookAlert(cleanUrl, {
    event: kind,
    title,
    text,
    groupId,
    groupName,
    memberName,
  });

  await db.run(
    `INSERT INTO audit_events (group_id, member_id, device_id, kind, detail, created_at_ms)
     VALUES (?, ?, '', ?, ?, ?)`,
    [
      groupId,
      memberId,
      outcome.sent ? `webhook:${kind}` : `webhook_failed:${kind}`,
      outcome.sent ? `Webhook delivered (${outcome.status})` : `Webhook failed: ${outcome.reason}`,
      nowMs,
    ]
  );

  return outcome;
}
