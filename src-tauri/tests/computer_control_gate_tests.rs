use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use yachiyo_desktop_lib::computer::risk::{
    RiskContext, DESKTOP_MEDIUM_AUTO_KEY, DESKTOP_SESSION_AUTH_KEY,
};
use yachiyo_desktop_lib::computer::vision::{
    CaptureMapping, CaptureSnapshot, ScreenRect, SomElement, VirtualScreenBounds,
};
use yachiyo_desktop_lib::computer::ControlGate;
use yachiyo_desktop_lib::gateway::agent::messages::AgentMessage;
use yachiyo_desktop_lib::gateway::agent::permission::{ApprovalDecision, ApprovalRegistry};
use yachiyo_desktop_lib::gateway::agent::runtime::{
    run_agent_loop, AgentLoopConfig, LoopEmit, LoopOutcome, TurnExecutor, TurnOutcome,
};
use yachiyo_desktop_lib::types::{AgentExecutionMode, ClientStreamEvent, ToolInvocation};

struct ScriptedExecutor {
    turns: Mutex<Vec<TurnOutcome>>,
}

impl ScriptedExecutor {
    fn new(turns: Vec<TurnOutcome>) -> Self {
        Self {
            turns: Mutex::new(turns),
        }
    }
}

impl TurnExecutor for ScriptedExecutor {
    fn execute(
        &self,
        _messages: &[AgentMessage],
        _sink: &yachiyo_desktop_lib::gateway::agent::runtime::EventSink,
    ) -> futures::future::BoxFuture<'_, Result<TurnOutcome, String>> {
        let next = self.turns.lock().unwrap().remove(0);
        Box::pin(async move { Ok(next) })
    }
}

fn collector() -> (
    yachiyo_desktop_lib::gateway::agent::runtime::EventSink,
    Arc<Mutex<Vec<ClientStreamEvent>>>,
) {
    let events: Arc<Mutex<Vec<ClientStreamEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let sink: yachiyo_desktop_lib::gateway::agent::runtime::EventSink =
        Arc::new(move |emit| {
            if let LoopEmit::Event(ev) = emit {
                sink_events.lock().unwrap().push(ev);
            }
        });
    (sink, events)
}

fn tool_turn(id: &str, name: &str, arguments: serde_json::Value) -> TurnOutcome {
    TurnOutcome {
        reasoning: String::new(),
        native: Vec::new(),
        text: String::new(),
        tool_calls: vec![ToolInvocation {
            id: id.to_string(),
            name: name.to_string(),
            arguments,
        }],
        usage: None,
    }
}

fn finish_turn(text: &str) -> TurnOutcome {
    TurnOutcome {
        reasoning: String::new(),
        native: Vec::new(),
        text: text.to_string(),
        tool_calls: vec![],
        usage: None,
    }
}

fn safe_notepad_context(password_elem_id: Option<u32>) -> RiskContext {
    let elements = password_elem_id
        .map(|id| {
            vec![SomElement {
                id,
                role: "Edit",
                name: "密码".to_string(),
                automation_id: "password-input".to_string(),
                rect: ScreenRect {
                    left: 120,
                    top: 220,
                    right: 320,
                    bottom: 250,
                },
                center: (220, 235),
                is_password: true,
            }]
        })
        .unwrap_or_default();

    RiskContext {
        session_authorized: false,
        session_auto_enabled: false,
        snapshot: Some(CaptureSnapshot {
            sequence: 1,
            mapping: CaptureMapping {
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                image_width: 960,
                image_height: 540,
            },
            virtual_screen: VirtualScreenBounds {
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
            },
            monitors: vec![],
            target_hwnd: Some(1001),
            window_title: Some("记事本".to_string()),
            elements,
            som_degraded_reason: None,
            captured_at_ms: 1,
            fingerprint: None,
        }),
        foreground_window_title: Some("记事本".to_string()),
        foreground_process_exe: Some("notepad.exe".to_string()),
        foreground_class_name: Some("Notepad".to_string()),
        foreground_elevated: false,
        target_point_window_title: Some("记事本".to_string()),
        target_point_process_exe: Some("notepad.exe".to_string()),
        target_point_elevated: false,
        focused_is_password: false,
        point_is_password: false,
    }
}

#[tokio::test]
async fn computer_control_first_takeover_always_prompts_and_unlocks_low_risk_reads() {
    let executor = ScriptedExecutor::new(vec![
        tool_turn("call-look", "mcp__windows_mcp__look", serde_json::json!({"scope": "screen"})),
        tool_turn("call-wait", "mcp__windows_mcp__wait", serde_json::json!({"duration_ms": 10})),
        finish_turn("已观察画面"),
    ]);
    let (sink, events) = collector();
    let gate = Arc::new(ApprovalRegistry::new());
    let control_gate = Arc::new(ControlGate::new());
    control_gate.set_risk_context_override(Some(safe_notepad_context(None)));
    let mut checkpoint = None;
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let gate_ref = Arc::clone(&gate);
    let approver = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
        gate_ref.resolve("run-cc1-call-look", ApprovalDecision::once(true));
    });

    let outcome = run_agent_loop(
        vec![AgentMessage::User {
            text: "看下桌面".to_string(),
            image_data_url: None,
        }],
        vec![],
        AgentLoopConfig {
            run_id: Some("run-cc1".to_string()),
            conversation_id: Some("conv-cc1".to_string()),
            execution_mode: AgentExecutionMode::Confirm,
            control_gate: Some(Arc::clone(&control_gate)),
            ..AgentLoopConfig::default()
        },
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        None,
        &http,
    )
    .await
    .unwrap();
    approver.await.unwrap();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    assert!(gate.is_allowed_for(Some("conv-cc1"), DESKTOP_SESSION_AUTH_KEY));

    let captured = events.lock().unwrap();
    let perm_requests: Vec<_> = captured
        .iter()
        .filter(|ev| matches!(ev, ClientStreamEvent::PermissionRequest { .. }))
        .collect();
    // 只有首次接管 look 弹出强制高危确认；授权后 wait 自动放行
    assert_eq!(perm_requests.len(), 1);
    match &perm_requests[0] {
        ClientStreamEvent::PermissionRequest { tool_name, meta, .. } => {
            assert_eq!(tool_name, "mcp__windows_mcp__look");
            let meta = meta.as_ref().expect("应携带桌面风控元数据");
            assert_eq!(meta.get("riskTier").and_then(|v| v.as_str()), Some("high"));
            assert_eq!(meta.get("allowSessionToggle").and_then(|v| v.as_bool()), Some(false));
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn computer_control_medium_risk_switches_between_step_confirm_and_session_auto() {
    let executor = ScriptedExecutor::new(vec![
        tool_turn("c1", "mcp__windows_mcp__click", serde_json::json!({"x": 120, "y": 140})),
        tool_turn("c2", "mcp__windows_mcp__type", serde_json::json!({"text": "hello"})),
        finish_turn("已输入"),
    ]);
    let (sink, events) = collector();
    let gate = Arc::new(ApprovalRegistry::new());
    gate.remember_session(Some("conv-cc2"), DESKTOP_SESSION_AUTH_KEY).unwrap();

    let control_gate = Arc::new(ControlGate::new());
    control_gate.set_risk_context_override(Some(safe_notepad_context(None)));
    let mut checkpoint = None;
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let gate_ref = Arc::clone(&gate);
    let approver = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
        // 用户在 c1 选择「本次控制会话自动放行」
        gate_ref.resolve("run-cc2-c1", ApprovalDecision::session());
    });

    let outcome = run_agent_loop(
        vec![AgentMessage::User {
            text: "点击并输入".to_string(),
            image_data_url: None,
        }],
        vec![],
        AgentLoopConfig {
            run_id: Some("run-cc2".to_string()),
            conversation_id: Some("conv-cc2".to_string()),
            execution_mode: AgentExecutionMode::Confirm,
            control_gate: Some(Arc::clone(&control_gate)),
            ..AgentLoopConfig::default()
        },
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        None,
        &http,
    )
    .await
    .unwrap();
    approver.await.unwrap();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    assert!(gate.is_allowed_for(Some("conv-cc2"), DESKTOP_MEDIUM_AUTO_KEY));
    assert!(control_gate.snapshot().session_auto_approve);

    let captured = events.lock().unwrap();
    let reqs: Vec<_> = captured
        .iter()
        .filter(|ev| matches!(ev, ClientStreamEvent::PermissionRequest { .. }))
        .collect();
    // 只有 c1 申请了审批，c2 在会话自动放行开启后自动通过
    assert_eq!(reqs.len(), 1);
    if let ClientStreamEvent::PermissionRequest { meta, .. } = &reqs[0] {
        let meta = meta.as_ref().unwrap();
        assert_eq!(meta.get("riskTier").and_then(|v| v.as_str()), Some("medium"));
        assert_eq!(meta.get("allowSessionToggle").and_then(|v| v.as_bool()), Some(true));
    }

    // 切回「每步确认（默认安全档）」后，下一步中风险交互必须重新弹出审批
    gate.forget_session(Some("conv-cc2"), DESKTOP_MEDIUM_AUTO_KEY);
    control_gate.set_session_auto_approve(false);

    let executor2 = ScriptedExecutor::new(vec![
        tool_turn("c3", "mcp__windows_mcp__scroll", serde_json::json!({"direction": "down", "amount": 2})),
        finish_turn("已滚动"),
    ]);
    let (sink2, events2) = collector();
    let gate_ref2 = Arc::clone(&gate);
    let approver2 = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
        gate_ref2.resolve("run-cc2b-c3", ApprovalDecision::once(true));
    });
    let outcome2 = run_agent_loop(
        vec![AgentMessage::User {
            text: "滚动".to_string(),
            image_data_url: None,
        }],
        vec![],
        AgentLoopConfig {
            run_id: Some("run-cc2b".to_string()),
            conversation_id: Some("conv-cc2".to_string()),
            execution_mode: AgentExecutionMode::Confirm,
            control_gate: Some(Arc::clone(&control_gate)),
            ..AgentLoopConfig::default()
        },
        &executor2,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink2,
        None,
        &http,
    )
    .await
    .unwrap();
    approver2.await.unwrap();
    assert!(matches!(outcome2, LoopOutcome::Completed { .. }));
    assert_eq!(
        events2
            .lock()
            .unwrap()
            .iter()
            .filter(|ev| matches!(ev, ClientStreamEvent::PermissionRequest { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn computer_control_high_risk_operations_never_bypassed_even_in_full_auto() {
    let executor = ScriptedExecutor::new(vec![
        tool_turn("h1", "mcp__windows_mcp__shortcut", serde_json::json!({"shortcut": "Alt+F4"})),
        tool_turn("h2", "mcp__windows_mcp__type", serde_json::json!({"element_id": 7, "text": "secret"})),
        finish_turn("完成"),
    ]);
    let (sink, events) = collector();
    let gate = Arc::new(ApprovalRegistry::new());
    // 即便已授予接管权、开启中风险自动放行、且运行在 FullAuto 模式，高危操作依然强制确认
    gate.remember_session(Some("conv-cc3"), DESKTOP_SESSION_AUTH_KEY).unwrap();
    gate.remember_session(Some("conv-cc3"), DESKTOP_MEDIUM_AUTO_KEY).unwrap();

    let control_gate = Arc::new(ControlGate::new());
    control_gate.set_risk_context_override(Some(safe_notepad_context(Some(7))));
    let mut checkpoint = None;
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let gate_ref = Arc::clone(&gate);
    let approver = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
        // 哪怕错误传入 ApprovalDecision::session()，高危操作也必须单次处理
        gate_ref.resolve("run-cc3-h1", ApprovalDecision::session());
        tokio::time::sleep(std::time::Duration::from_millis(35)).await;
        gate_ref.resolve("run-cc3-h2", ApprovalDecision::once(false));
    });

    let outcome = run_agent_loop(
        vec![AgentMessage::User {
            text: "关闭或填密码".to_string(),
            image_data_url: None,
        }],
        vec![],
        AgentLoopConfig {
            run_id: Some("run-cc3".to_string()),
            conversation_id: Some("conv-cc3".to_string()),
            execution_mode: AgentExecutionMode::FullAuto,
            control_gate: Some(Arc::clone(&control_gate)),
            ..AgentLoopConfig::default()
        },
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        None,
        &http,
    )
    .await
    .unwrap();
    approver.await.unwrap();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));

    let captured = events.lock().unwrap();
    let reqs: Vec<_> = captured
        .iter()
        .filter_map(|ev| match ev {
            ClientStreamEvent::PermissionRequest { tool_name, meta, .. } => {
                Some((tool_name.clone(), meta.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(reqs.len(), 2);
    for (_, meta) in &reqs {
        let m = meta.as_ref().unwrap();
        assert_eq!(m.get("riskTier").and_then(|v| v.as_str()), Some("high"));
        assert_eq!(m.get("allowSessionToggle").and_then(|v| v.as_bool()), Some(false));
    }
    assert_eq!(
        reqs[1].1.as_ref().unwrap().get("isPassword").and_then(|v| v.as_bool()),
        Some(true)
    );
}

#[tokio::test]
async fn computer_control_emergency_stop_aborts_pending_run_immediately() {
    let executor = ScriptedExecutor::new(vec![
        tool_turn("s1", "mcp__windows_mcp__click", serde_json::json!({"x": 10, "y": 10})),
        finish_turn("绝不应执行到这里"),
    ]);
    let (sink, _events) = collector();
    let gate = Arc::new(ApprovalRegistry::new());
    gate.remember_session(Some("conv-cc4"), DESKTOP_SESSION_AUTH_KEY).unwrap();

    let control_gate = Arc::new(ControlGate::new());
    control_gate.set_risk_context_override(Some(safe_notepad_context(None)));
    let mut checkpoint = None;
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let cg_stop = Arc::clone(&control_gate);
    let stopper = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        cg_stop.trigger_emergency_stop();
    });

    let outcome = run_agent_loop(
        vec![AgentMessage::User {
            text: "点击并触发急停".to_string(),
            image_data_url: None,
        }],
        vec![],
        AgentLoopConfig {
            run_id: Some("run-cc4".to_string()),
            conversation_id: Some("conv-cc4".to_string()),
            execution_mode: AgentExecutionMode::Confirm,
            permission_timeout_secs: 30,
            control_gate: Some(Arc::clone(&control_gate)),
            ..AgentLoopConfig::default()
        },
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        None,
        &http,
    )
    .await
    .unwrap();
    stopper.await.unwrap();

    assert!(matches!(outcome, LoopOutcome::Cancelled { .. }));
}
