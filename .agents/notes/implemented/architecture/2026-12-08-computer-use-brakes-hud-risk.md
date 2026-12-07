# Agent Note: 桌面操控三层物理刹车、双窗截屏隐身 HUD 与动作风险分级闭环

Status: implemented

## Problem
第一批 UIA + SoM 混合定位、多屏 HiDPI 三层换算与剪贴板中文输入重构落地后，桌面操控在真实交互现场仍存在三类安全与可用性缺口：
1. **单窗遮罩的可点击与穿透矛盾**：早期单全屏窗口同时承担边框绘制与顶栏提示，全窗开启 `WS_EX_TRANSPARENT` 后无法放置红色「急停」与「继续/中止」按钮，且窗口未启用硬件级截屏排除时易污染截图输入；
2. **人工干预与死循环刹车缺失**：仅靠软件侧审批无法拦截运行过程中的物理鼠标抢占、多键注入期间中止引发修饰键卡死、UIPI 高权限窗口静默失败以及模型盲目重试造成的界面停滞；
3. **粗粒度二元审批权限失配**：所有 `mcp__windows_mcp__*` 调用共用通用写工具审批逻辑，`FullAuto` 模式会绕过高危确认，常规点击又难以在会话内动态切换「每步确认」与「本次会话自动放行」。

## Decision
1. **双窗物理分离与硬件级截屏隐身（`control_overlay.rs`、`ControlOverlayWindow.tsx`、`win.rs`）**：
   - 将全屏高亮边框/逻辑光标/点击涟漪窗口（`control_overlay`，`WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`）与顶部紧凑悬浮控制胶囊（`control_hud`，`WS_EX_NOACTIVATE` 可点击，仅承载状态徽标、动作摘要、模式切换与「急停/继续/中止」按钮）物理拆分，两者共同施加 `SetWindowDisplayAffinity(..., WDA_EXCLUDEFROMCAPTURE)` 并纳入 `is_own_window` 与 `own_visible_windows` 自窗口屏蔽集。
   - 通过 `tauri.conf.json` 与 `restrict_window_commands` 收敛窗口各自允许调用的 IPC 命令集，并将 `control_hud` 写入窗口状态持久化黑名单。
2. **三层物理刹车与防死循环熔断（`computer/mod.rs`、`control_overlay.rs`、`gateway/agent/runtime.rs`）**：
   - **全局硬急停热键**：20ms 轮询同步检测与 `quick_entry` 快捷键互斥的 `Esc`（过滤 `INPUT_GUARD` 合成按键窗口）及 `Ctrl+Alt+Backspace`；触发急停时立即清零 `INPUT_GUARD`、显式发送按下修饰键与鼠标键释放事件、置位全局 `ControlGate` 并调用共享 `RunRegistry::cancel_all` 中止活跃运行。
   - **20ms 物理接管自动暂停 (`paused_takeover`)**：`TakeoverDetector` 基于 `INPUT_GUARD` 过滤 AI 注入输入后，以非合成窗口期稳定坐标为锚点累计判断超过 `24px` 真实位移或物理按键按下，瞬时切入 `paused_takeover`，同步挂起执行循环与恢复系统光标，等待 HUD 点击「继续」或「中止」。`ControlGate::set_overlay_presence` 仅维护前端审批暂停态，绝不覆盖后端持有的接管与协助状态。
   - **UIPI 边界与画面停滞熔断 (`paused_uipi` / `paused_stalled`)**：当提权进程拒绝输入（`SendInput` / 提权边界 `UIPI_BLOCKED_PREFIX`）或 `VisualStallTracker` 观测到连续 3 轮同窗口同区域操作后 `32x32` Rec.601 亮度指纹变化低于阈值（容忍光标闪烁），自动挂起控制并下发 `assist` 人工协助请求至主窗口审批卡与悬浮 HUD。
3. **桌面操控三级风控门禁（`computer/risk.rs`、`gateway/agent/runtime.rs`、`PermissionCard.tsx`）**：
   - 对 `mcp__windows_mcp__*` 工具在通用 `FullAuto` 判断前独立执行 `assess_computer_action` 三级判定：
     - **低风险只读**（`look`、`screenshot`、`snapshot`、`inspect`、`wait`）：已在内存会话授信后自动放行；
     - **中风险常规交互**：支持在默认安全档（「每步确认」）与内存会话开关（「本次控制会话自动放行」）之间双向切换（可在 `PermissionCard` 与 HUD 上实时切换）；
     - **高风险强制确认**：覆盖 `first_takeover`、高危快捷键（`Alt+F4`、`Win+R`、`Ctrl+W`、`Delete` 等）、`is_password` 密码输入框、`app(close)`、提权窗口及系统边界进程，无论当前是否处于 `FullAuto` 或已开启常规操作自动放行，一律强弹窗单次确认。

## Alternatives considered
1. **单全屏窗口内切换 `set_ignore_cursor_events(true/false)` 实现按需点击**：需在 20ms 循环中持续探测指针是否悬停胶囊矩形并跨线程反复切换扩展样式，在高刷新移动及卡顿瞬间易出现鼠标穿漏或短时锁死，故放弃并采用物理双窗架构。
2. **用进程级持久化配置记忆桌面操控自动放行权限**：电脑屏幕接管直接作用于系统 GUI 与外部软件，持久化保存放行状态会扩大重启后的误操作面，故严格绑定按 `conversation_id` 隔离的纯内存 `ApprovalRegistry::session_scopes` 并在重启后自动失效。

## Consequences
- **收益**：`capture_screen` / UIA 采集完全零污染；人手抢占鼠标或按急停可毫秒级冻结后续动作并避免粘滞修饰键；高危按键与密码框不会因会话开关或全自动模式失守；UIPI 与无响应界面自动停损，避免重复烧光 Token。
- **代价与约束**：`lib.rs`、`http.rs` 与 `control_overlay.rs` 须共享同一套 `Arc<ApprovalRegistry>` 与 `Arc<RunRegistry>` 实例，保证纯 HTTP 审批接口与独立 HUD 窗口的双向状态一致性；前端 `ControlOverlayWindow` 必须由 URL 查询参数或 `mode` 属性显式区分穿透层与 HUD 胶囊。

## Verification
- Rust 离线检查与全部单测/集成测试：`CARGO_TARGET_DIR=%LOCALAPPDATA%\yachiyo-cargo-target cargo check --manifest-path src-tauri/Cargo.toml --tests --offline` 与 `cargo test --manifest-path src-tauri/Cargo.toml --offline`
- 前端类型、规范与单元测试：`npm run typecheck`、`npm run lint`、`npm run test:unit`
