# Agent Note: 模型上下文窗口对齐、工程态上下文压缩、跨轮推理回放与 SMB UNC 测试兼容

Status: implemented

## Problem

1. 内置与第三方厂商列表保留未核实供应商 `magic_ark` 及 OpenRouter / SiliconFlow / PPIO 的 2025 旧版占位模型，同时缺失部分 2026 已发布子型号；桌面网关 `context_budget.rs` 仅读取自定义模型显式配置的 `contextWindow`，绝大多数内置模型缺失该字段时统一回退到保守值 `DEFAULT_CONTEXT_WINDOW_TOKENS = 64_000`，无法匹配真实 128K–1.05M 模型窗口。
2. `conversation-compression.ts` 仅使用日常陪伴模板提示词，且 `use-chat-controller.ts` 与 `request-history.ts` 在压缩候选筛选和序列化阶段会过滤无正文的 `toolSteps` 消息或直接丢弃全部 `toolSteps` 记录，导致工程对话压缩后丢失文件路径、命令退出码、报错与待办状态。
3. `ContextMeter.tsx` 在未显式传入 `contextLimit` 时一律假定 `~12.7k` 上限并硬编码 `systemTokens = 1200`、`toolsTokens = 600`，未体现桌面端 `角色提示词.txt`、`tools_schema`、`activeSkills`、`userMemory`、`toolSteps`、`@file` 引用与上游实测 `usage.promptTokens` 的真实开销。
4. `src-tauri/src/gateway/agent/messages.rs` 中的 `history_to_agent_messages` 在从客户端历史重建 `AgentMessage::Assistant` 时硬编码 `reasoning: String::new()` 与 `native: Vec::new()`，导致 Gemini 多轮工具回放缺失 `thoughtSignature` 触发 HTTP 400 报错；同时跨厂商切换模型时若携带异构 `native` 块也缺少协议校验。
5. 当工作区位于 SMB UNC 挂载目录（如 `D:\...` 映射至 `\\10.0.0.5\...`）时，直接运行 `npm run test:unit` 会因 Windows 禁止加载 UNC 路径 `.node` 原生模块（`@rolldown/binding-win32-x64-msvc`、`lightningcss`）、`realpathSync` 返回 UNC 前缀触发 `ERR_INVALID_FILE_URL_PATH` / `/@fs/...`、以及 `jsdom` 跨网络加载超时而阻断测试执行。

## Decision

- **真实模型列表收敛与双端上下文窗口映射**：
  - 在 [llm.ts](../../../src/domain/llm.ts)、[registry.ts](../../../functions/_shared/providers/registry.ts)、[anthropic.ts](../../../functions/_shared/providers/anthropic.ts)、[gemini.ts](../../../functions/_shared/providers/gemini.ts)、[registry.rs](../../../src-tauri/src/gateway/providers/registry.rs) 与 [anthropic.rs](../../../src-tauri/src/gateway/providers/anthropic.rs) 中移除未核实的 `magic_ark` 及 2025 过期占位预设，补全 `claude-fable-5-2` 与 `gemini-4-carbon`/`gemini-4-hydrogen`/`gemini-4-neon`。
  - 在 [llm.ts](../../../src/domain/llm.ts)（`lookupModelContextWindow` / `resolveModelContextWindow`）与 [context_budget.rs](../../../src-tauri/src/gateway/agent/context_budget.rs)（`model_context_window`）建立一致的模型上下文窗口映射表，将未知自定义模型默认兜底由 `64_000` 调整为 `128_000`，并在 [use-chat-controller.ts](../../../src/app/use-chat-controller.ts) 与 [runtime.rs](../../../src-tauri/src/gateway/agent/runtime.rs) 中始终解析并传递真实窗口值。
- **保留 `toolSteps` 与工程上下文的增量压缩**：
  - 在 [request-history.ts](../../../src/app/request-history.ts) 中修复无正文仅含 `toolSteps` 的助手消息被提前过滤的问题。
  - 重构 [conversation-compression.ts](../../../src/app/conversation-compression.ts)：更新 `compressionInstruction` 为兼顾工程状态与会话记忆的结构化模板（同步调整 [prompt.rs](../../../src-tauri/src/gateway/prompt.rs) 与 [prompt.ts](../../../functions/_shared/prompt.ts)），新增 `formatMessageForCompression` 在压缩请求中序列化 `toolSteps` 参数目标、命令退出状态与截断输出，并通过 `appendPreservedToolState` 为含 `toolSteps` 的压缩摘要追加确定性工程状态快照（含修改文件、命令退出码、失败/未完成步骤、用户拒绝的操作与最新待办）。
- **真实上下文开销与 `ContextMeter` 对齐**：
  - 在 [context-budget.ts](../../../src/domain/context-budget.ts) 中让 `contextCharacters` 纳入 `toolStepsCharacters`，新增 `estimateContextBreakdown` 区分桌面模型窗口模式与 Web 24K 请求预算模式：桌面模式结合 [prompt.rs](../../../src-tauri/src/gateway/prompt.rs) / [tools/mod.rs](../../../src-tauri/src/tools/mod.rs) 实测常驻系统与工具 Schema 基线、工作区上下文、`activeSkills`、`userMemory`、`@file` 引用估算及最近 `usage.promptTokens` + 增量消息校准；[ContextMeter.tsx](../../../src/components/ContextMeter.tsx) 与 [DesktopChatArea.tsx](../../../src/views/desktop/DesktopChatArea.tsx) 全量接入该估算与解析后的模型上下文窗口。
- **历史回放 `reasoning` / `native` 保留与 Gemini 签名兼容**：
  - 在 [types.rs](../../../src-tauri/src/types.rs) `ClientHistoryMessage`（及 [chat-client.ts](../../../src/services/chat-client.ts) `StreamChatMessage`）补充可选 `reasoning` 与 `native` 字段，并在 [messages.rs](../../../src-tauri/src/gateway/agent/messages.rs) 中保留传递；[use-chat-controller.ts](../../../src/app/use-chat-controller.ts) 仅在桌面端路径附加 `message.thought` 作为 `reasoning`，保持 Web 端 `allowedMessageKeys` 严格校验不受影响。
  - 在 [gemini.rs](../../../src-tauri/src/gateway/providers/gemini.rs) 增加 `is_gemini_native_parts` 格式归属校验，并为缺失 `thoughtSignature` 的历史回放 `functionCall` 自动填充 Google 官方校验跳过标记 `skip_thought_signature_validator`；同步为 [anthropic.rs](../../../src-tauri/src/gateway/providers/anthropic.rs) 与 [openai_responses.rs](../../../src-tauri/src/gateway/providers/openai_responses.rs) 补充跨厂商 `native` 格式校验守卫。
- **SMB UNC 路径 Vitest 运行兼容**：
  - 在 [vitest.config.ts](../../../vitest.config.ts) 修复 Windows UNC 下 `fileURLToPath` 转换并按需开启 `resolve.preserveSymlinks`；新增 [run-vitest.mjs](../../../scripts/run-vitest.mjs) 并接入 [package.json](../../../package.json) 的 `test:unit` / `test:functions`：非 UNC 本地环境直通执行 `vitest`，检测到 Windows UNC 时以 `package-lock.json` 哈希为凭证将 `node_modules` 与源码增量镜像到 `%LOCALAPPDATA%\yachiyo-vitest-cache` 运行，彻底规避 `.node` 加载拒绝与 SMB 小文件超时。

## Alternatives considered

- 在原地直接通过 `--import` preload 脚本拦截 `fs.realpathSync` 与 `process.dlopen` 而不缓存 `node_modules`：实测单个 `import('jsdom')` 在 SMB HDD 挂载路径上耗时约 48–80 秒，直接触发 Vitest `60s`/`90s` Worker 启动硬超时且 91 个测试文件难以全量完成，故采用按锁文件哈希增量镜像到本地 `%LOCALAPPDATA%` 的模式（与现有 `CARGO_TARGET_DIR=%LOCALAPPDATA%\yachiyo-cargo-target` 实践一致）。
- 为保留 Gemini 跨轮签名直接把多轮 Agent 运行拆分成全新的 `ToolStep` 存储结构重写 IndexedDB 架构：改动面过大且存在迁移风险；改为先打通 `ClientHistoryMessage` 的 `reasoning`/`native` 透传契约，并在网关侧以 `is_gemini_native_parts` + `skip_thought_signature_validator` 保障无签名历史与跨模型切换稳定零 400 报错。

## Consequences

- 模型列表与各模型的真实上下文窗口前后端一致，桌面端长上下文与百 K/百万窗口模型不再被提前按 `64_000` 错误折叠。
- 压缩后的工程记忆可完整回溯 `toolSteps`、文件修改与命令退出状态；跨轮回放与切换模型时 Gemini 不再因缺失 `thoughtSignature` 触发 400 错误。
- `ContextMeter` 准确体现桌面 Agent 运行中的系统、工具、技能与真实用量；Web 端继续准确反映 24K 请求历史上限。
- `npm run test:unit` 与 `npm run test:functions` 在当前 SMB UNC 工作区下可稳定全量跑通。

## Verification

- `npm run typecheck`
- `npm run lint`
- `npm run test:unit`
- `npm run test:functions`
- `$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\yachiyo-cargo-target"; cargo check --manifest-path src-tauri/Cargo.toml --tests --offline`
- `$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\yachiyo-cargo-target"; cargo test --manifest-path src-tauri/Cargo.toml --offline`
