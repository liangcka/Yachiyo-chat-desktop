# Agent Note: Computer Use 第 1 批核心引擎（UIA+SoM 混合定位、三层 DPI 坐标与 IME 安全输入）

Status: implemented

## Problem

原桌面控制引擎在实战中存在四项结构性缺陷：

1. **纯文本坐标孤岛与线程模型冲突**：`inspect` 仅输出最多 40 条文本坐标且运行在共享阻塞线程池中调用 `UIAutomation::new()`（硬编码 MTA COM 初始化），遇到 STA 线程状态容易触发 `RPC_E_CHANGED_MODE`，且无超时控制导致复杂 Electron/自绘界面拖死工具循环；`look` 只返回裸截图，VLM 对密集图标容易产生像素偏差，且缺乏 `right_click`、`move`、`scroll`、`drag`、`wait` 完整动作契约。
2. **多屏混合缩放与绝对输入偏移**：跨 100%/125%/150%/200% 混合 DPI 及副屏位于主屏左侧/上方（负坐标）时，缺少进程级 Per-Monitor V2 DPI Awareness 兜底与「模型图坐标 → 物理/逻辑坐标 → `MOUSEEVENTF_VIRTUALDESK`」三层统一换算；原有的整数截断式归一化在高分辨率下存在系统性 1px 左偏。
3. **Z 序穿透自窗口误触盲区**：仅检查 `WindowFromPoint` 时，透明穿透遮罩或无标题浮层可能在极端时序下产生误判边界。
4. **中文输入法干扰**：`type_text` 全部通过 `KEYEVENTF_UNICODE` 逐字发送，中文 IME 激活或现代浏览器/即时通讯框易丢字、触发候选框拦截。

## Decision

保持全部能力在 Rust Tauri 主进程内演进（不引入外部 Sidecar），落地以下底层引擎：

### 1. 独立 STA 线程 + 500ms 硬超时 UIA 采集与 SoM 混合定位（`src-tauri/src/computer/uia.rs`, `vision.rs`）

- 每次控件采集在新建独立 STA 线程（`CoInitializeEx(..., COINIT_APARTMENTTHREADED)` + RAII `CoUninitialize` 守卫 + `UIAutomation::new_direct()`）中执行，并通过 `UICacheRequest` 一次性预取 `ControlType`、`Name`、`AutomationId`、`BoundingRectangle`、`IsEnabled`、`IsOffscreen`、`IsKeyboardFocusable`、`IsPassword`、`ProcessId`、`NativeWindowHandle`。
- 强制 500ms 硬超时（`mpsc::sync_channel::recv_timeout` + 内部遍历软期限），同时过滤不可见、`offscreen`、禁用、零面积、区域外及本应用进程/遮罩窗口/被本应用窗口遮挡的控件（限制最大深度 32、访问 1500 节点、候选 80 个元素）。超时或遇到自绘界面（无有效控件）时静默平滑降级为纯视觉模式。
- `vision::annotate_som_boxes` 使用内置 5x7 位图数字点阵（不依赖系统字体）和高对比度调色板在截图上绘制边框及防重叠 `[1]..[N]` 编号徽章，并将 `CaptureSnapshot`（含 `element_id -> SomElement`、物理区域、显示器布局、目标 HWND、时间戳）绑定到当前截屏上下文。
- 解析 `element_id` 时验证快照存在性、120 秒 TTL、虚拟桌面尺寸一致性及目标窗口存活状态（`app` 切换/关闭时主动调用 `invalidate_capture`）；失效或不存在时返回提示重新 `look` 的明确错误，同时保留 `image_x/image_y` 与 `x/y` 兜底定位。

### 2. Per-Monitor V2 DPI 与多屏三层坐标严密换算（`src-tauri/src/computer/vision.rs`, `win.rs`）

- 在 `win::ensure_per_monitor_dpi_aware` 中以 `Once` 确保启用 `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`（失败回退 `PROCESS_PER_MONITOR_DPI_AWARE`），并通过 `EnumDisplayMonitors` + `GetDpiForMonitor` 采集每台显示器物理边界与有效 DPI。
- 在 `vision.rs` 统一规范三层换算：第一层缩放图 `(image_x, image_y)` 与归一化 `[0.0, 1.0]` ↔ 第二层虚拟桌面物理坐标与各显示器局部逻辑坐标（`ScreenLayout` / `DisplayMonitorInfo`） ↔ 第三层 `MOUSEEVENTF_VIRTUALDESK` (0..=65535)，采用像素中心对齐 `(delta + 0.5) * 65536 / span` 消除高分屏与负坐标副屏的截断偏差。
- `ensure_point_not_self` 结合 `WindowFromPoint`（含 `GetAncestor(..., GA_ROOT)`）与按 Z 序枚举可见非遮罩顶层窗口（含无标题自身窗），在 `click`、`right_click`、`move`、`scroll`、`drag` 双端点与 `type` 聚焦步骤前均实施拦截。

### 3. 安全剪贴板文本输入与完整工具契约（`src-tauri/src/computer/win.rs`, `mod.rs`, `src/features/computer-control/control-tools.ts`, `src-tauri/src/gateway/prompt.rs`）

- `type_text` 抽离可测 `ClipboardBackend` 状态机：遇到阻塞时最多重试 10 次打开剪贴板；快照备份标准 `HGLOBAL` 格式（`CF_UNICODETEXT`、`CF_TEXT`、`CF_OEMTEXT`、`CF_LOCALE`、`CF_DIB`、`CF_DIBV5`、`CF_HDROP` 及安全 HTML/RTF 格式）；写入规范化 `\r\n` 的 UTF-16 `CF_UNICODETEXT` 并记录序列号后立即关闭剪贴板；激活 `INPUT_GUARD` 后发送 `Ctrl+V`（`ConsoleWindowClass` 自动切换为 `Shift+Insert`）；延时 160ms 后核对剪贴板序列号未变才执行无损还原（失败亦先还原再报错）。密码框或 `mode="keystrokes"` 自动走 `KEYEVENTF_UNICODE` 逐键输入，保护口令不落剪贴板。
- 对齐后端 `Action` 枚举与工具声明，补齐 `right_click`、`move`、`scroll`、`drag`、`wait`，并在前端 `control-tools.ts` 同步纳入 `right_click` 与 `drag`。

## Alternatives considered

- **直接在默认线程池调用 `UIAutomation::new()`**：易在已有 STA 状态线程上引发 `RPC_E_CHANGED_MODE`，且 COM 跨进程阻塞无超时控制，已弃用并改为独立 STA 线程 + 500ms 硬超时通道。
- **使用系统字体渲染或外部图像库绘制 SoM 标签**：增加字体加载失败风险与依赖体积，采用内置 5x7 点阵字模与反差描边零外部依赖且跨平台可测。

## Consequences

- `windows-sys` 在不修改 `Cargo.lock` 且保持离线构建的前提下新增启用本地特性 `Win32_System_Com` 与 `Win32_UI_HiDpi`。
- `mcp__windows_mcp__*` 工具数量扩展至 13 个，后续批次（20ms 接管暂停、HUD 改造、风险分级弹窗）可直接复用本批落地的 `SomElement`、`ScreenLayout` 及 `is_password` 元数据。

## Verification

- `cargo check --manifest-path src-tauri/Cargo.toml --tests --offline`：通过（0 错误）。
- `cargo test --manifest-path src-tauri/Cargo.toml --offline`：全部通过（含 82 个单元测试与 11 组集成测试，共 285 条用例，涵盖三层坐标与混合 DPI/负坐标副屏、SoM 绘制与过期/不存在 `element_id` 校验、STA 500ms 硬超时降级、自窗口过滤、剪贴板快照无损还原及序列号并发保护、新增工具契约测试）。
- `npm run typecheck`、`npm run lint`（0 errors）、`npm run test:unit`（94 文件 752 用例全绿）：通过。
