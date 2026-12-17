# 更新日志

[English Changelog](CHANGELOG.md)

本项目的所有重要变更都记录在本文件中。
格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [语义化版本](https://semver.org/lang/zh-CN/)。

## [0.8.0] - 2026-12-17

### 新增

- **可选私有群组云同步（Group Hub：单机模式 / 家庭组共享池 / 多账号多设备独立池）**
  - 新增零第三方依赖的私有后端 `hub/`，一套共享核心协议与内置深浅双主题 Web 看板同时支持双部署形态（谁用谁部署自己的私有实例）：
    - **Cloudflare Workers + D1**（`hub/wrangler.jsonc`、`hub/src/worker.mjs`）：0 元永久免费层（每日 10 万次请求 + 5 GB D1）。
    - **Docker / VPS / 局域网 NAS + SQLite WAL**（`hub/Dockerfile`、`hub/docker-compose.yml`、`hub/src/server.mjs`）：零 npm 依赖、无请求次数上限。
  - **同一套桌面客户端自由切换 3 种模式**（**设置中心 › 群组云同步**）：
    - **单机模式（默认）**：纯本地监控、零联网上报、零界面打扰。
    - **共享池模式（家庭组拼车）**：按 Gemini / 3P(Claude) 双池核算每位成员占比与约定份额、服务端高水位防删日志保护、切回非家庭组个人号自动暂停上报防混算。
    - **独立池模式（多账号 / 多设备）**：各自显示独立 5h/周官方余量，同一账号跨多台设备自动归并汇总。
  - 支持剪贴板一键粘贴邀请码（`aum-hub://join?d=...`）加入、手动配置 Cloudflare / VPS 地址与密钥、随时查看原始上报 JSON（验证绝不上传对话正文与凭据）、变更防抖 + 单次 POST 双向交换（局域网 NAS 自动绕过系统代理）、命令行 `--hub-join` / `--hub-sync-once`，并在主面板与全屏详情仪表盘实时展示群组概览。
- **群组多渠道 Webhook 告警与官方 `PreInvocation` 0-Token 自动拦截钩子**
  - `hub/` 新增多渠道 Webhook 推送（`hub/src/webhooks.mjs`），自动识别 **飞书 / 钉钉 / 企业微信 / Discord / Telegram（`telegram://<botToken>/<chatId>`）及通用 JSON**，强制 HTTPS 传输、内置 4 小时防轰炸去重与一键测试接口（`POST /api/v1/admin/groups/:id/test-webhook`），并在 Web 管理后台新增群组超额策略、Webhook 配置与审计日志面板。
  - 桌面端新增可选 **0-Token `PreInvocation` 自动拦截钩子**（`--family-guard`），基于 Antigravity 官方 `~/.gemini/config/hooks.json` 规范在模型发起请求前直接拦截（零 Token 消耗）：Gemini 与 3P(Claude) 双池独立拦截、自动豁免管理员与已切出的个人账号、通过快速 `POST /api/v1/guard` 实现管理员解封下一条对话秒生效，且严格仅读取 `modelName` 绝不读取用户输入正文。
  - 在 **设置中心 › 群组云同步** 提供一键可逆安装/卸载按钮，并在 `--uninstall-bridge` 时自动清理。

## [0.7.1] - 2026-12-17

### 新增

- **三端应用内在线检查更新与一键原地升级（Windows / macOS / Linux）**
  - 在 Rust + GPUI 跨平台客户端完整补齐与原版 Swift 客户端一致的在线升级能力：严格 HTTPS 域名白名单（含每一跳重定向校验）、强制 `SHA256SUMS.txt` 校验（失败即中止）、系统代理自动探测（环境变量 + Windows 注册表系统代理 + macOS `scutil --proxy`）、实时下载进度条、可折叠中文更新说明、忽略当前版本、每 4 小时后台自动检查、系统通知与主面板底栏红点/蓝点徽标。
  - 按当前安装形态自动选择最安全的原地升级与重启策略：支持 Windows 便携版 ZIP 原子替换 / NSIS 静默升级 / MSI 平滑覆盖升级、macOS `.app`（防符号链接校验 + Bundle ID 校验 + `codesign --verify --deep --strict` + 原子替换重启）、Linux AppImage 单文件原子替换及用户目录 `.tar.gz` 替换，并对只读系统 `.deb`/`.rpm` 安装给出精确包管理器升级指引。
  - 新增 `--check-update` 无头命令行检查子命令。
- **全架构与全包管理器分发渠道补齐**
  - Release 自动构建矩阵全面覆盖 6 大桌面架构（Windows `x64` / `arm64`、Linux `x86_64` / `aarch64`、macOS `arm64` / `x64`）。
  - Linux 新增 **`.deb`**（Debian/Ubuntu）、**`.rpm`**（Fedora/RHEL/openSUSE）与通用单文件 **`.AppImage`**（双架构 `x86_64` & `aarch64`）。
  - 仓库直接内建 **macOS Homebrew Tap**（`Casks/`，含原版 Swift 与 Rust 双 Cask）、**Windows Scoop Bucket**（`bucket/`，支持 `64bit` 与 `arm64`）、**Windows Winget v1.6** 清单（`packaging/winget/`）与 **Arch Linux AUR**（`packaging/aur/PKGBUILD` & `.SRCINFO`），并由 `Scripts/update-package-manifests.sh` 随发版自动同步校验和。

### 修复

- **原版 Swift macOS 客户端在线更新适配**
  - 将 Swift `UpdateChecker` 默认检查地址对齐至 `gnmsss/antigravity-usage-monitor`，并在资产筛选中显式排除 `*-Rust-*` 压缩包，确保 Swift 客户端始终精确升级到对应 Swift 版本。

## [0.7.0] - 2026-12-17

### 新增

- **纯 Rust + GPUI 原生跨平台桌面客户端（Windows / macOS / Linux）**
  - 在完整保留上游 [cassianpan/antigravity-usage-monitor](https://github.com/cassianpan/antigravity-usage-monitor) 原版 macOS Swift 6 客户端与 Antigravity MCP 插件的前提下，新增零第三方运行时的 `rust/` 工作区（`usage-core`、`platform`、`app`），与原仓 100% 共享定价表、协作拓扑归并、模型路由异常检测与官方配额安全配速线契约。
  - 严格坚守隐私与口径红线：官方配额仅来源于 `agy` CLI 官方 `statusLine` 桥接快照（绝不伪造百分比），本地统计仅只读解析 `transcript.jsonl`、`UsageLedger` 与只读 SQLite 元数据/枚举（绝不读取对话正文、绝不做抓包或调用未公开接口）。
- **三端原生桌面集成**
  - **Windows 11/10**：免 DLL 注入 Direct2D/DirectWrite 任务栏双行嵌入条（深浅主题自适应 + 水平偏移微调）、系统托盘图标、桌面悬浮胶囊 / 悬浮球（贴边自动半隐藏 + 独立显隐开关）、ConPTY + Win32 Job Object 零残留后台静默同步、便携版 `.zip` 与免管理员权限 NSIS 安装包（`-setup.exe`）。
  - **macOS 15+（Apple Silicon & Intel）**：纯菜单栏客户端（2x Retina CoreGraphics 四芒星旋转 + 呼吸灯 + 双行指标，去除桌面悬浮层保持菜单栏纯净体验）、`openpty` + `kqueue` 零残留后台同步、`SMAppService`/LaunchAgent 登录项、`UNUserNotificationCenter` 通知，并同步提供 Apple Silicon（`arm64`）与 Intel（`x64`）`.dmg`/`.zip` 包。
  - **Linux（X11 / Wayland）**：D-Bus `StatusNotifierItem`（支持 `X-Ayatana-Label` 顶栏实时文字）、`--bar-json` 供 Waybar / KDE Plasma 6 集成、X11/Wayland 桌面悬浮层（GNOME Wayland 自动降级为顶栏文字）、`openpty` + `PR_SET_PDEATHSIG` 静默同步与 `.tar.gz` 便携包。
- **深浅双主题、独立悬浮层显隐控制与三端 CI 视觉回归截图**
  - 主概览弹窗、设置中心与全屏详情仪表盘全面支持深 / 浅双主题及跟随系统外观，并与原生窗口标题栏联动。
  - 新增桌面悬浮层独立显隐开关（设置中心 `[ 显示 | 隐藏 ]` 分段控制、主面板顶栏 `浮层 开/关` 快捷胶囊及任务栏/托盘右键菜单同步）。
  - 新增 `--screenshot-dir <dir>` 与 `--theme dark|light` 进程内视觉截图模式与离线 `index.html` 对比页，接入 GitHub Actions 三端自动构建、打包与截图 Artifact 归档。

## [0.6.4] - 2026-12-16

### 新增

- **`agy` CLI runner 来源标注与菜单栏实时运行计数（#30）**
  - 在 macOS 客户端（`CLIRunnerClassifier`）与 Antigravity 插件双端新增只读进程树来源识别，基于按运行时收紧的严格选项白名单与 `ps comm` 路径边界（绝不读取提示词正文），识别调用脚本/技能名或宿主应用（如 `CLI · task-review`、`Terminal`、`Antigravity`）及工作目录，并在菜单栏进程行与插件会话列表中标注来源。
  - macOS 端通过 Darwin `PROC_PIDLISTFDS` 只读匹配进程持有的唯一 `presence/<uuid>.lock` 或 `conversations/<uuid>.db*`，将活跃无头 `agy` runner 纳入菜单栏实时运行计数（即使数据库尚未切到 `RUNNING`）；多进程且无唯一会话绑定时，未归属 DB 会话按来源级单行展示，不再在多个进程行重复挂靠。
- **插件 `open_usage_dashboard` 支持显式 `conversationId` 锁定会话（#30）**
  - `open_usage_dashboard` 新增可选 `conversationId` 参数，支持按指定对话锁定看板与右侧面板并在刷新后保持，点击「跟随最新」即可恢复自动跟随。

### 修复

- **提高模型漂移检测 TPS 样本 `streamingMs` 下限至 `1000ms`（#29）**
  - 在 Swift、Antigravity 插件与共享测试样例中统一过滤 `streamingMs < 1000ms` 的极短流式输出样本，避免短回复突刺抬高 30 天个人速度基线或触发误报。
- **修正右侧面板默认焦点归属与诚实文案（#30）**
  - 插件默认焦点改为桌面会话优先（运行中桌面含子代理 → 2 小时内活跃桌面含子树更新时间 → 其他运行中会话 → 快照会话 → 最新顶层会话），避免后台 `agy` CLI 抢占桌面侧栏焦点；未显式锁定会话时展示「最新 / 最近会话 / 已选会话」，仅显式绑定时展示「当前 / 当前会话」。
- **修复会话标题丢失、镜像 CLI 重复计数与 `type-22` 派生子轨迹孤立（#30）**
  - 保留原始空标题直到最终展示层，修复跨库合并前被 `shortId` 提前覆盖真实桌面标题的问题；排除桌面库中 `CORTEX_TRAJECTORY_SOURCE_CLI` 镜像行对桌面运行数的重复统计；SQLite 只读 `busy_timeout` 提升至 `500ms`；Swift 端新增 `RunningAgentDetector.loadKnownTitles` 供空闲会话查标题。
  - 双端只读解码 `conversations/<id>.db` 中 `trajectory_type = 22` 的 `parent_references`（protobuf field 6 UUID），将派生桌面子轨迹归并到有标题的父对话下，并回填已有行中缺失的 `parent_conversation_id`（保留已有非空父级）。

## [0.6.3] - 2026-12-15

### 修复

- **优化双端模型异常提示文案，新增疑似降级目标模型标注与点击已读机制（#27）**
  - 重写 macOS 菜单栏客户端与 Antigravity 插件中的异常标签、悬停浮层、设置项与通知文案（如 `疑似降级`、`模型状态`、`平时`），表述更直白，移除正文里的底层实现词汇。
  - 在双端个人 30 天历史基线中补充 P10–P90 区间比对：触发疑似降级且明显落入本机同系列低档模型特征区间（无反证与平手冲突）时，直接标注接近的模型（如 `Gemini 4 Neon (High) 连续 5 轮表现接近 Gemini 4 Hydrogen`），跨系列归并到模型名，匹配不上则保持不猜。
  - 新增基于确认轮与稳定事件键的已读状态（30 天 TTL / 上限 300 条）：点击 macOS 菜单栏顶部提示即可标为已读并收起，同时同步过滤运行中 Agent 24 小时浮层；点击插件聚焦会话提示会展开下方异常请求明细并标为已读，自动继承 macOS 客户端已读记录，且底部请求明细保留可随时回查。

## [0.6.2] - 2026-12-14

### 修复

- **修复模型悬停「来源（蜂群 / Teamwork / 子代理）」偶发消失与冷启动滞后，并重构双端协作拓扑缓存（#25 / #26）**
  - 新增独立持久化文件 `usage-monitor-topology-v1.json`（`0600` 原子写入、`futureVersion` 只读，仅存 UUID、层级整数、4 态模式与 `isBuiltinSubagent` 布尔标记，保持 `UsageLedger` v1 与 `SourceAttributionStore` v1 schema 不变），解决冷启动、SQLite 锁冲突或历史 DB 清理导致来源归属丢失的问题。
  - 双端读取 `conversation_summaries.db` 严格校验 `SQLITE_DONE` 与读前后 `(db, -wal, -shm, -journal)` 签名及防符号链接，仅缓存原始行并在 `SQLITE_BUSY` 时沿用旧缓存不推进签名；插件端移除 `LIMIT 2000` 截断并合并全部 Desktop 候选库，重复 Desktop 状态按纳秒级时间戳裁决，避免旧库 `RUNNING` 覆盖新库已结束状态。
  - 双端统一图优先根解析与祖先链校验，防止同根下中间祖先改挂遗留旧树模式，并通过共享测试样例文件 `shared/topology-merge-fixtures.json` 校验 Swift 与插件一致性。

## [0.6.1] - 2026-12-13

### 修复

- **消除 Plan Mode 与用户手动切换导致的短时低档回切误报（#24）**
  - 从 `transcript.jsonl` 提取非持久化切换边界信号（`USER_INPUT` / `USER_EXPLICIT` 与 `enter_plan_mode` / `exit_plan_mode`，兼容无 token 工具行、状态顺序变化与 `CHECKPOINT` 记账行），绝不读取正文，保持 `UsageLedger` v1 schema 与纯 DB 证据旁表不变。
  - 仅当 1–2 轮短时回切 `A → B → A` 的切入与切回两端均具备明确的用户输入或 Plan Mode 工具边界时，将事件降级为中性 `model_switch`；无边界/单边缺失的静默降级，以及同轮模型冲突、思考归零和疑似漂移检测在 Swift 与插件双端均保持原判。

## [0.6.0] - 2026-12-13

### 新增

- **第三方隔离数据源静默发现与单源控制（#21 / #22）**
  - 自动探测 T3 Code（`~/.t3/userdata/providers/antigravity/*/antigravity-acp`）及运行中带有 `--gemini-dir` / `--app-data-dir` 参数的 `agy` 进程目录，发现后静默以启用状态加入共享来源列表（默认不计入主账号周限额校准），不打扰主面板阅读；加载旧配置中的待确认项时自动迁移为启用。
  - 在客户端「设置 › 数据 › 数据来源」提供统一分组管理视图，支持一键扫描、默认显示隐藏目录的文件夹选择与 4 层 / 300 目录上限的 4 态目录预检，支持行内重命名、单独开关、移除（加入 `ignoredPaths` 抑制自动重添）以及按来源开关周限额校准。
  - 关闭或移除数据源后立即从统计、会话列表与周校准中剔除；底层 `UsageLedger` v1 与 `usage-monitor-attribution-v1.json` 保留记录与来源归属（含旧版 UUID ID 保留与 `retiredIdsByPath`），重新开启或手动加回同一目录时恢复历史记录。
  - Antigravity 插件热读取 `usage-monitor-sources-v1.json` 与环境变量 `AUM_EXTRA_DATA_DIRS`，支持来源标签展示、按来源筛选与归档别名迁移；所有路径与 SQLite 数据库访问均逐级拒绝符号链接。
- **双端模型路由异常与疑似漂移检测（#20 / #23）**
  - 在严格纯本地只读且不改动 `UsageLedger` v1 持久化格式的前提下，基于 `transcript.jsonl` 与 `conversations/<id>.db` 的只读遥测旁表实现双端一致检测：覆盖三类确定性硬异常（同轮模型字段冲突、已知非 Low 推理模型长输出思考归零、30 分钟内突发 1–2 轮低档回落后回切），并将连续 ≥ 3 轮全低思考叠加同模型近 30 天个人基线速度/TTFT 共振偏离标为疑似漂移，常规切换归为中性「会中切模型」。
  - macOS 菜单栏正常态零改动，仅近 24 小时出现异常时在顶部栏展示紧凑徽章与悬停证据，并仅对确定性硬异常发送去重通知（「设置 › 通用」可单独开关）；插件看板同步提供焦点会话、会话明细表及逐轮请求明细筛选。
  - 插件资源 URI 升级至 `dashboard-v13.html`（保留 `dashboard-v12.html` 及更早版本兼容），并新增打包体积 `< 500 KB` 校验。

## [0.5.1] - 2026-12-13

### 修复

- **修复 Windows 下 Antigravity 插件「账单日」下拉框白底白字不可读的问题**
  - 将底部「账单日」控件由原生 `<select>` 替换为独立封装的浮层自定义下拉框，深浅色弹层底色与文字改由插件自有样式 token 控制，彻底消除 Windows Chromium 原生弹层把半透明背景合成纯白导致白字不可见的问题。
  - 支持视口边界约束与上下自动翻转展开、完整键盘导航（方向键、`Home`/`End`、`PageUp`/`PageDown`、`Enter`/`Space`、`Escape` 及 `Tab` 焦点还原）、点击外部与窗口失焦关闭，以及后台静默刷新时保持展开态与滚动位置不中断。
  - 插件资源 URI 升级至 `dashboard-v11.html`（保留 `dashboard-v10.html` 等旧版兼容）。

## [0.5.0] - 2026-12-12

### 新增

- **双端协作来源归因与模型漂移检测（#19）**
  - 只读读取本地 `conversation_summaries.db`（`conversation_id`、`parent_conversation_id`、`agent_name`、`nesting_depth`，通过 `PRAGMA table_info` 兼容旧库并安全回退）与 `.system_generated/swarm/swarm.json`，在 macOS 客户端与 Antigravity 插件双端以一致口径将所有本地会话归类为 **单会话 / 蜂群（Swarm）/ Teamwork / 普通子代理** 四类。
  - 在增量解析 `transcript.jsonl` 时仅提取 `tool_calls[].name` 枚举（绝不读取正文、命令参数或凭据，`UsageLedger` v1 持久化格式保持不变），汇总活跃会话的最近工具动作与近 1 小时粗粒度工具计数（编辑 / 命令 / 读文件）。
  - 自动比对根会话主模型与子会话主导模型，识别子代理未继承主会话模型的「模型不一致」情况。
- **macOS 菜单栏小窗零噪音 Hover 透视（主界面布局零改动）**
  - **模型来源归因**：悬停单模型行或「其他 N 个模型」浮层时，仅对包含多代理消耗的模型展示来源占比与子会话数（如 `来源：Teamwork 93.7%（24 子会话）· 子代理 6.3%`），纯单会话模型保持原样不占行。
  - **运行中 Agent 客观进度**：悬停「运行中」徽章时，直接展示每个活跃会话的当前模型、今日估算/轮数、最新上下文、最近工具动作、近 1 小时粗粒度工具计数、距上次响应时长，以及旗下子代理的模型不一致提醒。
- **Antigravity 插件 Dashboard 协作来源占比与会话树归并**
  - 左侧「按模型拆解」下方新增「协作来源」四色占比条（仅在存在非单会话消耗时显示），模型悬停气泡同步展示来源归因。
  - 宽屏「会话明细」新增 **「按根归并 / 平铺全部」** 切换：归并模式自动将多级子会话折叠至根会话并展示子树总费用/总 Token、`Teamwork / 蜂群` 徽章与 `模型不一致` 提醒，支持按子树最新活跃时间排序与展开查看、点选任意子会话的完整详情（输出速度、上下文、单次请求明细）。
  - 插件资源 URI 升级至 `dashboard-v10.html`（保留 `dashboard-v9.html` 等旧版兼容）。

## [0.4.0] - 2026-12-11

### 新增

- **Antigravity 插件新增单次请求明细与当前上下文视图（#18）**
  - 新增纯本地只读按需工具 `app_get_session_requests`，仅基于本机 `transcript.jsonl` 与 SQLite 数值遥测推导每轮请求的输入、缓存命中、输出/思考、速度、首字延迟与估算费用，不读取对话正文、零网络请求。
  - 在宽屏看板焦点会话与右侧边栏当前会话中同步加入单条上下文水位条：同时展示相对模型窗口（如 `1M`）的当前占用、4 色构成占比（历史缓存 / 新增输入 / 思考过程 / 模型回复）、历史峰值标线及自动识别的已压缩次数，点击「已压缩 N 次」可直接定位压缩轮次。
  - 新增默认折叠的「单次请求明细」（采用项目原生标题 + SVG 折叠箭头样式）：收起态默认在标题栏露出当前会话最贵单次金额，可在 macOS 客户端 `设置 › 通用 › Antigravity 插件` 中通过 **「折叠时显示最贵单次金额」** 开关实时控制；宽屏展开采用 216px 限高粘性 6 列可排序表 + 底边单行详情条，右侧边栏支持「最贵 Top 5 / 压缩」切换。
  - 插件资源 URI 升级至 `dashboard-v9.html`（保留 `dashboard-v8.html` 等旧版本兼容）。
- **macOS 客户端安装/更新插件后自动热重载**
  - 在客户端手动安装/更新或启动自动同步插件完成后，自动通过 `agy plugin` CLI 触发热重载（已有启用插件执行 `disable → enable` 并在失败时有界重试，首次安装直接 `enable`，已停用或状态未知时保留用户原状态）；子进程改用 `PosixSpawn` 独立进程组与非阻塞 `poll` 防管道死锁与超时残留。

## [0.3.5] - 2026-12-10

### 修复与优化

- **修复客户端后台官方配额同步延迟与周估算同步差值**
  - 将新增消耗检测从每 30 秒覆写的 `lastSeenTotalTokens` 改为基于上次成功同步的水位 `lastSyncedTotalTokens`，活跃消耗时满 60 秒即触发同步、空闲每 3 分钟同步，并将 `agy` 静默探测超时放宽至 22 秒，解决后台偶发超时导致快照滞后数十分钟的问题。
  - 点开菜单栏面板时，若当前快照缺失或已满 60 秒（且距上次尝试满 15 秒）立即触发同步，避免被常规节流吞掉。
  - 客户端在 `usedPriorOnly` 状态下同步写回 `savedFullWeekCostUSD` / `savedFullWeekTokens`，消除客户端与插件「本周期」预计差值。
- **提升 Antigravity 插件自动刷新频率并加固防死锁**
  - 插件面板改为动态静默轮询（有活跃会话/生成中每 5 秒，空闲每 15 秒），补齐 `window.focus`、`pageshow` 及面板从隐藏展开时的恢复刷新（冷却缩至 3 秒）。
  - 为 `app.callServerTool` 增加 12 秒超时保护，防止宿主桥接偶发丢包导致刷新状态永久锁死；资源 URI 升级为 `dashboard-v8.html`（兼容 `dashboard-v7.html`）以清除旧版页面缓存。

## [0.3.4] - 2026-12-09

### 修复与优化

- **修正「本月周期」与「本周期」预计及剩余额度计算口径（Swift + 插件双端）**
  - 本月周期改按本周期实际消耗节奏外推，使用精确已过时间计算，并在周期前 3 天结合近 7 天日均消除月初波动，不再把历史周已过期作废的额度算作本月剩余。
  - 本周期（7 天）的预计剩余改为按官方剩余配额比例 `(1 − u) × 周满额` 计算（快照过期或缺失时回退扣减本周 Gemini 实花），避免第三方模型开销或跨设备偏移污染周剩余估算。
  - 当官方周重置时间已过期且新快照尚未同步时，按 7 天整数倍顺延推算新周期起点，不再回退滚动近 7 天。
- **加固 `QuotaEstimator` 满额校准与重置异常防护（v1 兼容）**
  - 按采样跨度融合 Theil-Sen 斜率与全周累计比值，并通过截距识别跨设备偏移，解决单日模型构成漂移导致单周满额被高估的问题；周期归档同步改用融合估计。
  - Regime Shift 判定引入最小跨度与随跨度自适应放宽的双重闸门，大幅降低周初重度使用时的误触发。
  - 补齐 4 类重置异常处理：周中配额回弹分级去抖与 `u == 0` 归零二次确认、基于快照采集时间区分乱序旧快照与提前重置/非整周锚点漂移、切换套餐（`plan_tier`）时自动隔离旧先验，以及过期周重置同步的指数退避。

## [0.3.3] - 2026-12-07

### 移除

- **下架临时「后台安全审查额外损耗」监控模块（#16）**
  - 随着 Antigravity 服务端已停止触发后台安全审查链路（`agy_tool_safety` / `sir_flash_lite` / `severe_internal_risks_agy`），按原定计划整体移除 macOS 客户端与 Antigravity 插件中的日志轮询解析器、面板「后台审查损耗」区块、菜单栏 `AUDIT` 列及对应设置项。
  - 插件 MCP 工具 `get_quota_and_audit` 精简更名为 `get_quota`（服务端同时兼容旧名称调用），MCP App 资源 URI 升级为 `dashboard-v7.html`。
  - **遗留本地账本清理提示**：旧版本生成的安全审查纯数字账本文件 `usage-monitor-safety-audit-v1.json` 已不再读写，可按需手动删除以释放磁盘空间：
    - macOS 客户端：`rm -f ~/Library/Application\ Support/AntigravityUsageMonitor/usage-monitor-safety-audit-v1.json`
    - 插件（macOS / Linux）：`rm -f ~/.gemini/antigravity/plugin_data/antigravity-usage-monitor/usage-monitor-safety-audit-v1.json ~/.gemini/antigravity/plugin-data/antigravity-usage-monitor/usage-monitor-safety-audit-v1.json`
    - 插件（Windows PowerShell）：`Remove-Item -ErrorAction SilentlyContinue "$env:USERPROFILE\.gemini\antigravity\plugin_data\antigravity-usage-monitor\usage-monitor-safety-audit-v1.json", "$env:USERPROFILE\.gemini\antigravity\plugin-data\antigravity-usage-monitor\usage-monitor-safety-audit-v1.json"`

## [0.3.2] - 2026-12-02

### 新增与修复

- **双端补齐 `agy CLI` 会话统计并在插件展示会话来源（#14）**
  - macOS 客户端（`TranscriptIndex`）与 Antigravity 插件（`paths.ts` / `transcript.ts` / `engine.ts`）同步支持扫描桌面端（`~/.gemini/antigravity/{brain,conversations}`）与 CLI 端（`~/.gemini/antigravity-cli/{brain,conversations}`）两套目录，各自配对同源 SQLite 会话库补齐精确流式耗时、思考 Token 与模型识别，自定义 `AUM_BRAIN_DIR` 保持目录隔离。
  - 兼容既有 `usage-monitor-ledger-v1.json` 账本，升级后首次刷新自动回填历史 CLI 会话记录。
  - 插件在焦点会话、会话明细表、窄栏当前会话与切换列表中展示 `CLI` / `桌面` 来源标签，并支持在搜索框按来源筛选。
- **插件新增输出速度模块并修复窄双栏会话表布局错位**
  - 插件侧边栏与宽屏左栏新增输出速度模块，展示实时/近 5 分钟输出速度（tok/s）、平均 TTFT 与交互式趋势图。
  - 修复双栏较窄宽度下右侧「会话明细」标题换行以及 `Tokens` / `缓存` / `估算费用` / `更新` 列重叠挤压问题。

## [0.3.1] - 2026-12-02

### 修复与优化

- **修复通知权限回调触发 Swift 6 隔离断言启动崩溃（#7）**
  - 将 `UNUserNotificationCenter.getNotificationSettings` 回调收敛至 `nonisolated` 辅助方法，避免在非主线程回调队列上触发 `_dispatch_assert_queue_fail`（`SIGTRAP`）。
- **加固 Antigravity 插件升级、防版本错位与静默同步**
  - `server.mjs` 启动时冻结本进程对应的 `app.html` 与磁盘启动版本（保留 `AUM_PLUGIN_APP_HTML` 开发热读），杜绝升级后「旧进程 + 新 UI」错位；当磁盘 `plugin.json` 版本变化时在插件看板顶部提示前往 MCP Servers 点击 **Restart** 或按 **`⌘R`** 生效。
  - `AntigravityPluginInstaller` 覆盖插件目录时优先使用 macOS 原生 `RENAME_SWAP` 单步原子交换（不支持时回退备份两步 `rename`），配合 `startUninstallWatchdog` 的 `500ms` 二次复核防抖，避免升级空窗误触发卸载退出。
  - macOS 客户端启动时自动静默同步已安装且版本低于内置包的插件（带防降级与操作互斥保护）。
- **补齐 `fnm` / `mise` Node.js 探测、绝对路径绑定与设置窗口防裁切**
  - `locateNodeBinary()` 补齐 `~/Library/Application Support/fnm`、`~/.local/share/fnm`、`~/.local/share/mise` 等路径，改用 SemVer 数值降序并跳过临时 `fnm_multishells` 路径，在干净环境下校验 Node.js 20+ 可独立执行；安装落盘时向 `mcp_config.json` 注入稳定 Node 绝对路径并在「设置 › 通用」巡检失效路径。
  - 设置窗口开启垂直滚动条并增高至 `520px`，解决告警条与更新反馈同时显示时底部文案被截断的问题。

## [0.3.0] - 2026-12-02

### 新增

- **会话 DB 只读遥测增强（Swift + Plugin 双端，零第三方依赖）**
  - 在保持 `transcript.jsonl` + `UsageLedger` 为主账本的前提下，只读读取 `~/.gemini/antigravity/conversations/<id>.db` 的 `gen_metadata` 表（闭库 WAL 以 `immutable=1` 打开、活跃 WAL 以只读方式打开，拒跟符号链接，按 `(inputTokens, cacheReadTokens, outputTokens)` 三元组严格有序匹配，缺失或异常时静默回退原统计）。
  - **精确流式输出速度与平均 TTFT（macOS 客户端）**：当近 1 小时含 `streamingMs` 精确样本达到 `≥ 3` 条或占比 `≥ 50%` 时，输出速度由近似估算切换为精确流式速率（去掉 `~` 前缀，分子含 thinking token）并显示平均首字延迟（`TTFT`）；低于阈值时自动回退原有近似算法。
  - **Thinking Token 占比（Swift + Plugin 双端）**：提取 `thinkingTokens`（严格校验 `0 < thinking <= output`），在 macOS 客户端总 Token / 输出 / 模型悬浮提示以及插件模型悬浮提示与焦点会话中展示思考 Token 数与占比（无思考数据时保持界面简洁）。
  - **Orchestrator 子模型拆价（Swift + Plugin 双端）**：在 `shared/pricing-catalog.json` 维护 27 项 `modelEnums` 共享映射并由三端 parity 测试校验；仅对 `Orchestrator` 家族与 `unknown` 记录结合 `chat.modelName` 白名单和 `modelEnum` 解析真实子模型拆价并带定价保护，非 Orchestrator 会话原模型名保持不变，裸 `Orchestrator` 与未知枚举保持未定价。
- **v1 账本只升不降兼容与抗损坏加固**
  - `usage-monitor-ledger-v1.json` 保持 `version = 1`，新增可选字段 `k/f/s`（thinking / TTFT / streaming），非法或超范围值逐字段丢弃且不损坏基础条目；双端按公共前缀做只升不降合并并具备短扫描防截断、legacy 非前缀分叉保护与连续失败 3 次退避。

## [0.2.1] - 2026-12-01

### 修复

- **校准后台安全审查损耗公式与模型定价（Swift + Plugin 双端）**
  - 按本机实测截断上限（S2 `48K` 字 / `16K` token，S3 `300K` 字 / `100K` token）将字符折算系数从 `3.8` 校准为 **`3.0 字/token`**；补齐 S2 每次调用约 **`12K` token 固定 rubric 提示**与 **`17%` 缓存读取**估算；在 `shared/pricing-catalog.json` 与 `PricingCatalog.swift` 显式收录 `MODEL_TIER_FLASH_LITE`（`$0.30/$0.03/$2.50`）与 `MODEL_TIER_FLASH`（`$0.50/$0.05/$3.00`），修正此前系统性低估约 `1.6×` 的问题。
  - **统一分母为 Gemini 家族可见花费**：审查占比、燃烧倍率、未缓存倍率与菜单栏 `AUDIT` 均不再混入 Claude / GPT 第三方模型消费；悬停明细中的「估算多消耗配额」改以区间呈现（下限仅计与主模型共享配额桶的 S3，上限计 S2+S3）。
- **无损清理历史审查账本重复入库**
  - 修复 `usage-monitor-safety-audit-v1.json` 在时间戳由毫秒升级为微秒精度后重扫日志导致的双份入库问题：加载与入库时按毫秒对齐配对（±1ms 粗键）及微秒标志位变体键（`variantKey`）无损去重或原地更新，不误合并同毫秒内的真实不同事件，并保持账本 `version = 1` 向后兼容。
- **精细化失败分类、拒单不计费与并发回退队列**
  - 仅从非触发的 `Failed:` / 结构化错误原因解析失败类型（`429` / `4xx` / `5xx` / `timeout` / `unmarshal` / `canceled` / `other`），避免 `triggered=true` 自由文本触发 429 误报，并优先采用明确 HTTP 状态码覆盖前置 `CODE_UNKNOWN`。
  - 被拒请求（`429`/`4xx`/`5xx` 且 `outChars == 0`）按 `$0 / 0 token` 计费；超时与解析失败不计入 S3 误报率；并发 `parent sir_flash_lite failed` 改为 FIFO 队列关联避免漏计。
- **对齐 macOS 客户端与 Plugin UI 展示细节**
  - 统一双端严重度阈值、百分比四舍五入、无可见花费时的 `+$x` 与 `≥10×` 一位小数格式、零损耗单行安心提示、失败明细警示文案、0 位小数字符缩写与悬停明细字段。

## [0.2.0] - 2026-12-01

### 新增

- **跨平台 Antigravity 原生插件与 MCP App（`plugin/`，支持 macOS / Windows / Linux）**
  - 单文件零运行时依赖构建（`dist/server.mjs` + 单文件内联 `dist/app.html`），同时挂载 **左侧栏全屏双栏看板（`global`）**、**右侧辅助面板（`aux_pane`）**、**对话内联卡片**与 **`usage-monitor` Skill**（暴露 `open_usage_dashboard`、`get_usage_summary`、`get_session_usage`、`get_quota_and_audit` 4 个只读工具）。
  - **双形态原生界面与透明底色**：面板透明融入 Antigravity 宿主侧边栏与页签底色，吸顶栏与表头采用半透明毛玻璃；窄侧边栏顶部直出**当前会话**（三色圆点 Token 与分项费用拆解、缓存省费进度条），宽屏采用**左侧固定 `356px` 原生比例轨道 + 右侧焦点会话拆解与多列可排序会话明细表**，打开期间每 30 秒静默增量刷新。
  - **顶层会话自动识别与双向会话 ID 定位**：自动优先锁定顶层主会话（`nestingDepth = 0`），点击任意短 ID 一键复制完整 `conversationId`，支持在窄栏切换抽屉或宽屏搜索框直接粘贴完整 UUID、8 位短 ID 或 `conversation://` 链接跳转锁定。
  - **自适应半透明毛玻璃数据气泡**：对齐 macOS 客户端 `TipBubble` 交互（`140ms` 延迟、`600ms` 连续扫动瞬时切换与视口防贴边裁剪），覆盖 **近 14 天单日柱图**、**后台审查 `S1/S2/S3` 完整明细**、**按模型分项拆解**与**满额预计推算口径** 4 处高信息密度位置。
- **macOS 客户端口径与偏好实时对齐**
  - 插件在 macOS 下自动只读继承菜单栏客户端 `UserDefaults`（`cfprefsd` 实时同步账单日、跟随系统语言、展示币种、实时牌价、默认周期页签与周配额满额校准基准）；`本期消耗` 统一为 **`本月周期 / 本周期 / 每日`** 三栏与 **前 2 名模型 + `其他`** 100% 归并口径，`billingDay = 0` 对齐滚动近 30 天窗口。
- **客户端离线一键安装、彻底卸载与第三方对接契约**
  - macOS 应用包内置零依赖插件产物，在「**设置 › 通用 › Antigravity 插件**」提供 Node.js 环境检测、原子替换安装 / 更新与连带清理 `plugin_data` 缓存目录的彻底卸载；`server.mjs` 内置卸载自退守卫，适配 Antigravity 2.0 `⌘R（View → Reload）` 刷新提示。
  - GitHub Release 同步发布独立跨平台插件包 `AntigravityUsageMonitor-Plugin-<version>.zip` 与 `SHA256SUMS.txt`，并在 `plugin/README.md` 附上 Windows / 第三方客户端一键安装对接规范。
- **双端共享模型价目表与一致性门禁**
  - 新增 `shared/pricing-catalog.json` 作为唯一价目源，CI 自动核验 Swift `PricingCatalog` 与插件 TypeScript 引擎的全部模型费率、生效日期切点与长上下文阶梯计价一致。

## [0.1.14] - 2026-11-30

### 安全与稳定性

- **自更新改为 fail-closed 校验与原子回滚**：下载与校验强制要求 HTTPS 及 GitHub 可信域名白名单，缺失或校验不通过 64 位 SHA-256 时直接中止；解压后核验符号链接、`CFBundleIdentifier` 与 `codesign --verify --deep --strict` 签名；替换脚本改为同卷原子交换并在异常时自动回滚 `.bak`。
- **Swift 6 并发与 POSIX 生命周期加固**：`UsageLedger`、`QuotaEstimator`、`SafetyAuditMonitor`、`TranscriptIndex` 全面迁移至 Swift 6 `Synchronization.Mutex` 并将磁盘 I/O 移出状态锁；抽取统一的 `VersionedJSONFileStore`（`0600` 原子写盘、拒跟符号链接、高版本只读、损坏自动备份）；全目标启用 `ExistentialAny`；加固 POSIX `FD_CLOEXEC`、`dup2` 碰撞重映射、`kqueue` 信号/退出检测与 `DispatchSource` 释放。

### 修复与优化

- **浅色菜单栏适配与低常驻 CPU**：新增浅色菜单栏高对比度配色，消除 `effectiveAppearance` KVO 引起的菜单栏重绘循环，按钮排版属性仅初始化设置一次，常驻呼吸动画降至 10fps（保持 2 秒周期），显著降低后台 CPU 占用。
- **英文界面补齐与面板交互打磨**：额度倒计时、上次同步时间、配额分组名、悬浮 Tip 与系统通知全面随语言切换；拆分 `PanelView` 为独立子视图并支持小屏自适应滚动，固定活跃进程行高并在未溢出时关闭滚动条以消除 hover 闪烁，补齐 VoiceOver 无障碍与 macOS HIG 规范。
- **日志解析与索引边界修复**：修复安全审计 1MB 字节切分截断多字节 UTF-8、跨年日期推断、`<256B` 文件头指纹增长误判、CLI 游标累积与微秒级 Stage 1 去重；`RunningAgentDetector` 在 `SQLITE_BUSY` 时保留最近缓存避免空列表闪烁。
- **Homebrew Cask 与打包脚本升级**：Cask 升级至 `postflight_steps` 并补充 `zap` 卸载清理，修复打包脚本的架构参数、`CFBundleVersion` 同步、签名与 DMG 版本一致性校验。

## [0.1.13] - 2026-11-30

### 新增

- **后台安全审查额外损耗实时监控（临时功能）**：针对 `google-antigravity/antigravity-cli#1886`，纯本地只读增量解析桌面端 `language_server.log` 与 CLI/ACP 日志（零抓包、不改动 Antigravity 任何配置或进程），在「用量限额」下方新增可折叠的「后台审查损耗」区块（仅在使用 Gemini 4 系列模型或存在审查记录时展示）。支持 `5h / 今日 / 本周` 独立窗口切换，展开态以紧凑双色占比条展示额外 API 等效消耗、占比、隐藏燃烧倍率、Stage 3 复审次数/误报率/均长与隐藏未缓存 Token，遇 HTTP 429 或强制降级即时标红警示；收起态在切换胶囊旁直出倍率与次数并支持随时切换窗口；悬停查看完整明细与 Top Stage 1 触发原因。同步在「设置 › 菜单栏」新增可选 `AUDIT` 列（默认关闭），并在「设置 › 面板」支持详细 / 简洁 / 隐藏密度切换。
- **60 天纯数字审查账本与 5 小时窗口对齐**：将去重后的纯数字审查事件持久化到 `~/Library/Application Support/AntigravityUsageMonitor/usage-monitor-safety-audit-v1.json`（`0600` 权限、拒跟符号链接，绝不保存命令原文或路径），避免 Antigravity 桌面端重启清空日志导致当日与本周统计归零；主对话 5 小时窗口同步对齐官方重置时间。待官方修复并停止将后台安全审查计入用户配额后，后续版本将整体移除该功能模块并提示清理该账本文件。

## [0.1.12] - 2026-11-28

### 新增

- **菜单栏运行中 Agent 呼吸灯指示器**：通过系统原生 `SQLite3` 只读查询本地桌面端与 CLI 端 `conversation_summaries.db`（不拆包、不调私有接口、零第三方依赖），在四星图标后、额度列前展示与图标同色的品牌蓝径向渐变呼吸灯与同步微呼吸数字（仅计顶层运行中 Agent，与 Antigravity 控制栏口径一致；空闲自动隐藏并停表零耗电，适配系统「减少动态效果」，并在「设置 › 菜单栏」提供独立开关与实时预览）。
- **「活跃进程」区运行中提示与悬停会话详情**：在「活跃进程」标题栏与对应 `Antigravity` / `agy CLI` 行旁以无底色品牌蓝光点展示「`N 运行中`」，悬停即可查看正在运行的会话标题、子 Agent 数量（`+N 子任务`）与最近活跃时间。

## [0.1.11] - 2026-11-28

### 修复

- **根治网络/代理闪断或休眠唤醒时误报「agy CLI 需要重新登录」**：后台静默探针改为传 `--log-file <临时目录>/probe.log` 并在退出后检查探针日志，精准区分真正的登录失效/吊销（`invalid_grant` 或 Keychain 无凭证）与 OAuth 自动续签期间的瞬时网络异常（`EOF` / 超时 / 代理波动），避免把正常登录态错判为掉登录。
- **新增休眠唤醒缓冲与自动静默自愈**：监听 `NSWorkspace.didWakeNotification`，Mac 唤醒后延迟 5 秒等网络和代理就绪再同步；已有登录账号首次命中鉴权失败时先静默复核一次（15 秒后）再决定是否提示重登；遇到瞬时网络失败按 `30s → 60s → 120s` 自动退避重试，面板同时忽略启动瞬间 `< 15s` 的 `authenticating` 过渡态。
- **消除后台探针在 `~/.gemini/antigravity-cli/log/` 堆积日志**：静默探针日志改写进临时目录并随探针结束自动清理，不再每 5 分钟留下一份日志文件。

## [0.1.10] - 2026-11-25

### 新增

- **防删会话的本地纯数值账本（UsageLedger）**：将各会话的 Token 与时间戳统计（仅存纯数值，绝不保存任何对话内容）持久化到 `~/Library/Application Support/AntigravityUsageMonitor/usage-monitor-ledger-v1.json`（`0600` 权限），删除或清理历史对话后本月、本周期与累计统计不再丢失；支持退出/`SIGTERM` 立即落盘、未来 schema 只读保护、损坏文件自动 `.bak` 备份与符号链接隔离。
- **混合 Theil-Sen 斜率 + 经验贝叶斯周配额校准引擎**：将原先单一比例 `花费 / 已用%` 升级为跨周校准器（`usage-monitor-quota-calibration-v1.json`），结合单调采样、抗跨设备偏移的 Theil-Sen 中位斜率（`Δ花费 / Δ用量%`）、跨周重置经验贝叶斯平滑与多点体制突变检测，并严格按官方快照时间与 Gemini 额度模型族对齐，消除非 Gemini 3P 模型与过期快照导致的估算失真。
- **2026/2027 分生效日期与长上下文阶梯计价表**：完整覆盖 Gemini 4（`Carbon` / `Argon` / `Neon` / `Hydrogen` / `Orchestrator (Neon)`）、Gemini 3.6–3.8 Flash（内置 `2026-12-01` 与 `2027-01-01` 定时阶梯调价）、Claude Opus 4.5/4.6（`$5/$25`）、Claude Opus 5.5（`$4/$20`）、Claude Haiku 5.5、GPT 5.4 及 `gpt-4.1-mini/nano`、`gpt-5-mini/nano`、`o3-mini` 等子模型精确匹配，并支持 `>100K` / `>200K` / `>272K` 长上下文自动升档计费。

### 变更

- **输出速度按模型 MAD 异常值隔离**：基于按模型分组的中位绝对偏差（MAD，过滤 `> 中位数 + 4×MAD` 或 `> 8×中位数`）剔除瞬时工具调用与时间戳抖动造成的假高峰，让近 5 分钟输出速度与曲线更真实稳定。
- **加固 `statusLine` 桥接与探针脚本安全性**：脚本统一启用 `umask 077` 与 `mktemp` 原子临时文件（`0600`），链式命令改在原子替换前读取私有临时文件以消除多终端并发串扰，且始终 `exit 0` 绝不阻塞宿主 `agy` 终端。

### 修复

- **增量模型回填与快照监听精准化**：增量读取 `transcript.jsonl` 时若后续出现真实模型名将自动回填前序 `unknown` 记录；目录监听器改为按 `lstat` 精确比对快照签名，避免无关配置写入触发多余刷新，并在首次启动目录尚未创建时自动建目录挂载监听。

## [0.1.9] - 2026-11-24

### 新增

- **点击金额一键切换美元 / 人民币与实时牌价**：点击主面板大金额（或预计金额、设置页累计花费）即可在美元（`$`）与人民币（`¥`）间平滑切换并同步菜单栏；金额补齐千分位逗号（`$1,234.56`），启动及每小时自动从欧洲央行 Frankfurter 接口更新参考牌价（离线自动兜底 `7.20`）。
- **金额与数值变化滚动特效 & 滑动周期底块**：对齐原项目 `claude-usage-monitor`，为大金额、预计/还剩、今日花费、省费、Tokens、请求数、缓存命中率、各模型花费、输出速度与限额百分比全面接入 `.contentTransition(.numericText(value:))` 里程表滚动过渡（按增减方向自动上下滚动）；「本月周期 / 本周期 / 每日」升级为平滑滑动选中底块，并在面板展开期间每 2.5 秒轻量增量刷新，对话中打开面板即可实时看到金额滚动上涨。

### 修复

- **修复底部按模型列表不随周期切换且加总对不上的问题**：改为「本月 / 本周期 / 每日」三周期各自独立聚合模型并按花费降序排列，超过 3 个模型时自动合并为「前 2 名 + 其他」（悬停「其他」展示内部全部模型），并通过最大余数法拆分占比与金额，确保所有行加起来严格等于 `100%` 且精确等于顶部总花费。
- **修复后台同步期间「活跃进程」计数闪跳**：按父子进程树整棵排除本应用及其后台派生进程（`--agy-sync-wrapper` 与临时 `agy` 探针），同步时不再从 `1` 闪跳到 `2`。
- **修复「每日」视图重复展示两遍缓存省费**：大金额下方改为简洁的「当天」，`省 $xxx` 仅在缓存命中率行展示一次，并在周重置当天为「今日」补充悬停说明。

## [0.1.8] - 2026-11-24

### 新增

- **「活跃进程」归并展示、孤儿标识与悬停一键结束**：将 `Antigravity` 主应用及全部 Helper 合并为一行并汇总内存占用，过滤系统 XPC 服务与后台同步探针；对脱离终端的孤儿 `agy CLI`（`PPID=1, TTY=??`）标注琥珀色「无终端」标签；鼠标悬停进程行显示「结束」按钮，通过 `proc_bsdinfo` 启动时间戳防 PID 复用并清理整棵子进程树。

### 变更

- **输出速度折线图改为平滑曲线**：将近 5 分钟输出速度折线升级为 Steffen 单调三次 Hermite 样条曲线（对齐 `claude-usage-monitor`），消除锯齿硬折线。

### 修复

- **根治 `agy` CLI 登录与后台静默同步残留孤儿进程**：在主二进制内新增两个无 UI POSIX 监督模式（`--cli-login-helper` 与 `--agy-sync-wrapper`）。终端登录通过 `poll(POLLERR|POLLHUP)` 零抢占监听终端关闭（随时点红叉关窗立即清掉整组 `agy`），登录拿到额度后自动落盘、退出 `agy` 并自动关闭本次打开的终端窗口；后台静默同步接入 `kqueue` 管道 EOF 看门狗（主进程被 `kill -9` 强杀也能毫秒级自毁）、`applicationWillTerminate` / 信号同步清理、启动自扫历史残余探针，以及保留用户原有字段的临时 `settings.json` 合并。

## [0.1.7] - 2026-11-24

### 新增

- **「设置 › 数据」新增累计 API 等效用量卡片**：汇总本机全部历史会话的累计 API 等效花费、缓存累计节省金额、总 Tokens（新增输入 / 输出 / 缓存读取）、总请求数、总会话数、缓存命中率与起始统计日期。
- **历史周满额基准记忆与日均节奏预计**：当某一周官方用量达到 ≥ 10% 时自动持久化记住满额花费与 Token 基准，下周刚重置时直接沿用；尚未累计历史基准前自动按当前周期日均消耗推算预计金额，避免预计数字突然消失。

### 变更

- **主面板顶部精简与 `Ultra` 胶囊配色升级**：移除右上角新版本胶囊，仅在左下角「设置…」保留小蓝点角标（点击自动跳至「通用」并展开更新说明）；将 `Ultra` 胶囊由黑字改为呼应四角星图标的蓝紫渐变白字（`#3B82F6 → #6366F1`），观感更柔和精致。

## [0.1.6] - 2026-11-24

### 变更

- **更新说明改用富文本渲染并支持点击展开/收起**：在「设置 › 通用 › 软件更新」中引入原生 `AttributedString` + `MarkdownNotesView` 渲染更新日志（标题、圆点列表、加粗与行内代码），自动按当前语言只展示对应更新正文并滤除安装命令尾巴；默认收起保持界面清爽，点击状态文案即可展开/收起（从主面板新版本胶囊进入时自动展开）。
- **精简按钮布局与加快自动检查**：移除更新行里多余的 `GitHub`、`brew` 按钮（在展开后的更新说明右上角保留「在浏览器中打开」文字链），并将后台自动检查新版本的频率缩短至每 4 小时一次。

## [0.1.5] - 2026-11-24

### 修复

- **5 小时安全线增加前 30 分钟起步缓冲（`settling`）**：对齐原项目 `claude-usage-monitor` 的 `settlingShare = 0.1` 规则，5 小时窗口开启后的前 30 分钟（前 10%）仅画出安全线刻度，不判超速、不标红、不发超速通知（悬停显示「刚开启周期」），彻底解决刚开窗 1 分钟用 1% 就爆红预警的问题。

## [0.1.4] - 2026-11-24

### 新增

- **应用内一键自更新**：在「设置 › 通用 › 软件更新」点击「立即更新」，即可在应用内完成带实时进度条（0%–100%）的 `.zip` 下载、系统原生 `CryptoKit` SHA-256 核对（对照 `SHA256SUMS.txt`）、`ditto` 解压，以及退出后自动原地替换 `.app`、清除 `com.apple.quarantine` 隔离属性并重新拉起新版本。
- **内置更新日志与忽略此版本**：设置页直接展示当前最新版本的更新日志，支持「忽略此版本」（仅跳过当前版本提醒，下一个新版本自动恢复提醒），并保留「GitHub」和「复制 brew 升级命令」快捷入口。
- **多触点低打扰提醒**：每 12 小时静默检查 GitHub `releases/latest`；发现新版本时，主面板右上角显示 `↑ vX.Y.Z` 胶囊、底栏「设置…」亮起小蓝点角标，并推送一次 macOS 系统通知。

## [0.1.3] - 2026-11-24

### 新增

- **内置 GitHub 新版本检查**：新增 `UpdateChecker` 与语义版本号比较，启动及定时静默检查 GitHub Releases 最新版本（纯只读公开 API，不上传任何隐私数据）。
- **用量限额按模型分组与自动折叠**：将配额按 `Gemini` 与 `第三方模型` 分组展示，每组下紧挨显示「5 小时」与「本周」进度条；当第三方模型本周期尚未使用时自动折叠为一行紧凑摘要（可点击展开/收起），一旦产生用量自动展开。

### 变更

- **顶部锁死 + `CADisplayLink` 锁步展开动效**：重构浮层面板尺寸管理（`TopPinnedRootLayout` + `DisclosureRevealContainer` + 原生 `CADisplayLink`），展开/收起第三方模型或切换 1 小时输出速度热点图时，面板顶部严格固定在菜单栏下方，窗口、毛玻璃与内容同帧向下平滑伸展/收回，并消除按钮按下时的文字闪动。
- **订阅标签与分组文案优化**：顶部订阅徽章由全大写 `ULTRA` / `PRO` 调整为首字母大写 `Ultra` / `Pro`；将「第三方模型 (3P)」精简为「第三方模型」。

### 修复

- **修复额度百分比与安全余量算术不一致**：统一按展示整数派生 `剩余 = 100 - 已用` 与 `安全余量 = max(0, 安全线 - 已用)`，避免同时出现「已用 0% / 剩余 99%」或「显示 0% 却标红超安全线」。
- **修复未激活第三方模型桶误判为「已重置」**：过滤官方占位时间 `1970-01-01T00:00:00Z`，未用过的周期桶正确展示「本周期未使用」。
- **修复小样本下满额预计花费虚高**：将周额度满额推算的最低样本门槛从 `1%` 提高至 `10%`，避免周期刚开始时外推出失真的数千美元预估值。
- **修复后台静默同步误报「agy CLI 的登录已失效」**：`agy` 启动瞬间短暂经过 `authenticating` 状态不再立刻判定为登录失效，仅当持续超过 5 秒仍无配额/账号信息时才提示重新登录。

## [0.1.2] - 2026-11-23

### 修复

- **修复上下文压缩步 `CHECKPOINT` 触发「含未定价模型 / Unknown」**：`transcript.jsonl` 中系统自动压缩上下文生成的 `CHECKPOINT` 记录不含 `model` 字段；`TranscriptParser` 与增量游标 `TranscriptIndex` 现会自动继承当前会话最近使用的模型名（并对文件开头缺失模型名的记录做向前回填），既保留完整 token 统计又不再误报 `Unknown`。

## [0.1.1] - 2026-11-23

### 新增

- **新增 `.dmg` 镜像打包与 Homebrew Cask 分发**：支持 `make dmg` 与 GitHub Actions 自动产出 `.dmg`、`.zip` 与 `SHA256SUMS.txt`；新增 `Casks/antigravity-usage-monitor.rb`（安装后自动清除 `com.apple.quarantine` 实现免弹窗启动）。
- **完善中英文 README**：新增应用图标、脱敏中英文高清界面截图、自签与 Gatekeeper 放行指南、原项目 `claude-usage-monitor` 致谢，以及 Fork 适配其他 AI Agent 的架构说明。

### 修复

- **修复云端 Xcode 16 / Swift 6 打包版启动闪退（`SIGTRAP`）**：`NotificationManager.requestPermissionIfNeeded()` 改用 Swift Concurrency 原生 `async` 接口 `UNUserNotificationCenter.current().requestAuthorization(options:)`，修复 ObjC completion handler 在后台 XPC 线程回调触发 `@MainActor` 隔离断言崩溃的问题。
- **修复 Homebrew Cask 废弃语法警告**：将 `depends_on macos: ">= :sequoia"` 更新为 `depends_on macos: :sequoia`。

## [0.1.0] - 2026-11-23

### 新增

- **首个开源版本发布**：纯 Swift 6 + SwiftPM（macOS 15+ Apple Silicon，零第三方依赖）原生菜单栏应用。
- **官方配额静默同步**：通过官方 `agy` CLI `statusLine` 契约与后台 PTY 临时会话静默获取 5 小时与每周额度、重置时间、安全线与订阅方案——零抓包、零未公开接口、零 Keychain 访问。
- **本地对话增量统计**：增量解析 `~/.gemini/antigravity/brain/**/transcript.jsonl`，计算新增输入 / 缓存命中 / 输出 Token、缓存命中率与节省金额、按模型占比、14 天趋势柱图、可选估算输出速度，以及 USD / CNY 汇率换算。
- **原生毛玻璃浮层与设置窗口**：支持菜单栏自定义列（默认仅显示倾斜四角星图标与 5H 百分比）、面板区块「详细 / 简洁 / 隐藏」切换、中英文切换、账单日提醒与额度预警通知。
