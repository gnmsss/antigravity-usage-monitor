# Antigravity Usage Monitor — Private Group Hub (`hub/`)

零第三方依赖的私有群组统计后端，**一套代码同时支持**：
- **共享池模式（家庭组拼车）**：多人共享同一 5h / 周池，按 Gemini 与 3P(Claude) 双池核算个人占比、超额状态、高水位防删日志保护。
- **独立池模式（多账号 / 多设备 / 团队）**：各自显示独立 5h / 周剩余额度与重置倒计时，同一账号跨多台电脑自动归并汇总。
- **双部署形态（客户端完全通用）**：
  1. **Cloudflare Workers + D1**（永久免费层：10 万次请求/天 + 5 GB D1，0 元免服务器）
  2. **Docker / VPS / NAS + SQLite (WAL)**（无请求次数上限，数据 100% 落在自己机器上）

> 严格隐私底线：服务端仅接收纯数值时间桶、模型池枚举与官方百分比，**绝不接收任何对话正文、标题、代码、路径或 Google 凭据**。

---

## 方式一：Cloudflare Workers + D1（0 元免服务器）

```bash
cd hub
npx wrangler d1 create aum-hub
# 将返回的 database_id 填入 hub/wrangler.jsonc
npx wrangler d1 execute aum-hub --remote --file=./schema.sql
npx wrangler secret put AGY_HUB_ADMIN_KEY   # 输入一段高强度随机密钥
npx wrangler deploy
```

部署完成后在浏览器打开你的 Worker 网址，用 `AGY_HUB_ADMIN_KEY` 登录即可创建「共享池」或「独立池」群组，并生成 `aum-hub://join?d=...` 邀请码。

---

## 方式二：Docker / VPS / NAS（内置 SQLite WAL，无请求上限）

```bash
cd hub
cp .env.example .env
# 编辑 .env 设置强随机 AGY_HUB_ADMIN_KEY（可用 openssl rand -hex 24 生成）
docker compose up -d
```

或者在已安装 Node.js 22.13+ 的机器上直接运行（零 `npm install`）：

```bash
AGY_HUB_ADMIN_KEY="$(openssl rand -hex 24)" node hub/src/server.mjs
```

默认监听 `http://127.0.0.1:8787`，建议配合 Caddy / Nginx / Cloudflare Tunnel 提供 HTTPS。

---

## 在桌面客户端一键接入

1. 在 Web 看板中添加成员并点击复制 **邀请码（`aum-hub://join?d=...`）**。
2. 打开 **Antigravity Usage Monitor** 桌面客户端 → **设置中心 › 群组同步**。
3. 切到 **Cloudflare 免费层** 或 **VPS / NAS 自托管** 模式，点击 **「从剪贴板粘贴邀请码并加入」**（或手动粘贴地址 + Token 测试连接）。
4. 随时可点击 **「查看最近上报 JSON」** 核对零隐私上报，或一键切回 **单机模式（零联网）**。

---

## 多渠道 Webhook 告警与 0-Token 自动拦截（可选）

- **Webhook 告警**：在 Web 管理后台展开对应群组的 **「规则 / Webhook / 审计」** 面板，填写飞书、钉钉、企业微信、Discord、Telegram（`telegram://<botToken>/<chatId>`）或通用 HTTPS Webhook 地址，即可在成员超额、手动封禁/解封或检测到本地日志回退时自动推送（内置 4 小时防轰炸去重与一键测试按钮）。
- **0-Token `PreInvocation` 自动拦截**：当共享池群组开启 `auto_lock`（超额自动拦截）或管理员手动锁定某位成员时，客户端可在 **设置中心 › 群组云同步** 一键安装官方 `~/.gemini/config/hooks.json` `PreInvocation` 钩子（`antigravity-usage-monitor --family-guard`）：
  - 在模型实际调用前拦截超额请求（0 Token 消耗），Gemini 与 3P(Claude) 双池互不影响。
  - 自动豁免群组管理员及切回非绑定个人账号的会话；管理员解封后通过 `/api/v1/guard` 下一条对话立即恢复。
  - 严格仅解析 `modelName`，绝不读取用户输入正文；随时可一键可逆卸载。
