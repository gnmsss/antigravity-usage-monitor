# Group Hub（群组云同步）真实环境测试追踪清单

本清单严格区分**已在真实环境实测通过的项目**与**仍需后续外部账号/真机补测的项目**（绝不把本地 Mock 冒充成线上真实测试）。

---

## 一、已完成真实环境验证

- [x] **Node + SQLite Hub 后端核心逻辑与契约**
  - `node --test hub/test/hub.test.mjs`（4/4 通过，含共享池双池配额计算、独立池多设备汇总、高水位防删日志、`auto_lock` 策略与管理员豁免、Webhook 4 小时去重、Cloudflare D1 严格类型模拟）。
- [x] **Docker 真实构建、容器运行、SQLite WAL 重启持久化与跨系统联调**
  - 在 WSL2 Linux Docker Engine 28.5.1 上基于 `hub/Dockerfile`（`node:22-alpine`）与 `hub/docker-compose.yml` 执行 `docker compose up -d --build`。
  - 实测创建群组/成员/同步数据后执行 `docker compose restart`，验证 `/data/aum-hub.sqlite`（WAL）数据完整保留。
  - 实测从 Windows 原生二进制 `antigravity-usage-monitor.exe` 执行 `--hub-join` 与 `--hub-sync-once` 直接连入 Linux Docker 容器双向同步成功。
  - 已将 Docker 镜像构建与重启持久化冒烟固化到 `.github/workflows/ci.yml`。
- [x] **真实 Chrome 浏览器 Web 看板 E2E 与深/浅色视觉走查**
  - 实拉本机 Chrome（CDP）操作实时 Hub 服务：错密钥报错、回车登录、建组（共享池+独立池）、删组、勾选管理员加成员、复制邀请码 Toast、保存 `auto_lock` 与 Webhook 并实收 HTTP POST、锁车与审计日志、退出切换成员只读视角（0 JS 异常 / 0 Console 错误）。
- [x] **Windows 原生 GPUI 桌面端视觉渲染走查**
  - 捕获并逐张肉眼检查 16 张深/浅色截图（含设置中心群组页、主概览弹窗群组卡片、详情仪表盘群组看板），已修复弹窗高度不足导致群组卡片被藏出视口、设置页副标题截断与首屏排序问题。
- [x] **Windows 原生 GPUI 桌面端真实 Win32 鼠标点击交互 E2E**
  - 实起独立配置目录的 `antigravity-usage-monitor.exe` 连接实时本地 Hub，通过真实 Win32 鼠标消息 + 真实系统剪贴板验证全部核心按钮：`单机模式 → 云同步模式`、`粘贴邀请码并加入`、`全部立即同步`、`隐私审计 JSON` 展开/收起、`已启用 ↔ 已暂停` 切换（并修复快速双击时的乐观 UI 状态更新）、`一键安装拦截钩子` / `安全移除钩子`（实写并干净还原 `~/.gemini/config/hooks.json`）、`手动配置 ▾` 展开粘贴接入第二群组（独立池）、`退出` 移除群组。
- [x] **Webhook 多渠道协议与错误检测加固（本地实测）**
  - 已修复真实 Telegram Bot Token 含冒号被编码为 `%3A` 导致 404 的问题、修复飞书/钉钉/企微 HTTP 200 业务错误码（`code`/`errcode` 非 0）误报成功的问题、修复发送失败误触发 4 小时去重冷却的问题；已补充自动化单测（5/5 通过）。
- [x] **Windows 原生二进制 `--hub-join` / `--hub-sync-once` / `--family-guard` 实时联调**
  - 实测双模式共存、管理员锁车实时 `/api/v1/guard` 阻断、切回个人邮箱自动放行且跳过上报、解锁 0 秒恢复、Gemini 超额 0-Token 阻断同时 Claude 3P 独立放行。
- [ ] **GitHub Actions 三端（Windows x64 / macOS / Linux x64）CI 编译、单测与 Docker 冒烟**（本轮触发后待勾绿）

---

## 二、仍待后续真实外部环境补测（目前仅本地模拟）

- [ ] **1. 真实 Cloudflare 账号线上部署（Workers + D1）**
  - 待办：使用真实 Cloudflare 账号执行 `npx wrangler d1 create`、`npx wrangler d1 execute --remote --file=schema.sql`、`npx wrangler secret put AGY_HUB_ADMIN_KEY`、`npx wrangler deploy`。
  - 验证项：公网 `https://<worker>.workers.dev` 访问 Web 看板、桌面客户端跨公网邀请码接入与同步、D1 实际写入与读取、10 万次/天额度内实际请求消耗。
- [ ] **2. 真实 `agy` CLI 触发 `~/.gemini/config/hooks.json` 0-Token 拦截**
  - 待办：在一台开启了 `auto_lock` 共享池的真实 Antigravity CLI/桌面环境中点击「一键安装拦截钩子」，故意将测试成员设为锁定或 Gemini 超额。
  - 验证项：发送真实消息确认 Antigravity 本体调用 `PreInvocation` 钩子并在发往上游前 0-Token 阻断；确认锁定解除后下一条消息立刻放行、切回个人账号自动放行、且卸载钩子后其他用户自定义 hook 完好无损。
- [ ] **4. 真实外部群聊 Webhook 推送（飞书 / 钉钉 / 企业微信 / Discord / Telegram）**
  - 待办：在真实 Hub 看板填入真实飞书/钉钉/企微/Discord/Telegram 测试群机器人 Webhook URL，点击「测试告警」并触发一次真实超额/锁车告警。
  - 验证项：各目标群聊真实收到格式正确的中文卡片/文本通知，且 4 小时内重复同步不刷屏。
- [ ] **5b. macOS 与 Linux 真机桌面端交互体验**
  - 说明：GitHub Actions 可验证三端编译、单测、headless 截图与打包，但 macOS 菜单栏与 Linux Wayland/X11 托盘的实际手动点击交互仍建议在真实 macOS / Linux 桌面环境实点一次。
