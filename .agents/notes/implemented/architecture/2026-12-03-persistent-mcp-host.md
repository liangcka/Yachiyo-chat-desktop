# Agent Note: 桌面端持久本地 MCP Host 与多传输协议升级

Status: implemented

## Problem

桌面端既有的 MCP 客户端存在四项限制，无法支撑有状态外部工具与日常稳定运行：
1. **每次调用冷启停**：`StdioSession` 在每次 `tools/list` 与 `tools/call` 时重新启动子进程并在返回后立即销毁，破坏如 filesystem、memory、sqlite 等服务跨轮次状态，并带来高额进程拉起延迟。
2. **传输协议不完整**：原 `SseSession` 仅在握手时短暂读取 `endpoint` 事件即丢弃 `GET` SSE 长连接，且未附带自定义请求头发送 `POST` 请求；同时缺少 MCP `2025-03-26` Streamable HTTP 规范实现。
3. **首轮对话阻塞与无异常自愈**：`get_agent_tools_schema` 在 `/api/chat` 入口同步串联拉取未缓存 MCP 服务，首字响应前易因单个外部服务缓慢而卡死；子进程崩溃或远端会话过期后缺少自动检测与重连。
4. **缺少诊断与桥接闭环**：前端 `mcp-manager.ts` 直接散落调用 Tauri `invoke`；设置面板缺少真实连接态（`Connected / Connecting / Error / Disabled`）、`stderr` 诊断日志与手动重连/刷新工具操作。

## Decision

1. **统一持久化连接池与生命周期管理 (`src-tauri/src/mcp/manager.rs`)**：
   - `McpManager` 以 `server_id + connection_hash` 为键缓存活动 `McpSession`，结合每服务独立的异步建连互斥锁（`connect_locks`）防止并发重复拉起。
   - 应用启动（`lib.rs` `.setup`）及保存/启用/导入配置时非阻塞异步预热已启用服务；`get_agent_tools_schema` 仅读取内存就绪工具缓存，消除 `/api/chat` 启动阻塞。
   - 后台事件循环处理 `McpSessionEvent`（`ToolsListChanged`、`StderrLine`、`Disconnected`）：收到 `notifications/tools/list_changed` 自动刷新工具缓存；连接异常断开时执行最多 3 次指数退避重连（`500ms` / `1000ms` / `2000ms`）；应用退出（`RunEvent::Exit`）与实例销毁时统一执行 `shutdown_all` / `force_shutdown_sync`，避免僵尸子进程残留。

2. **Stdio 与远程双协议持久化实现 (`src-tauri/src/mcp/client.rs` & `types.rs`)**：
   - **`StdioSession`**：保持 `CREATE_NO_WINDOW`（Windows）与 `kill_on_drop(true)`，Windows 下绑定带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Win32 Job Object 并在优雅退出等待（`400ms` 关闭 `stdin`）超时后兜底清理整棵进程树；独立协程持续路由 stdout JSON-RPC 响应、自动回复 `ping` / `roots/list`、采集最近 50 行 `stderr` 环形缓冲并监测子进程异常退出。
   - **`SseSession`**：为长驻 `GET` SSE 流配置无总响应超时限制的专用 `reqwest` 客户端，维持后台持续帧解析与异步响应路由（兼容 `202 Accepted` + SSE 回传及直接 JSON/SSE 响应），全链路附带自定义请求头。
   - **`StreamableHttpSession`**：新增 `streamable_http` 传输类型（兼容 `http` / `streamable-http` / `streamableHttp` 别名及 Claude Desktop JSON 导入导出），支持 `Accept: application/json, text/event-stream`、`Mcp-Session-Id` 与 `MCP-Protocol-Version` 会话维护、可选 `GET` SSE 通知流（对 `405`/`404`/`406`/`501` 规范降级）、`HTTP 404` 会话过期自动重建重连以及关闭时发送 `DELETE` 注销。

3. **唯一桥接出口与前端诊断 UI (`src/services/desktop-bridge.ts`、`McpPanel.tsx`、`SettingsModal.tsx`)**：
   - 将全部 MCP Tauri IPC（含新增 `list_mcp_server_statuses`、`reconnect_mcp_server`、`refresh_mcp_server_tools`）及本地 HTTP 网关端点（`/api/mcp/statuses`、`/api/mcp/servers/{id}/status|reconnect|refresh-tools`）收口至 `desktop-bridge.ts` 并导出 `mcpBridge`，`mcp-manager.ts` 仅保留预设、工具名解析与重导出。
   - `McpPanel.tsx` 与 `SettingsModal.tsx` 展示各服务连接状态灯、工具计数与清单、最近 50 行 `stderr` 诊断日志控制台、手动重连、刷新工具及 `Streamable HTTP` / 自定义请求头配置能力。

## Alternatives considered

- **引入第三方 Rust MCP SDK Crate**：需要额外拉取依赖并受限于上游 API 演化节奏；基于现有 `tokio`、`reqwest`、`serde_json` 与 `windows-sys` 原生实现可零新增依赖完成完整协议与进程树控制。
- **保留同步按需连接而不做预热池**：无法解决有状态工具跨轮丢失与 `/api/chat` 阻塞问题，故淘汰。

## Consequences

- **收益**：有状态 MCP 工具跨对话轮次稳定保持状态；`/api/chat` 不再因外部 MCP 冷启动阻塞；支持连接断开自愈与面板级 `stderr` 排障。
- **代价与约束**：长驻子进程随应用生命周期运行，依赖配置变更、禁用、删除及 `RunEvent::Exit` 时的会话回收路径保证无进程泄漏；每个服务需在内存中维持最多 50 行（单行上限 4KB）的 `stderr` 环形日志。

## Verification

- `CARGO_TARGET_DIR=%LOCALAPPDATA%\yachiyo-cargo-target cargo check --manifest-path src-tauri/Cargo.toml --tests --offline`
- `CARGO_TARGET_DIR=%LOCALAPPDATA%\yachiyo-cargo-target cargo test --manifest-path src-tauri/Cargo.toml --test mcp_tests --offline`
- `CARGO_TARGET_DIR=%LOCALAPPDATA%\yachiyo-cargo-target cargo test --manifest-path src-tauri/Cargo.toml --lib mcp::client --offline`
- `CARGO_TARGET_DIR=%LOCALAPPDATA%\yachiyo-cargo-target cargo test --manifest-path src-tauri/Cargo.toml --lib server::http --offline`
- `npm run typecheck && npm run lint && npm run test:unit`
