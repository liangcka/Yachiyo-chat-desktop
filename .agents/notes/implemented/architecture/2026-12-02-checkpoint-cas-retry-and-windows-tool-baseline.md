# Agent Note: 上游重试退避与纯思考恢复、CAS 检查点 LRU、子 Agent 执行守卫及 Windows 工具链契约加固

Status: implemented

## Problem

1. 上游 `429` 限流响应头缺少 `Retry-After` 解析，退避缺少抖动与最大等待熔断上限；同时，流式响应在仅输出 `thought` 后中断或缺少结束标记提前 EOF 时缺少安全重连窗口，若不区分“纯思考阶段”与“已产出正文/来源/工具调用的不可逆阶段”，则要么直接报错失败，要么可能重放副作用工具调用。
2. `CheckpointStore` 每轮全量复制文件（`files/<idx>`）导致大量冗余存储、缺少总容量/条目 LRU 淘汰与孤立对象回收，且工作区存在符号链接/联接点（junction）或单文件超限时会直接阻断整轮编辑。
3. 子 Agent（`subagent.rs`）除 Schema 过滤外缺乏执行层高危/写入命令校验，若在自动批准或确认放行模式下执行 `run_command`，可能通过重定向、写入命令、嵌套 Shell 或内联脚本越界修改工作区。
4. Windows 桌面工具链在实际环境中存在四类契约隐患：
   - `git.rs` 调用可能继承控制台弹窗或因索引锁/凭证弹窗无限挂起；
   - `process.rs` 对 Windows PowerShell 5.1 默认未启用非终止错误阻断与 `&&`/`||` 链式支持，且将 GBK/CP936 等 OEM 编码字节按 UTF-8 有损替换；`shell.rs` 与 `resolve_unbound_read_path` 未统一拦截私有凭据与检查点存储目录访问；
   - `fs.rs` / `tools/mod.rs` 对文件版本缺少内容摘要校验、写回会覆写原始 BOM/UTF-16/GB18030 与 CRLF 格式、`edit_file` 对 `new_string` 误剥离前缀行号、单行超宽文本按行分页仍可能超出上下文预算；
   - `search.rs` 的 `glob_files` / `grep_files` 未读取 `.gitignore`/`.ignore`/`.git/info/exclude` 且单线程扫描规模受限于较小上限。

## Decision

- **上游重试、`Retry-After` 与纯思考可恢复边界（`gateway/agent/runtime.rs`）**：
  - 新增 `parse_retry_after` / `parse_retry_after_value` / `parse_http_date` 解析 `Retry-After` 秒数与 RFC 9110 HTTP-date；`compute_retry_delay` 在未携带 `Retry-After` 时采用基于 `RETRY_BASE_DELAY_MS`（1500ms）和 `RETRY_MAX_BACKOFF_MS`（30000ms）的指数退避并叠加 ±25% 随机抖动；携带 `Retry-After` 时叠加正向小幅抖动，若超出 `UPSTREAM_MAX_RETRY_AFTER_SECS`（60 秒）则直接熔断返回错误。
  - 在 `HttpTurnExecutor::execute_checked` 的流式读取循环中以 `emitted_thought` 与 `has_irreversible_output` 划分状态机：一旦产生非空正文（`Delta`）、来源（`Sources`）或 `tool_calls`，立即标记 `has_irreversible_output = true` 并禁止整轮重放；仅当尚处纯 `thought` 阶段（无正文/来源/工具调用）遇到流中断或无结束标记（`is_stream_terminal_marker` / `[DONE]`）提前 EOF 时允许重试，并向思考流发出连接中断重试提示。
- **CAS 内容寻址检查点、非阻塞过滤与 LRU 清理（`gateway/agent/checkpoint.rs` & `runtime.rs`）**：
  - 清单升级为 `version: 2`（兼容读取 `version: 1`），文件内容按 SHA-256 存入 `blobs/<sha256>` 实现跨轮次去重，仅写入新对象。
  - 清单构建阶段通过 `is_link` 跳过工作区符号链接/Windows 重解析点及超过 `MAX_SNAPSHOT_FILE_BYTES`（16 MiB）的单文件；超出单轮 `MAX_FILES`（20,000）或 `MAX_BYTES`（256 MiB）时优先纳入较小文件并置 `partial = true`、记录 `skipped_paths` 与 `warnings`，恢复时保留被跳过的已有文件且不阻断当前编辑；`runtime.rs` 通过 `RUN_NOTE_CHECKPOINT_WARNING` 向运行事件反馈扫描告警。
  - 新增 `prune_storage`，按检查点创建时间保留最近状态（默认上限 `DEFAULT_MAX_STORAGE_BYTES = 1 GiB`、`DEFAULT_MAX_CHECKPOINTS = 64`），淘汰最旧检查点并回收不再被任何清单引用的孤立对象文件。
- **子 Agent 执行层防写隔离（`gateway/agent/subagent.rs` & `runtime.rs`）**：
  - `AgentLoopConfig` 增加 `is_subagent: bool`（由 `subagent::run_subagent` 强制置位），执行层强制通过 `is_subagent_allowed_tool` 校验许可，拒绝非只读、桌面控制或嵌套子 Agent 调用。
  - `validate_subagent_command` 经由 `split_subagent_segments` 做引号与句柄感知拆解：放行 `2>&1` / `1>&2` / `>/dev/null` 等流重定向及纯诊断命令，拦截 `is_dangerous_command`、文件重定向、写入/删除/移动/权限/服务/包管理写入动词，并递归检查 `cmd /c`、`powershell -Command`、`sh -c` 及阻断多行内联写入脚本。
- **Windows 工具链、编码保留与忽略规则升级（`tools/{git,process,shell,fs,mod,search}.rs`）**：
  - `git.rs` 统一经 `run_git_with_timeout` 执行，设置 `GIT_COMMAND_TIMEOUT = 15s`、`CREATE_NO_WINDOW`、`kill_on_drop(true)`、`Stdio::null()` 与 `-c core.fsmonitor=false`，输出使用 `decode_file_bytes` 解码。
  - `process.rs` 通过 `build_windows_powershell_script` 在 PowerShell 5.1 入口注入 `$ErrorActionPreference = 'Stop'` 并按 `$?` 与 `$LASTEXITCODE` 传播真实退出码，同时以引号/花括号/注释感知点号作用域包装函数 `__yachiyo_step` 还原顶层 `&&`/`||` 链式语义；`Utf8Decoder` 与 `decode_process_bytes_with_codepage` 在非法 UTF-8 行回退宿主 `GetOEMCP()` / `GetACP()`（及 `encoding_rs::GB18030` 映射），消除中文终端乱码与替换符；`shell.rs` 与 `fs::resolve_unbound_read_path` 共同阻止访问 `.yachiyo/checkpoints`、`keys.enc`、`keys.dat`、`agent-approvals.json`、`~/.ssh` 及应用私有存储目录。
  - `fs.rs` 与 `tools/mod.rs` 为 `FsObservationTracker` 增加 `size` + SHA-256 摘要 + `mtime` 校验（`record_read_snapshot` / `record_write_snapshot`）；`detect_file_bytes` / `encode_file_bytes` 在编辑与写回时保留 `Utf8`、`Utf8Bom`、`Utf16LeBom`、`Utf16BeBom`、`Utf16LeNoBom`、`Gb18030` 与原文件 CRLF 风格；`edit_file_guarded` 停止对 `new_string` 剥离行号前缀、仅在双方非同时带前缀且 `old_string` 严格连续命中 `N | ` 时容错纠正，并在 `diagnose_fuzzy_match` 提供空白折叠与局部重叠窗口定位；`read_file` 新增 `char_offset` / `char_limit` 分块读取长单行或超宽文件（`lines <= 20` 且超 `48KB`）。
  - `search.rs` 将扫描上限提升至 `MAX_SCAN_FILES = 100_000`，实现 `.git/info/exclude` 及逐层 `.gitignore` / `.ignore` 解析匹配（支持 `/` 锚定、`/` 末尾目录限定、`!` 反选重入目录与转义），并结合 `std::thread::scope` 并行扫描与匹配检索。

## Alternatives considered

- 在无原生 `ignore`/`globset` 离线依赖条件下引入外部 crate：当前本地离线构建锁文件中不存在上述 crate，直接在 `search.rs` 基于现有 `regex` 与目录递归规则实现轻量 `.gitignore`/`.ignore` 解析与 `std::thread::scope` 并行分块扫描，零新增外部依赖且行为可控。
- 在发生单文件超限或工作区符号链接时保留整轮检查点失败：会导致仓库含大体积资产或构建软链时代理无法修改任何文件；改为跳过超限与链接条目并标记 `partial`、通过告警告知模型与前端且恢复时不误删未纳入文件，兼顾可用性与可逆安全。
- 对所有非空字符串统一使用 `strip_leading_line_numbers` 处理 `edit_file`：可能静默破坏带竖线分隔的表格、Rust 闭包或配置文本的 `new_string` 写入，故将其收敛为严格连续递增且仅单侧命中的 `old_string` 容错，并强化模糊匹配定位提示。

## Consequences

- `429` 限流与纯思考断流场景下交互链路可按规范等待或自动恢复，同时严格杜绝已输出文本或工具调用后的重放风险；检查点存储体积受控于工作区预算上限，且支持跨重启向后读取旧版清单。
- 子 Agent 即使运行在自动批准模式下也无法通过命令工具落盘改写工作区或读取私有凭据与检查点存储。
- Windows PowerShell 5.1 命令失败码、原生命令退出码及 GBK/OEM 混合输出均可准确回传；多编码/CRLF 源文件经 `read_file`/`edit_file`/`write_file` 往返后不会损坏原有编码或行尾约定；`glob_files`/`grep_files` 自动跳过 `.gitignore` 产物目录（如构建与依赖输出）。

## Verification

- `npm run typecheck`
- `npm run lint`
- `$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\yachiyo-cargo-target"; cargo check --manifest-path src-tauri/Cargo.toml --tests --offline`
- `$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\yachiyo-cargo-target"; cargo test --manifest-path src-tauri/Cargo.toml --offline`
