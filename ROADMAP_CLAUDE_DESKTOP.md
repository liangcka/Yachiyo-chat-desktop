# Yachiyo Chat Desktop 架构审计与 Claude Desktop 对标改造路线图

> **文档性质**：基于当前仓库 HEAD 状态的冷峻工程审计基线与分阶段改造施工图。
> **目标产品形态**：对标生产级 **Claude Desktop**，并将具备工业级安全闭环的 **本地屏幕操控（Computer Use / GUI Agent）** 作为核心一等能力落地。
> **硬性架构边界**：严格遵循 `AGENTS.md` 移动端隔离铁律——全流程严禁修改 `android/` 与 `capacitor.config.ts`，全部改造聚焦 PC 桌面端（Tauri v2 + Rust Gateway + React 19）。

---

## 0. 严苛审计结论与基线评分

### 0.1 总体判定

**【Phase P0、Phase P1 与 Phase P2 已全部完成 · 全路线图收官闭环】**

仓库在 Rust 本地 Gateway（`src-tauri/src/server/http.rs`）、SSE 运行态重连（`RunRegistry` / `RunEventLog`）、Win32 进程树回收（`ProcessTree` Job Object）、敏感凭据 DPAPI 加密（`src-tauri/src/crypto/keys.rs`）、CAS 增量检查点、内存隔离会话授权、工程态上下文压缩、Quick Entry 全局悬浮窗、离线沙箱 Artifacts 预览、持久化本地 MCP Host、脱敏诊断导出以及具备截屏隐身双窗 HUD、三层物理刹车与三级风控确认体系的 **Computer Use 本地屏幕操控**上已形成完整生产闭环；下文第 0.2/0.3 节保留改造前的基线审计快照供回归复核，实际改造进度以第 4 节为准（**P0-1 至 P0-6、P1-1 至 P1-4 与 P2-1 至 P2-4 均已实施并通过门禁验证**）。

### 0.2 五维度量化审计（1-10 分）

| 审计维度 | 得分 | 核心致命短板（绑定具体文件与符号） |
|---|---|---|
| **1. 核心闭环稳定性** | **4 / 10** | ① `ToolCallAggregator`（`src-tauri/src/gateway/agent/stream_agg.rs:80`）与 `AnthropicTurnCollector`（`src-tauri/src/gateway/providers/anthropic.rs:375`）对残缺/非法工具参数 JSON 静默降级为 `.unwrap_or(json!({}))`，导致无必填参数工具直接按空参数误执行；② `HttpTurnExecutor`（`src-tauri/src/gateway/agent/runtime.rs:1007`）只要在流式阶段已吐出任意字节（含 `thought`），遇到瞬断直接放弃重试并整轮失败；③ `edit_file_guarded`（`src-tauri/src/tools/fs.rs:275-314,427-456`）在精确匹配失败后强行剥离 `old`/`new` 中的 `<digits>[:|]` 行号前缀，会误伤合法源码/YAML/Markdown；④ 单行压缩文件（>64KB）与 `read_file` 按 `2000` 行分页（`tools/mod.rs:149-200,633`）及 `CheckpointStore`（`checkpoint.rs:206-223`）遇到符号链接或 256MiB 上限即阻断写入，导致 Agent 在真实大项目中频繁卡死。 |
| **2. 安全性与可回滚性** | **4 / 10** | ① 未提交的 `codex::perform_action`（`src-tauri/src/computer/mod.rs:243-248`、`codex.rs`）在 `win::perform` 之前抢先执行外挂 `codex-computer-use-swift.exe`，**完全绕过** `win.rs` 的 `is_own_window` 与 `ensure_point_not_self` 自窗口隔离防护，且无超时、无 `id` 校验、`Action::Shortcut` 透传原始 `label`；② `PermissionCard.tsx`（L313-320）将 `sessionScope=true` 标注为“本会话允许”，后端 `ApprovalRegistry::remember`（`permission.rs:126-169`、`http.rs:746`）却将 SHA-256 审批指纹**永久持久化**到 `agent-approvals.json`（上限 65,536 条），且前端无撤销管理入口；③ `run_command` 仅靠 `shell.rs:20` 的静态分词黑名单 `is_dangerous_command` 防护，无任何 OS 文件系统/网络沙箱，命令可直接读写 `.yachiyo/checkpoints`、`keys.enc` 与 `~/.ssh`；④ `subagent.rs` 向子智能体暴露 `run_command` 却只依赖提示词约束只读，无执行层写拦截。 |
| **3. 上下文与大项目适配** | **3 / 10** | ① 前端 `REQUEST_CHARACTER_BUDGET = 24_000`（`src/domain/context-budget.ts:4`）与 `maximumRequestMessages = 20`（`src/app/request-history.ts:6`）硬截断历史，且不计入 `toolSteps` 与 `@file`（单文件最大 32KB）展开体积；② `ContextMeter.tsx:27,36-37` 硬编码 `systemTokens = 1200`、`toolsTokens = 600`，完全无视仅 `角色提示词.txt` 即占 `56,930` 字节及 MCP/工作区上下文的真实负载；③ `conversation-compression.ts:23-54` 使用二次元角色扮演 `<conversation_memory>` 模板摘要，且 `compressConversation`（`use-chat-controller.ts:1702-1706`）直接丢弃全部 `toolSteps`（清空改过的文件与命令验证记忆）；④ 跨轮回放 `history_to_agent_messages`（`messages.rs:27-47`）使用 2KB 截断预览且清空 `reasoning` 与 `native`，触发 Gemini 3/4 `thoughtSignature` 400 报错（`gemini.rs:170`）；⑤ 所有内置模型在 `context_budget.rs:12` 均回退至 `DEFAULT_CONTEXT_WINDOW_TOKENS = 64_000`；⑥ `walk_files`（`search.rs:114-144`）忽略 `.gitignore`/`.ignore`，仅硬编码 12 个目录并在 20,000 文件处硬停止。 |
| **4. 工程体验与边界处理** | **5 / 10** | ① Windows `shell_command`（`process.rs:237-260`）固定用 PowerShell 5.1 执行，Model 生成的 `&&`/`||` 链式命令直接语法报错；未注入 `$ErrorActionPreference = 'Stop'` 导致 cmdlet 失败仍返回退出码 0；原生 GBK/CP936 工具输出按 UTF-8 解码成 `\u{fffd}` 乱码；② `git.rs:16,39,62` 调用 `Command::new("git")` 未设置 `CREATE_NO_WINDOW` 也无超时，Windows 下闪烁黑框且可永久挂起；③ `write_file_guarded`（`fs.rs:496`）无视原文件编码，将 GBK/GB18030/UTF-16LE 文件静默改写为 UTF-8；④ `StdioSession`（`mcp/client.rs:442-479`）每次 `fetch_server_tools` / `execute_server_tool` 均重新冷启动并杀死子进程，彻底破坏有状态 MCP 工具；⑤ 缺少真正的 Artifacts 实时沙箱与全局快捷键 Quick Entry 入口。 |
| **5. 分发与运维就绪度** | **3 / 10** | ① `tauri.conf.json:90-92` 打包 `bin/codex-computer-use-swift.exe`（56.5MB 未跟踪二进制），clean git 环境下 `.github/workflows/release.yml` 直接构建失败，且安装包无 Windows 代码签名；② `registry.ts`、`domain/llm.ts`、`LlmSettingsPanel.tsx` 内置虚构/前瞻模型 ID（如 `gpt-6-astra`、`claude-fable-5-1`）；③ 429/529 退避仅用 `1500 * attempt` ms 线性等待，不解析 `Retry-After` 响应头，无抖动与熔断；④ 无前端日志查看与脱敏诊断导出面板；⑤ `server/http.rs:708-710` 按 `current_dir().join("dist")` 找静态资源，在非仓库根目录拉起 HTTP 模式时直接失效；⑥ Vitest 在 SMB UNC 路径下加载 Rollup 原生 `.node` 报错阻断单测。 |

### 0.3 最易打崩当前软件的 5 个端到端冒烟测试用例

请在当前工作区基准下直接执行以下 5 个高危用例，用于复核上述缺陷边界：

1. **T1｜大仓库 + 符号链接 Checkpoint 硬锁死测试**
   - **前置**：打开含 `pnpm` 硬链/符号链接或体积 >256MB（非 `node_modules`/`target` 内）资源目录的工作区。
   - **动作**：要求 Agent 对任意源码文件执行 `edit_file` 修改 1 行。
   - **预期崩点**：`CheckpointStore::capture_turn`（`checkpoint.rs:206-223`）遇到符号链接或体积超限直接报错，`runtime.rs:578-586` 拦截全部写/命令工具执行，Agent 彻底丧失写能力。
2. **T2｜“仅本会话允许”跨重启永久越权测试**
   - **前置**：切至手动审批模式；在终端窗口确认当前提示词会让 Agent 调用 `run_command`。
   - **动作**：触发一条可疑命令审批，在 `PermissionCard.tsx` 选择**“本会话允许”**；随后**完全关闭应用进程并重启**，再次触发完全相同的命令调用。
   - **预期崩点**：`ApprovalRegistry::remember`（`permission.rs:126-169`）将其写入磁盘 `agent-approvals.json`，重启后命令不再弹窗直接放行，且设置界面中没有任何地方可查看或撤销该永久授权。
3. **T3｜Windows PowerShell 5.1 链式命令 + 中文 GBK 工具输出双杀测试**
   - **前置**：Windows 默认简体中文系统环境（OEM CP936）。
   - **动作**：在对话中要求 Agent“用一条命令同时列出不存在路径并检查 Git 状态，同时运行一个输出中文报错的 `cmd /c dir 不存在`”。
   - **预期崩点**：若模型输出 `cmd1 && cmd2`，PowerShell 5.1 直接报 token `'&&'` 语法错误；若运行原生 GBK 命令，`process.rs:260` `Utf8Decoder` 输出满屏 `\u{fffd}` 替换符，模型误判路径继续乱试；同时 `git.rs` 触发桌面短暂闪烁黑框。
4. **T4｜编码触发自动压缩后的跨轮失忆与 Gemini 400 崩溃测试**
   - **前置**：在一次长对话中让 Agent 连续执行 6 次以上 `read_file` + `edit_file` + `run_command`，触发 `compressConversation`（`use-chat-controller.ts:1702`）；随后切换或继续使用带推理签名的 Gemini / Anthropic Thinking 模型发送追问。
   - **预期崩点**：`compressConversation` 按二次元剧情模板（`conversation-compression.ts`）重写记忆并剥离所有 `toolSteps`，模型当场遗忘刚改过哪些文件与测试是否通过；跨轮重放 `messages.rs:27-47` 丢失 `native.thoughtSignature`，Gemini 接口直接返回 400 参数缺失错误。
5. **T5｜屏幕操控自点击循环与外挂进程抢占挂死测试**
   - **前置**：开启桌面端电脑操控，保持主窗口（或任意含“发送/停止”按钮的区域）在屏幕上可见，触发 `codex` 分支未清理状态。
   - **动作**：让 Agent 识别并点击屏幕上半区靠近自身主窗口的位置，或在执行期间快速用物理鼠标移走光标抢占焦点。
   - **预期崩点**：`computer/mod.rs:243-248` 优先走 `codex::perform_action` 绕开 `is_own_window` 与 `ensure_point_not_self`，可直接点击自身窗口按钮触发死循环或吞噬异常；物理鼠标移开时 `control_overlay.rs` 无接管检测，Agent 与人手持续抢夺光标直至强制 `Esc` 急停。

---

## 1. 现有资产复用与重构边界

在接入任何 Claude Desktop 新体验与增强 Computer Use 前，必须明确“保留复用层”与“先拆雷重构层”的硬边界。

### 1.1 可直接复用（或局部微调复用）的达标资产

| 现有模块 / 文件 | 当前工程价值 | 后续定位与复用边界 |
|---|---|---|
| `src-tauri/src/gateway/agent/run_registry.rs`<br>`src-tauri/src/gateway/agent/run_events.rs`<br>`src/components/chat/RunRecoveryNotice.tsx` | 完整的服务端运行生命周期注册、断线重连 SSE 日志回放（`MAX_EVENTS = 20_000`）与刷新恢复提示。 | **直接复用**。只需为 Computer Use 补充 `paused_takeover` / `resumed` 事件状态，供前端实时同步接管状态。 |
| `src-tauri/src/gateway/agent/changes.rs`<br>`src/components/editor/TaskReviewPanel.tsx`<br>`src/components/desktop/WorkspacePanel.tsx` | `ChangeLedger` 已实现基于内容寻址 Blob（`.yachiyo/checkpoints/.../runs/<run_id>/`）的变更追踪、冲突检测与单文件/整轮回滚；`TaskReviewPanel` 与 `WorkspacePanel` 已打通 Diff 审阅。 | **直接复用为核心基石**。将全盘同步复制的 `CheckpointStore` 逐步并入基于 Blob + Git/增量的统一回滚体系，保留两处前端审阅 UI 契约不变。 |
| `src-tauri/src/crypto/keys.rs` | Windows DPAPI 密钥槽位加密与 `endpoint` 绑定校验逻辑完备。 | **直接复用**。禁止重写或绕过密钥加密路径；MCP 鉴权凭据亦可复用同等 DPAPI 加密存储。 |
| `src-tauri/src/gateway/agent/loop_guard.rs`<br>`src-tauri/src/gateway/agent/delivery_check.rs` | 已具备 1-3 周期死循环纠偏/熔断及交付前验证提醒。 | **保留主框架**，补充“工具 JSON 解析失败计数”进熔断权重，避免格式错误无限重试。 |
| `src/components/desktop/CheckpointPanel.tsx` | 展示检查点列表与恢复入口的 UI 外壳已对齐后端 IPC（`list_checkpoints` / `restore_checkpoint`）。 | **复用 UI 外壳与恢复调用链**，底层数据改为展示增量快照信息与安全失败降级态。 |
| `src/services/desktop-bridge.ts` | 已集中封装 `x-yachiyo-gateway-token` 鉴权头、Tauri Invoke 与 Axum HTTP Gateway 双通道桥接。 | **保留为唯一前端跨端桥接入口，但须去耦拆层**：拆分“运行控制 / 审批撤销 / MCP 状态 / 电脑控制安全指令”四组强类型子接口，禁止散落裸 `invoke`。 |

### 1.2 存在硬伤、必须优先重构的阻断层

| 缺陷模块 | 硬伤表现 | 加新功能前必须完成的重构动作 |
|---|---|---|
| `src-tauri/src/computer/codex.rs` + `computer/mod.rs` + `tauri.conf.json` | 未经审批旁路挂载 56.5MB 外挂二进制；绕过 `is_own_window` / `ensure_point_not_self`；阻塞读无超时；破坏 clean git CI。 | **彻底移除 `codex.rs` 与 `bin/codex-computer-use-swift.exe`**，删除 `tauri.conf.json` 中失效 `bundle.resources` 引用；收拢所有屏幕动作至经统一守卫拦截的 Rust 控制内核。 |
| `PermissionCard.tsx` + `permission.rs` | “本会话允许”实际写盘永久生效，前后端契约欺骗；无已授权策略管理界面。 | **严格区分两级作用域**：① `session` 仅驻留内存 Map（按 `conversation_id` / 应用进程生命周期隔离，重启必清空）；② `workspace_always` 才显式写盘，并在 `SettingsModal.tsx` 暴露权限审计与一键撤销列表。 |
| `stream_agg.rs` + `anthropic.rs` | 流式工具 JSON 损坏静默变 `{}`，触发不可逆的错参工具调用。 | 废除 `.unwrap_or(json!({}))`；JSON 反序列化失败时返回显式工具校验错误消息给模型自纠（同一轮计入循环检测），禁止触达实际执行器。 |
| `checkpoint.rs` | 遇非排除符号链接或 >256MB/>20k 文件即硬阻断写操作；全量重复拷字节膨胀磁盘；无 GC。 | 改为 **按需目标快照 + CAS 内容寻址去重 + Git 感知**：写入仅备份受影响路径及新增追踪集；跳过符号链接并记录告警而非阻断；建立最近 N 次/空间上限（如 1GB）LRU 自动清理。 |
| `request-history.ts` + `conversation-compression.ts` + `ContextMeter.tsx` + `messages.rs` | 前端假定 24K 字符/12.7K 上限与服务端 64K 脱节；压缩丢弃 `toolSteps` 且注入角色扮演字段；`ContextMeter` 显示假数据；丢失 `native` 推理块。 | 下放上下文预算真值到 Rust Gateway 统一按“模型真实窗口 + 系统提示/工具 Schema/历史 Token 实测”计算；重写 `conversation-compression.ts` 为工程态结构化摘要（保留：当前目标、已改文件清单、命令结果、未完成项、关键约束）；重放保留完整工具交互摘要与可选 `native` 块并淘汰失效 `thoughtSignature` 时的降级兼容策略。 |
| `process.rs` + `shell.rs` + `git.rs` + `fs.rs` + `search.rs` | PowerShell 5.1 不认 `&&`、吞报错、GBK 乱码；Git 弹黑框无超时；`edit_file` 误删行号前缀；`search` 忽略 `.gitignore`。 | 为命令执行注入统一 UTF-8/OEM 自适应解码、失败传播脚手架（或显式多语句提示与报错指引）及超时/工作区边界强约束；为 `git.rs` 全面补齐 `CREATE_NO_WINDOW` 与超时；`search.rs` 接入真实 `.gitignore` 解析器；取消 `edit_file` 盲目剥离 `new` 字符串行号的行为，只保留带严格行号模式检出的只读对齐容错；`FsObservationTracker` 升级为 `mtime + size + SHA-256` 校验并保留源文件原始编码。 |

---

## 2. 对标 Claude 桌面端的体验缺口与最小可行补齐方案

对标生产级 Claude Desktop，当前缺失三大决定日常高频打开率的核心能力：

| 能力域 | 当前仓库现状 | 最小可行补齐方案（MVP Scope） |
|---|---|---|
| **1. Quick Entry（全局快捷键速启窗）** | `DesktopLayout.tsx:216-280` 仅主窗口聚焦时响应 `Ctrl+K`，唤起 `CommandPalette.tsx` 仅能搜历史对话/切换模型/打开设置；无系统级全局热键、无独立轻量化浮动输入框、无一键带入当前前景窗口上下文。 | ① **系统全局热键**：接入 `tauri-plugin-global-shortcut`，默认注册 `Alt+Space`（支持用户在设置页自定义与冲突提示），按下即刻呼出/隐藏独立置顶无边框 `quick_entry` 小窗（约 `640x180` 动态增高，毛玻璃悬浮）。<br>② **零切换上下文附加**：快捷键触发瞬间自动捕获两项可选上下文（用户可在浮窗一键切换胶囊开关）：**当前剪贴板文本/图片** + **当前失焦前窗口标题与可选快速截图**。<br>③ **平滑流转主工作台**：提交后在当前活跃会话直接启动后台 Run，小窗内实时流式展示前几行响应或“在主窗口继续展开”，按 `Esc` 收回不影响原窗口焦点。 |
| **2. Artifacts（独立实时沙箱预览）** | `ArtifactsPaneView.tsx:1-255` 实际只是“动作流水看板”（列举图片生成、文件编辑、终端命令步骤）；`MarkdownContent.tsx` 仅做基础语法高亮与复制按钮；`tauri.conf.json:54` 设为 `"frame-src": "'none'"`，**完全无法实时运行与交互预览前端/图表/原型代码**。 | ① **流式结构化解析**：扩展 `artifact-parser.ts`，支持标准代码块标注及 `<antArtifact id="..." type="..." title="...">`（重点优先支持 4 类高频生产产物：`text/html`、`image/svg+xml`、`application/vnd.ant.mermaid`、`text/markdown` 及单文件 React/HTML Bundle）。<br>② **最小权限实时沙箱**：在不放宽主窗口 CSP 规则的前提下，于右侧栏新增 **Artifact 预览容器**，采用独立无状态 `iframe sandbox="allow-scripts"`（禁止 `allow-same-origin` 防读写主应用 IndexedDB/Gateway Token，搭配 `tauri.conf.json` 对特定沙箱方案的最小放行策略）通过 `srcdoc` 渲染；注入轻量错误捕获 `postMessage` 将运行时报错一键回传给模型“一键修复”。<br>③ **产品双视图共存**：重构 `ArtifactsPaneView.tsx`，保留既有“变更/步骤”为「执行记录」Tab，新增默认优先激活的「实时产物 / Preview」Tab（支持源码/预览切换、版本切换、复制与导出单文件）。 |
| **3. 标准本地持久 MCP Host** | `mcp/client.rs` 每次工具调用都冷启动-握手-杀死 stdio 进程；`SseSession` 缺少后台常驻流；`manager.rs:325-333` 静默吞错误；`runtime.rs:1285` 在每次 `/api/chat` 前同步扫全部 MCP。 | ① **持久化连接池（Connection Pooling）**：以 `server_id + config_hash` 为键缓存长连接 `StdioSession`（托管异步 Reader Task 处理 `notifications/tools/list_changed`、`stderr` 日志环形缓冲、断线退避自愈、随 `RunEvent::Exit` 统一清理）；新增对 MCP **Streamable HTTP** 规范及长驻 SSE 通道的支持。<br>② **非阻塞工具目录缓存**：应用启动后异步预热 MCP 工具清单并缓存至内存，`/api/chat` 直接读取已就绪缓存，将“首字响应前卡死”降为 0。<br>③ **可视运维诊断**：在 `SettingsModal.tsx` MCP 设置页显示每个 Server 的真实状态灯（`Connected / Connecting / Error / Disabled`）、暴露工具数量、最近 50 行 `stderr` 诊断日志与“手动重连”按钮。 |

---

## 3. 本地屏幕操控（Computer Use / GUI Agent）落地方案

### 3.1 执行层选型决策：坚持 Rust Tauri 进程内核化，废弃外挂 Sidecar

**架构拍板**：**直接基于现有 `src-tauri/src/computer/` 与 `control_overlay.rs` 在 Rust 主后端进程内深化演进，坚决移除 `codex-computer-use-swift.exe` 独立 Sidecar，并在 `mcp/manager.rs` 内建适配器继续向 Agent 暴露统一的 `windows_mcp` 工具契约。**

核心工程依据如下：
1. **消除安全隔离盲区**：屏幕操控的最高危故障是“模型操控点击/键盘击中本应用的停止/发送按钮导致失控”。内核化共享同一进程内存内的 `AppHandle`、`main`/`quick_entry`/`control_overlay` 的原生 `HWND` 句柄集合及原子态 `INPUT_GUARD_UNTIL_MS`，在**每次鼠标/键盘硬件注入前 <0.1ms 完成同进程句柄与坐标校验**，不存在跨进程窗口状态漂移或外挂进程不受控的问题。
2. **共享急停与接管状态机**：`control_overlay.rs` 的 30ms `VK_ESCAPE` 急停轮询与用户鼠标接管检测必须直接与输入执行器同步（共享程序合成移动标记与运行取消令牌）。若拆为独立 Sidecar 进程，额外 IPC 往返会在急停瞬间产生竞争窗口（人已按 Esc 或抢走鼠标，Sidecar 仍刚发出下一个点击）。
3. **分发体积与原生性能**：`src-tauri` 仓库已直接引入 `windows-sys` 与 `uiautomation = "0.25"`；消除 56.5MB 无源码可控性的外挂 EXE 后，安装包体积立减半数以上，且 Windows UIA COM 遍历与 GDI/DXGI 截屏均保持毫秒级零序列化开销。
4. **开放生态兼容**：若未来用户需要把本地 GUI 能力提供给外部 IDE，仅需补薄薄一层 MCP Loopback 暴露现有内部服务，不必让自家主产品自缚手脚去走阻塞的 stdio 管道。

### 3.2 结合现有资产的安全闭环设计

打通 **`PermissionCard.tsx`（交互审批与风险分层） ↔ `desktop-bridge.ts`（前后端状态桥接） ↔ `use-computer-control-session.ts`（会话级节流与暂停状态机） ↔ `control_overlay.rs` & `ControlOverlayWindow.tsx`（物理急停、接管感知与 HUD 反馈）** 的五段式安全闭环：

```text
[模型发起 GUI Action]
   │
   ▼ 1. 参数与自窗口前置门禁 (computer/mod.rs + win.rs)
   ├─ 校验 element_id / 坐标合法性 & 目标 HWND/点位绝不落入本应用主窗/悬浮窗
   │
   ▼ 2. 风险分级与审批闸门 (PermissionCard.tsx + desktop-bridge.ts)
   ├─ 低风险观察 (look / wait / scroll / 非敏感区域激活): 运行中会期已批准“桌面控制托管”后自动放行
   ├─ 中高风险动作 (向提权窗口输入 / 文件保存对话框确认 / UAC / 终端执行 / 系统设置) 或 首轮启动:
   │    └─ 暂停 Overlay 写入 → 弹出 PermissionCard（展示 SoM 裁切高亮缩略图 + 操作意图）
   │
   ▼ 3. 状态机确认与写入防误判窗口 (use-computer-control-session.ts + control_overlay.rs)
   ├─ 若状态为 paused_takeover / emergency_stopped → 拒绝执行，直接向模型返回状态要求等待恢复
   ├─ 设置原子 INPUT_GUARD 期望坐标窗 → 执行输入动作
   │
   ▼ 4. 并行物理刹车监控 (control_overlay.rs 30ms Tick)
   ├─ 检测 VK_ESCAPE → 瞬时中止当前 Run + 恢复光标 + 关闭控制态
   └─ 检测物理鼠标位移偏离程序轨迹 > 阈值 或 人类按下物理鼠标键 → 切入 paused_takeover
   │
   ▼ 5. 动作回执与视觉对齐 (ControlOverlayWindow.tsx + vision.rs)
   └─ HUD 顶栏实时更新动作摘要 → 等待 UI 稳定窗口 (120ms-250ms) → 回传新截图 + SoM 树供模型校验
```

### 3.3 四项关键核心能力实现规格

#### ① Windows UIA 控件树 + 编号标框（Set-of-Mark, SoM）混合定位
* **现状问题**：`uia.rs` 仅打印前 40 条文本坐标且无画面视觉标记；`vision.rs` 只发裸截图，VLM 对密集小图标极易产生像素幻觉，且 `mod.rs` 未对齐 `control-tools.ts` 期望的 `scroll`/`move` 动作。
* **改造设计**：
  1. `uia.rs` 对当前前台窗口及桌面任务栏执行有界深度遍历，过滤掉不可见、`offscreen`、零面积及自身应用节点，按交互语义（`Button`, `Edit`, `CheckBox`, `ComboBox`, `MenuItem`, `TabItem`, `Hyperlink`, `ListItem`）提取最多 80 个候选控件的 **物理屏幕 `RECT`、可点击中心点、控件类型、`Name` 与 `AutomationId`**，分配自增整数编号 `1..N`。
  2. `vision.rs` 在生成发送给模型的缩放图后，直接在图像缓冲层绘制**高对比度抗遮挡半透明编号徽章 `[12]` 与细边框**（避开彼此重叠），同时返回结构化 SoM 索引表给模型上下文。
  3. 统一交互工具参数支持 **`element_id`（优先）与物理归一化/图像像素坐标（兜底）** 双模式：当模型传入 `click(element_id=12)` 时，Rust 直接读取实时 UIA 缓存矩形中心点执行点击，将 VLM 坐标误差归零；对于无 UIA 节点的自绘 Canvas / 游戏 / Electron 顽固区域，退化为模型视觉坐标点击。

#### ② 高分屏 DPI 坐标换算与多显示器 Virtual Screen 对齐
* **现状问题**：Windows 混合缩放（如主屏 150%、副屏 100%）下，GDI/DXGI 截屏尺寸、图像缩给 VLM 的降采样尺寸、UIA `BoundingRectangle` 以及 `SendInput(MOUSEEVENTF_ABSOLUTE)` 的 `[0..65535]` 归一化空间极易混淆，导致点偏数十上百像素。
* **改造设计**：
  1. 在 Rust 控制初始化阶段强制确保进程具备 **Per-Monitor V2 DPI Awareness**（检查并兜底设置，不依赖 Webview 默认缩放行为影响后端采集）。
  2. 明确定义三级坐标系转换函数（全部集中于 `computer/vision.rs` 与 `computer/win.rs`）：
     * **模型图像坐标 `(img_x, img_y)`** ↔ **物理虚拟桌面坐标 `(phys_x, phys_y)`**：记录每次 `look` 截图时的实际虚拟屏原点 `(vs_left, vs_top)`、原始物理宽高 `(vs_w, vs_h)` 与发给模型的缩放比 `(scale_x, scale_y)`，保存于当轮 `ScreenCaptureMeta`（仅在未超过期/分辨率未变时有效）；换算公式为 `phys_x = vs_left + round(img_x / scale_x)`。
     * **物理坐标 `(phys_x, phys_y)`** → **`SendInput` 绝对坐标 `[0..65535]`**：必须带 `MOUSEEVENTF_VIRTUALDESK` 标志并严格按主系统指标 `SM_XVIRTUALSCREEN` / `SM_CXVIRTUALSCREEN` 计算偏移映射，避免副屏负坐标失效。
     * **前端 `ControlOverlayWindow` 渲染光标位置**：将物理坐标按 Overlay 窗口所在显示器逻辑 DPI 比例反向换算为 CSS 逻辑像素传送给 `.fullscreen-control-window__cursor`。

#### ③ 剪贴板快照恢复型中文（UTF-8）输入
* **现状问题**：`win.rs:364-384` 采用 `KEYEVENTF_UNICODE` 逐字 `SendInput`，在中文输入法激活态、现代 Chromium/Electron 文本框、终端及某些游戏引擎中极易吞字、变调或完全丢失非 ASCII 字符。
* **改造设计**：
  1. `type_text` 增加参数 `mode: "auto" | "paste" | "keystrokes"`（默认 `auto`）。
  2. **Windows `auto` 默认策略（当文本含非 ASCII 或长度 > 8 字符且非密码框时）**：
     * **加锁并快照当前剪贴板**：备份当前 `CF_UNICODETEXT`（若含图片/文件流仅备份文本并在无法无损保留富对象时记录/快速还原）；
     * **写入目标 UTF-8 文本**：通过 `OpenClipboard` + `GlobalAlloc(GMEM_MOVEABLE)` + `SetClipboardData(CF_UNICODETEXT)` 写入带 `\0` 结尾的 UTF-16 串；
     * **激活输入防护窗并发送粘贴**：置位 `INPUT_GUARD`，发送 `Ctrl+V`（若目标识别为标准 Windows Console `ConsoleWindowClass`，自动降级为 `Shift+Insert` 或右键/逐键流）；
     * **延迟恢复原剪贴板**：等待目标进程读取完成后（120ms-180ms）还原旧剪贴板文本并释放句柄，避免污染用户个人剪贴板历史。
  3. 对明确标注为密码/单字符快捷键场景保留 `KEYEVENTF_UNICODE` / 虚拟键码发送。

#### ④ 全局急停热键 + 鼠标接管自动暂停 + 悬浮 HUD 边框
* **现状问题**：`control_overlay.rs` 已有 `VK_ESCAPE` 30ms 轮询与基础浅蓝边框/状态条，但**无人类鼠标接管判定**、光标被强隐藏后若人机争抢极不直观、且按 `Esc` 后运行流清理不够干脆。
* **改造设计**：
  1. **人机碰撞与鼠标接管检测（Mouse Takeover Auto-Pause）**：
     * Rust 维护共享原子状态：`EXPECTED_CURSOR_POS: (i32, i32)`、`SYNTHETIC_INPUT_DEADLINE_MS` 与 `SESSION_PAUSE_STATE`。
     * 每 30ms 在 `control_overlay.rs` 读取 `GetCursorPos` 以及左/右键物理按键状态；当系统处于**非合成输入窗口期**时，若检测到物理光标位移超过 `24px`（防微小手抖）或用户按下真实鼠标键，**立即置位 `paused_takeover`**，冻结后续 Agent 动作入队，瞬间恢复系统默认光标，向 `RunRegistry` 与前端推送接管事件。
     * 用户在接管完成后，既可通过 HUD 顶部**可点击的微小恢复/停止胶囊**（局部切换该胶囊 `WS_EX_TRANSPARENT` 穿透属性，或直接使用热键 `Ctrl+Shift+Space`）继续托管或彻底终止。
  2. **升级 `ControlOverlayWindow.tsx` 与 `fullscreen-control-overlay.css` 状态视觉**：
     * **运行中**：浅蓝 `#60a5fa` 脉冲细边框 + 顶部单行胶囊（显示当前步骤如 `正在点击 [12] 保存按钮 · Esc 急停 / 动鼠标暂停`）+ 平滑目标光标圆环点击涟漪动画。
     * **人类接管暂停中 (`paused_takeover`)**：边框转为琥珀黄 `#f59e0b` 呼吸态，状态条明确提示 `已由用户接管并暂停 · 按 Ctrl+Shift+Space 恢复 / Esc 结束`。
  3. **零延迟急停与收尾保底**：按下 `Esc` 后，后端立刻调用 `RunRegistry` 取消当前活跃 Run Token、清零合成按键状态（防止 `Ctrl/Shift/Alt` 修饰键物理卡死）、恢复 Cursor 并在 100ms 内隐藏 Overlay。

---

## 4. 分阶段施工图（精确到文件路径）

以下工程计划严格按 **`P0` → `P1` → `P2`** 顺序推进；每阶段完成后需依据 `AGENTS.md §5` 执行对应精准验证命令，凡涉及架构契约或状态生命周期变更的任务均需同步在 `.agents/notes/` 下补齐对应记录。

### Phase P0：现有致命缺陷修补（阻断清零 · 已全部完成）

> **阶段目标**：消除静默损坏文件、旁路自点击、永久越权假象与上下文截断失忆问题，保证项目可干净编译与稳定运行基础编码 Agent 闭环。
> **完成状态**：**`P0-1` 至 `P0-6` 已全量实施并通过门禁验证**，下一阶段可直接进入 **Phase P1**。

| 任务包 | 状态 | 精确文件路径（修改 / 删除 / 新增） | 核心工程动作与关键变更记录 |
|---|---|---|---|
| **P0-1 清理旁路外挂控制进程** | **已完成** (`904db78`) | **删除**：`src-tauri/src/computer/codex.rs`、`src-tauri/bin/codex-computer-use-swift.exe`<br>**修改**：`src-tauri/src/computer/mod.rs`、`src-tauri/tauri.conf.json`、`src-tauri/src/crypto/keys.rs` | 彻底移除 `codex::perform_action` 调用分流与 `bundle.resources` 中未受控的 `codex-computer-use-swift.exe`；统一归口 `win::perform` 与自窗口校验；恢复 clean git 下 `tauri build` 可复现构建。 |
| **P0-2 工具参数与流式重试止血** | **已完成** (`904db78` / `6ee27e2`) | **修改**：`src-tauri/src/gateway/agent/stream_agg.rs`、`src-tauri/src/gateway/providers/anthropic.rs`、`src-tauri/src/gateway/agent/loop_guard.rs`、`src-tauri/src/gateway/agent/runtime.rs`、`src-tauri/src/gateway/providers/registry.rs` | 废除工具参数 `.unwrap_or(json!({}))`，将非法 JSON 解析失败显式转为错误回执反馈模型自纠并计入循环检测；`runtime.rs` 解析 `429 Retry-After`（含指数抖动退避与 60s 熔断）；支持仅输出过 `thought` 且无不可逆产出前的可控流式恢复重试。 |
| **P0-3 权限作用域真实语义修复** | **已完成** (`904db78`) | **修改**：`src-tauri/src/gateway/agent/permission.rs`、`src-tauri/src/server/http.rs`、`src/components/tools/PermissionCard.tsx`、`src/services/desktop-bridge.ts`、`src/components/settings/SettingsModal.tsx` | 将“本会话允许”收口为按会话隔离的纯内存态 `session_scopes`；“永久记住”经 DPAPI/AES 密文落盘；新增 `/api/agent/approvals` 审计与单条/全部撤销接口并在设置页展示管理。 |
| **P0-4 Checkpoint CAS 去重与不阻断降级** | **已完成** (`6ee27e2`) | **修改**：`src-tauri/src/gateway/agent/checkpoint.rs`、`src-tauri/src/gateway/agent/runtime.rs`、`src-tauri/src/gateway/agent/subagent.rs` | `CheckpointStore` 升级 v2 内容寻址去重（`blobs/<sha256>`）与 1GiB/64 条 LRU 清理；跳过符号链接与超限大文件并回报 `partial` 告警而非阻断写入；`subagent.rs` 增加执行层只读工具与写命令强拦截。 |
| **P0-5 Windows 终端、文件与检索基线** | **已完成** (`6ee27e2`) | **修改**：`src-tauri/src/tools/process.rs`、`src-tauri/src/tools/shell.rs`、`src-tauri/src/tools/git.rs`、`src-tauri/src/tools/fs.rs`、`src-tauri/src/tools/mod.rs`、`src-tauri/src/tools/search.rs` | ① `git.rs` 增加 `CREATE_NO_WINDOW`、`core.fsmonitor=false` 与 15s 超时；② `process.rs`/`shell.rs` 注入 PowerShell 5.1 错误传播与顶层 `&&`/`||` 适配包装，支持 UTF-8 / OEM CP936/ACP 自适应解码，禁止访问私有凭据/检查点目录；③ `fs.rs` 增加 `size + SHA-256` 观察校验、保留原文件多编码（UTF-8 BOM / UTF-16 / GB18030）与 CRLF，停止对 `new_string` 剥离行号前缀；④ `tools/mod.rs` 支持超宽单行字符分片；⑤ `search.rs` 接入 `.gitignore`/`.ignore`/`.git/info/exclude` 并支持多线程并发检索。 |
| **P0-6 上下文预算与工程态压缩重建** | **已完成** | **修改**：`src/domain/llm.ts`、`src/domain/context-budget.ts`、`src/app/request-history.ts`、`src/app/conversation-compression.ts`、`src/app/use-chat-controller.ts`、`src/components/ContextMeter.tsx`、`src/views/desktop/DesktopChatArea.tsx`、`src/services/chat-client.ts`、`functions/_shared/prompt.ts`、`functions/_shared/providers/{anthropic,gemini}.ts`、`src-tauri/src/types.rs`、`src-tauri/src/gateway/prompt.rs`、`src-tauri/src/gateway/agent/{context_budget,messages,runtime}.rs`、`src-tauri/src/gateway/providers/{registry,anthropic,gemini,openai_responses}.rs`、`vitest.config.ts`、`package.json`<br>**新增**：`scripts/run-vitest.mjs`、`src/app/conversation-compression.test.ts` | ① 清除未核实的 `magic_ark` 及 OpenRouter/SiliconFlow/PPIO 中 2025 旧占位预设，补全 `claude-fable-5-2`、`gemini-4-carbon/hydrogen/neon`；双端内置模型上下文窗口映射表并把默认兜底由 `64_000` 调整为 `128_000`；② 修复 `request-history.ts` 过滤纯 `toolSteps` 消息缺陷，重构 `conversation-compression.ts` 序列化 `toolSteps` 与工程摘要结构并追加确定性工具/文件/命令/待办状态快照；③ `ContextMeter.tsx` 接入真实模型窗口、`agent_role_prompt` 与 `tools_schema` 基线、`activeSkills`/`userMemory`/`@file` 开销与 `usage.promptTokens` 校准；④ `types.rs`/`messages.rs` 保留 `reasoning` 与 `native` 块，[gemini.rs](src-tauri/src/gateway/providers/gemini.rs) 补充 `is_gemini_native_parts` 守卫与缺失签名时官方 `skip_thought_signature_validator` 回退，防止 400 崩溃；⑤ 通过 [run-vitest.mjs](scripts/run-vitest.mjs) 将 SMB UNC 工作区测试透明镜像至 `%LOCALAPPDATA%\yachiyo-vitest-cache` 执行，全面打通 `test:unit` / `test:functions`。 |

**P0 验证门禁**：`npm run typecheck && npm run lint && npm run test:unit && npm run test:functions` 与 `CARGO_TARGET_DIR=%LOCALAPPDATA%\yachiyo-cargo-target cargo test --manifest-path src-tauri/Cargo.toml --offline` 已完成验证并全绿，现可直接推进 **Phase P1**。

---

### Phase P1：Claude 桌面核心体验与标准本地 MCP Host（已全部完成）

> **阶段目标**：补齐 Quick Entry 全局速启、真沙箱 Artifacts 预览、以及真正持久化的 MCP Host 生态底座，达到日常主流桌面 AI 工作台体感。
> **完成状态**：**`P1-1` 至 `P1-4` 已全量实施并通过门禁验证**，下一阶段可直接进入 **Phase P2**。

| 任务包 | 状态 | 精确文件路径（新建 / 修改） | 核心工程动作 |
|---|---|---|---|
| **P1-1 Quick Entry 全局快捷键与轻浮窗** | **已完成** | **修改**：`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src-tauri/src/lib.rs`、`src/App.tsx`、`src/app/use-chat-controller.ts`、`src/components/settings/SettingsModal.tsx`、`src/services/desktop-bridge.ts`、`src/styles/desktop.css`、`vite.config.ts`<br>**新建**：`quick-entry.html`、`src-tauri/capabilities/quick-entry.json`、`src-tauri/src/quick_entry.rs`、`src/components/settings/QuickEntrySettings.tsx`、`src/features/quick-entry/QuickEntryWindow.tsx`、`src/features/quick-entry/copy.ts`、`src/features/quick-entry/main.tsx`、`src/styles/quick-entry.css`、`.agents/notes/implemented/feature/2026-12-04-quick-entry-and-diagnostics.md` | 接入 `tauri-plugin-global-shortcut`（默认 `Alt+Space` 可改键与冲突提示，保留托盘与设置手动入口兜底）；预建置顶无边框 `quick_entry` 浮窗与多入口构建路由，严格限制仅开放 3 项专用 IPC；唤起瞬间捕获 Windows 前台窗口标题与后台剪贴板文本供一键切换附加；提交后由主窗口接管并复用常规流式会话（忙碌或含待发图片时保留浮窗草稿）。 |
| **P1-2 Artifacts 实时沙箱预览** | **已完成** | **修改**：`src/components/desktop/ArtifactsPaneView.tsx`、`src/components/desktop/ArtifactsPaneView.test.tsx`、`src/components/chat/MarkdownContent.tsx`、`src/components/chat/MarkdownContent.test.tsx`、`src/components/chat/MessageContent.tsx`、`src/components/chat/review-context.ts`、`src/views/desktop/DesktopRightPane.tsx`、`src/views/desktop/DesktopLayout.tsx`、`src/views/desktop/DesktopLayout.test.tsx`、`src/styles/desktop.css`、`src/styles/chat.css`、`vite.config.ts`、`public/_headers`、`src-tauri/tauri.conf.json`、`package.json`、`package-lock.json`<br>**新建**：`src/features/artifacts/artifact-parser.ts`、`src/features/artifacts/artifact-parser.test.ts`、`src/features/artifacts/artifact-fix-prompt.ts`、`src/features/artifacts/jsx-compiler.ts`、`src/features/artifacts/sandbox-types.ts`、`src/features/artifacts/sandbox-document.ts`、`src/features/artifacts/sandbox-bootstrap.ts`、`src/features/artifacts/sandbox-react-entry.ts`、`src/features/artifacts/ArtifactSandboxPreview.tsx`、`src/features/artifacts/ArtifactSandboxPreview.test.tsx`、`.agents/notes/implemented/feature/2026-12-04-artifacts-sandbox-canvas.md` | 新增流式状态机解析层 `artifact-parser.ts`（支持 `<antArtifact>` 及可配置 HTML/SVG/Mermaid/JSX/TSX 代码块与跨消息同 ID 多版本追踪）；构建离线本地沙箱运行时（`sucrase` 本地 JSX/TSX 编译 + `esbuild` 打包 `react`/`react-dom`/`lucide-react` 与 `mermaid.min.js` 离线 IIFE 资产），在保持主窗口无 `'unsafe-inline'`/`'unsafe-eval'` 的前提下以 `<iframe sandbox="allow-scripts">` + 严格 CSP 渲染；改造 `ArtifactsPaneView.tsx` 为「实时产物 / 执行记录」双标签页，实现流式防闪烁（流式默认源码态、闭合自动无缝预览）、版本切换、复制、下载、刷新与报错捕获一键自修复闭环；`MarkdownContent.tsx` 将大型产物折叠为可点击定位右侧画布的交互卡片。 |
| **P1-3 标准持久化本地 MCP Host** | **已完成** | **修改**：`src-tauri/src/mcp/mod.rs`、`src-tauri/src/mcp/types.rs`、`src-tauri/src/mcp/client.rs`、`src-tauri/src/mcp/manager.rs`、`src-tauri/src/server/http.rs`、`src-tauri/src/lib.rs`、`src-tauri/tests/mcp_tests.rs`、`src/services/desktop-bridge.ts`、`src/services/mcp-manager.ts`、`src/services/mcp-manager.test.ts`、`src/components/settings/McpPanel.tsx`、`src/components/settings/SettingsModal.tsx`、`src/components/settings/SettingsModal.test.tsx`、`src/styles/desktop.css`<br>**新增**：`.agents/notes/implemented/architecture/2026-12-03-persistent-mcp-host.md` | 将 `StdioSession` 重构为 `server_id + config_hash` 跨轮次持久连接池（含 Windows `CREATE_NO_WINDOW` + Job Object 进程树回收、退出清理、异常退避自愈、最近 50 行 `stderr` 环形缓冲与 `notifications/tools/list_changed` 监听）；补齐 **Streamable HTTP** 与长驻 **SSE** 传输支持；启动后非阻塞异步预热并使 `/api/chat` 仅读取内存缓存；在 `desktop-bridge.ts` 统一封装 `mcpBridge` 与网关 `/api/mcp/*` 状态/重连/刷新接口并在设置页提供状态灯、重连、刷新工具与 `stderr` 诊断日志面板。 |
| **P1-4 运维日志与诊断面板** | **已完成** | **修改**：`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`src-tauri/src/crypto/keys.rs`、`src-tauri/src/lib.rs`、`src-tauri/src/server/http.rs`、`src/components/AppErrorBoundary.tsx`、`src/components/settings/SettingsModal.tsx`、`src/services/desktop-bridge.ts`、`src/styles/desktop.css`<br>**新建**：`src-tauri/src/diagnostics.rs`、`src/components/settings/DesktopDiagnosticsSettings.tsx`、`.agents/notes/implemented/feature/2026-12-04-quick-entry-and-diagnostics.md` | 新增 `tauri-plugin-log` 受管事件位置日志、Rust panic 钩子与前端渲染异常记录；实现日志白名单裁剪与凭据/令牌脱敏预览及 `yachiyo-diagnostics.zip` 原子导出；桌面网关通过 `tauri::AssetResolver` 提供安装包内嵌前端资源并在独立服务模式下优先解析可执行文件旁 `dist` 目录。 |

**P1 验证门禁**：`npm run typecheck`、`npm run lint`、`npm run test:unit`、`npm run test:functions`、`vite build --configLoader runner`（经 `%LOCALAPPDATA%\yachiyo-vitest-cache` 本地镜像验证）与 `CARGO_TARGET_DIR=%LOCALAPPDATA%\yachiyo-cargo-target cargo test --manifest-path src-tauri/Cargo.toml --offline` 已完成验证并全绿，现可直接推进 **Phase P2**。

---

### Phase P2：带完整安全刹车的本地屏幕操控（Computer Use MVP）

> **阶段目标**：基于内核化 Rust 控制层与五段式安全闭环，交付支持高精度 UIA+SoM 混合定位、高分屏多屏兼容、稳定中文输入及零延迟物理刹车接管的 Computer Use 核心能力。
> **当前进度**：**Phase P2（`P2-1` 至 `P2-4` 第 1/2 批）已全部完成并全面收官**，涵盖 UIA+SoM 混合定位、三层 HiDPI 换算与安全粘贴中文输入、双窗 `WDA_EXCLUDEFROMCAPTURE` 截屏隐身 HUD、三层物理刹车（热键急停、20ms 物理鼠标接管 `paused_takeover`、UIPI 与画面停滞熔断）以及三级风控审批闭环。

| 任务包 | 状态 | 精确文件路径（新建 / 修改） | 核心工程动作 |
|---|---|---|---|
| **P2-1 UIA + SoM 混合定位与完整工具契约** | **已完成（第 1 批）** | **修改**：`src-tauri/Cargo.toml`、`src-tauri/src/computer/mod.rs`、`src-tauri/src/computer/uia.rs`、`src-tauri/src/computer/vision.rs`、`src-tauri/src/gateway/prompt.rs`、`src-tauri/tests/mcp_tests.rs`、`src/features/computer-control/control-tools.ts`、`src/features/computer-control/control-tools.test.ts`<br>**新建**：`.agents/notes/implemented/architecture/2026-12-08-computer-use-som-dpi-ime.md` | ① 对齐后端 `Action` 枚举与前端 `control-tools.ts` 契约，补齐 `move`、`scroll`、`drag`、`right_click`、`wait`；② `uia.rs` 在独立 STA 线程通过 `UICacheRequest` 采集可见非自身可交互控件并强制 500ms 硬超时平滑降级；③ `vision.rs` 使用内置 5x7 点阵字模绘制高对比防重叠 `[1]..[N]` SoM 徽章并绑定 `CaptureSnapshot` 上下文（含过期/窗口失效/不存在 `element_id` 明确纠错），使操作优先支持 `element_id` 直达并保留坐标兜底。 |
| **P2-2 多屏 HiDPI 与剪贴板中文输入重构** | **已完成（第 1 批 + 第 2 批 HUD 联调）** | **修改**：`src-tauri/src/computer/win.rs`、`src-tauri/src/computer/vision.rs`、`src-tauri/src/control_overlay.rs` | ① 强制 `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` 并枚举混合 DPI 显示器拓扑，统一规范「模型图/归一化坐标 → 物理/显示器局部逻辑坐标 → `MOUSEEVENTF_VIRTUALDESK` (0..=65535)」三层严密换算（兼容 125%/150%/200% 与负坐标副屏），强化 Z 序穿透与 `WDA_EXCLUDEFROMCAPTURE` 双窗隔离校验；② 重构 `type_text` 实现可测 `ClipboardBackend` 状态机：「短重试打开 → 多格式快照 → 写入 `CF_UNICODETEXT` → 发送 `Ctrl+V` / `Shift+Insert` → 160ms 延时后按序列号校验无损还原」，密码框/`keystrokes` 保留 `KEYEVENTF_UNICODE` 兜底。 |
| **P2-3 人机接管暂停状态机与物理刹车闭环** | **已完成（第 2 批）** | **修改**：`src-tauri/src/control_overlay.rs`、`src-tauri/src/computer/mod.rs`、`src-tauri/src/computer/win.rs`、`src-tauri/src/computer/vision.rs`、`src-tauri/src/quick_entry.rs`、`src-tauri/src/lib.rs`、`src-tauri/src/gateway/agent/run_registry.rs`、`src-tauri/tauri.conf.json`、`src-tauri/capabilities/control-overlay.json`、`src/main.tsx`、`src/features/computer-control/ControlOverlayWindow.tsx`、`src/features/computer-control/ControlOverlayWindow.test.tsx`、`src/styles/fullscreen-control-overlay.css`、`src/features/computer-control/use-computer-control-session.ts`<br>**新建**：`src/features/computer-control/use-computer-control-session.test.tsx` | ① 在 `control_overlay.rs` 20ms 轮询中集成与 Quick Entry 快捷键互斥的硬急停热键检测（`Esc`/`Ctrl+Alt+Backspace`，急停释放所有按下鼠标/修饰键并取消全部活跃 Run）及基于 `INPUT_GUARD` 的物理鼠标接管检测 (`paused_takeover`)；② 物理拆分为严格鼠标穿透的全屏边框/逻辑光标/点击涟漪窗口 (`control_overlay`) 与可交互紧凑控制条胶囊 (`control_hud`)，均启用 `WDA_EXCLUDEFROMCAPTURE` 与 `is_own_window` 屏蔽；③ 落地 `ScreenFingerprint` 画面停滞熔断（连续 3 轮无变化或 6 步盲操作）与 UIPI 提权窗口拦截检测，自动切入暂停并触发人工协助闭环。 |
| **P2-4 分级确认与危险区强制接管弹窗** | **已完成（第 2 批）** | **修改**：`src-tauri/src/types.rs`、`src-tauri/src/gateway/stream.rs`、`src-tauri/src/gateway/agent/permission.rs`、`src-tauri/src/gateway/agent/runtime.rs`、`src-tauri/src/gateway/agent/subagent.rs`、`src-tauri/src/server/http.rs`、`src-tauri/src/computer/uia.rs`、`src/services/desktop-bridge.ts`、`src/services/chat-client.ts`、`src/app/chat-reducer.ts`、`src/app/use-chat-controller.ts`、`src/views/desktop/DesktopChatArea.tsx`、`src/components/tools/PermissionCard.tsx`、`src/components/tools/PermissionCard.test.tsx`、`src/styles/desktop.css`<br>**新建**：`src-tauri/src/computer/risk.rs`、`src-tauri/tests/computer_control_gate_tests.rs`、`.agents/notes/implemented/architecture/2026-12-08-computer-use-brakes-hud-risk.md` | ① 实现桌面操控三级风控门禁：低风险只读在授权会话内自动放行；中风险常规交互支持在 `PermissionCard` 与 HUD 胶囊间动态切换「每步确认（默认安全档）」与纯内存「本次控制会话自动放行」；高风险操作（首次开启屏幕接管、`Alt+F4`/`Win+R`/`Ctrl+W`/`Delete`、密码框 `is_password`、提权/系统边界、`app(close)`）在任何模式下强制逐次人工确认；② 对接 `assist` 类型人工协助卡承接 UIPI 与画面停滞熔断恢复流程。 |

**Phase P2 最终验收门禁**：`cargo check --manifest-path src-tauri/Cargo.toml --tests --offline`、`cargo test --manifest-path src-tauri/Cargo.toml --offline`、`npm run typecheck`、`npm run lint` 与 `npm run test:unit` 已全量验证通过（暂未提交）。
