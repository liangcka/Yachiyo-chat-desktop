# Agent Note: 权限作用域隔离、规则审计撤销与工具参数严格校验

Status: implemented

## Problem

1. 桌面端权限确认卡片中的「本会话允许」（`sessionScope=true`）在网关侧直接写入 `agent-approvals.json` 持久化保存，导致应用重启后仍自动放行且设置界面缺少规则查看与撤销入口。
2. `ToolCallAggregator` 与 `AnthropicTurnCollector` 在反序列化流式拼接的工具参数 JSON 失败时静默回退为空对象 `{}`，导致缺失参数或参数截断的工具调用以空参数触发审批或实际执行。
3. `src-tauri/src/computer/codex.rs` 与外挂可执行文件 `src-tauri/bin/codex-computer-use-swift.exe` 绕过内置 `win::perform` 自窗口安全隔离校验并在未跟踪构建资产中破坏 clean git 构建一致性。

## Decision

- **移除旁路控制进程**：删除 `computer::codex` 与 `codex-computer-use-swift.exe`，清理 `tauri.conf.json` 中的 `bundle.resources` 引用，所有桌面控制动作统一经由 `win::perform` 与自窗口校验路径执行。
- **两级审批作用域隔离**：
  - `ApprovalChoice::Session`（及兼容的 `sessionScope: true`）仅写入 `ApprovalRegistry::session_scopes` 纯内存映射，按 `conversation_id`（缺省归入进程级默认桶）隔离，重启即失效且不落盘。
  - `ApprovalChoice::Always`（别名 `workspace_always`）通过 `ApprovalRegistry::remember_persistent` 持久化到 `agent-approvals.json`，将规则明细使用当前用户 DPAPI/AES 密钥（`crypto::keys::seal_local_blob`）密文封装，磁盘明文中不保留命令文本与文件路径。
  - 本地 HTTP 网关新增 `GET /api/agent/approvals`、`DELETE /api/agent/approvals` 与 `DELETE /api/agent/approvals/{id}`，由 `desktop-bridge.ts` 对接并在 `SettingsModal`「应用」面板展示可单条/全量撤销的持久化规则列表；`PermissionCard` 提供「拒绝」「永久记住」「本会话允许」「允许一次」四态操作。
- **废除工具 JSON 静默 `{}` 降级**：
  - `ToolCallAggregator` 与 `AnthropicTurnCollector` 对非空且非法或非对象的 JSON 参数返回显式 `parse_error`，并在断流缺少 `content_block_stop` 时仍收敛未决 `partial_json`。
  - `HttpTurnExecutor::execute_checked` 向 `run_agent_loop_ext` 传递 `CheckedTurnOutcome`，解析失败的调用禁止参与并发或触达审批、检查点与工具执行器，直接回填 `ToolResult` 错误供模型自纠，并由 `ToolLoopDetector::record_turn` 计入连续解析失败熔断阈值。

## Alternatives considered

- 在 `agent-approvals.json` 中明文保存命令文本与路径以便设置页展示：会破坏原有「落盘授权不泄露敏感命令参数」的安全不变量，故改为复用了现有 DPAPI/AES 本地密封机制加密保存规则明细。
- 将 `PermissionCard` 「本会话允许」直接改为永久保存文案：无法满足临时会话授权随重启自动收紧的安全语义，且缺少跨会话隔离能力。

## Consequences

- 「本会话允许」在跨对话与重启后均不会发生越权放行；只有显式选择「永久记住」才会跨重启生效，并可在设置中审计撤销。
- 流式工具 JSON 截断或格式损坏不会再触发空参数误执行或 `approval_key` 中断循环，连续多次损坏可由循环检测安全熔断。
- 移除 56.5MB 未受控外挂二进制后，桌面端构建不再依赖仓库外私有资源文件。

## Verification

- `npm run typecheck`
- `cargo check --manifest-path src-tauri/Cargo.toml --tests`
- `cargo test --manifest-path src-tauri/Cargo.toml --test agent_tests --test execution_tests --test command_lifecycle_tests --test agent_capabilities_tests --test unbound_file_tools_tests`
- `npm run test:unit -- src/components/tools/PermissionCard.test.tsx src/app/use-chat-controller.cancel.test.tsx src/components/settings/SettingsModal.test.tsx`
