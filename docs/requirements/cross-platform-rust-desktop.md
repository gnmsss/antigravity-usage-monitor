# 跨平台原生桌面客户端架构与改造方案（Rust + GPUI）

- 状态：已对齐
- 更新时间：2026-12-16
- 适用范围：macOS 15+ / Windows 10 & 11（x64 / ARM64）/ Linux（X11 & Wayland）

## 目标

将 **Antigravity Usage Monitor** 桌面客户端从仅支持 macOS（Swift 6）演进为**单核心、三端统一的纯 Rust + GPUI 原生桌面客户端**，同时支持 **macOS、Windows、Linux**，达成以下目标：

1. **三端唯一核心引擎**：把核心统计、遥测、配额与异常检测逻辑统一收敛至纯 Rust 核心库 `usage-core`，消除跨端重复实现导致的口径漂移。
2. **保持“极致轻量、原生质感”定位**：零 WebView、零 Electron，三端直连系统原生 GPU 渲染管线（macOS Metal、Windows Direct3D 11、Linux Vulkan），实现低常驻内存、毫秒级响应与丝滑毛玻璃动效。
3. **三端本地化的常驻交互入口**：
   - **macOS**：完整复刻现有顶部菜单栏自定义矢量动效（旋转星标、呼吸灯、双行多列排版）与全屏应用上方不切屏浮窗。
   - **Windows**：实现任务栏 `^` 展开箭头左侧**嵌入式双行实时显示**（TrafficMonitor 风格，免 DLL 注入）+ 类似夸克/百度网盘的**桌面置顶可拖拽悬浮球/悬浮胶囊**，点击两者均可弹出详情面板。
   - **Linux**：按桌面环境分层提供顶栏/任务栏实时显示（GNOME `X-Ayatana-Label`、KDE Plasmoid、Waybar `--bar-json`）与桌面悬浮层（X11 自由悬浮 / Wayland `wlr-layer-shell` 贴边悬浮）。
4. **平滑渐进迁移**：迁移验收完成前保留现有 `Sources/`（Swift macOS 版）与 `plugin/`（Antigravity MCP App 插件）零破坏共存。

## 非目标

- 不做网络抓包、逆向或调用未公开私有 RPC 接口。
- 不访问系统 Keychain、不提取或代持 OAuth Token、不代理或改写 LLM 请求。
- 不读取、不缓存、不落盘任何对话正文、提示词或命令原文参数。
- 不向 Windows `explorer.exe` 注入 DLL（任务栏嵌入严格采用无注入原生子窗停靠方案，并提供标准托盘兜底）。
- 本期不推倒重写 Antigravity 内部插件前端 `plugin/ui`（插件在 Antigravity 宿主内仍需单文件 `app.html` 渲染）。

## 边界与合规底线

- **数据源严格分离**：
  - 官方 5 小时/周限额、重置倒计时与计划档位**仅**读取 `agy` CLI 官方 `statusLine` 桥接快照，绝不用本地 Token 冒充官方剩余比例。
  - 本地统计以 `~/.gemini/antigravity/brain/**/transcript.jsonl`（及已确认外部隔离源如 T3 Code）与持久化 `UsageLedger` 为主账本。
  - 本地 SQLite（`conversation_summaries.db`、`conversations/<id>.db`）仅以只读模式（`SQLITE_OPEN_READ_ONLY` + `busy_timeout = 500ms`）提取数值、枚举、工具名与状态位，缺失、损坏或加锁时静默回退。
- **文件系统安全**：所有用户数据根目录、外部扫描目录与 SQLite 文件均须逐级拒绝符号链接与 Windows Junction；状态文件采用同目录临时文件 + 原子替换写入（POSIX 强制 `0600` 权限）。
- **持久化向后兼容**：100% 兼容既有版本化 JSON schema，遇到更高 `version`（`futureVersion`）时自动降级只读，不覆盖用户数据。
- **代码与提交规范**：Rust 依赖均须兼容仓库 MIT 协议（GPUI / `gpui-kit` / `gpui-component` 为 Apache-2.0）；Git 提交记录与 PR 不添加 AI 署名行。
- **既有架构文档参考**：[AGENTS.md](../../AGENTS.md)、[REVIEW.md](../../REVIEW.md)、[antigravity-usage-monitor.md](antigravity-usage-monitor.md)、[antigravity-plugin.md](antigravity-plugin.md)。

---

## 已确定的决策

### D1：采用「纯 Rust + GPUI」构建三端统一桌面端
- **决定**：桌面客户端采用纯 Rust 编写，UI 层采用 **GPUI**（及其组件生态 `gpui-kit` / `gpui-component`），平台系统交互按 `#[cfg(target_os)]` 封装在同一 Cargo Workspace 中。
- **技术可行性核验结果**：
  - GPUI 原生支持 `QuitMode::Explicit`（关闭所有窗口后继续后台常驻）。
  - GPUI 原生提供 `WindowKind::Normal` / `PopUp` / `Floating` / `LayerShell(LayerShellOptions)`，以及 `WindowBackgroundAppearance::Opaque` / `Transparent` / `Blurred`（macOS `NSVisualEffectView` + Windows DWM）。
  - GPUI 窗口实现 `HasWindowHandle`（`raw_window_handle` v0.6+），可直接获取底层 `HWND` / `NSWindow` 实施细粒度系统定制。
  - 同类生产开源项目 `Ray-lea/Argus` 已在 Windows 10/11 验证纯 Rust + GPUI 实现任务栏嵌入式监控、桌面悬浮窗与托盘全链路可行。
- **否掉的方案**：
  - *保留 Swift + 为 Win/Linux 另写第三种语言*：导致仓库长期维护三份核心引擎，成本失控。
  - *Electron*：安装包（~80–120 MB）与常驻内存（~100–160 MB）与常驻轻量托盘工具定位背离。
  - *Tauri v2*：虽轻于 Electron，但在 macOS/Windows 仍会派生 WKWebView/WebView2 渲染子进程，且 WebView 跨进程动态窗口高度动画流畅度弱于纯 GPU 原生渲染。
- **来源**：用户确认

### D2：仓库平滑演进策略——`rust/` 独立 Workspace 与现有代码共存
- **决定**：在仓库新增 `rust/` Cargo Workspace 承接全部三端 Rust 代码；在 Rust 客户端于 macOS / Windows / Linux 全部验收达标前，完整保留现有 `Sources/`（Swift macOS 版）、`Tests/` 与 `plugin/`，不破坏现有版本构建与发版。
- **口径对齐机制**：仓库根目录既有 [shared/pricing-catalog.json](../../shared/pricing-catalog.json)、[shared/routing-anomaly-fixtures.json](../../shared/routing-anomaly-fixtures.json) 与 [shared/topology-merge-fixtures.json](../../shared/topology-merge-fixtures.json) 直接作为 `usage-core` 的黄金测试用例，确保核心计算与 v0.6.4 现版 100% 一致。
- **来源**：用户确认

### D3：单一数据引擎（`usage-core`）与持久化兼容契约
- **决定**：`usage-core` 统一管理以下模块，三端共享 100% 相同业务逻辑：
  - `paths` & `fs_safe`：三端路径规范、大小写去重、UNC 路径支持、逐级防符号链接/Junction、原子落盘与 `futureVersion` 保护。
  - `pricing`：编译期内嵌 `shared/pricing-catalog.json`，支持生效日期与长上下文阶梯价，未收录模型明确标记未定价而不编造单价。
  - `transcript`：增量偏移量解析 `transcript.jsonl`，仅提取时间戳、模型、Token、`tool_calls[].name` 枚举与切换边界信号（`USER_INPUT` / `enter_plan_mode` / `exit_plan_mode`）。
  - `telemetry`：内嵌 `rusqlite`（bundled，零系统 SQLite 依赖）只读解析 `conversations/<id>.db` 的 `gen_metadata`（`thinkingTokens`、`ttftMs`、`streamingMs`、Orchestrator 子模型、`trajectory_type = 22` 的 `parent_references` UUID）。
  - `ledger` & `aggregator`：兼容 `UsageLedger` v1（含 `k/f/s` 只升不降），输出 5h / 今日 / 本周 / 本月账单周期 / 14 天趋势 / 缓存省钱 / 模型与 Thinking 拆解。
  - `quota`：解析 `usage-monitor-snapshot.json`，计算 5h/周安全配速线（Safe Line）、过期自动归零与跨周期周校准。
  - `topology` & `running_agents`：合并 `conversation_summaries.db`、`.system_generated/swarm/swarm.json` 与持久化拓扑缓存，输出单会话 / 蜂群 / Teamwork / 子代理四态归因、模型不一致检测与活跃会话列表。
  - `routing_anomaly`：硬异常（同轮冲突、非 Low 推理模型长输出思考归零、无明确边界的短时低档回切）与疑似漂移检测（连续 ≥3 轮低思考 + 30 天个人基线 P10–P90 速度/TTFT 共振，`streamingMs >= 1000ms`），支持稳定事件键已读状态（30 天 TTL / 上限 300 条）。
  - `external_sources`：静默发现 T3 Code 及自定义 `--gemini-dir` / `--app-data-dir` 隔离目录，支持单源启停、`ignoredPaths` 移除抑制、独立周校准开关及插件热同步。
- **三端标准数据目录**（与插件共享配置路径对齐）：
  - **macOS**：`~/Library/Application Support/AntigravityUsageMonitor/`
  - **Windows**：`%LOCALAPPDATA%\AntigravityUsageMonitor\`
  - **Linux**：`$XDG_DATA_HOME/antigravity-usage-monitor/`（回退 `~/.local/share/antigravity-usage-monitor/`）
- **兼容文件清单**：`usage-monitor-ledger-v1.json`、`usage-monitor-sources-v1.json`、`usage-monitor-topology-v1.json`、`usage-monitor-attribution-v1.json`、`usage-monitor-read-alerts-v1.json`、`usage-monitor-preferences-v1.json`。
- **来源**：用户确认

### D4：三端「任务栏 / 顶栏常驻入口」实现规范
- **决定**：常驻入口层使用各平台原生轻量化渲染（不额外常驻重型 WebView），点击后统一唤起 GPUI 主详情面板：
  - **Windows（Win10 / Win11）**：
    - **任务栏嵌入式双行显示（主模式）**：通过 `windows-rs` 查找 `Shell_TrayWnd` 与 `TrayNotifyWnd`，使用 Direct2D / GDI+ 创建透明自绘子窗并通过 `SetParent` 停靠在 `^` 展开箭头正左侧；展示两行紧凑指标（默认如上行 `5H 42% · 2⚡`、下行 `WK 18% · $1.2`，可自定义列）；监听系统深浅色任务栏主题与 DPI 变化，全屏应用时自动随任务栏隐藏；支持“左右偏移像素微调”。
    - **标准系统托盘图标（兜底与快捷菜单）**：同步常驻标准托盘图标（支持动态绘制迷你百分比/进度环图标、悬停 Tooltip 与右键快捷菜单），用户可在设置中一键关闭任务栏嵌入、回退纯托盘模式。
  - **macOS**：
    - 通过 `objc2-app-kit` + `CoreGraphics` 直接操作 `NSStatusItem`，1:1 复刻现有四角星同步旋转动画、运行中 Agent 非线性呼吸灯与数量、双行多列紧凑排版，以及 `button.effectiveAppearance` 壁纸深浅色自适应。
  - **Linux**：
    - **GNOME（Ubuntu / Fedora 默认）**：通过 D-Bus `org.kde.StatusNotifierItem` 的 `X-Ayatana-Label` 属性直接在顶栏图标旁原生渲染实时文字，点击弹出主面板。
    - **KDE Plasma（5 / 6）**：提供标准 SNI 托盘，并随仓库附带轻量级 QML Plasmoid（只读消费本地状态文件/Socket）实现任务栏双行彩字嵌入。
    - **Hyprland / Sway / i3 等**：主程序提供极速 `--bar-json` 子命令，3 行配置即可接入 Waybar / Polybar。
- **来源**：用户确认

### D5：跨平台「桌面悬浮层（悬浮球 / 悬浮胶囊）」交互规范
- **决定**：新增类似夸克/百度网盘体验的桌面浮层，与任务栏常驻入口互为补充，均可在设置中独立开关：
  - **视觉形态**：支持两种预设切换——**迷你悬浮球**（四芒星 + 环形 5h 配额进度 + 运行中呼吸点）与**紧凑悬浮胶囊**（`✦ 5H 42% · WK 18% · $1.2`），自动跟随浅色/深色风格并支持透明度调节。
  - **交互行为**：
    - 左键点击（可选支持悬停触发）：在悬浮层邻近可见区域弹出 GPUI 主详情面板（自动做多屏边界避让，不会裁出屏幕外）。
    - 右键点击：打开快捷菜单（立即刷新 / 切换球形与胶囊 / 隐藏浮层 / 设置 / 退出）。
    - 拖拽与贴边（Windows & Linux X11）：支持自由拖拽、多显示器位置记忆、靠近屏幕左右/顶边自动贴边半隐藏（鼠标移入平滑展开）。
  - **各平台窗口实现**：
    - **Windows**：GPUI 透明无边框窗口 + `HWND` 叠加 `WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE`（不入任务栏、不入 `Alt+Tab`、点击不抢编辑器焦点）。
    - **Linux（X11）**：GPUI `WindowKind::PopUp` / `Transparent` + X11 `_NET_WM_STATE_ABOVE` / `_NET_WM_STATE_SKIP_TASKBAR`，能力与 Windows 持平。
    - **Linux（Wayland：KDE / Hyprland / Sway / COSMIC）**：采用 GPUI 原生 `WindowKind::LayerShell(LayerShellOptions)` 挂于 `Overlay/Top` 层，支持在设置中选择屏幕四边停靠方位与偏移量（遵守 Wayland 坐标隔离协议）。
    - **Linux（Wayland：GNOME）**：因 GNOME Wayland 安全策略禁止普通软件全局强置顶悬浮球，该环境下默认隐藏桌面浮球开关并提示使用顶栏原生实时文字（`X-Ayatana-Label`）。
    - **macOS**：可选开启（默认关闭，尊重 macOS 菜单栏优先习惯）。
- **来源**：用户确认

### D6：主详情面板与设置中心（三端统一 GPUI UI）
- **决定**：
  - **主详情面板（356pt 宽深/浅色毛玻璃浮层）**：完整对齐 v0.6.4 的信息架构与视觉语言（Antigravity 品牌蓝 `#4F8CFF`、极细分割线、`tabular-nums` 等宽数字、安全配速竖线）：
    1. 顶栏状态（账号/计划标签、模型路由异常紧凑徽章与点击已读、手动刷新、设置入口）。
    2. 官方限额区（`Limits`：`gemini-5h`、`gemini-weekly`、`3p-5h`、`3p-weekly` 安全配速线、重置倒计时、过期归零与未配置桥接引导）。
    3. 输出速度与上下文区（`Output Speed`：精确流式 `tok/s` + 均值 `TTFT` 或回退近似 `~tok/s` + 活跃上下文窗口占比）。
    4. 花费与趋势区（`Spend`：今日/本周/本月切换、API 等效花费 USD/CNY、14 天趋势柱图、Token 构成圆点、缓存命中率与省钱额、按模型拆解 + Thinking 占比 + 协作来源悬停归因）。
    5. 运行中 Agent 与进程区（`Processes`：运行中会话、Runner 来源标注、内存与一键终止确认）。
    6. 底栏与悬停提示（原生毛玻璃浮层提示，支持各区块详细/简洁/隐藏配置）。
  - **macOS 全屏浮窗特化**：通过 `HasWindowHandle` 获取 `NSWindow` 并配置为 `NSPanel` 行为（`.nonactivatingPanel` + `.canJoinAllSpaces` + `.fullScreenAuxiliary` + `.statusBar` 层级），确保在全屏 IDE/视频上方弹出不切回桌面。
  - **设置中心（独立 GPUI 窗口）**：涵盖通用（语言、币种/汇率、账单日、开机自启、告警通知）、常驻入口（任务栏双行栏位预览与开关、偏移微调、悬浮球/胶囊样式与贴边设置）、CLI 与数据（桥接状态一键安装/还原、静默同步频率、外部数据源管理与目录预检）、关于与更新。
- **来源**：用户确认

### D7：跨平台官方配额桥接与后台静默同步
- **决定**：
  - **统一跨平台桥接命令（`--statusline-bridge`）**：
    - 替代原有仅 POSIX 可用的 `usage-monitor-statusline.sh`，改为由桌面主程序自身提供极速无 GUI 子命令：`"<app-binary>" --statusline-bridge`。
    - 执行逻辑：从 `stdin` 读取 `agy` 推送的 JSON → 原子落盘至 `~/.gemini/antigravity-cli/usage-monitor-snapshot.json` → 如原 `settings.json` 存在自定义 `statusLine.command` 则链式转发 `stdin/stdout`。
    - 写入 `settings.json` 前自动创建不可覆盖的原始备份（`settings.json.usage-monitor.bak`），支持随时一键完整回滚；Windows 下无控制台黑框闪烁。
  - **三端后台无感同步（`SilentCLISyncer`）**：
    - 使用 `portable-pty` 分配短暂伪终端运行 `agy --settings <mergedTempSettings.json>`（不改动用户默认 `settings.json`、不消耗 LLM Token）。
    - **三端防孤儿看门狗**：
      - **Windows**：ConPTY + Win32 Job Object（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`），主进程异常崩溃时由内核立即清理子进程树。
      - **macOS**：`openpty` + `kqueue` Pipe-EOF 看门狗（与现有 Swift 版等价）。
      - **Linux**：`openpty` + `PR_SET_PDEATHSIG` / 管道 EOF 看门狗。
    - **跨平台 `agy` 可执行文件探测**：适配 Windows（`agy.cmd` / `agy.exe` / `%LOCALAPPDATA%` / `PATH`）、macOS（`~/.local/bin` / Homebrew / `Antigravity.app` / `PATH`）与 Linux（`~/.local/bin` / `/usr/local/bin` / `/usr/bin` / nvm/fnm/mise）。
- **来源**：用户确认

### D8：三端进程追踪与外部源发现适配
- **决定**：
  - **macOS**：沿用 Darwin `libproc`（`PROC_PIDLISTFDS` / `proc_pidpath`）匹配无头 `agy` runner 持有的唯一 `presence/<uuid>.lock` 或 `conversations/<uuid>.db*`，保留与 v0.6.4 一致的来源标注与实时运行计数。
  - **Linux**：纯只读扫描 `/proc/<pid>/{cmdline,cwd,statm,fd}`，无需外部 `ps` 子进程，直接完成进程树来源分类与 FD 会话绑定。
  - **Windows**：通过 Win32 API（`CreateToolhelp32Snapshot` / `GetProcessMemoryInfo` / 进程命令行读取）识别 Antigravity 桌面端与 `agy` CLI 进程、提取 `--gemini-dir` / `--app-data-dir` 隔离根目录与内存占用；跨进程文件句柄枚举在 Windows 上成本高且受权限限制，无头 runner 会话绑定优雅降级为「命令行隔离目录 + `presence/*.lock` 活跃时间 + SQLite 活跃状态」组合推导。
- **来源**：用户确认

---

## 系统架构与目录规划

### 整体分层架构

```mermaid
flowchart TD
    subgraph UI["rust/crates/app (GPUI 统一桌面层)"]
        MainPanel["主毛玻璃详情面板 (356pt)"]
        FloatingWidget["桌面悬浮球 / 悬浮胶囊"]
        SettingsWin["设置中心窗口"]
        AppState["后台调度器 / 配置 / 告警去重"]
    end

    subgraph Platform["rust/crates/platform (OS 原生桥接层)"]
        Win["Windows: Shell_TrayWnd 嵌入(D2D) + 托盘 + ConPTY/JobObject + Win32 进程"]
        Mac["macOS: NSStatusItem 双行自绘 + NSPanel + openpty/kqueue + libproc"]
        Linux["Linux: D-Bus SNI(Label) + LayerShell/X11 + openpty + /proc + Waybar JSON"]
    end

    subgraph Core["rust/crates/usage-core (三端唯一纯 Rust 数据大脑)"]
        Parser["Transcript 增量解析 & 外部源发现"]
        SQLite["rusqlite 只读遥测 & 拓扑归因"]
        Calc["PricingCatalog + Ledger v1 + 安全配速线"]
        Anomaly["RoutingAnomaly 检测 & 已读管理"]
        BridgeCLI["--statusline-bridge / --bar-json 子命令"]
    end

    subgraph LocalData["纯本地只读数据源 & 共享夹具"]
        Transcripts["brain/**/transcript.jsonl & 外部隔离源"]
        DBs["conversation_summaries.db & conversations/<id>.db"]
        Snapshot["statusLine 官方配额快照 JSON"]
        SharedFixtures["shared/*.json 黄金契约夹具"]
    end

    UI --> AppState
    AppState --> Platform
    AppState --> Core
    Platform --> Core
    Core --> LocalData
```

### 建议目录结构

```text
rust/
├── Cargo.toml                         # Workspace 根配置 (resolver = "2")
├── Cargo.lock
└── crates/
    ├── usage-core/                    # 纯跨平台核心库（无任何 GUI 依赖，可独立 cargo test）
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs
    │       ├── models.rs              # 统一数据结构与序列化模型
    │       ├── paths.rs               # macOS / Windows / Linux 路径解析与去重
    │       ├── fs_safe.rs             # 防符号链接/Junction、原子落盘、futureVersion 保护
    │       ├── pricing.rs             # 内嵌 shared/pricing-catalog.json 计费引擎
    │       ├── transcript.rs          # transcript.jsonl 增量解析与工具/边界信号提取
    │       ├── telemetry.rs           # rusqlite 只读 gen_metadata & protobuf field 6 解码
    │       ├── ledger.rs              # UsageLedger v1 读写与升级兼容
    │       ├── aggregator.rs          # 周期聚合、14 天趋势、缓存省钱、模型/Thinking 拆分
    │       ├── quota.rs               # 5h/周官方配额评估、安全配速线、过期归零与周校准
    │       ├── topology.rs            # 协作拓扑归并（单会话/蜂群/Teamwork/子代理）
    │       ├── running_agents.rs      # 活跃会话识别与标题归并
    │       ├── routing_anomaly.rs     # 硬异常与 30 天基线疑似降级检测、已读状态存储
    │       ├── external_sources.rs    # 外部数据源配置、目录 4 态预检与发现规则
    │       ├── bridge.rs              # statusLine 桥接安装/备份/回滚与 --statusline-bridge 执行
    │       └── formatting.rs          # 数字、Token、币种、倒计时与双语格式化
    │
    ├── platform/                      # 按目标操作系统隔离的原生能力封装
    │   ├── Cargo.toml
    │   └── src/
    │       ├── lib.rs                 # 跨平台统一 Trait（TrayHost / TaskbarDock / Syncer / ProcessScanner / Notifier / Autostart）
    │       ├── windows/
    │       │   ├── mod.rs
    │       │   ├── taskbar_dock.rs    # Shell_TrayWnd + TrayNotifyWnd 无注入双行子窗 (D2D/GDI+)
    │       │   ├── tray.rs            # 标准系统托盘图标与右键菜单
    │       │   ├── window_ext.rs      # HWND 工具窗/置顶/贴边/不抢焦点/DWM 毛玻璃适配
    │       │   ├── pty_sync.rs        # ConPTY + Win32 Job Object 静默同步
    │       │   ├── process_scan.rs    # Win32 进程扫描、内存与 CLI 来源识别
    │       │   └── autostart.rs       # Windows 注册表 / 启动项与 Toast 通知
    │       ├── macos/
    │       │   ├── mod.rs
    │       │   ├── status_bar.rs      # NSStatusItem 旋转星标/呼吸灯/双行排版与外观 KVO
    │       │   ├── panel_ext.rs       # NSPanel 全屏辅助悬浮与 NSVisualEffectView
    │       │   ├── pty_sync.rs        # openpty + kqueue 看门狗静默同步
    │       │   ├── process_scan.rs    # Darwin libproc / PROC_PIDLISTFDS 进程与锁文件关联
    │       │   └── autostart.rs       # SMAppService 与 UserNotifications
    │       └── linux/
    │           ├── mod.rs
    │           ├── tray_dbus.rs       # D-Bus StatusNotifierItem (含 X-Ayatana-Label)
    │           ├── window_ext.rs      # X11 置顶跳任务栏 & Wayland LayerShell 辅助
    │           ├── pty_sync.rs        # openpty + PR_SET_PDEATHSIG 静默同步
    │           ├── process_scan.rs    # /proc/<pid> 只读进程与 FD 扫描
    │           └── bar_export.rs      # Waybar/Polybar --bar-json 与 KDE Plasmoid 状态桥接
    │
    └── app/                           # GPUI 桌面应用二进制（antigravity-usage-monitor）
        ├── Cargo.toml
        ├── build.rs                   # Windows manifest（DPI 感知、图标资源）
        └── src/
            ├── main.rs                # 优先分发 --statusline-bridge / --bar-json，否则启动 GPUI
            ├── store.rs               # 定时刷新、文件变更监听、通知去重、偏好持久化
            ├── theme.rs               # 深/浅色语义配色与 Antigravity Blue (#4F8CFF) Token
            ├── i18n.rs                # 中/英双语文案表
            └── ui/
                ├── mod.rs
                ├── panel.rs           # 主详情毛玻璃面板及各区块组件
                ├── limits_section.rs  # 官方配额与安全配速线组件
                ├── speed_section.rs   # 输出速度 / TTFT / 上下文进度条
                ├── spend_section.rs   # 花费总览、14 天柱图、Token 构成与模型拆解
                ├── process_section.rs # 运行中 Agent 与进程管理行
                ├── floating_widget.rs # 桌面悬浮球 / 悬浮胶囊（拖拽、贴边隐藏、点击弹主面板）
                └── settings.rs        # 设置中心窗口（外观、任务栏/浮层、CLI 与数据源、通知）
```

---

## 风险、约束与兜底机制

| 风险项 | 影响范围 | 缓解与兜底策略 |
| :--- | :--- | :--- |
| **Win11 任务栏结构未来变动或第三方任务栏美化冲突** | Windows 任务栏嵌入式双行显示 | 采用无 DLL 注入停靠；每次刷新动态重查 `TrayNotifyWnd` 矩形并做越界保护；提供「左右偏移微调」与「一键切换纯标准托盘图标」开关，任何异常自动回退不崩溃。 |
| **GNOME Wayland 禁止普通窗口全局强置顶与自读坐标** | Linux GNOME Wayland | 不做脆弱 hack；自动检测 `XDG_SESSION_TYPE` 与 `XDG_CURRENT_DESKTOP`，GNOME Wayland 下以顶栏原生文字（`X-Ayatana-Label`）为主入口，KDE/Hyprland/Sway 使用 GPUI 原生 `LayerShell` 贴边悬浮，X11 支持自由拖拽悬浮球。 |
| **Linux 无独显/旧虚拟机缺失 Vulkan 驱动** | Linux GUI 启动 | 在发布说明与启动检测中提示 Mesa / `lavapipe` 软渲染回退方案（`VK_ICD_FILENAMES`），核心 `--bar-json` 与 `--statusline-bridge` 纯 CLI 模式不依赖 GPU。 |
| **跨平台实时开发验证环境差异** | macOS / Linux 视觉细节 | 优先在当前 Windows 机器完成全部交互与功能闭环；macOS 与 Linux 编译、单测通过 GitHub Actions CI（`macos-latest` / `ubuntu-latest`）实时把关，真机视觉细节在阶段 4 集中精调。 |
| **旧账本与多端配置互通一致性** | macOS 升级用户 / 插件联动用户 | `usage-core` 直接跑现有 `shared/*.json` 夹具测试并补齐 v1 账本升级回归测试；发现更高 schema 版本时强制只读不覆写。 |

---

## 分阶段实施路线与验收标准

### 阶段 1（M1）：Windows 交互骨架 PoC（优先验证高风险交互）
- **交付物**：
  - 初始化 `rust/` Cargo Workspace（`usage-core` 骨架、`platform` Windows 模块、`app` GPUI 主程序）。
  - 实现 **Windows 任务栏 `^` 左侧嵌入式双行文字**（自适应深浅色任务栏与高 DPI + 标准托盘兜底开关）。
  - 实现 **Windows 桌面悬浮球 / 悬浮胶囊**（无边框透明置顶、不进任务栏和 `Alt+Tab`、拖拽与贴边隐藏、球/胶囊切换）。
  - 实现 **点击任务栏内嵌条或桌面悬浮层弹出 GPUI 毛玻璃主面板**（智能定位、点击外部自动收起、关闭窗口程序继续常驻后台）。
- **验收标准**：在本机 Windows 11 实机运行 `cargo run`，任务栏显示清晰无重影、悬浮层拖拽丝滑且点击可稳定弹出主面板。

### 阶段 2（M2）：`usage-core` 纯 Rust 核心引擎迁移与 100% 口径校验
- **交付物**：
  - 完成 `paths`、`fs_safe`、`pricing`、`transcript`、`telemetry`（`rusqlite` 只读）、`ledger`、`aggregator`、`quota`、`topology`、`running_agents`、`routing_anomaly`、`external_sources`。
  - 全部接通 `shared/pricing-catalog.json`、`shared/routing-anomaly-fixtures.json`、`shared/topology-merge-fixtures.json` 自动化测试。
  - 将 M1 的主面板、任务栏双行与悬浮胶囊切换为**本机真实数据**（含 T3 Code 隔离目录发现与完整主面板各区块）。
- **验收标准**：`cargo test --workspace` 全绿；与现有 TS 插件统计同目录数据对比，Token、缓存命中率、估算费用、拓扑归因与路由异常结论 100% 一致。

### 阶段 3（M3）：Windows 全功能闭环与打包
- **交付物**：
  - 实现 `--statusline-bridge` 子命令与可逆配置安装/还原器；实现 Windows ConPTY + Job Object 后台无感同步 `agy` 配额。
  - 实现 Windows 进程监控与 `agy` CLI Runner 来源识别。
  - 补齐完整 GPUI 设置中心（外观/栏位预览、任务栏偏移与浮层设置、数据源管理、告警开关）、Windows 原生 Toast 通知与开机自启。
  - 产出 Windows 免安装便携包与安装器（NSIS / MSI）构建脚本。
- **验收标准**：Windows 端达到与现有 macOS v0.6.4 功能 1:1 对齐，并额外完整具备任务栏双行嵌入与桌面悬浮层。

### 阶段 4（M4）：打通 macOS & Linux 平台层与三端 CI 发布
- **交付物**：
  - 完成 `platform/macos`（`NSStatusItem` 矢量双行/星标/呼吸灯、`NSPanel` 全屏浮窗、`openpty+kqueue`、`libproc`、`SMAppService`）。
  - 完成 `platform/linux`（D-Bus `StatusNotifierItem` + `X-Ayatana-Label`、`LayerShell`/X11 浮层、`openpty`、`/proc` 扫描、`--bar-json` 与可选 KDE Plasmoid 模板）。
  - 在 `.github/workflows/` 接入三端（`windows-latest`、`macos-latest`、`ubuntu-latest`）自动编译、单元测试与打包流水线。
- **验收标准**：三端 CI 全绿，完成 macOS 与 Linux 真机体验核验，形成正式发版能力。

---

## 待定

无（核心架构、平台边界与分阶段计划已对齐；具体到各阶段的细节样式微调在对应里程碑实机验收时确定）。

## 关键术语

- 项目通用术语见 [GLOSSARY.md](../../GLOSSARY.md) 中的 `5 小时限额`、`周限额`、`安全配速线`、`缓存命中率`、`statusLine 桥接`、`本地对话日志`、`外部扫描源`。
- **任务栏嵌入式子窗（Taskbar Dock）**：在 Windows 10/11 上免 DLL 注入，将原生轻量自绘窗口停靠于 `Shell_TrayWnd` 内 `TrayNotifyWnd` 左侧以实时呈现双行监控指标的交互形态。
- **桌面悬浮层（Floating Widget）**：常驻于桌面最前（不入任务栏与窗口切换列表）、支持贴边吸附与一键唤起详情面板的迷你悬浮球或悬浮胶囊组件。
