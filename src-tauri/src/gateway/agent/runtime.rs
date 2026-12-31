use crate::crypto::keys::KeyStore;
use crate::gateway::agent::changes::{changed_paths, fingerprint, read_before_write, tool_target, ChangeLedger, Fingerprint};
use crate::gateway::agent::checkpoint::CheckpointStore;
use crate::gateway::providers::compat_vendor::CompatVendor;
use crate::gateway::agent::loop_guard::{
    RepetitionDetector, ToolLoopDetector, ToolLoopVerdict, DONE_REASON_LOOP_DETECTED, REPETITION_LOOP_DETECTED,
};
use crate::gateway::agent::messages::{history_to_agent_messages, AgentMessage};
use crate::gateway::agent::permission::{approval_key, ApprovalRegistry, ApprovalRuleMeta, ApprovalScope};
use crate::gateway::agent::context_budget::{compact_to_budget, estimate_messages, estimate_tokens, CallOutcome, ContextBudget, RunProgress};
use crate::gateway::agent::delivery_check::{DeliveryCheck, DeliveryReminder};
use crate::gateway::agent::run_records::RunEndStatus;
use crate::gateway::agent::run_registry::{
    approval_request_id, generate_run_id, RunInfo, RunRegistry, RunStatus, Supplement, SupplementQueue,
};
use crate::tools::process::{clamp_timeout, execute_command, format_for_model, CommandControl, CommandOutcome, OutputStream, ProcessTable};
use crate::gateway::agent::subagent::{run_subagent, SUBAGENT_TOOL};
use crate::gateway::agent::pruner::{
    compact_agent_messages, DEFAULT_PRUNE_HEAD_CHARS, DEFAULT_PRUNE_TAIL_CHARS,
    DEFAULT_PRUNE_THRESHOLD_CHARS,
};
use crate::gateway::prompt::{build_agent_system_prompt, build_time_note};
use crate::gateway::providers::registry::get_provider_config;
use crate::gateway::stream::encode_client_event;
use crate::tools::{
    authorize_tool, execute_tool_with_context, preview_command_output, preview_tool_output, process_tool_output, tool_risk,
    file_write_root, is_unbound_file_read, working_root, FsObservationTracker, ToolAuthorization, ToolRisk, WorkspaceManager,
};
use crate::types::{
    ChatLocale,
    AgentExecutionMode, ClientChatRequest, ClientStreamEvent, PendingOperation, PermissionOutcome, ProviderId, TokenUsage,
    ToolInvocation, UnknownOperation,
};

use async_stream::stream;
use futures::Stream;
use futures_util::StreamExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub type EventSink = Arc<dyn Fn(LoopEmit) + Send + Sync>;

pub enum LoopEmit {
    Event(ClientStreamEvent),
    Ping,
}

#[derive(Debug, Clone)]
pub struct AgentLoopConfig {
    /// 轮次上限；None 表示不限，运行由模型自行结束或循环检测叫停
    pub max_turns: Option<u32>,
    pub permission_timeout_secs: u64,
    pub execution_mode: AgentExecutionMode,
    /// 运行编号：审批编号以它为前缀，只对所属运行有效；缺省时取检查点的运行编号
    pub run_id: Option<String>,
    /// 所属会话编号：用于隔离纯内存的本会话授权，缺省时归入进程级默认会话桶
    pub conversation_id: Option<String>,
    /// 运行内的受管命令表，供查询与单独停止；缺省时命令不登记
    pub processes: Option<Arc<ProcessTable>>,
    /// 工作区写入锁：同一项目中的运行轮流执行有副作用的工具
    pub workspace_lock: Option<Arc<tokio::sync::Mutex<()>>>,
    /// 运行改动账本：记录本次运行改动的文件与改动前后的版本
    pub ledger: Option<Arc<std::sync::Mutex<ChangeLedger>>>,
    /// 用户在运行中追加的要求；每次调用模型前送达，缺省时不接受补充
    pub supplements: Option<Arc<SupplementQueue>>,
    /// 本次运行消息的上下文预算；超出时折叠较早的轮次，缺省时不做预算
    pub context_budget: Option<ContextBudget>,
    /// 交付前执行反馈的语言
    pub locale: ChatLocale,
    /// 当前是否处于子 Agent 只读边界内运行；启用后在执行层拦截写类工具与高危/写入命令
    pub is_subagent: bool,
    /// 可选桌面操控物理刹车与接管状态机（仅主 Agent 在桌面环境注入）
    pub control_gate: Option<Arc<crate::computer::ControlGate>>,
}

impl Default for AgentLoopConfig {
    fn default() -> Self {
        Self {
            max_turns: None,
            permission_timeout_secs: 300,
            execution_mode: AgentExecutionMode::Confirm,
            run_id: None,
            conversation_id: None,
            processes: None,
            workspace_lock: None,
            ledger: None,
            supplements: None,
            context_budget: None,
            locale: ChatLocale::ZhCn,
            is_subagent: false,
            control_gate: None,
        }
    }
}

pub struct TurnOutcome {
    pub text: String,
    /// 本轮思维链原文，随 assistant 消息回传给需要 reasoning replay 的 provider
    pub reasoning: String,
    pub tool_calls: Vec<ToolInvocation>,
    pub usage: Option<TokenUsage>,
    /// 本轮厂商原生输出，随 assistant 消息原样回传（见 `AgentMessage::Assistant::native`）
    pub native: Vec<serde_json::Value>,
}

/// 携带工具参数解析错误索引的执行结果，防止非法 JSON 静默变成 `{}` 后触达实际工具执行器
pub struct CheckedTurnOutcome {
    pub outcome: TurnOutcome,
    pub tool_errors: std::collections::HashMap<usize, String>,
}

pub trait TurnExecutor: Send + Sync {
    fn execute(
        &self,
        messages: &[AgentMessage],
        sink: &EventSink,
    ) -> futures::future::BoxFuture<'_, Result<TurnOutcome, String>>;

    fn execute_checked(
        &self,
        messages: &[AgentMessage],
        sink: &EventSink,
    ) -> futures::future::BoxFuture<'_, Result<CheckedTurnOutcome, String>> {
        let fut = self.execute(messages, sink);
        Box::pin(async move {
            Ok(CheckedTurnOutcome {
                outcome: fut.await?,
                tool_errors: std::collections::HashMap::new(),
            })
        })
    }

    /// 以独立的系统提示词与工具集派生同一模型通道的执行器，供子 Agent 使用；不支持时返回 None
    fn fork(&self, _system_prompt: String, _tools_schema: Vec<serde_json::Value>) -> Option<Box<dyn TurnExecutor>> {
        None
    }
}

#[derive(Debug)]
pub enum LoopOutcome {
    Completed { usage: TokenUsage },
    MaxTurnsReached { usage: TokenUsage },
    /// 检测到没有进展的工具循环或输出复读，提前结束
    LoopDetected { usage: TokenUsage },
    /// 某一轮输出因输出 token 预算耗尽被截断，提前结束并如实告知，而不是当作正常完成
    Truncated { usage: TokenUsage },
    /// 已取消；unknown 为收尾期间未能确认结果的外部操作
    Cancelled { unknown: Vec<UnknownOperation> },
    /// 折叠到不能再折叠，消息仍超出模型窗口：如实停止，不让上游报错或静默截断
    ContextOverflow { usage: TokenUsage },
}

fn accumulate_usage(acc: &mut TokenUsage, inc: &Option<TokenUsage>) {
    if let Some(u) = inc {
        // 提示词与缓存都反映最近一轮请求的上下文，三者一起取自同一轮，命中率才可比
        if u.prompt_tokens.is_some() {
            acc.prompt_tokens = u.prompt_tokens;
            acc.cache_read_tokens = u.cache_read_tokens;
            acc.cache_write_tokens = u.cache_write_tokens;
        }
        if let Some(c) = u.completion_tokens {
            acc.completion_tokens = Some(acc.completion_tokens.unwrap_or(0) + c);
        }
        if let Some(t) = u.total_tokens {
            acc.total_tokens = Some(acc.total_tokens.unwrap_or(0) + t);
        }
    }
}

/// 执行器在本轮输出被输出预算截断时返回的错误标记，循环据此以“已截断”结束
pub const OUTPUT_TRUNCATED: &str = "agent-output-truncated";

/// 所选思考档位被上游拒绝、已去掉强度字段重发时下发的提示码（与前端 chat-client 的契约）
pub const NOTICE_REASONING_EFFORT_REJECTED: &str = "REASONING_EFFORT_REJECTED";

/// 取消标志的轮询周期：足够及时地断开上游，又不至于空转占用 CPU
const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(200);

fn is_cancelled_or_stopped(
    cancelled: &AtomicBool,
    control_gate: Option<&crate::computer::ControlGate>,
) -> bool {
    cancelled.load(Ordering::Relaxed)
        || control_gate.is_some_and(crate::computer::ControlGate::is_emergency_stopped)
}

async fn wait_cancelled(cancelled: &AtomicBool) {
    while !cancelled.load(Ordering::Relaxed) {
        tokio::time::sleep(CANCEL_POLL_INTERVAL).await;
    }
}

async fn wait_cancelled_or_stopped(
    cancelled: &AtomicBool,
    control_gate: Option<&crate::computer::ControlGate>,
) {
    while !is_cancelled_or_stopped(cancelled, control_gate) {
        tokio::time::sleep(CANCEL_POLL_INTERVAL).await;
    }
}

/// 在等待人工审批或人工介入协助期间保持 SSE 心跳并感知急停/取消信号
async fn wait_permission_decision(
    gate: &ApprovalRegistry,
    request_id: &str,
    timeout_secs: u64,
    cancelled: &AtomicBool,
    control_gate: Option<&crate::computer::ControlGate>,
    sink: &EventSink,
    mut rx: tokio::sync::oneshot::Receiver<crate::gateway::agent::permission::ApprovalDecision>,
) -> Result<(Option<crate::gateway::agent::permission::ApprovalDecision>, PermissionOutcome), LoopOutcome> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    let mut last_ping = Instant::now();
    let decision = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break None;
        }
        tokio::select! {
            decided = &mut rx => break decided.ok(),
            _ = tokio::time::sleep(remaining) => break None,
            _ = tokio::time::sleep(Duration::from_millis(250)) => {
                if is_cancelled_or_stopped(cancelled, control_gate) {
                    gate.cancel(request_id);
                    return Err(LoopOutcome::Cancelled { unknown: Vec::new() });
                }
                if last_ping.elapsed() >= Duration::from_secs(5) {
                    sink(LoopEmit::Ping);
                    last_ping = Instant::now();
                }
            }
        }
    };
    gate.cancel(request_id);
    if is_cancelled_or_stopped(cancelled, control_gate) {
        return Err(LoopOutcome::Cancelled { unknown: Vec::new() });
    }
    let reason = match decision {
        None => PermissionOutcome::Timeout,
        Some(d) if d.approved => PermissionOutcome::Approved,
        Some(_) => PermissionOutcome::Denied,
    };
    Ok((decision, reason))
}

/// 挂起当前桌面操控动作直到物理接管/协助暂停恢复；等待期间持续发送心跳保持 SSE 存活
async fn wait_control_gate_ready(
    control_gate: &crate::computer::ControlGate,
    cancelled: &AtomicBool,
    sink: &EventSink,
) -> Result<(), String> {
    let mut last_ping = Instant::now();
    loop {
        let wait_fut = control_gate.wait_until_ready(cancelled);
        tokio::pin!(wait_fut);
        tokio::select! {
            res = &mut wait_fut => return res,
            _ = tokio::time::sleep(Duration::from_secs(5)) => {
                if last_ping.elapsed() >= Duration::from_secs(5) {
                    sink(LoopEmit::Ping);
                    last_ping = Instant::now();
                }
            }
        }
    }
}

/// UIPI 高权限边界或画面停滞熔断触发人工协助确认，允许用户从主窗口卡片或 HUD 继续/中止
#[allow(clippy::too_many_arguments)]
async fn await_human_assist(
    gate: &ApprovalRegistry,
    control_gate: Option<&crate::computer::ControlGate>,
    run_id: &str,
    assist_seq: &mut u32,
    call: &ToolInvocation,
    kind: crate::computer::AssistPauseKind,
    reason: crate::computer::risk::ComputerRiskReason,
    action_summary: &str,
    window_title: Option<String>,
    detail: &str,
    session_auto_enabled: bool,
    timeout_secs: u64,
    cancelled: &AtomicBool,
    sink: &EventSink,
) -> Result<bool, LoopOutcome> {
    *assist_seq += 1;
    let request_id = format!("{run_id}-{}-assist-{assist_seq}", call.id);
    let rx = gate.register(&request_id);
    if let Some(cg) = control_gate {
        cg.trigger_assist_pause(kind, detail.to_string(), Some(request_id.clone()));
    }
    let meta = crate::computer::risk::assist_permission_meta(
        reason,
        action_summary.to_string(),
        window_title,
        detail.to_string(),
        session_auto_enabled,
    );
    sink(LoopEmit::Event(ClientStreamEvent::PermissionRequest {
        request_id: request_id.clone(),
        tool_name: call.name.clone(),
        arguments: call.arguments.clone(),
        call_id: call.id.clone(),
        meta: serde_json::to_value(&meta).ok(),
    }));

    let wait_res = wait_permission_decision(
        gate,
        &request_id,
        timeout_secs,
        cancelled,
        control_gate,
        sink,
        rx,
    )
    .await;

    if let Some(cg) = control_gate {
        cg.clear_assist_pause();
    }

    let (decision, outcome_reason) = wait_res?;
    let approved = decision.as_ref().is_some_and(|d| d.approved);
    sink(LoopEmit::Event(ClientStreamEvent::PermissionResolved {
        request_id,
        approved,
        reason: outcome_reason,
    }));
    Ok(approved)
}

#[allow(clippy::too_many_arguments)]
async fn handle_computer_tool_post_exec(
    call: &ToolInvocation,
    output: String,
    is_error: bool,
    action_summary: &str,
    window_title: Option<String>,
    session_auto_enabled: bool,
    latest_snapshot: Option<crate::computer::vision::CaptureSnapshot>,
    stall_tracker: &mut crate::computer::risk::VisualStallTracker,
    gate: &ApprovalRegistry,
    control_gate: Option<&crate::computer::ControlGate>,
    run_id: &str,
    assist_seq: &mut u32,
    timeout_secs: u64,
    cancelled: &AtomicBool,
    sink: &EventSink,
) -> Result<(String, bool), LoopOutcome> {
    if is_error && output.starts_with(crate::computer::UIPI_BLOCKED_PREFIX) {
        let detail = output
            .trim_start_matches(crate::computer::UIPI_BLOCKED_PREFIX)
            .trim();
        let continued = await_human_assist(
            gate,
            control_gate,
            run_id,
            assist_seq,
            call,
            crate::computer::AssistPauseKind::Uipi,
            crate::computer::risk::ComputerRiskReason::UipiBlocked,
            action_summary,
            window_title,
            detail,
            session_auto_enabled,
            timeout_secs,
            cancelled,
            sink,
        )
        .await?;
        stall_tracker.reset_after_assist();
        if continued {
            return Ok((
                format!(
                    "{output}\n[用户已协助处理高权限窗口限制并选择继续。请先调用 look 重新观察当前桌面状态后再决定下一步。]"
                ),
                false,
            ));
        }
        return Ok((
            format!("{output}\n[用户已中止本次高权限协助，请停止继续操控桌面并向用户汇报现状。]"),
            true,
        ));
    }

    if is_error {
        return Ok((output, true));
    }

    let verdict = if crate::computer::risk::strip_windows_mcp_prefix(&call.name) == Some("look") {
        match latest_snapshot {
            Some(snap) => match snap.fingerprint {
                Some(fp) => {
                    let region = crate::computer::vision::ScreenRect {
                        left: snap.mapping.left,
                        top: snap.mapping.top,
                        right: snap.mapping.left + snap.mapping.width as i32,
                        bottom: snap.mapping.top + snap.mapping.height as i32,
                    };
                    stall_tracker.record_look(fp, snap.target_hwnd, region)
                }
                None => crate::computer::risk::StallVerdict::Ok,
            },
            None => crate::computer::risk::StallVerdict::Ok,
        }
    } else {
        stall_tracker.record_mutating_action(&call.name)
    };

    if let crate::computer::risk::StallVerdict::Stalled { detail, .. } = verdict {
        let continued = await_human_assist(
            gate,
            control_gate,
            run_id,
            assist_seq,
            call,
            crate::computer::AssistPauseKind::Stalled,
            crate::computer::risk::ComputerRiskReason::VisualStall,
            action_summary,
            window_title,
            &detail,
            session_auto_enabled,
            timeout_secs,
            cancelled,
            sink,
        )
        .await?;
        stall_tracker.reset_after_assist();
        if continued {
            return Ok((
                format!(
                    "{output}\n[安全熔断提示：{detail}。用户已检查并选择继续，请先观察页面最新状态或换用其他方式操作。]"
                ),
                false,
            ));
        }
        return Ok((
            format!("{output}\n[安全熔断中止：{detail}。用户已选择停止桌面控制，请结束当前尝试并说明阻塞原因。]"),
            true,
        ));
    }

    Ok((output, false))
}

/// 工具被用户拒绝时回填给模型的说明
const DENIED_TOOL_RESULT: &str = "用户拒绝了本次操作。不要立即重试同一动作；请改用其他方案，或向用户说明需要该操作的理由。";

/// 取消后等待 MCP 调用返回的时长：外部副作用无法撤回，超时后只能如实标记结果未知
const MCP_CANCEL_GRACE: Duration = Duration::from_secs(10);

fn cancelled_outcome() -> Result<LoopOutcome, String> {
    Ok(LoopOutcome::Cancelled { unknown: Vec::new() })
}

/// 获取工作区写入锁；需要等待时告知界面在等哪个工具，等待期间被取消则返回 None
async fn acquire_write_lock(
    lock: &Arc<tokio::sync::Mutex<()>>,
    cancelled: &AtomicBool,
    sink: &EventSink,
    run_id: &str,
    call: &ToolInvocation,
) -> Option<tokio::sync::OwnedMutexGuard<()>> {
    if let Ok(guard) = Arc::clone(lock).try_lock_owned() {
        return Some(guard);
    }
    sink(LoopEmit::Event(ClientStreamEvent::RunStatus {
        run_id: run_id.to_string(),
        status: RunStatus::WaitingForWorkspace,
        pending: vec![PendingOperation {
            call_id: call.id.clone(),
            name: call.name.clone(),
            detail: "等待同一项目中的其他任务完成写入".to_string(),
        }],
    }));
    let guard = tokio::select! {
        guard = Arc::clone(lock).lock_owned() => Some(guard),
        _ = wait_cancelled(cancelled) => None,
    };
    if guard.is_some() {
        sink(LoopEmit::Event(ClientStreamEvent::RunStatus { run_id: run_id.to_string(), status: RunStatus::Running, pending: Vec::new() }));
    }
    guard
}

/// 执行前为改动账本准备的信息：文件工具记录写前内容，其余工具记录文件指纹
enum ChangeProbe {
    FileTool { target: String, baseline: Result<Option<Vec<u8>>, String> },
    Observed(Result<Fingerprint, String>),
}

fn probe_changes(root: &Path, call: &ToolInvocation) -> ChangeProbe {
    if matches!(call.name.as_str(), "write_file" | "edit_file") {
        if let Some(target) = tool_target(root, &call.arguments) {
            let baseline = read_before_write(root, &target);
            return ChangeProbe::FileTool { target, baseline };
        }
    }
    ChangeProbe::Observed(fingerprint(root))
}

/// 工具执行后把改动写入账本；失败时返回原因，由调用方附在工具结果里而不是静默丢弃
fn record_changes(
    ledger: &std::sync::Mutex<ChangeLedger>,
    root: &Path,
    call: &ToolInvocation,
    probe: ChangeProbe,
    failed: bool,
    checkpoint: Option<&CheckpointStore>,
) -> Result<(), String> {
    let mut ledger = ledger.lock().map_err(|_| "改动账本不可用".to_string())?;
    match probe {
        ChangeProbe::FileTool { target, baseline } => {
            if failed {
                return Ok(());
            }
            ledger.record_file_tool(&target, baseline?.as_deref(), &call.id)
        }
        ChangeProbe::Observed(before) => {
            let changed = changed_paths(&before?, &fingerprint(root)?);
            if changed.is_empty() {
                return Ok(());
            }
            let turn_checkpoint = checkpoint.and_then(|store| store.entries().last().map(|entry| (store, entry.id.as_str())));
            ledger.record_observed(&changed, turn_checkpoint, &call.id)
        }
    }
}

pub async fn run_agent_loop(
    messages: Vec<AgentMessage>,
    tools_schema: Vec<serde_json::Value>,
    config: AgentLoopConfig,
    executor: &dyn TurnExecutor,
    gate: &ApprovalRegistry,
    checkpoint: &mut Option<CheckpointStore>,
    cancelled: &AtomicBool,
    sink: &EventSink,
    workspace_root: Option<&Path>,
    http_client: &reqwest::Client,
) -> Result<LoopOutcome, String> {
    run_agent_loop_ext(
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
    )
    .await
}

pub async fn run_agent_loop_ext(
    mut messages: Vec<AgentMessage>,
    // 发给模型的 schema 由执行器自带；循环内核只用它为子 Agent 筛选可下放的工具
    tools_schema: Vec<serde_json::Value>,
    config: AgentLoopConfig,
    executor: &dyn TurnExecutor,
    gate: &ApprovalRegistry,
    checkpoint: &mut Option<CheckpointStore>,
    cancelled: &AtomicBool,
    sink: &EventSink,
    workspace_root: Option<&Path>,
    http_client: &reqwest::Client,
    mcp_manager: Option<&Arc<crate::mcp::McpManager>>,
) -> Result<LoopOutcome, String> {
    let mut usage = TokenUsage::default();
    let fs_tracker = FsObservationTracker::new();
    let run_id = config
        .run_id
        .clone()
        .or_else(|| checkpoint.as_ref().map(|c| c.run_id().to_string()))
        .unwrap_or_else(generate_run_id);

    let mut loop_detector = ToolLoopDetector::default();
    // 本次运行从最后一条用户消息开始；之前的对话历史由客户端按自己的预算裁剪
    let run_start = messages.iter().rposition(|message| matches!(message, AgentMessage::User { .. })).unwrap_or(0);
    let goal = match messages.get(run_start) {
        Some(AgentMessage::User { text, .. }) => text.clone(),
        _ => String::new(),
    };
    let mut progress = RunProgress::default();
    let mut delivery = DeliveryCheck::default();
    let mut stall_tracker = crate::computer::risk::VisualStallTracker::new();
    let mut assist_seq: u32 = 0;
    if let Some(cg) = config.control_gate.as_deref() {
        cg.clear_emergency_stop();
        let auto = gate.is_allowed_for(
            config.conversation_id.as_deref(),
            crate::computer::risk::DESKTOP_MEDIUM_AUTO_KEY,
        );
        cg.set_run_context(config.conversation_id.clone(), auto);
    }
    let mut turn: u32 = 0;
    loop {
        turn += 1;
        if config.max_turns.is_some_and(|max| turn > max) {
            return Ok(LoopOutcome::MaxTurnsReached { usage });
        }
        let mut turn_checkpoint_created = false;
        if is_cancelled_or_stopped(cancelled, config.control_gate.as_deref()) {
            return cancelled_outcome();
        }
        if let Some(queue) = config.supplements.as_deref() {
            deliver_supplements(&mut messages, queue.drain(), &run_id, sink, &mut progress);
        }
        if let Some(budget) = config.context_budget {
            let measure = |candidate: &[AgentMessage]| {
                let mut sent = candidate.to_vec();
                compact_agent_messages(&mut sent, DEFAULT_PRUNE_THRESHOLD_CHARS, DEFAULT_PRUNE_HEAD_CHARS, DEFAULT_PRUNE_TAIL_CHARS);
                estimate_messages(&sent)
            };
            match compact_to_budget(&mut messages, run_start, &goal, &mut progress, budget, measure) {
                Ok(Some(compaction)) => sink(LoopEmit::Event(ClientStreamEvent::RunNote {
                    kind: RUN_NOTE_CONTEXT_COMPACTED.to_string(),
                    detail: serde_json::json!({
                        "foldedTurns": compaction.folded_turns,
                        "totalFoldedTurns": progress.folded_turns(),
                        "beforeTokens": compaction.before_tokens,
                        "afterTokens": compaction.after_tokens,
                        "budgetTokens": budget.input_tokens,
                    }),
                })),
                Ok(None) => {}
                Err(overflow) => {
                    sink(LoopEmit::Event(ClientStreamEvent::RunNote {
                        kind: RUN_NOTE_CONTEXT_OVERFLOW.to_string(),
                        detail: serde_json::json!({ "tokens": overflow.tokens, "budgetTokens": overflow.budget }),
                    }));
                    return Ok(LoopOutcome::ContextOverflow { usage });
                }
            }
        }
        sink(LoopEmit::Event(ClientStreamEvent::Turn { index: turn, usage: None }));

        let folded = compact_agent_messages(
            &mut messages,
            DEFAULT_PRUNE_THRESHOLD_CHARS,
            DEFAULT_PRUNE_HEAD_CHARS,
            DEFAULT_PRUNE_TAIL_CHARS,
        );
        if folded > 0 {
            tracing::info!(turn, folded, "上下文越过高水位，已折叠早期只读工具结果");
        }
        // 用户停止时丢弃进行中的上游请求 Future 即断开 HTTP 连接，厂商随之停止生成与计费，
        // 而不是等这一轮（可能是长时间思考或数万 token 的输出）完整跑完
        let checked = tokio::select! {
            outcome = executor.execute_checked(&messages, sink) => outcome,
            _ = wait_cancelled(cancelled) => return cancelled_outcome(),
        };
        let CheckedTurnOutcome { outcome, tool_errors } = match checked {
            Err(error) if error == REPETITION_LOOP_DETECTED => return Ok(LoopOutcome::LoopDetected { usage }),
            Err(error) if error == OUTPUT_TRUNCATED => return Ok(LoopOutcome::Truncated { usage }),
            other => other?,
        };
        accumulate_usage(&mut usage, &outcome.usage);
        if let Some(turn_usage) = &outcome.usage {
            tracing::info!(
                turn,
                prompt_tokens = ?turn_usage.prompt_tokens,
                cache_read_tokens = ?turn_usage.cache_read_tokens,
                cache_write_tokens = ?turn_usage.cache_write_tokens,
                "Agent 轮次用量"
            );
        }

        if outcome.tool_calls.is_empty() {
            // 交付前检查执行记录：修改了代码却没验证，或最近一次验证失败，提醒一次后继续
            if let Some(reminder) = delivery.before_finish() {
                sink(LoopEmit::Event(ClientStreamEvent::RunNote {
                    kind: RUN_NOTE_VERIFICATION_REMINDER.to_string(),
                    detail: match &reminder {
                        DeliveryReminder::NotVerified { files } => serde_json::json!({ "reason": reminder.kind(), "files": files }),
                        DeliveryReminder::VerificationFailed { command } => serde_json::json!({ "reason": reminder.kind(), "command": command }),
                    },
                }));
                messages.push(AgentMessage::Assistant {
                    text: outcome.text.clone(),
                    reasoning: outcome.reasoning.clone(),
                    tool_calls: Vec::new(),
                    native: outcome.native.clone(),
                });
                messages.push(AgentMessage::User { text: reminder.message(config.locale == ChatLocale::JaJp), image_data_url: None });
                continue;
            }
            // 模型给出最终回复时仍有未送达的补充要求：保留这轮回复，带着补充继续下一轮
            if config.supplements.as_deref().is_none_or(SupplementQueue::close_if_empty) {
                return Ok(LoopOutcome::Completed { usage });
            }
            messages.push(AgentMessage::Assistant {
                text: outcome.text.clone(),
                reasoning: outcome.reasoning.clone(),
                tool_calls: Vec::new(),
                native: outcome.native.clone(),
            });
            continue;
        }

        messages.push(AgentMessage::Assistant {
            text: outcome.text.clone(),
            reasoning: outcome.reasoning.clone(),
            tool_calls: outcome.tool_calls.clone(),
            native: outcome.native.clone(),
        });

        let mut turn_outputs: Vec<String> = Vec::with_capacity(outcome.tool_calls.len());
        // look 截图：工具结果只回填文字，图片在本轮工具结果之后作为一条带图消息交给模型
        let mut turn_image: Option<String> = None;
        let mut screens = Vec::new();
        let mut succeeded = true;
        let spill_root = if config.execution_mode == AgentExecutionMode::Readonly { None } else { workspace_root };
        let mut record_result = |call: &ToolInvocation, output: String, is_error: bool, duration_ms: u64, command: Option<&CommandOutcome>| {
            let declined = output == DENIED_TOOL_RESULT;
            // 失败命令的输出同样可能很长，统一按上限落盘，避免撑爆上下文
            let model_output = process_tool_output(&call.name, &output, spill_root);
            sink(LoopEmit::Event(ClientStreamEvent::ToolResult {
                id: call.id.clone(),
                name: call.name.clone(),
                output: if command.is_some() { preview_command_output(&model_output) } else { preview_tool_output(&model_output) },
                is_error,
                duration_ms,
                command: command.and_then(|outcome| serde_json::to_value(outcome).ok()),
                declined,
            }));
            let result = if declined { CallOutcome::Declined } else if is_error { CallOutcome::Failed } else { CallOutcome::Succeeded };
            progress.record_result(&call.id, result, &model_output);
            delivery.observe(call, is_error, command);
            succeeded &= !is_error;
            turn_outputs.push(model_output.clone());
            messages.push(AgentMessage::ToolResult {
                tool_call_id: call.id.clone(),
                name: call.name.clone(),
                content: model_output,
            });
        };
        let calls = &outcome.tool_calls;
        let mut turn_parse_errors = 0usize;
        let mut index = 0;
        while index < calls.len() {
            if is_cancelled_or_stopped(cancelled, config.control_gate.as_deref()) { return cancelled_outcome(); }
            // 连续的免审批只读调用互不依赖，整段并发执行，结果仍按调用顺序回填；参数校验失败的调用不参与并发执行
            let concurrent = calls[index..]
                .iter()
                .enumerate()
                .take_while(|(offset, call)| {
                    !tool_errors.contains_key(&(index + offset))
                        && runs_concurrently(call, workspace_root)
                })
                .count();
            if concurrent > 1 {
                let batch = &calls[index..index + concurrent];
                index += concurrent;
                for call in batch {
                    sink(LoopEmit::Event(ClientStreamEvent::ToolCall {
                        id: call.id.clone(),
                        name: call.name.clone(),
                        arguments: call.arguments.clone(),
                    }));
                }
                let auth = ToolAuthorization::Agent { mode: config.execution_mode, approved: true };
                // 只读调用没有副作用，取消时直接放弃等待
                let results = tokio::select! {
                    results = execute_concurrently(batch, workspace_root, http_client, &fs_tracker, auth) => results,
                    _ = wait_cancelled(cancelled) => return cancelled_outcome(),
                };
                for (call, (output, is_error, duration_ms)) in batch.iter().zip(results) {
                    record_result(call, output, is_error, duration_ms, None);
                }
                continue;
            }
            let call_index = index;
            let call = &calls[call_index];
            index += 1;
            sink(LoopEmit::Event(ClientStreamEvent::ToolCall {
                id: call.id.clone(),
                name: call.name.clone(),
                arguments: call.arguments.clone(),
            }));

            if let Some(parse_error) = tool_errors.get(&call_index) {
                turn_parse_errors += 1;
                let feedback = format!(
                    "工具 '{}' 的参数 JSON 校验失败，未执行该工具。请检查并输出合法的 JSON 对象参数后重试。（{}）",
                    call.name, parse_error
                );
                record_result(call, feedback, true, 0, None);
                continue;
            }

            let subagent_error = if config.is_subagent {
                if !crate::gateway::agent::subagent::is_subagent_allowed_tool(&call.name) {
                    Some(format!(
                        "子 Agent 安全边界拦截：只读子任务禁止调用工具 '{}'。",
                        call.name
                    ))
                } else if call.name == "run_command" {
                    call.arguments
                        .get("command")
                        .and_then(|v| v.as_str())
                        .and_then(|cmd| crate::gateway::agent::subagent::validate_subagent_command(cmd).err())
                } else {
                    None
                }
            } else {
                None
            };
            // 无项目的无效路径不进入批准等待；执行边界仍会重新校验实际路径。
            let path_arg = call.arguments.get("path").and_then(|value| value.as_str());
            let external_read = is_unbound_file_read(&call.name, &call.arguments, workspace_root);
            let path_error = if let Some(err) = subagent_error {
                Some(err)
            } else if external_read {
                crate::tools::fs::resolve_unbound_read_path(path_arg.unwrap_or(".")).err()
            } else if workspace_root.is_none() && matches!(call.name.as_str(), "write_file" | "edit_file") {
                let path = path_arg.unwrap_or("");
                file_write_root(path, None).and_then(|root| crate::tools::fs::resolve_tool_path(path, &root)).err()
            } else {
                None
            };
            let mut approval_timed_out = false;
            let mut key_error: Option<String> = None;
            let is_computer_control = call.name.starts_with(crate::computer::TOOL_PREFIX);
            let mut computer_assessment: Option<(crate::computer::risk::RiskAssessment, bool)> = None;
            let approved = if is_computer_control {
                let session_authorized = gate.is_allowed_for(
                    config.conversation_id.as_deref(),
                    crate::computer::risk::DESKTOP_SESSION_AUTH_KEY,
                );
                let session_auto_enabled = gate.is_allowed_for(
                    config.conversation_id.as_deref(),
                    crate::computer::risk::DESKTOP_MEDIUM_AUTO_KEY,
                );
                let risk_ctx = config
                    .control_gate
                    .as_deref()
                    .and_then(|cg| cg.override_risk_context(session_authorized, session_auto_enabled))
                    .unwrap_or_else(|| {
                        crate::computer::collect_risk_context(
                            &call.name,
                            &call.arguments,
                            session_authorized,
                            session_auto_enabled,
                        )
                    });
                let assessment = crate::computer::risk::assess_computer_action(
                    &call.name,
                    &call.arguments,
                    &risk_ctx,
                );
                if let Some(cg) = config.control_gate.as_deref() {
                    cg.set_action_summary(&assessment.action_summary);
                }
                let blocked_by_readonly =
                    path_error.is_some() || config.execution_mode == AgentExecutionMode::Readonly;
                let auto_pass = !blocked_by_readonly
                    && match assessment.tier {
                        crate::computer::risk::ComputerRiskTier::Low => true,
                        crate::computer::risk::ComputerRiskTier::Medium => {
                            session_auto_enabled || config.execution_mode == AgentExecutionMode::FullAuto
                        }
                        crate::computer::risk::ComputerRiskTier::High => false,
                    };
                let approved = if blocked_by_readonly {
                    false
                } else if auto_pass {
                    true
                } else {
                    let request_id = approval_request_id(&run_id, &call.id);
                    let rx = gate.register(&request_id);
                    let meta = assessment.into_permission_meta(session_auto_enabled, None);
                    sink(LoopEmit::Event(ClientStreamEvent::PermissionRequest {
                        request_id: request_id.clone(),
                        tool_name: call.name.clone(),
                        arguments: call.arguments.clone(),
                        call_id: call.id.clone(),
                        meta: serde_json::to_value(&meta).ok(),
                    }));
                    let (decision, reason) = match wait_permission_decision(
                        gate,
                        &request_id,
                        config.permission_timeout_secs,
                        cancelled,
                        config.control_gate.as_deref(),
                        sink,
                        rx,
                    )
                    .await
                    {
                        Ok(res) => res,
                        Err(outcome) => return Ok(outcome),
                    };
                    if reason == PermissionOutcome::Timeout {
                        approval_timed_out = true;
                    }
                    let approved = decision.as_ref().is_some_and(|d| d.approved);
                    sink(LoopEmit::Event(ClientStreamEvent::PermissionResolved {
                        request_id,
                        approved,
                        reason,
                    }));
                    if approved {
                        if let Err(error) = gate.remember_session(
                            config.conversation_id.as_deref(),
                            crate::computer::risk::DESKTOP_SESSION_AUTH_KEY,
                        ) {
                            tracing::warn!("记录桌面操控会话接管权失败: {}", error);
                        }
                        if let Some(d) = decision {
                            // 仅中风险常规交互可开启「本次控制会话自动放行」；高风险操作强制逐次确认
                            if d.scope == ApprovalScope::Session
                                && assessment.tier == crate::computer::risk::ComputerRiskTier::Medium
                            {
                                if let Err(error) = gate.remember_session(
                                    config.conversation_id.as_deref(),
                                    crate::computer::risk::DESKTOP_MEDIUM_AUTO_KEY,
                                ) {
                                    tracing::warn!("记录桌面操控会话自动放行失败: {}", error);
                                } else if let Some(cg) = config.control_gate.as_deref() {
                                    cg.set_session_auto_approve(true);
                                }
                            }
                        }
                    }
                    approved
                };
                computer_assessment = Some((assessment, session_auto_enabled));
                approved
            } else {
                match tool_risk(&call.name) {
                    _ if path_error.is_some() => false,
                    Some(ToolRisk::Read) if !external_read => true,
                    None => true,
                    Some(ToolRisk::Write) if config.execution_mode == AgentExecutionMode::Readonly => false,
                    _ if config.execution_mode == AgentExecutionMode::FullAuto => true,
                    _ => match approval_key(&call.name, &call.arguments, workspace_root) {
                        Err(error) => {
                            key_error = Some(error);
                            false
                        }
                        Ok(key) => {
                            if gate.is_allowed_for(config.conversation_id.as_deref(), &key) {
                                true
                            } else {
                                let request_id = approval_request_id(&run_id, &call.id);
                                let rx = gate.register(&request_id);
                                sink(LoopEmit::Event(ClientStreamEvent::PermissionRequest {
                                    request_id: request_id.clone(),
                                    tool_name: call.name.clone(),
                                    arguments: call.arguments.clone(),
                                    call_id: call.id.clone(),
                                    meta: None,
                                }));
                                let (decision, reason) = match wait_permission_decision(
                                    gate,
                                    &request_id,
                                    config.permission_timeout_secs,
                                    cancelled,
                                    config.control_gate.as_deref(),
                                    sink,
                                    rx,
                                )
                                .await
                                {
                                    Ok(res) => res,
                                    Err(outcome) => return Ok(outcome),
                                };
                                if reason == PermissionOutcome::Timeout {
                                    approval_timed_out = true;
                                }
                                let approved = decision.as_ref().is_some_and(|d| d.approved);
                                sink(LoopEmit::Event(ClientStreamEvent::PermissionResolved {
                                    request_id,
                                    approved,
                                    reason,
                                }));
                                if approved {
                                    if let Some(d) = decision {
                                        match d.scope {
                                            ApprovalScope::Once => {}
                                            ApprovalScope::Session => {
                                                if let Err(error) = gate.remember_session(config.conversation_id.as_deref(), &key) {
                                                    tracing::warn!("会话授权记录失败，本次调用仍按单次批准执行: {}", error);
                                                }
                                            }
                                            ApprovalScope::Persistent => {
                                                let meta = ApprovalRuleMeta::from_tool(&call.name, &call.arguments, workspace_root);
                                                if let Err(error) = gate.remember_persistent(key, Some(meta)) {
                                                    tracing::warn!("长期授权保存失败，本次调用仍按单次批准执行: {}", error);
                                                }
                                            }
                                        }
                                    }
                                }
                                approved
                            }
                        }
                    }
                }
            };

            if is_cancelled_or_stopped(cancelled, config.control_gate.as_deref()) { return cancelled_outcome(); }

            let started = Instant::now();
            let mut command_outcome: Option<CommandOutcome> = None;
            // 有副作用的工具在工作区写入锁内执行：检查点、写前基线、执行与改动记录在同一窗口内完成，
            // 同一项目中的其他运行不会在窗口内写入，命令观察到的改动因此只属于本次调用
            let side_effect = approved && tool_risk(&call.name) == Some(ToolRisk::Write) && workspace_root.is_some();
            let _write_guard = match (side_effect, config.workspace_lock.as_ref()) {
                (true, Some(lock)) => match acquire_write_lock(lock, cancelled, sink, &run_id, call).await {
                    Some(guard) => Some(guard),
                    None => return cancelled_outcome(),
                },
                _ => None,
            };
            let tracking = config.ledger.as_ref().zip(workspace_root).filter(|_| side_effect);
            let probe = tracking.map(|(_, root)| probe_changes(root, call));
            let (output, is_error) = if approved {
                let auth = ToolAuthorization::Agent { mode: config.execution_mode, approved };
                let preparation = authorize_tool(&call.name, auth).and_then(|_| {
                    if config.is_subagent {
                        if !crate::gateway::agent::subagent::is_subagent_allowed_tool(&call.name) {
                            return Err(format!(
                                "子 Agent 安全边界拦截：只读子任务禁止调用工具 '{}'。",
                                call.name
                            ));
                        }
                        if call.name == "run_command" {
                            if let Some(cmd) = call.arguments.get("command").and_then(|v| v.as_str()) {
                                crate::gateway::agent::subagent::validate_subagent_command(cmd)?;
                            }
                        }
                    }
                    if tool_risk(&call.name) == Some(ToolRisk::Write) && !turn_checkpoint_created {
                        if let Some(cp) = checkpoint.as_mut() {
                            cp.capture_turn(turn)?;
                            for warning in cp.last_warnings() {
                                sink(LoopEmit::Event(ClientStreamEvent::RunNote {
                                    kind: RUN_NOTE_CHECKPOINT_WARNING.to_string(),
                                    detail: serde_json::json!({ "turn": turn, "message": warning }),
                                }));
                            }
                        }
                        turn_checkpoint_created = true;
                    }
                    Ok(())
                });
                if let Err(error) = preparation {
                    (error, true)
                } else if call.name == SUBAGENT_TOOL {
                    match run_subagent(
                        &call.arguments, &tools_schema, executor, &config, gate, checkpoint, cancelled, sink,
                        workspace_root, http_client,
                    )
                    .await
                    {
                        Ok((report, sub_usage)) => {
                            accumulate_usage(&mut usage, &Some(sub_usage));
                            (report, false)
                        }
                        Err(error) => (error, true),
                    }
                } else if call.name.starts_with("mcp__") {
                    if let Some(mcp) = mcp_manager {
                        if is_computer_control {
                            if let Some(cg) = config.control_gate.as_deref() {
                                if wait_control_gate_ready(cg, cancelled, sink).await.is_err() {
                                    return cancelled_outcome();
                                }
                                if let Some((ref assessment, _)) = computer_assessment {
                                    if assessment.is_mutating_action {
                                        if let Some(coords) = assessment.coordinates {
                                            cg.emit_cursor_ripple(coords.x, coords.y);
                                        }
                                    }
                                }
                            }
                        }
                        // MCP 调用的外部副作用无法撤回：取消时不直接丢弃，给它一段收尾时间，
                        // 仍未返回才放弃等待并如实标记结果未知
                        let call_future = mcp.execute_tool(&call.name, &call.arguments);
                        tokio::pin!(call_future);
                        let finished = tokio::select! {
                            result = &mut call_future => Some(result),
                            _ = wait_cancelled_or_stopped(cancelled, config.control_gate.as_deref()) => {
                                sink(LoopEmit::Event(ClientStreamEvent::RunStatus {
                                    run_id: run_id.clone(),
                                    status: RunStatus::Cancelling,
                                    pending: vec![PendingOperation {
                                        call_id: call.id.clone(),
                                        name: call.name.clone(),
                                        detail: format!("等待 MCP 工具返回（最多 {} 秒）", MCP_CANCEL_GRACE.as_secs()),
                                    }],
                                }));
                                tokio::time::timeout(MCP_CANCEL_GRACE, &mut call_future).await.ok()
                            }
                        };
                        match finished {
                            Some(exec_res) => {
                                let (mut text, mut is_err) = match exec_res {
                                    Ok(out) => {
                                        let (text, image) = crate::computer::vision::split_image_output(out);
                                        if image.is_some() {
                                            turn_image = image;
                                        }
                                        (text, false)
                                    }
                                    Err(err) => (err, true),
                                };
                                if (is_err && text.starts_with(crate::computer::EMERGENCY_ABORTED_PREFIX))
                                    || is_cancelled_or_stopped(cancelled, config.control_gate.as_deref())
                                {
                                    return cancelled_outcome();
                                }
                                if is_computer_control {
                                    let (summary, win_title, auto_enabled) = computer_assessment
                                        .as_ref()
                                        .map(|(a, auto)| (a.action_summary.as_str(), a.window_title.clone(), *auto))
                                        .unwrap_or((call.name.as_str(), None, false));
                                    let latest_snapshot = if crate::computer::risk::strip_windows_mcp_prefix(&call.name) == Some("look") {
                                        crate::computer::vision::last_snapshot()
                                    } else {
                                        None
                                    };
                                    // look 的文字不含像素，复用停滞检测的采样网格，忽略快照序号和时间戳。
                                    if !is_err {
                                        if let Some(fp) = latest_snapshot.as_ref().and_then(|s| s.fingerprint.as_ref()) {
                                            screens.push(fp.grid.clone());
                                        }
                                    }
                                    match handle_computer_tool_post_exec(
                                        call,
                                        text,
                                        is_err,
                                        summary,
                                        win_title,
                                        auto_enabled,
                                        latest_snapshot,
                                        &mut stall_tracker,
                                        gate,
                                        config.control_gate.as_deref(),
                                        &run_id,
                                        &mut assist_seq,
                                        config.permission_timeout_secs,
                                        cancelled,
                                        sink,
                                    )
                                    .await
                                    {
                                        Ok((next_text, next_err)) => {
                                            text = next_text;
                                            is_err = next_err;
                                        }
                                        Err(outcome) => return Ok(outcome),
                                    }
                                }
                                (text, is_err)
                            }
                            None => {
                                let detail = format!("取消后 {} 秒内未返回，外部操作是否完成未知", MCP_CANCEL_GRACE.as_secs());
                                record_result(call, format!("已取消：MCP 工具{detail}。"), true, started.elapsed().as_millis() as u64, None);
                                return Ok(LoopOutcome::Cancelled {
                                    unknown: vec![UnknownOperation { call_id: call.id.clone(), name: call.name.clone(), detail }],
                                });
                            }
                        }
                    } else {
                        ("未配置或不可用的 MCP 管理器".to_string(), true)
                    }
                } else if call.name == "run_command" {
                    match call.arguments.get("command").and_then(|v| v.as_str()) {
                        None => ("Missing 'command' argument".to_string(), true),
                        Some(command) => {
                            let timeout = clamp_timeout(call.arguments.get("timeout_secs").and_then(|v| v.as_u64()));
                            let cwd = working_root(workspace_root);
                            let call_id = call.id.clone();
                            let output_sink = Arc::clone(sink);
                            let observer = move |stream: OutputStream, text: &str| {
                                output_sink(LoopEmit::Event(ClientStreamEvent::ToolOutput { id: call_id.clone(), stream, text: text.to_string() }));
                            };
                            // 取消在命令内部处理：终止整棵进程树并确认退出后才返回，不丢弃仍在运行的进程
                            let outcome = execute_command(command, &cwd, timeout, CommandControl {
                                cancelled: Some(cancelled),
                                processes: config.processes.as_deref(),
                                call_id: Some(&call.id),
                                observer: Some(&observer),
                                log_root: spill_root,
                                ..Default::default()
                            })
                            .await;
                            let text = format_for_model(&outcome, Some(timeout));
                            let failed = !outcome.succeeded();
                            command_outcome = Some(outcome);
                            (text, failed)
                        }
                    }
                } else {
                    match execute_tool_with_context(
                        &call.name,
                        &call.arguments,
                        workspace_root,
                        http_client,
                        Some(&fs_tracker),
                        // 授权凭据显式随调用下发：执行边界按 `approved` 独立判定，
                        // 循环内的门禁只用于给出面向模型的拒绝话术
                        auth,
                    )
                    .await
                    {
                        Ok(out) => (out, false),
                        Err(err) => (err, true),
                    }
                }
            } else {
                (if let Some(error) = path_error.as_deref().or(key_error.as_deref()) {
                    error.to_string()
                } else if config.execution_mode == AgentExecutionMode::Readonly && tool_risk(&call.name) == Some(ToolRisk::Write) {
                    "当前为只读模式，该操作不会执行。请用户显式切换执行模式后再操作。".to_string()
                } else if approval_timed_out {
                    format!("审批等待超时（{} 秒内没有回应），本次操作未执行。需要时请向用户说明理由后重新申请。", config.permission_timeout_secs)
                } else {
                    DENIED_TOOL_RESULT.to_string()
                }, true)
            };
            let output = match (tracking, probe) {
                (Some((ledger, root)), Some(probe)) => match record_changes(ledger, root, call, probe, is_error, checkpoint.as_ref()) {
                    Ok(()) => output,
                    Err(error) => format!("{output}\n[改动跟踪失败：{error}。任务审阅中可能缺少本次改动。]"),
                },
                _ => output,
            };
            record_result(call, output, is_error, started.elapsed().as_millis() as u64, command_outcome.as_ref());
            // 命令或控制会话在取消/急停时已终止并记录结果，随后结束运行
            if is_cancelled_or_stopped(cancelled, config.control_gate.as_deref()) {
                return cancelled_outcome();
            }
        }

        if let Some(image) = turn_image {
            attach_screenshot(&mut messages, image);
        }

        match loop_detector.record_observation(&outcome.tool_calls, &turn_outputs, turn_parse_errors, succeeded, &screens) {
            ToolLoopVerdict::Progressing => {}
            ToolLoopVerdict::Nudge => {
                // 提醒附在工具结果末尾而不是另起一条用户消息，各家协议的消息交替约束都不受影响
                if let Some(AgentMessage::ToolResult { content, .. }) = messages.iter_mut().rev()
                    .find(|m| matches!(m, AgentMessage::ToolResult { .. }))
                {
                    content.push_str(loop_detector.nudge());
                }
            }
            ToolLoopVerdict::Stop => {
                let prompt = "工具循环已停止。请用用户的语言简短总结已经完成的工作、卡住的原因和建议的下一步。只输出正文，不再调用工具，不要将未完成的工作说成已完成。";
                if let Some(summary) = executor.fork(prompt.into(), Vec::new()) {
                    tokio::select! {
                        biased;
                        _ = wait_cancelled_or_stopped(cancelled, config.control_gate.as_deref()) => {}
                        result = summary.execute(&messages, sink) => {
                            if let Ok(turn) = result {
                                accumulate_usage(&mut usage, &turn.usage);
                            }
                        }
                    }
                }
                return Ok(LoopOutcome::LoopDetected { usage });
            }
        }
    }
}

/// 把补充要求交给模型：接在最后一条工具结果或用户消息之后，不另起一条用户消息，
/// 各家协议的消息交替约束都不受影响；上一条是助手回复时才新增用户消息
fn deliver_supplements(messages: &mut Vec<AgentMessage>, supplements: Vec<Supplement>, run_id: &str, sink: &EventSink, progress: &mut RunProgress) {
    if supplements.is_empty() {
        return;
    }
    // 补充要求属于约束：上下文折叠时写进运行进展摘要，不会随较早的轮次丢失
    for item in &supplements {
        progress.record_constraint(&item.text);
    }
    let body = supplements.iter().map(|item| item.text.trim()).collect::<Vec<_>>().join("\n\n");
    let note = format!("\n\n[用户在任务进行中补充的要求]\n{body}");
    match messages.last_mut() {
        Some(AgentMessage::ToolResult { content, .. }) => content.push_str(&note),
        Some(AgentMessage::User { text, .. }) => text.push_str(&note),
        _ => messages.push(AgentMessage::User { text: note.trim_start().to_string(), image_data_url: None }),
    }
    sink(LoopEmit::Event(ClientStreamEvent::SupplementDelivered {
        run_id: run_id.to_string(),
        ids: supplements.into_iter().map(|item| item.id).collect(),
    }));
}

/// 同一轮里可以并发执行的工具：无副作用、无需审批，也不依赖本轮其他调用的结果。
/// 子 Agent 会占用检查点并可能发起审批，仍逐个执行
fn runs_concurrently(call: &ToolInvocation, workspace_root: Option<&Path>) -> bool {
    tool_risk(&call.name) == Some(ToolRisk::Read) && call.name != SUBAGENT_TOOL
        && !is_unbound_file_read(&call.name, &call.arguments, workspace_root)
}

/// 并发执行一段只读工具调用，按调用顺序返回（输出，是否出错，耗时毫秒）。
/// 文件读取与检索是同步阻塞 IO，放进阻塞线程池才能真正并行，也不会占住异步工作线程
async fn execute_concurrently(
    calls: &[ToolInvocation],
    workspace_root: Option<&Path>,
    http_client: &reqwest::Client,
    fs_tracker: &FsObservationTracker,
    auth: ToolAuthorization,
) -> Vec<(String, bool, u64)> {
    let runtime = tokio::runtime::Handle::current();
    let tasks = calls.iter().map(|call| {
        let (runtime, name, arguments) = (runtime.clone(), call.name.clone(), call.arguments.clone());
        let (root, client, tracker) = (workspace_root.map(Path::to_path_buf), http_client.clone(), fs_tracker.clone());
        tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            let result = runtime.block_on(execute_tool_with_context(
                &name, &arguments, root.as_deref(), &client, Some(&tracker), auth,
            ));
            (result, started.elapsed().as_millis() as u64)
        })
    });
    futures::future::join_all(tasks)
        .await
        .into_iter()
        .map(|joined| match joined {
            Ok((Ok(output), duration_ms)) => (output, false, duration_ms),
            Ok((Err(error), duration_ms)) => (error, true, duration_ms),
            Err(error) => (format!("工具执行异常: {}", error), true, 0),
        })
        .collect()
}

pub const SCREENSHOT_MESSAGE: &str = "【系统附图】这是 look 工具刚截取的画面，请据此判断界面状态；需要点击时用图上的像素坐标作为 click 的 image_x / image_y。";
const SCREENSHOT_EXPIRED: &str = "（较早的截图已省略，以最新截图为准）";

/// 追加最新截图；较早截图的图片随后每一轮都会重复计费，只保留最新一张，旧的换成说明文字。
/// 截图消息紧跟工具结果，各家协议都接受（Anthropic 构造请求时会并入同一条用户消息）
pub fn attach_screenshot(messages: &mut Vec<AgentMessage>, image_data_url: String) {
    for message in messages.iter_mut() {
        if let AgentMessage::User { text, image_data_url: image } = message {
            if image.is_some() && text.starts_with(SCREENSHOT_MESSAGE) {
                *image = None;
                text.push_str(SCREENSHOT_EXPIRED);
            }
        }
    }
    messages.push(AgentMessage::User { text: SCREENSHOT_MESSAGE.to_string(), image_data_url: Some(image_data_url) });
}

#[path = "recovery.rs"]
mod recovery;

/// 真实执行器：走上游 HTTP 流式接口，透传 thought/delta/sources 事件
#[derive(Clone)]
pub struct HttpTurnExecutor {
    pub client: reqwest::Client,
    pub fallback_client: Option<reqwest::Client>,
    pub provider_id: ProviderId,
    /// 已校验的自定义 OpenAI 兼容端点；存在时 OpenAI 也改走 Chat Completions
    pub base_url: Option<String>,
    pub api_key: String,
    pub model: String,
    pub system_prompt: String,
    pub tools_schema: Vec<serde_json::Value>,
    /// 用户所选思考档位的原生取值；None 时沿用各厂商的默认规则
    pub reasoning_effort: Option<&'static str>,
    /// 上游拒绝过该档位后置位，本次运行（含子 Agent）后续轮次不再携带强度字段
    pub effort_rejected: Arc<AtomicBool>,
    /// 只在相同端点的本次运行和派生执行器间共享。
    pub markerless: Arc<AtomicBool>,
    /// 收尾请求保留历史调用所需的定义，但禁止发起新调用。
    pub tools_disabled: bool,
    /// 自定义模型的线路协议与采样参数；仅与 base_url 同时生效
    pub custom_model: Option<crate::types::CustomModelOptions>,
}

impl TurnExecutor for HttpTurnExecutor {
    fn fork(&self, system_prompt: String, tools_schema: Vec<serde_json::Value>) -> Option<Box<dyn TurnExecutor>> {
        let tools_disabled = tools_schema.is_empty();
        let tools_schema = if tools_disabled { self.tools_schema.clone() } else { tools_schema };
        Some(Box::new(HttpTurnExecutor { system_prompt, tools_schema, tools_disabled, ..self.clone() }))
    }

    fn execute(
        &self,
        messages: &[AgentMessage],
        sink: &EventSink,
    ) -> futures::future::BoxFuture<'_, Result<TurnOutcome, String>> {
        let fut = self.execute_checked(messages, sink);
        Box::pin(async move { Ok(fut.await?.outcome) })
    }

    fn execute_checked(
        &self,
        messages: &[AgentMessage],
        sink: &EventSink,
    ) -> futures::future::BoxFuture<'_, Result<CheckedTurnOutcome, String>> {
        let client = self.client.clone();
        let summary = self.tools_disabled;
        let markerless = self.markerless.clone();
        let fallback_client = if summary { None } else { self.fallback_client.clone() };
        let provider_id = self.provider_id;
        let base_url = self.base_url.clone();
        let api_key = self.api_key.clone();
        let model = self.model.clone();
        let system_prompt = self.system_prompt.clone();
        let tools_schema = self.tools_schema.clone();
        let reasoning_effort = self.reasoning_effort;
        let effort_rejected = Arc::clone(&self.effort_rejected);
        let custom_model = self.custom_model.clone().filter(|_| base_url.is_some());
        let messages = messages.to_vec();
        let sink = Arc::clone(sink);
        Box::pin(async move {
            use crate::gateway::providers::custom_model;
            let config = get_provider_config(provider_id);
            let protocol = custom_model
                .as_ref()
                .map(|options| custom_model::protocol(options.api_format))
                .unwrap_or_else(|| WireProtocol::resolve(provider_id, base_url.as_deref()));
            let vendor = match (custom_model.as_ref(), base_url.as_deref()) {
                (Some(options), Some(base)) => custom_model::vendor(options, base),
                _ => CompatVendor::resolve(base_url.as_deref(), config.endpoint),
            };

            let build_request = |messages: &[AgentMessage]| if let (Some(options), Some(base)) = (custom_model.as_ref(), base_url.as_deref()) {
                let mut body = match protocol {
                    WireProtocol::Responses => crate::gateway::providers::openai_responses::build_openai_responses_agent_body(
                        &model, messages, &system_prompt, &tools_schema,
                    ),
                    WireProtocol::Anthropic => crate::gateway::providers::anthropic::build_anthropic_agent_body(
                        &model, messages, &system_prompt, &tools_schema,
                    ),
                    WireProtocol::ChatCompletions | WireProtocol::Gemini => {
                        crate::gateway::providers::openai_compat::build_openai_agent_body_for(
                            vendor,
                            options.family == Some(crate::types::ModelFamily::Deepseek),
                            &model, messages, &system_prompt, &tools_schema,
                        )
                    }
                };
                custom_model::apply_options(&mut body, protocol, options, None, true);
                (custom_model::resolve_endpoint(base, options), body)
            } else {
                match protocol {
                WireProtocol::ChatCompletions => (
                    crate::gateway::providers::openai_compat::resolve_chat_endpoint(base_url.as_deref(), config.endpoint),
                    crate::gateway::providers::openai_compat::build_openai_agent_body(
                        provider_id, base_url.as_deref(), &model, messages, &system_prompt, &tools_schema,
                    ),
                ),
                WireProtocol::Responses => (
                    crate::gateway::providers::openai_responses::OPENAI_RESPONSES_ENDPOINT.to_string(),
                    crate::gateway::providers::openai_responses::build_openai_responses_agent_body(
                        &model, messages, &system_prompt, &tools_schema,
                    ),
                ),
                WireProtocol::Anthropic => (
                    config.endpoint.to_string(),
                    crate::gateway::providers::anthropic::build_anthropic_agent_body(
                        &model, messages, &system_prompt, &tools_schema,
                    ),
                ),
                WireProtocol::Gemini => (
                    format!("{}/models/{}:streamGenerateContent?alt=sse", config.endpoint, model),
                    crate::gateway::providers::gemini::build_gemini_agent_body(
                        &model, messages, &system_prompt, &tools_schema,
                    ),
                ),
                }
            };

            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(reqwest::header::CONTENT_TYPE, reqwest::header::HeaderValue::from_static("application/json"));
            headers.insert(reqwest::header::ACCEPT, reqwest::header::HeaderValue::from_static("text/event-stream"));
            // 服务端回退的 beta 头只对官方 Claude 端点有效
            let anthropic_beta = (provider_id == ProviderId::Claude && custom_model.is_none())
                .then(|| crate::gateway::providers::anthropic::anthropic_beta_header(&model))
                .flatten();
            crate::gateway::insert_auth_headers(&mut headers, protocol, &api_key, anthropic_beta)?;

            let mut attempt = 0;
            let mut full_text = String::new();
            let mut text_repetition = RepetitionDetector::default();
            let mut total_usage = None;
            let mut probing = false;
            let mut requested_answer = false;
            let mut retry_note: Option<ClientStreamEvent> = None;
            'attempts: loop {
                attempt += 1;
                let can_retry = !summary && attempt < UPSTREAM_MAX_ATTEMPTS;
                let (url, mut body) = build_request(&recovery::history(&messages, &full_text, requested_answer));
                if summary {
                    recovery::disable_tools(&mut body, protocol);
                }
                let effort = reasoning_effort.filter(|_| !effort_rejected.load(Ordering::Relaxed));
                if let Some(level) = effort {
                    crate::gateway::providers::reasoning::apply_agent_effort(&mut body, protocol, level);
                }
                let first_attempt = client
                    .post(&url)
                    .headers(headers.clone())
                    .body(body.to_string())
                    .send()
                    .await;

                let res = match first_attempt {
                    Ok(res) if res.status().is_success() => Ok(res),
                    Err(err) if fallback_client.is_some() => {
                        tracing::warn!("Agent 主 HTTP 客户端网络错误 ({})，尝试备用客户端重试...", err);
                        let fallback = fallback_client.as_ref().unwrap();
                        fallback.post(&url).headers(headers.clone()).body(body.to_string()).send().await
                    }
                    Ok(res)
                        if fallback_client.is_some()
                            && (res.status().is_server_error()
                                || res.status() == reqwest::StatusCode::FORBIDDEN) =>
                    {
                        tracing::warn!(
                            "Agent 主 HTTP 客户端状态异常 ({})，尝试备用客户端重试...",
                            res.status()
                        );
                        let fallback = fallback_client.as_ref().unwrap();
                        match fallback.post(&url).headers(headers.clone()).body(body.to_string()).send().await {
                            Ok(fb_res) if fb_res.status().is_success() => Ok(fb_res),
                            _ => Ok(res),
                        }
                    }
                    other => other,
                };
                let res = match res {
                    Ok(res) => res,
                    Err(error) if can_retry && is_transient_send_error(&error, &url) => {
                        let delay = compute_retry_delay(attempt, None)
                            .unwrap_or_else(|| Duration::from_millis(RETRY_BASE_DELAY_MS));
                        tracing::warn!(
                            "Agent 上游网络错误，等待 {}ms 后第 {} 次重试: {}",
                            delay.as_millis(),
                            attempt,
                            error
                        );
                        tokio::time::sleep(delay).await;
                        continue 'attempts;
                    }
                    Err(error) => return Err(format!("上游网络错误: {}", error)),
                };
                if !res.status().is_success() {
                    let status = res.status();
                    let retry_after = parse_retry_after(res.headers());
                    if can_retry && is_transient_status(status) {
                        if let Some(delay) = compute_retry_delay(attempt, retry_after) {
                            tracing::warn!(
                                "Agent 上游暂时不可用 ({})，等待 {}ms 后第 {} 次重试",
                                status,
                                delay.as_millis(),
                                attempt
                            );
                            tokio::time::sleep(delay).await;
                            continue 'attempts;
                        }
                        tracing::warn!(
                            "Agent 上游 ({}) Retry-After 超过 {} 秒上限，触发限流熔断不再重试",
                            status,
                            UPSTREAM_MAX_RETRY_AFTER_SECS
                        );
                    }
                    let text = res.text().await.unwrap_or_default();
                    // 档位取值或字段不被该模型接受时去掉强度字段重发，而不是让整个运行失败
                    if matches!(status.as_u16(), 400 | 422) {
                        if !summary && effort.is_some() {
                            tracing::warn!("上游拒绝了思考档位参数 ({}): {}，去掉后重发", status, text);
                            effort_rejected.store(true, Ordering::Relaxed);
                            attempt -= 1;
                            sink(LoopEmit::Event(ClientStreamEvent::Notice {
                                code: NOTICE_REASONING_EFFORT_REJECTED.to_string(),
                            }));
                            continue 'attempts;
                        }
                    }
                    return Err(format!("上游返回错误 {}: {}", status, text));
                }

                let mut agg = crate::gateway::agent::stream_agg::ToolCallAggregator::new();
                let mut pending = recovery::PendingArguments::default();
                let mut native = NativeTurnCollector::for_protocol(protocol, vendor);
                let mut openai_parser = crate::gateway::stream::OpenAiDeltaParser::default();
                let mut join = recovery::Continuation::new(&full_text);
                let prefix_len = full_text.len();
                let mut reasoning = String::new();
                let mut thought_repetition = RepetitionDetector::default();
                let mut usage: Option<TokenUsage> = None;
                let mut sse = crate::gateway::stream::SseDecoder::default();
                let mut byte_stream = res.bytes_stream();
                let mut stream_error = None;
                let mut saw_text = false;
                let mut saw_stream_end = false;
                let mut truncated = false;

                while let Some(chunk_res) = byte_stream.next().await {
                    let bytes = match chunk_res {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            stream_error = Some(error);
                            break;
                        }
                    };
                    for data_str in sse.push(&bytes) {
                        if data_str == "[DONE]" {
                            saw_stream_end = true;
                            continue;
                        }
                        native.push(&data_str);
                        if is_stream_terminal_marker(protocol, &data_str) {
                            saw_stream_end = true;
                        }
                        truncated = truncated || is_output_limit_stop(protocol, &data_str);
                        let delta = match protocol {
                            WireProtocol::ChatCompletions => openai_parser.parse(&data_str),
                            WireProtocol::Responses => crate::gateway::providers::openai_responses::extract_openai_responses_delta(&data_str),
                            WireProtocol::Anthropic => crate::gateway::providers::anthropic::extract_anthropic_delta(&data_str),
                            WireProtocol::Gemini => crate::gateway::providers::gemini::extract_gemini_delta(&data_str),
                        };
                        let Some(delta) = delta else { continue };
                        let has_output = !delta.tool_calls.is_empty()
                            || [&delta.content, &delta.thought].into_iter().flatten().any(|text| !text.is_empty());
                        if has_output {
                            if let Some(note) = retry_note.take() {
                                sink(LoopEmit::Event(note));
                            }
                        }
                        if let Some(sources) = delta.sources {
                            if !sources.is_empty() {
                                sink(LoopEmit::Event(ClientStreamEvent::Sources { sources }));
                            }
                        }
                        if let Some(u) = delta.usage {
                            usage.get_or_insert_with(TokenUsage::default).merge_from(&u);
                        }
                        if let Some(thought) = delta.thought {
                            if !thought.is_empty() {
                                reasoning.push_str(&thought);
                                let repeating = thought_repetition.push(&thought);
                                sink(LoopEmit::Event(ClientStreamEvent::Thought { text: thought }));
                                // 丢弃响应流即断开上游连接，不再为退化输出继续计费
                                if repeating {
                                    return Err(REPETITION_LOOP_DETECTED.to_string());
                                }
                            }
                        }
                        if let Some(content) = delta.content {
                            if !content.is_empty() {
                                saw_text |= !content.trim().is_empty();
                                if let Some(text) = join.push(content) {
                                    recovery::emit(text, &mut full_text, &mut text_repetition, &sink)?;
                                }
                            }
                        }
                        for tc in &delta.tool_calls {
                            pending.observe(tc);
                            agg.push(tc);
                        }
                    }
                }

                // 暂存的文字与已有正文重合，还分不清是不是重发。要再次续写时丢弃它，由下一次响应重新给出；
                // 先输出的话，重发到一半又断开就会在正文里出现两遍
                let held = join.finish();
                if truncated {
                    if let Some(held) = held {
                        recovery::emit(held.text, &mut full_text, &mut text_repetition, &sink)?;
                    }
                    return Err(OUTPUT_TRUNCATED.to_string());
                }
                if usage.is_some() {
                    accumulate_usage(total_usage.get_or_insert_with(TokenUsage::default), &usage);
                }
                let (mut native, collected_calls) = native.finish(agg)?;
                let has_calls = !collected_calls.is_empty();
                let invalid_call = collected_calls.iter().any(|item| item.parse_error.is_some());
                // 正常 EOF 与传输层读错分开处理，只有连续两次带正文的正常 EOF 才记为端点特性。
                if !saw_stream_end && !summary {
                    let clean_eof = stream_error.is_none() && !has_calls;
                    let probe = clean_eof && saw_text;
                    // 试探性的续写没有得到新内容，说明上一段已是完整答复，端点只是不发结束标记
                    let nothing_to_add = probing && clean_eof && !saw_text && !full_text.trim().is_empty();
                    // 试探时上游从头重发，却没有重发到上次断开的地方：两次都没有说完，不是端点的特性
                    let cut_again = probing && clean_eof && held.as_ref().is_some_and(|held| held.resent);
                    let retry = stream_error.is_some()
                        || pending.incomplete()
                        || invalid_call
                        || (!has_calls && !saw_text && !nothing_to_add)
                        || (probe && !probing && !markerless.load(Ordering::Relaxed))
                        || (cut_again && can_retry);
                    if retry {
                        if !can_retry {
                            return Err(match stream_error {
                                Some(err) => format!("上游流读取失败，重试已用尽: {err}"),
                                None => "上游流提前结束，重试后仍未收到完整回复或工具调用".into(),
                            });
                        }
                        probing |= probe;
                        if !reasoning.is_empty() && !saw_text {
                            sink(LoopEmit::Event(ClientStreamEvent::Thought {
                                text: "\n[连接中断，正在重试…]\n".into(),
                            }));
                        }
                        retry_note = Some(recovery::resumed_note(attempt));
                        let delay = compute_retry_delay(attempt, None).unwrap_or(Duration::from_millis(RETRY_BASE_DELAY_MS));
                        tokio::time::sleep(delay).await;
                        continue 'attempts;
                    }
                    if (probe && probing && !cut_again) || nothing_to_add {
                        markerless.store(true, Ordering::Relaxed);
                    }
                }
                // 没有说完的重发片段不是新内容，接上去正文就重复了
                if let Some(held) = held.filter(|held| saw_stream_end || !held.resent) {
                    recovery::emit(held.text, &mut full_text, &mut text_repetition, &sink)?;
                }
                if saw_stream_end && !has_calls && full_text.trim().is_empty() && !requested_answer && can_retry {
                    requested_answer = true;
                    retry_note = Some(recovery::answer_requested_note());
                    continue 'attempts;
                }
                // 原生块优先于通用正文回放。续写片段不能代替完整正文，未封口的签名也不能回传。
                if prefix_len > 0 || !saw_stream_end {
                    native.clear();
                }
                if !saw_stream_end {
                    reasoning.clear();
                }
                let mut tool_calls = Vec::with_capacity(collected_calls.len());
                let mut tool_errors = std::collections::HashMap::new();
                for (idx, item) in collected_calls.into_iter().enumerate() {
                    tool_calls.push(item.call);
                    if let Some(error) = item.parse_error {
                        tool_errors.insert(idx, error);
                    }
                }
                return Ok(CheckedTurnOutcome {
                    outcome: TurnOutcome { text: full_text, reasoning, tool_calls, usage: total_usage, native },
                    tool_errors,
                });
            }
        })
    }
}

/// 本轮输出是否因输出 token 预算耗尽而被截断；各协议的结束原因字段不同
pub fn is_output_limit_stop(protocol: WireProtocol, data: &str) -> bool {
    // 绝大多数事件不含结束原因，先按子串过滤，避免逐条重复解析 JSON
    let marker = match protocol {
        WireProtocol::ChatCompletions => "\"length\"",
        WireProtocol::Anthropic => "\"max_tokens\"",
        WireProtocol::Gemini => "\"MAX_TOKENS\"",
        WireProtocol::Responses => "max_output_tokens",
    };
    if !data.contains(marker) {
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else { return false };
    let field = |pointer: &str| value.pointer(pointer).and_then(|v| v.as_str());
    match protocol {
        WireProtocol::ChatCompletions => field("/choices/0/finish_reason") == Some("length"),
        WireProtocol::Anthropic => field("/delta/stop_reason") == Some("max_tokens"),
        WireProtocol::Gemini => field("/candidates/0/finishReason") == Some("MAX_TOKENS"),
        WireProtocol::Responses => field("/response/incomplete_details/reason") == Some("max_output_tokens"),
    }
}

/// 把执行器错误整理成给用户看的一行说明：优先取上游 JSON 里的 error.message，限制长度
pub fn upstream_error_summary(error: &str) -> String {
    const LIMIT: usize = 300;
    let readable = error
        .find('{')
        .and_then(|start| {
            let body: serde_json::Value = serde_json::from_str(&error[start..]).ok()?;
            let message = body
                .pointer("/error/message")
                .or_else(|| body.get("message"))
                .or_else(|| body.get("error"))
                .and_then(|value| value.as_str())?;
            Some(format!("{}：{}", error[..start].trim_end_matches([':', ' ']), message))
        })
        .unwrap_or_else(|| error.trim().to_string());
    match readable.char_indices().nth(LIMIT) {
        Some((cut, _)) => format!("{}…", &readable[..cut]),
        None => readable,
    }
}

/// Agent 请求的线路协议：OpenAI 官方端点走 Responses，自定义端点与国内厂商走 Chat Completions
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireProtocol {
    ChatCompletions,
    Responses,
    Anthropic,
    Gemini,
}

impl WireProtocol {
    pub fn resolve(provider: ProviderId, base_url: Option<&str>) -> Self {
        match provider {
            ProviderId::Claude => Self::Anthropic,
            ProviderId::Gemini => Self::Gemini,
            ProviderId::Openai if base_url.is_none() => Self::Responses,
            ProviderId::Openai | ProviderId::Stepfun | ProviderId::Deepseek | ProviderId::Glm => Self::ChatCompletions,
        }
    }
}

/// 按线路协议收集需要原样回传的原生输出；Chat Completions 无需收集
enum NativeTurnCollector {
    None,
    Anthropic(crate::gateway::providers::anthropic::AnthropicTurnCollector),
    Gemini(crate::gateway::providers::gemini::GeminiTurnCollector),
    Responses(crate::gateway::providers::openai_responses::ResponsesTurnCollector),
    /// 方舟 Seed 2.1 起思考以加密块下发，流里单独一个 chunk 携带整串 encrypted_content
    ArkEncrypted(Option<String>),
}

impl NativeTurnCollector {
    fn for_protocol(protocol: WireProtocol, vendor: Option<CompatVendor>) -> Self {
        if protocol == WireProtocol::ChatCompletions && vendor == Some(CompatVendor::Ark) {
            return Self::ArkEncrypted(None);
        }
        match protocol {
            WireProtocol::Anthropic => Self::Anthropic(Default::default()),
            WireProtocol::Gemini => Self::Gemini(Default::default()),
            WireProtocol::Responses => Self::Responses(Default::default()),
            WireProtocol::ChatCompletions => Self::None,
        }
    }

    fn push(&mut self, data: &str) {
        match self {
            Self::None => {}
            Self::Anthropic(collector) => collector.push(data),
            Self::Gemini(collector) => collector.push(data),
            Self::Responses(collector) => collector.push(data),
            Self::ArkEncrypted(encrypted) => {
                let found = serde_json::from_str::<serde_json::Value>(data).ok().and_then(|chunk| {
                    chunk
                        .pointer("/choices/0/delta/encrypted_content")
                        .and_then(|value| value.as_str())
                        .filter(|text| !text.is_empty())
                        .map(str::to_string)
                });
                if found.is_some() {
                    *encrypted = found;
                }
            }
        }
    }

    /// Anthropic 的工具调用取自已剔除拒答回退边界之前内容的内容块，其余 provider 取流式聚合结果
    fn finish(
        self,
        agg: crate::gateway::agent::stream_agg::ToolCallAggregator,
    ) -> Result<(Vec<serde_json::Value>, Vec<crate::gateway::agent::stream_agg::CollectedToolCall>), String> {
        match self {
            Self::None => Ok((Vec::new(), agg.finish())),
            Self::Anthropic(collector) => Ok(collector.finish()),
            Self::Gemini(collector) => Ok((collector.finish(), agg.finish())),
            Self::Responses(collector) => Ok((collector.finish()?, agg.finish())),
            Self::ArkEncrypted(encrypted) => Ok((
                encrypted.map(|text| vec![serde_json::json!({ "encrypted_content": text })]).unwrap_or_default(),
                agg.finish(),
            )),
        }
    }
}

/// 单轮共享重试预算，续写和空答补发也消耗一次尝试。
pub const UPSTREAM_MAX_ATTEMPTS: u32 = 3;
const RETRY_BASE_DELAY_MS: u64 = 1_500;
const RETRY_MAX_BACKOFF_MS: u64 = 30_000;
/// `Retry-After` 超过此阈值时直接熔断，避免交互链路长时间空等
pub const UPSTREAM_MAX_RETRY_AFTER_SECS: u64 = 60;

/// 限流、过载与网关类错误通常几秒内恢复，值得原样重发
pub fn is_transient_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504 | 529)
}

/// 没能发出请求时是否值得重试。本机服务拒绝连接说明它没有启动，重试只会让用户多等十秒才知道原因
pub fn is_transient_send_error(error: &reqwest::Error, url: &str) -> bool {
    !(error.is_connect() && crate::gateway::providers::compat_vendor::is_loopback_endpoint(url))
}

/// 协议层是否已经收到明确的一轮流结束标记（用于区分正常结束与纯思考阶段意外断流）
fn is_stream_terminal_marker(protocol: WireProtocol, data: &str) -> bool {
    let quick_hit = match protocol {
        WireProtocol::ChatCompletions => data.contains("finish_reason"),
        WireProtocol::Anthropic => data.contains("message_stop") || data.contains("stop_reason"),
        WireProtocol::Gemini => data.contains("finishReason"),
        WireProtocol::Responses => data.contains("response.completed") || data.contains("response.incomplete") || data.contains("response.failed"),
    };
    if !quick_hit {
        return false;
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else { return false };
    match protocol {
        WireProtocol::ChatCompletions => value.pointer("/choices/0/finish_reason").and_then(|v| v.as_str()).is_some(),
        WireProtocol::Anthropic => {
            value.get("type").and_then(|v| v.as_str()) == Some("message_stop")
                || value.pointer("/delta/stop_reason").and_then(|v| v.as_str()).is_some()
        }
        WireProtocol::Gemini => value.pointer("/candidates/0/finishReason").and_then(|v| v.as_str()).is_some(),
        WireProtocol::Responses => matches!(
            value.get("type").and_then(|v| v.as_str()),
            Some("response.completed" | "response.incomplete" | "response.failed")
        ),
    }
}

/// 从响应头提取 `Retry-After` 等待时长；支持秒数与 RFC 9110 HTTP-date
pub fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let raw = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    parse_retry_after_value(raw, std::time::SystemTime::now())
}

pub fn parse_retry_after_value(raw: &str, now: std::time::SystemTime) -> Option<Duration> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    if let Ok(secs) = trimmed.parse::<f64>() {
        if secs.is_finite() && secs >= 0.0 {
            let clamped = secs.min(86_400.0 * 365.0);
            return Some(Duration::from_secs_f64(clamped));
        }
        return None;
    }
    let target = parse_http_date(trimmed)?;
    Some(target.duration_since(now).unwrap_or(Duration::ZERO))
}

fn parse_http_date(raw: &str) -> Option<std::time::SystemTime> {
    let trimmed = raw.trim();
    let (year, month, day, h, m, s) = if let Some((_, rest)) = trimmed.split_once(',') {
        let mut parts = rest.split_whitespace();
        let date_part = parts.next()?;
        let time_or_year = parts.next()?;
        if date_part.contains('-') {
            // RFC 850: "21-Oct-15 07:28:00 GMT"
            let mut dp = date_part.split('-');
            let d: u8 = dp.next()?.parse().ok()?;
            let mon = parse_month(dp.next()?)?;
            let yy: i64 = dp.next()?.parse().ok()?;
            let y = if yy >= 70 { 1900 + yy } else { 2000 + yy };
            let (h, m, s) = parse_hms(time_or_year)?;
            if parts.next()? != "GMT" || parts.next().is_some() {
                return None;
            }
            (y, mon, d, h, m, s)
        } else {
            // IMF-fixdate: "21 Oct 2015 07:28:00 GMT"
            let d: u8 = date_part.parse().ok()?;
            let mon = parse_month(time_or_year)?;
            let y: i64 = parts.next()?.parse().ok()?;
            let (h, m, s) = parse_hms(parts.next()?)?;
            if parts.next()? != "GMT" || parts.next().is_some() {
                return None;
            }
            (y, mon, d, h, m, s)
        }
    } else {
        // asctime: "Wed Oct 21 07:28:00 2015"
        let mut parts = trimmed.split_whitespace();
        let _weekday = parts.next()?;
        let mon = parse_month(parts.next()?)?;
        let d: u8 = parts.next()?.parse().ok()?;
        let (h, m, s) = parse_hms(parts.next()?)?;
        let y: i64 = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        (y, mon, d, h, m, s)
    };

    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) || h > 23 || m > 59 || s > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + i64::from(h) * 3_600 + i64::from(m) * 60 + i64::from(s.min(59));
    if secs >= 0 {
        Some(std::time::UNIX_EPOCH + Duration::from_secs(secs as u64))
    } else {
        std::time::UNIX_EPOCH.checked_sub(Duration::from_secs(secs.unsigned_abs()))
    }
}

fn parse_month(name: &str) -> Option<u8> {
    match name {
        "Jan" => Some(1),
        "Feb" => Some(2),
        "Mar" => Some(3),
        "Apr" => Some(4),
        "May" => Some(5),
        "Jun" => Some(6),
        "Jul" => Some(7),
        "Aug" => Some(8),
        "Sep" => Some(9),
        "Oct" => Some(10),
        "Nov" => Some(11),
        "Dec" => Some(12),
        _ => None,
    }
}

fn parse_hms(hms: &str) -> Option<(u8, u8, u8)> {
    let mut parts = hms.split(':');
    let h = parts.next()?.parse().ok()?;
    let m = parts.next()?.parse().ok()?;
    let s = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((h, m, s))
}

fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 0,
    }
}

fn days_from_civil(year: i64, month: u8, day: u8) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 指数退避区间（毫秒）：用于验证未携带 `Retry-After` 时的退避增长与 ±25% 抖动范围
pub fn exponential_backoff_bounds_ms(attempt: u32) -> (u64, u64) {
    let shift = attempt.saturating_sub(1).min(5);
    let base = RETRY_BASE_DELAY_MS.saturating_mul(1u64 << shift).min(RETRY_MAX_BACKOFF_MS);
    let min_ms = base * 750 / 1000;
    let max_ms = (base * 1250 / 1000).min(RETRY_MAX_BACKOFF_MS);
    (min_ms, max_ms)
}

/// 计算本次重试等待时长；当服务端要求的 `Retry-After` 超出上限时返回 None 触发熔断
pub fn compute_retry_delay(attempt: u32, retry_after: Option<Duration>) -> Option<Duration> {
    if let Some(delay) = retry_after {
        let cap = Duration::from_secs(UPSTREAM_MAX_RETRY_AFTER_SECS);
        if delay > cap {
            return None;
        }
        let jitter_ms = if delay.is_zero() {
            rand::random::<u64>() % 51
        } else {
            rand::random::<u64>() % 201
        };
        return Some((delay + Duration::from_millis(jitter_ms)).min(cap));
    }
    let (min_ms, max_ms) = exponential_backoff_bounds_ms(attempt);
    let span = max_ms.saturating_sub(min_ms);
    let ms = if span == 0 {
        min_ms
    } else {
        min_ms + (rand::random::<u64>() % (span + 1))
    };
    Some(Duration::from_millis(ms))
}

/// Agent 模式的 /api/chat 入口：SSE 流承载完整多轮运行
pub fn run_agent_chat_stream(
    client: reqwest::Client,
    fallback_client: Option<reqwest::Client>,
    request: ClientChatRequest,
    key_store: Arc<KeyStore>,
    workspace_manager: Arc<WorkspaceManager>,
    approvals: Arc<ApprovalRegistry>,
    mcp_manager: Arc<crate::mcp::McpManager>,
    runs: Arc<RunRegistry>,
) -> impl Stream<Item = Result<String, axum::Error>> {
    stream! {
        let provider_id = request.provider.unwrap_or(ProviderId::Stepfun);
        let config = get_provider_config(provider_id);
        let model = request.model.clone().unwrap_or_else(|| config.default_model.to_string());

        let api_key = crate::gateway::resolve_api_key(&request, provider_id, &key_store);
        let api_key = match api_key {
            Some(k) if !k.is_empty() => k,
            _ => {
                yield Ok(encode_client_event(&ClientStreamEvent::Error { code: "API_KEY_MISSING".to_string() }));
                return;
            }
        };
        let base_url = match crate::gateway::validated_base_url(&request) {
            Ok(base_url) => base_url.map(str::to_string),
            Err(error) => {
                tracing::warn!("Agent 自定义端点无效: {}", error);
                yield Ok(encode_client_event(&ClientStreamEvent::Error { code: "INVALID_REQUEST".to_string() }));
                return;
            }
        };
        let custom_model = match crate::gateway::providers::custom_model::validated_custom_model(&request) {
            Ok(options) => options.cloned(),
            Err(error) => {
                tracing::warn!("Agent 自定义模型参数无效: {}", error);
                yield Ok(encode_client_event(&ClientStreamEvent::Error { code: "INVALID_REQUEST".to_string() }));
                return;
            }
        };

        // 运行的工作区只取自请求：界面随后切换项目不会改变它，也不回退到界面当前浏览的项目
        let root = match resolve_run_workspace(request.agent.as_ref().and_then(|a| a.workspace.as_deref())) {
            Ok(root) => root,
            Err(error) => {
                tracing::warn!("Agent 工作区无效: {}", error);
                yield Ok(encode_client_event(&ClientStreamEvent::Error { code: "WORKSPACE_UNAVAILABLE".to_string() }));
                return;
            }
        };

        let workspace_lease = match root.as_deref().map(|root| workspace_manager.acquire_shared_workspace(root)).transpose() {
            Ok(lease) => lease,
            Err(error) => {
                tracing::warn!("Agent 工作区忙: {}", error);
                yield Ok(encode_client_event(&ClientStreamEvent::Error { code: "WORKSPACE_BUSY".to_string() }));
                return;
            }
        };

        let execution_mode = request.agent.as_ref().map(|config| config.execution_mode).unwrap_or_default();
        let vision = request.agent.as_ref().is_some_and(|config| config.vision);
        let web_search = request.web_search.unwrap_or(false);
        let mut tools_schema = crate::tools::get_agent_tools_schema();
        // 联网搜索开关关闭时不下发 web_search，尊重用户的离线选择
        if !web_search {
            tools_schema.retain(|schema| schema.get("function").and_then(|function| function.get("name")).and_then(|name| name.as_str()) != Some("web_search"));
        }
        if execution_mode == AgentExecutionMode::Readonly {
            tools_schema.retain(|schema| schema.get("function").and_then(|function| function.get("name")).and_then(|name| name.as_str())
                .map(|name| tool_risk(name) == Some(ToolRisk::Read)).unwrap_or(false));
        } else {
            let mcp_schema = mcp_manager.get_agent_tools_schema().await;
            let look_tool = format!("{}look", crate::computer::TOOL_PREFIX);
            // 不能接收图片的模型拿到截图会直接报错，只给视觉模型下发 look
            tools_schema.extend(mcp_schema.into_iter().filter(|schema| {
                vision || schema.get("function").and_then(|function| function.get("name")).and_then(|name| name.as_str()) != Some(look_tool.as_str())
            }));
        }

        let desktop_control = tools_schema.iter().any(|schema| {
            schema.get("function").and_then(|function| function.get("name")).and_then(|name| name.as_str())
                .is_some_and(|name| name.starts_with(crate::computer::TOOL_PREFIX))
        });
        let system_prompt = build_agent_system_prompt(request.locale, root.as_deref(), desktop_control, web_search);
        // 档位映射只覆盖 Chat Completions 兼容厂商；自定义模型显式关闭思考或改用其他协议时不再携带强度字段
        let custom_allows_effort = custom_model.as_ref().map_or(true, |options| {
            options.api_format == crate::types::ApiFormat::ChatCompletions
                && options.thinking != Some(crate::types::ThinkingMode::Off)
        });
        let reasoning_effort = request.reasoning_effort.filter(|_| custom_allows_effort).and_then(|level| {
            crate::gateway::providers::reasoning::native_effort(provider_id, base_url.as_deref(), &model, level)
        });
        let executor = HttpTurnExecutor {
            client: client.clone(),
            fallback_client,
            provider_id,
            base_url,
            api_key,
            model,
            system_prompt,
            tools_schema,
            reasoning_effort,
            effort_rejected: Arc::new(AtomicBool::new(false)),
            markerless: Arc::default(),
            tools_disabled: false,
            custom_model,
        };

        let resolved_window = request
            .agent
            .as_ref()
            .and_then(|a| a.context_window)
            .or_else(|| crate::gateway::agent::context_budget::model_context_window(&executor.model));
        let context_budget = ContextBudget::for_window(
            resolved_window,
            estimate_tokens(&executor.system_prompt) + estimate_tokens(&serde_json::Value::from(executor.tools_schema.clone()).to_string()),
        );
        let run_id = request.agent.as_ref().and_then(|a| a.run_id.clone()).unwrap_or_else(generate_run_id);
        let started_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        let run_info = RunInfo {
            run_id: run_id.clone(),
            conversation_id: request.agent.as_ref().and_then(|a| a.conversation_id.clone()),
            workspace: root.clone(),
            provider: provider_id,
            model: executor.model.clone(),
            execution_mode,
            started_at,
        };
        let run_handle = match runs.begin(run_info.clone()) {
            Ok(handle) => handle,
            Err(code) => {
                tracing::warn!("Agent 运行登记失败: {}", code);
                yield Ok(encode_client_event(&ClientStreamEvent::Error { code }));
                return;
            }
        };
        // 取消标志归运行登记所有，只由显式取消接口置位：SSE 断开只是订阅者离开，运行继续，客户端可重新连接
        let cancelled = Arc::clone(&run_handle.control().cancelled);
        let events = Arc::clone(&run_handle.control().events);
        let ledger = match root.as_deref() {
            Some(root) => match ChangeLedger::open(root, &crate::gateway::agent::checkpoint::default_storage_base(), &run_id) {
                Ok(ledger) => Some(Arc::new(std::sync::Mutex::new(ledger))),
                Err(error) => {
                    tracing::warn!("改动账本不可用: {}", error);
                    None
                }
            },
            None => None,
        };
        let agent_config = AgentLoopConfig {
            max_turns: request.agent.as_ref().and_then(|a| a.max_turns),
            permission_timeout_secs: 300,
            execution_mode,
            run_id: Some(run_id.clone()),
            conversation_id: run_info.conversation_id.clone(),
            processes: Some(Arc::clone(&run_handle.control().processes)),
            workspace_lock: root.as_deref().map(|root| workspace_manager.write_lock(root)),
            ledger,
            supplements: Some(Arc::clone(&run_handle.control().supplements)),
            context_budget: Some(context_budget),
            locale: request.locale,
            is_subagent: false,
            control_gate: Some(Arc::clone(crate::computer::global_control_gate())),
        };
        let supplements = Arc::clone(&run_handle.control().supplements);
        events.push(encode_client_event(&ClientStreamEvent::RunStarted {
            run_id: run_id.clone(),
            conversation_id: run_info.conversation_id.clone(),
            workspace: root.as_deref().map(crate::tools::display_path),
            execution_mode,
            provider: provider_id,
            model: run_info.model.clone(),
            started_at,
        }));
        let mut checkpoint = root.as_deref().map(|r| CheckpointStore::new(r, &run_id));

        // 运行产生的事件按序写入事件日志；心跳由订阅者在空闲时补发，不进日志
        let log_for_sink = Arc::clone(&events);
        let sink: EventSink = Arc::new(move |emit| {
            if let LoopEmit::Event(event) = emit {
                log_for_sink.push(encode_client_event(&event));
            }
        });

        let mut loop_messages = history_to_agent_messages(&request.messages);
        if let Some(current_time) = request.current_time.as_deref() {
            if let Some(AgentMessage::User { text, .. }) = loop_messages.iter_mut().rev().find(|m| matches!(m, AgentMessage::User { .. })) {
                text.insert_str(0, &build_time_note(request.locale, current_time));
            }
        }
        let exec = executor;
        let root_for_task = root.clone();
        let mcp_for_loop = Arc::clone(&mcp_manager);
        let log_for_task = Arc::clone(&events);
        tokio::spawn(async move {
            // 租约与运行登记归执行任务持有，SSE 断开后也不能提前允许恢复或复用同一运行编号。
            let _workspace_lease = workspace_lease;
            let run_handle = run_handle;
            let agent_loop = run_agent_loop_ext(
                loop_messages,
                exec.tools_schema.clone(),
                agent_config,
                &exec,
                &approvals,
                &mut checkpoint,
                &cancelled,
                &sink,
                root_for_task.as_deref(),
                &exec.client,
                Some(&mcp_for_loop),
            );
            let outcome = crate::computer::FOCUS_CANCELLED.scope(Arc::clone(&cancelled), agent_loop).await;
            // 运行结束后不再接受补充；未送达的补充由界面以“未送达”呈现
            supplements.close();
            let (event, status, reason) = terminal_event(outcome);
            log_for_task.push(encode_client_event(&event));
            run_handle.complete(status, reason);
            // 注销运行登记：事件日志随之结束并写入运行记录
            drop(run_handle);
        });

        // SSE 连接只是事件日志的订阅者：从头读取并实时推送，断开不影响运行
        for await frame in crate::gateway::agent::run_events::subscribe(events, 0) {
            yield frame;
        }
    }
}

/// 运行的终止事件与记录中的结局
fn terminal_event(outcome: Result<LoopOutcome, String>) -> (ClientStreamEvent, RunEndStatus, Option<String>) {
    match outcome {
        Ok(LoopOutcome::Completed { usage }) => {
            (ClientStreamEvent::Done { truncated: false, usage: Some(usage), reason: None, unknown: Vec::new() }, RunEndStatus::Completed, None)
        }
        Ok(LoopOutcome::MaxTurnsReached { usage }) => (
            ClientStreamEvent::Done { truncated: true, usage: Some(usage), reason: None, unknown: Vec::new() },
            RunEndStatus::Completed,
            Some("max_turns".to_string()),
        ),
        Ok(LoopOutcome::Truncated { usage }) => (
            ClientStreamEvent::Done { truncated: true, usage: Some(usage), reason: None, unknown: Vec::new() },
            RunEndStatus::Completed,
            Some("truncated".to_string()),
        ),
        Ok(LoopOutcome::LoopDetected { usage }) => (
            ClientStreamEvent::Done { truncated: false, usage: Some(usage), reason: Some(DONE_REASON_LOOP_DETECTED.to_string()), unknown: Vec::new() },
            RunEndStatus::Completed,
            Some(DONE_REASON_LOOP_DETECTED.to_string()),
        ),
        Ok(LoopOutcome::ContextOverflow { usage }) => (
            ClientStreamEvent::Done { truncated: false, usage: Some(usage), reason: Some(DONE_REASON_CONTEXT_OVERFLOW.to_string()), unknown: Vec::new() },
            RunEndStatus::Completed,
            Some(DONE_REASON_CONTEXT_OVERFLOW.to_string()),
        ),
        // 运行到这里时命令已终止并确认，MCP 等无法确认的操作列在 unknown 中
        Ok(LoopOutcome::Cancelled { unknown }) => (
            ClientStreamEvent::Done { truncated: false, usage: None, reason: Some(DONE_REASON_CANCELLED.to_string()), unknown },
            RunEndStatus::Cancelled,
            Some(DONE_REASON_CANCELLED.to_string()),
        ),
        Err(error) => {
            tracing::error!("Agent loop error: {}", error);
            (ClientStreamEvent::UpstreamError { message: upstream_error_summary(&error) }, RunEndStatus::Failed, Some("upstream_error".to_string()))
        }
    }
}

/// done 事件中表示运行已按请求取消并完成收尾
pub const DONE_REASON_CANCELLED: &str = "cancelled";
/// done 事件中表示消息超出模型窗口、折叠后仍放不下而停止
pub const DONE_REASON_CONTEXT_OVERFLOW: &str = "context_overflow";
/// run_note 事件的种类
pub const RUN_NOTE_CONTEXT_COMPACTED: &str = "context_compacted";
pub const RUN_NOTE_CONTEXT_OVERFLOW: &str = "context_overflow";
pub const RUN_NOTE_VERIFICATION_REMINDER: &str = "verification_reminder";
pub const RUN_NOTE_CHECKPOINT_WARNING: &str = "checkpoint_warning";

/// 解析请求携带的运行工作区；缺省表示该运行不绑定项目
pub fn resolve_run_workspace(workspace: Option<&str>) -> Result<Option<std::path::PathBuf>, String> {
    workspace.map(crate::tools::resolve_workspace_dir).transpose()
}

#[cfg(test)]
mod computer_control_unit_tests {
    use super::*;
    use crate::computer::vision::{CaptureMapping, CaptureSnapshot, ScreenFingerprint, VirtualScreenBounds};
    use crate::gateway::agent::permission::ApprovalDecision;

    fn dummy_call(id: &str, name: &str) -> ToolInvocation {
        ToolInvocation {
            id: id.to_string(),
            name: name.to_string(),
            arguments: serde_json::json!({}),
        }
    }

    fn static_snapshot(luma: u8) -> CaptureSnapshot {
        let vs = VirtualScreenBounds {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        };
        CaptureSnapshot {
            sequence: 1,
            mapping: CaptureMapping {
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                image_width: 960,
                image_height: 540,
            },
            virtual_screen: vs,
            monitors: vec![],
            target_hwnd: Some(42),
            window_title: Some("记事本".to_string()),
            elements: vec![],
            som_degraded_reason: None,
            captured_at_ms: 100,
            fingerprint: Some(ScreenFingerprint::from_uniform(luma)),
        }
    }

    #[tokio::test]
    async fn uipi_blocked_pauses_gate_and_resumes_on_human_assist() {
        let gate = Arc::new(ApprovalRegistry::new());
        let control_gate = Arc::new(crate::computer::ControlGate::new());
        let events: Arc<std::sync::Mutex<Vec<ClientStreamEvent>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink_events = Arc::clone(&events);
        let sink: EventSink = Arc::new(move |emit| {
            if let LoopEmit::Event(ev) = emit {
                sink_events.lock().unwrap().push(ev);
            }
        });
        let cancelled = AtomicBool::new(false);
        let mut tracker = crate::computer::risk::VisualStallTracker::new();
        let mut assist_seq = 0u32;
        let call = dummy_call("c1", "mcp__windows_mcp__click");

        let gate_ref = Arc::clone(&gate);
        let cg_ref = Arc::clone(&control_gate);
        let responder = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            assert_eq!(cg_ref.snapshot().status, crate::computer::ControlHudStatus::PausedUipi);
            let req_id = cg_ref.snapshot().pause_reason;
            assert_eq!(req_id.as_deref(), Some("uipi"));
            let (_, pending) = cg_ref.resume();
            let pending_id = pending.expect("暂停态应记录协助请求 ID");
            gate_ref.resolve(&pending_id, ApprovalDecision::once(true));
        });

        let (text, is_err) = handle_computer_tool_post_exec(
            &call,
            "UIPI_BLOCKED: 目标窗口需要管理员权限".to_string(),
            true,
            "点击确认按钮",
            Some("任务管理器".to_string()),
            false,
            None,
            &mut tracker,
            &gate,
            Some(&control_gate),
            "run-uipi",
            &mut assist_seq,
            5,
            &cancelled,
            &sink,
        )
        .await
        .expect("协助继续应正常返回");

        responder.await.unwrap();
        assert!(!is_err);
        assert!(text.contains("请先调用 look"));
        assert_eq!(control_gate.snapshot().status, crate::computer::ControlHudStatus::Running);

        let captured = events.lock().unwrap();
        assert!(captured.iter().any(|ev| matches!(
            ev,
            ClientStreamEvent::PermissionRequest { meta: Some(m), .. }
                if m.get("riskTier").and_then(|v| v.as_str()) == Some("assist")
        )));
    }

    #[tokio::test]
    async fn visual_stall_triggers_circuit_breaker_and_resets_after_assist() {
        let gate = Arc::new(ApprovalRegistry::new());
        let control_gate = Arc::new(crate::computer::ControlGate::new());
        let events: Arc<std::sync::Mutex<Vec<ClientStreamEvent>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink_events = Arc::clone(&events);
        let sink: EventSink = Arc::new(move |emit| {
            if let LoopEmit::Event(ev) = emit {
                sink_events.lock().unwrap().push(ev);
            }
        });
        let cancelled = AtomicBool::new(false);
        let mut tracker = crate::computer::risk::VisualStallTracker::new();
        let mut assist_seq = 0u32;

        let snap = static_snapshot(128);
        let look_call = dummy_call("look-0", "mcp__windows_mcp__look");
        let click_call = dummy_call("click-1", "mcp__windows_mcp__click");

        // 首次观察建基线，随后 3 轮「点击 -> 完全相同的截屏」命中画面停滞熔断
        let _ = handle_computer_tool_post_exec(
            &look_call,
            "基线".to_string(),
            false,
            "观察画面",
            Some("记事本".to_string()),
            false,
            Some(snap.clone()),
            &mut tracker,
            &gate,
            Some(&control_gate),
            "run-stall",
            &mut assist_seq,
            5,
            &cancelled,
            &sink,
        )
        .await
        .unwrap();

        for idx in 1..=2 {
            let _ = handle_computer_tool_post_exec(
                &click_call,
                "已点击".to_string(),
                false,
                "点击按钮",
                Some("记事本".to_string()),
                false,
                None,
                &mut tracker,
                &gate,
                Some(&control_gate),
                "run-stall",
                &mut assist_seq,
                5,
                &cancelled,
                &sink,
            )
            .await
            .unwrap();
            let _ = handle_computer_tool_post_exec(
                &dummy_call(&format!("look-{idx}"), "mcp__windows_mcp__look"),
                "仍一致".to_string(),
                false,
                "再次观察",
                Some("记事本".to_string()),
                false,
                Some(snap.clone()),
                &mut tracker,
                &gate,
                Some(&control_gate),
                "run-stall",
                &mut assist_seq,
                5,
                &cancelled,
                &sink,
            )
            .await
            .unwrap();
        }
        assert_eq!(assist_seq, 0);

        let _ = handle_computer_tool_post_exec(
            &click_call,
            "已点击".to_string(),
            false,
            "点击按钮",
            Some("记事本".to_string()),
            false,
            None,
            &mut tracker,
            &gate,
            Some(&control_gate),
            "run-stall",
            &mut assist_seq,
            5,
            &cancelled,
            &sink,
        )
        .await
        .unwrap();

        let gate_ref = Arc::clone(&gate);
        let cg_ref = Arc::clone(&control_gate);
        let responder = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            assert_eq!(cg_ref.snapshot().status, crate::computer::ControlHudStatus::PausedStalled);
            let (_, pending) = cg_ref.resume();
            gate_ref.resolve(&pending.unwrap(), ApprovalDecision::once(true));
        });

        let (text, is_err) = handle_computer_tool_post_exec(
            &dummy_call("look-3", "mcp__windows_mcp__look"),
            "第三轮无变化".to_string(),
            false,
            "再次观察",
            Some("记事本".to_string()),
            false,
            Some(snap),
            &mut tracker,
            &gate,
            Some(&control_gate),
            "run-stall",
            &mut assist_seq,
            5,
            &cancelled,
            &sink,
        )
        .await
        .unwrap();

        responder.await.unwrap();
        assert_eq!(assist_seq, 1);
        assert!(!is_err);
        assert!(text.contains("安全熔断提示"));
        assert_eq!(control_gate.snapshot().status, crate::computer::ControlHudStatus::Running);
    }

    #[tokio::test]
    async fn control_gate_wait_unblocks_on_resume_and_aborts_on_emergency_stop() {
        let control_gate = Arc::new(crate::computer::ControlGate::new());
        let cancelled = AtomicBool::new(false);
        let (sink, _events) = {
            let sink: EventSink = Arc::new(|_| {});
            (sink, ())
        };

        control_gate.trigger_takeover();
        assert_eq!(control_gate.snapshot().status, crate::computer::ControlHudStatus::PausedTakeover);

        let cg_resume = Arc::clone(&control_gate);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(35)).await;
            cg_resume.resume();
        });
        wait_control_gate_ready(&control_gate, &cancelled, &sink)
            .await
            .expect("恢复控制后应立刻放行");

        control_gate.trigger_takeover();
        let cg_stop = Arc::clone(&control_gate);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(35)).await;
            cg_stop.trigger_emergency_stop();
        });
        let err = wait_control_gate_ready(&control_gate, &cancelled, &sink)
            .await
            .expect_err("急停后挂起调用应立即中止");
        assert!(err.starts_with(crate::computer::EMERGENCY_ABORTED_PREFIX));
    }
}

