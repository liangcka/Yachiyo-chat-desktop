# Agent Note: 快速提问与本地诊断

Status: implemented

## Problem

桌面会话需要一个可从其他应用全局唤起的轻量化输入入口。桌面端运行故障也需要可脱敏预览和导出的本地诊断包，以及不依赖当前工作目录的网关静态资源解析策略。

## Decision

1. **Quick Entry 全局快捷键与轻浮窗 (`src-tauri/src/quick_entry.rs`, `src/features/quick-entry/`, `src/components/settings/QuickEntrySettings.tsx`)**：
   - 启动时预建隐藏无边框置顶浮窗 `quick_entry`（加载独立入口 `quick-entry.html`），并持久化用户快捷键与上下文偏好至应用配置目录 `quick-entry.json`（默认 `Alt+Space`）。
   - 通过 `tauri-plugin-global-shortcut` 注册全局快捷键；当快捷键冲突或系统不可用时，记录错误状态并在设置页与系统托盘菜单保留手动唤起入口。
   - Windows 下在切换焦点前读取前景窗口标题，并在后台线程异步读取 `CF_UNICODETEXT` 剪贴板文本；用户开启读取后仍需在浮窗内主动切换胶囊决定是否随本次提问附加。
   - `restrict_window_commands` 与 `src-tauri/capabilities/quick-entry.json` 仅向 `quick_entry` 开放 `get_quick_entry_context`、`hide_quick_entry`、`submit_quick_entry` 三项应用 IPC 与原生聚焦事件监听。主窗口通过 `App.tsx` 接收后聚焦并复用常规 `useChatController.send` 流式流程；若未登录、离线、流式生成中或存在待发送图片，浮窗保留草稿并提示用户重试。

2. **脱敏诊断预览与 ZIP 导出 (`src-tauri/src/diagnostics.rs`, `src/components/settings/DesktopDiagnosticsSettings.tsx`, `src/components/AppErrorBoundary.tsx`)**：
   - `diagnostics::install` 与 `diagnostics::logger` 分别记录编译期 `yachiyo_desktop_lib::*` 事件位置、Rust `panic` 文件名与行号，以及 `AppErrorBoundary` 捕获的前端渲染失败标记，避免将用户请求或模型输出写入磁盘日志。
   - 日志预览与 ZIP 导出共用文件名白名单（仅采集受管 `yachiyo-diagnostics*.log` 与 `diagnostics-crashes.log`）与行级凭据脱敏（正则匹配常见令牌格式，并比对 `KeyStore::diagnostics_secrets` 与 `gateway_token`）。
   - 诊断导出通过 `rfd::AsyncFileDialog` 与临时文件原子替换写出包含 `system.json` 与脱敏日志的 `yachiyo-diagnostics.zip`。

3. **嵌入式与独立网关静态资源解析 (`src-tauri/src/server/http.rs`, `src-tauri/src/lib.rs`)**：
   - 桌面端启动网关改由 `start_local_server_with_frontend` 传入 `Arc<tauri::AssetResolver<tauri::Wry>>`，直接复用安装包内嵌前端资产并阻断 `/api*`、`/quick-entry.html`、编码字符及路径穿越请求。
   - 独立调用 `start_local_server` 时，优先解析可执行文件同级 `dist` 目录，其次回退至构建期 `CARGO_MANIFEST_DIR/../dist`，不再依赖进程启动工作目录。

## Consequences

- `src-tauri/Cargo.toml` 新增直接依赖 `tauri-plugin-global-shortcut`、`zip`（关闭默认压缩特性，采用 `Stored` 归档），并将 `tempfile` 移至常规 `[dependencies]`；`Cargo.lock` 同步锁定了 `tauri 2.13.0` 及其 Windows 依赖链。
- 诊断事件仅保留源码模块与行号位置，脱敏匹配命中的整行会被替换为 `[已隐藏含凭据的日志行]`，换取零凭据泄漏风险。

## Verification

- `npm run typecheck`
- `npm run lint`
- `npm run test:unit`
- `npm run test:functions`
- `vite build --configLoader runner`（通过 `%LOCALAPPDATA%\yachiyo-vitest-cache` 镜像执行以绕开 Windows UNC `.node` 加载限制）
- `cargo check --manifest-path src-tauri/Cargo.toml --tests --offline`
- `cargo test --manifest-path src-tauri/Cargo.toml --offline`
