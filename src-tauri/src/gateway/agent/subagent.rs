//! 子 Agent：主 Agent 通过 `task` 工具把独立的调查类子任务交给一个上下文隔离的子循环。
//! 子循环不带角色人设提示词，中间的大量读取与命令输出只留在子循环内，
//! 回填给主 Agent 的只有最终报告，主上下文与后续每一轮的输入 token 都因此保持精简。

use crate::gateway::agent::checkpoint::CheckpointStore;
use crate::gateway::agent::messages::AgentMessage;
use crate::gateway::agent::permission::ApprovalRegistry;
use crate::gateway::agent::runtime::{
    run_agent_loop_ext, AgentLoopConfig, EventSink, LoopEmit, LoopOutcome, TurnExecutor,
};
use crate::types::{ClientStreamEvent, TokenUsage};
use futures::future::BoxFuture;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

pub const SUBAGENT_TOOL: &str = "task";

/// 子任务轮次上限：调查类任务通常十几轮内收敛，上限兜住失控的费用
pub const SUBAGENT_MAX_TURNS: u32 = 30;

/// 子 Agent 可用的工具。文件写入留给掌握完整上下文的主 Agent；MCP 与桌面控制不下放，
/// 避免两个循环同时操作同一界面；`task` 不在其中，子 Agent 不能再派生子 Agent
const SUBAGENT_TOOL_NAMES: [&str; 9] = [
    "read_file",
    "list_directory",
    "glob",
    "grep",
    "git_status",
    "git_diff",
    "web_fetch",
    "web_search",
    "run_command",
];

pub fn is_subagent_allowed_tool(name: &str) -> bool {
    SUBAGENT_TOOL_NAMES.contains(&name)
}

/// 从主 Agent 本次实际下发的工具集中筛选：只读模式、联网开关等限制自动沿用
pub fn subagent_tools_schema(parent: &[serde_json::Value]) -> Vec<serde_json::Value> {
    parent
        .iter()
        .filter(|schema| {
            schema
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(|name| name.as_str())
                .is_some_and(|name| SUBAGENT_TOOL_NAMES.contains(&name))
        })
        .cloned()
        .collect()
}

fn strip_quotes_and_unescape(token: &str) -> String {
    let bytes = token.as_bytes();
    if bytes.len() >= 2 && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"') || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')) {
        token[1..token.len() - 1].to_string()
    } else {
        token.to_string()
    }
}

fn command_stem(token: &str) -> String {
    let clean = strip_quotes_and_unescape(token).to_ascii_lowercase();
    let base = clean.rsplit(['/', '\\']).next().unwrap_or(&clean);
    for ext in [".exe", ".com", ".bat", ".cmd"] {
        if let Some(stem) = base.strip_suffix(ext) {
            return stem.to_string();
        }
    }
    base.to_string()
}

/// 按引号/括号感知把命令拆成按语句分隔的词元序列；同时收集未加引号的重定向目标
fn split_subagent_segments(command: &str) -> (Vec<Vec<String>>, bool) {
    let mut segments: Vec<Vec<String>> = Vec::new();
    let mut current_seg: Vec<String> = Vec::new();
    let mut current_tok = String::new();
    let mut has_unsafe_redirect = false;

    let chars: Vec<char> = command.chars().collect();
    let mut i = 0usize;
    let mut quote: Option<char> = None;

    let flush_tok = |seg: &mut Vec<String>, tok: &mut String| {
        if !tok.is_empty() {
            seg.push(std::mem::take(tok));
        }
    };
    let flush_seg = |segs: &mut Vec<Vec<String>>, seg: &mut Vec<String>| {
        if !seg.is_empty() {
            segs.push(std::mem::take(seg));
        }
    };

    while i < chars.len() {
        let ch = chars[i];
        if let Some(q) = quote {
            current_tok.push(ch);
            if q == '"' && ch == '\\' && i + 1 < chars.len() {
                i += 1;
                current_tok.push(chars[i]);
            } else if ch == q {
                if q == '\'' && chars.get(i + 1) == Some(&'\'') {
                    i += 1;
                    current_tok.push(chars[i]);
                } else {
                    quote = None;
                }
            }
            i += 1;
            continue;
        }

        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                current_tok.push(ch);
                i += 1;
            }
            '`' => {
                if i + 1 < chars.len() {
                    i += 1;
                    current_tok.push(chars[i]);
                }
                i += 1;
            }
            ';' | '|' | '&' | '\n' | '\r' | '(' | ')' | '{' | '}' => {
                flush_tok(&mut current_seg, &mut current_tok);
                flush_seg(&mut segments, &mut current_seg);
                if (ch == '|' && chars.get(i + 1) == Some(&'|'))
                    || (ch == '&' && chars.get(i + 1) == Some(&'&'))
                {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '>' => {
                // 识别 2>&1 / 1>&2 / >&1 / >&2 与 >/dev/null 等无副作用重定向，其余输出重定向均判为不安全
                if matches!(current_tok.as_str(), "1" | "2" | "*" | "&") {
                    current_tok.clear();
                } else {
                    flush_tok(&mut current_seg, &mut current_tok);
                }
                let mut j = i + 1;
                if chars.get(j) == Some(&'>') {
                    j += 1;
                }
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                let mut target = String::new();
                if chars.get(j) == Some(&'&') && chars.get(j + 1) != Some(&'&') {
                    target.push('&');
                    j += 1;
                }
                while j < chars.len()
                    && !chars[j].is_whitespace()
                    && !matches!(chars[j], ';' | '|' | '&' | ')' | '}')
                {
                    target.push(chars[j]);
                    j += 1;
                }
                let target_lower = strip_quotes_and_unescape(&target).to_ascii_lowercase();
                let is_safe_dup = matches!(target_lower.as_str(), "&1" | "&2" | "/dev/null" | "nul" | "$null");
                if !is_safe_dup {
                    has_unsafe_redirect = true;
                }
                i = j;
            }
            c if c.is_whitespace() => {
                flush_tok(&mut current_seg, &mut current_tok);
                i += 1;
            }
            other => {
                current_tok.push(other);
                i += 1;
            }
        }
    }
    flush_tok(&mut current_seg, &mut current_tok);
    flush_seg(&mut segments, &mut current_seg);
    (segments, has_unsafe_redirect)
}

fn is_env_assignment(token: &str) -> bool {
    let clean = strip_quotes_and_unescape(token);
    if clean.starts_with("$env:") && clean.contains('=') {
        return true;
    }
    let Some((name, _)) = clean.split_once('=') else {
        return false;
    };
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// 子 Agent 执行层高危与写入命令拦截：防止子 Agent 在自动批准或确认模式下通过 `run_command` 篡改文件或宿主状态
pub fn validate_subagent_command(command: &str) -> Result<(), String> {
    validate_subagent_command_depth(command, 0)
}

fn validate_subagent_command_depth(command: &str, depth: u8) -> Result<(), String> {
    if depth > 4 {
        return Err("子 Agent 禁止深层嵌套脚本执行。".to_string());
    }
    if crate::tools::shell::is_dangerous_command(command) {
        return Err(format!(
            "子 Agent 安全边界拦截：命令 '{}' 包含高危或受保护路径操作，禁止在子任务中执行。",
            command
        ));
    }

    let (segments, has_unsafe_redirect) = split_subagent_segments(command);
    if has_unsafe_redirect {
        return Err("子 Agent 安全边界拦截：子任务为只读调研角色，禁止使用输出重定向写入文件。".to_string());
    }

    const MUTATING_VERBS: &[&str] = &[
        "rm", "rmdir", "unlink", "shred", "mv", "cp", "mkdir", "md", "touch", "truncate", "tee", "dd",
        "install", "ln", "mklink", "chmod", "chown", "chgrp", "attrib", "icacls", "takeown",
        "remove-item", "ri", "del", "erase", "rd", "move-item", "mi", "move", "copy-item", "cpi",
        "copy", "robocopy", "xcopy", "rename-item", "rni", "ren", "new-item", "ni", "set-content",
        "add-content", "ac", "clear-content", "clc", "out-file", "set-item", "si",
        "set-itemproperty", "new-itemproperty", "remove-itemproperty",
        "taskkill", "kill", "pkill", "killall", "stop-process", "stop-service", "start-service",
        "restart-service", "set-executionpolicy",
    ];

    for seg in segments {
        let mut idx = 0usize;
        while idx < seg.len() && is_env_assignment(&seg[idx]) {
            idx += 1;
        }
        if idx >= seg.len() {
            continue;
        }
        let args: Vec<String> = seg[idx..].iter().map(|t| strip_quotes_and_unescape(t)).collect();
        let verb = command_stem(&args[0]);
        let rest_lower: Vec<String> = args[1..].iter().map(|s| s.to_ascii_lowercase()).collect();

        // 嵌套 shell（如 cmd /c "..."、powershell -Command "..."、sh -c "..."）递归检查内联命令
        if matches!(verb.as_str(), "cmd" | "powershell" | "pwsh" | "sh" | "bash" | "zsh") {
            let mut pos = 1usize;
            while pos < args.len() {
                let flag = args[pos].to_ascii_lowercase();
                if matches!(flag.as_str(), "/c" | "/k" | "-c" | "-command") {
                    if pos + 1 < args.len() {
                        let inner = args[pos + 1..].join(" ");
                        validate_subagent_command_depth(&inner, depth + 1)?;
                    }
                    break;
                }
                pos += 1;
            }
        }

        if MUTATING_VERBS.contains(&verb.as_str()) {
            return Err(format!(
                "子 Agent 安全边界拦截：命令 '{}' 包含写入或破坏性动词 '{}'，子任务禁止执行。",
                command, verb
            ));
        }

        // PowerShell `sc` 是 Set-Content 别名；Windows `sc.exe` 控制服务（create/delete/config/start/stop）
        if verb == "sc" {
            let is_readonly_sc = rest_lower.first().is_some_and(|sub| {
                matches!(sub.as_str(), "query" | "queryex" | "qc" | "qdescription" | "qfailure")
            });
            if !is_readonly_sc {
                return Err(format!(
                    "子 Agent 安全边界拦截：禁止在子任务中执行服务/写入命令 '{}'。",
                    command
                ));
            }
        }

        // 就地编辑文本工具
        if matches!(verb.as_str(), "sed" | "perl")
            && rest_lower.iter().any(|a| a == "-i" || a.starts_with("-i") || a == "--in-place")
        {
            return Err(format!(
                "子 Agent 安全边界拦截：禁止在子任务中使用 '{}' 原地修改文件。",
                verb
            ));
        }

        // git 只放行只读查询子命令，拦截所有会改动仓库/工作区状态的子命令
        if verb == "git" {
            let mut j = 0usize;
            while j < rest_lower.len() {
                let tok = &rest_lower[j];
                if tok == "-c" || tok == "--git-dir" || tok == "--work-tree" {
                    j += 2;
                } else if tok.starts_with('-') {
                    j += 1;
                } else {
                    break;
                }
            }
            if let Some(sub) = rest_lower.get(j) {
                const MUTATING_GIT: &[&str] = &[
                    "add", "am", "apply", "bisect", "checkout", "cherry-pick", "clean", "clone",
                    "commit", "init", "merge", "mv", "pull", "push", "rebase", "reset", "restore",
                    "revert", "rm", "switch", "tag", "gc", "prune",
                ];
                if MUTATING_GIT.contains(&sub.as_str()) {
                    return Err(format!(
                        "子 Agent 安全边界拦截：禁止执行变更 Git 状态的命令 'git {}'。",
                        sub
                    ));
                }
                if sub == "stash"
                    && !rest_lower
                        .get(j + 1)
                        .is_some_and(|act| matches!(act.as_str(), "list" | "show"))
                {
                    return Err("子 Agent 安全边界拦截：禁止执行变更暂存区的 'git stash' 操作。".to_string());
                }
                if sub == "branch"
                    && rest_lower[j + 1..]
                        .iter()
                        .any(|a| matches!(a.as_str(), "-d" | "-m" | "-c" | "--delete" | "--move" | "--copy")
                            || args[1 + j + 1..].iter().any(|raw| matches!(raw.as_str(), "-D" | "-M" | "-C")))
                {
                    return Err("子 Agent 安全边界拦截：禁止修改或删除 Git 分支。".to_string());
                }
                if sub == "config" {
                    let has_write_flag = rest_lower[j + 1..].iter().any(|a| {
                        matches!(a.as_str(), "--add" | "--unset" | "--unset-all" | "--replace-all")
                    });
                    let positionals: Vec<&String> = rest_lower[j + 1..]
                        .iter()
                        .filter(|a| !a.starts_with('-'))
                        .collect();
                    if has_write_flag || positionals.len() >= 2 {
                        return Err("子 Agent 安全边界拦截：禁止修改 Git 配置。".to_string());
                    }
                }
            }
        }

        // 包管理器安装/卸载/发布
        if matches!(verb.as_str(), "npm" | "pnpm" | "yarn")
            && rest_lower.first().is_some_and(|sub| {
                matches!(
                    sub.as_str(),
                    "install" | "i" | "ci" | "add" | "remove" | "rm" | "uninstall" | "update" | "up" | "publish" | "link"
                )
            })
        {
            return Err(format!("子 Agent 安全边界拦截：禁止在子任务中安装或修改依赖 '{}'。", command));
        }
        if matches!(verb.as_str(), "pip" | "pip3")
            && rest_lower.first().is_some_and(|sub| matches!(sub.as_str(), "install" | "uninstall"))
        {
            return Err(format!("子 Agent 安全边界拦截：禁止在子任务中安装或卸载 Python 包 '{}'。", command));
        }
        if verb == "cargo"
            && rest_lower.first().is_some_and(|sub| matches!(sub.as_str(), "install" | "uninstall" | "add" | "remove" | "update"))
        {
            return Err(format!("子 Agent 安全边界拦截：禁止在子任务中修改 Cargo 依赖 '{}'。", command));
        }
        if matches!(verb.as_str(), "winget" | "choco" | "scoop" | "brew" | "apt" | "apt-get")
            && rest_lower.iter().any(|a| matches!(a.as_str(), "install" | "uninstall" | "remove" | "upgrade"))
        {
            return Err(format!("子 Agent 安全边界拦截：禁止在子任务中变更系统软件包 '{}'。", command));
        }

        // 注册表与账户修改
        if verb == "reg"
            && rest_lower.first().is_some_and(|sub| matches!(sub.as_str(), "add" | "delete" | "import" | "restore" | "copy" | "save"))
        {
            return Err("子 Agent 安全边界拦截：禁止修改 Windows 注册表。".to_string());
        }
        if verb == "net"
            && rest_lower.first().is_some_and(|sub| matches!(sub.as_str(), "user" | "localgroup" | "stop" | "start"))
        {
            return Err("子 Agent 安全边界拦截：禁止修改系统账户或服务状态。".to_string());
        }

        // 网络写操作或下载写盘
        if matches!(verb.as_str(), "curl" | "wget")
            && (rest_lower.iter().any(|a| matches!(a.as_str(), "-o" | "--output" | "-d" | "--data" | "--data-raw" | "--data-binary"))
                || args[1..].iter().any(|a| a == "-O")
                || rest_lower.windows(2).any(|w| matches!(w[0].as_str(), "-x" | "--request") && matches!(w[1].as_str(), "post" | "put" | "delete" | "patch")))
        {
            return Err("子 Agent 安全边界拦截：禁止在子任务中执行网络写入或下载落盘。".to_string());
        }
        if matches!(verb.as_str(), "invoke-webrequest" | "iwr" | "invoke-restmethod" | "irm")
            && (rest_lower.iter().any(|a| a == "-outfile")
                || rest_lower.windows(2).any(|w| w[0] == "-method" && matches!(w[1].as_str(), "post" | "put" | "delete" | "patch")))
        {
            return Err("子 Agent 安全边界拦截：禁止在子任务中执行网络写入或下载落盘。".to_string());
        }

        // 内联脚本显式文件写入特征
        if matches!(verb.as_str(), "python" | "python3" | "node" | "powershell" | "pwsh") {
            let joined = rest_lower.join(" ");
            if joined.contains("writefile")
                || joined.contains("appendfile")
                || joined.contains("write_text")
                || joined.contains("write_bytes")
                || joined.contains("rmsync")
                || joined.contains("unlinksync")
                || joined.contains("set-content")
                || joined.contains("out-file")
                || joined.contains("remove-item")
            {
                return Err("子 Agent 安全边界拦截：禁止通过内联脚本执行文件写入或删除操作。".to_string());
            }
        }
    }

    Ok(())
}

pub fn build_subagent_system_prompt(workspace_root: Option<&Path>) -> String {
    let workspace = match workspace_root {
        Some(root) => format!("当前项目根目录：{}（相对路径以此为基准）。", root.to_string_lossy()),
        None => "当前未选择项目：read_file / list_directory 需使用绝对路径，并可能需要用户在权限卡上批准。".to_string(),
    };
    format!(
        "你是主 Agent 派出的子 Agent，在用户本机上独立完成一项子任务，结果只交给主 Agent，不直接面向用户。\n\
规则：\n\
- 只围绕任务说明工作，自主组合工具完成，不要提问；信息不足时基于已查到的事实下结论并指出缺口。\n\
- 你不能修改文件。run_command 只用于查询系统信息、构建与测试，不得执行删除、移动、安装、写入等有副作用的命令。\n\
- 彼此独立的读取与检索在同一轮并行发起；大文件先用 grep 定位再读取相关片段，不要整份通读。\n\
- 结束时输出最终报告：先给结论，再列关键证据（文件路径与行号、命令输出要点、具体数据），2000 字以内；不复述中间过程，不做角色扮演。\n\
- 报告使用与任务说明相同的语言。\n\
{workspace}"
    )
}

/// 显式标注返回类型以切断「主循环 → 子 Agent → 主循环」的递归 Future 类型，
/// 否则编译器在推导 Send 时会陷入循环
fn run_nested_loop<'a>(
    messages: Vec<AgentMessage>,
    tools_schema: Vec<serde_json::Value>,
    config: AgentLoopConfig,
    executor: &'a dyn TurnExecutor,
    gate: &'a ApprovalRegistry,
    checkpoint: &'a mut Option<CheckpointStore>,
    cancelled: &'a AtomicBool,
    sink: &'a EventSink,
    workspace_root: Option<&'a Path>,
    http_client: &'a reqwest::Client,
) -> BoxFuture<'a, Result<LoopOutcome, String>> {
    Box::pin(run_agent_loop_ext(
        messages,
        tools_schema,
        config,
        executor,
        gate,
        checkpoint,
        cancelled,
        sink,
        workspace_root,
        http_client,
        None,
    ))
}

/// 运行一个子任务，返回（回填给主 Agent 的报告，子任务消耗的用量）
#[allow(clippy::too_many_arguments)]
pub async fn run_subagent(
    arguments: &serde_json::Value,
    parent_tools: &[serde_json::Value],
    executor: &dyn TurnExecutor,
    config: &AgentLoopConfig,
    gate: &ApprovalRegistry,
    checkpoint: &mut Option<CheckpointStore>,
    cancelled: &AtomicBool,
    sink: &EventSink,
    workspace_root: Option<&Path>,
    http_client: &reqwest::Client,
) -> Result<(String, TokenUsage), String> {
    let prompt = arguments
        .get("prompt")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or("缺少 prompt 参数：请写清子任务的目标、范围与期望的报告内容")?;
    let tools_schema = subagent_tools_schema(parent_tools);
    let child = executor
        .fork(build_subagent_system_prompt(workspace_root), tools_schema.clone())
        .ok_or("当前模型通道不支持子 Agent，请直接使用工具完成该任务")?;

    // 子循环的正文与工具步骤不进入前端消息，否则会被当作主 Agent 的工具调用写进历史、
    // 抵消上下文隔离的意义；只转发权限审批（用户必须能看到并批准）与心跳
    let report = Arc::new(Mutex::new(String::new()));
    let tool_names: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let parent_sink = Arc::clone(sink);
    let report_sink = Arc::clone(&report);
    let names_sink = Arc::clone(&tool_names);
    let child_sink: EventSink = Arc::new(move |emit| match emit {
        // 每轮开始清空，最终保留的是最后一轮（不再调用工具的那一轮）的正文
        LoopEmit::Event(ClientStreamEvent::Turn { .. }) => report_sink.lock().unwrap().clear(),
        LoopEmit::Event(ClientStreamEvent::Delta { text }) => report_sink.lock().unwrap().push_str(&text),
        LoopEmit::Event(ClientStreamEvent::ToolCall { name, .. }) => names_sink.lock().unwrap().push(name),
        LoopEmit::Event(event @ (ClientStreamEvent::PermissionRequest { .. } | ClientStreamEvent::PermissionResolved { .. })) => {
            parent_sink(LoopEmit::Event(event));
        }
        LoopEmit::Ping => parent_sink(LoopEmit::Ping),
        LoopEmit::Event(_) => {}
    });

    // 子循环沿用运行编号与进程表：子任务的审批属于同一运行，命令同样可查询与停止，并强制启用子 Agent 执行边界
    let child_config = AgentLoopConfig {
        max_turns: Some(SUBAGENT_MAX_TURNS),
        is_subagent: true,
        control_gate: None,
        ..config.clone()
    };
    let outcome = run_nested_loop(
        vec![AgentMessage::User { text: prompt.to_string(), image_data_url: None }],
        tools_schema,
        child_config,
        child.as_ref(),
        gate,
        checkpoint,
        cancelled,
        &child_sink,
        workspace_root,
        http_client,
    )
    .await?;

    let (usage, stop_note) = match outcome {
        LoopOutcome::Completed { usage } => (usage, None),
        LoopOutcome::MaxTurnsReached { usage } => (usage, Some("子任务达到轮次上限，以下为截至目前的结果")),
        LoopOutcome::LoopDetected { usage } => (usage, Some("子任务陷入重复操作被提前结束，以下为截至目前的结果")),
        LoopOutcome::Truncated { usage } => (usage, Some("子任务输出被截断，以下为截至目前的结果")),
        LoopOutcome::ContextOverflow { usage } => (usage, Some("子任务上下文超出模型窗口被停止，以下为截至目前的结果")),
        LoopOutcome::Cancelled { .. } => return Err("子任务已取消".to_string()),
    };
    let report = report.lock().unwrap().trim().to_string();
    let tool_names = tool_names.lock().unwrap();
    let mut output = String::new();
    if let Some(note) = stop_note {
        output.push_str(&format!("[{note}]\n"));
    }
    output.push_str(if report.is_empty() { "（子 Agent 没有给出文字报告）" } else { &report });
    output.push_str(&format!("\n\n[子 Agent 共调用 {} 次工具{}]", tool_names.len(), summarize_tools(&tool_names)));
    Ok((output, usage))
}

/// 「read_file×3、grep×2」形式的工具使用摘要，让主 Agent 与用户知道报告的证据来源
fn summarize_tools(names: &[String]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for name in names {
        match counts.iter_mut().find(|(existing, _)| *existing == name.as_str()) {
            Some((_, count)) => *count += 1,
            None => counts.push((name.as_str(), 1)),
        }
    }
    if counts.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = counts.iter().map(|(name, count)| format!("{name}×{count}")).collect();
    format!("：{}", parts.join("、"))
}
