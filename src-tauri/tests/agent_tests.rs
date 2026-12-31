use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use yachiyo_desktop_lib::gateway::agent::checkpoint::CheckpointStore;
use yachiyo_desktop_lib::gateway::agent::messages::{history_to_agent_messages, AgentMessage};
use yachiyo_desktop_lib::gateway::agent::permission::{ApprovalDecision, ApprovalRegistry};
use yachiyo_desktop_lib::gateway::agent::runtime::{
    run_agent_loop, AgentLoopConfig, LoopEmit, LoopOutcome, TurnExecutor, TurnOutcome,
};
use yachiyo_desktop_lib::gateway::agent::stream_agg::ToolCallAggregator;
use yachiyo_desktop_lib::gateway::providers::openai_compat::build_openai_agent_body;
use yachiyo_desktop_lib::gateway::stream::extract_openai_delta;
use yachiyo_desktop_lib::tools::get_agent_tools_schema;
use yachiyo_desktop_lib::types::{
    AgentExecutionMode, ClientHistoryMessage, ClientStreamEvent, ProviderId, TokenUsage, ToolInvocation,
};

struct TestWorkspace { _directory: tempfile::TempDir, root: std::path::PathBuf }
impl TestWorkspace { fn path(&self) -> &std::path::Path { &self.root } }
fn temp_workspace() -> TestWorkspace {
    let directory = tempfile::Builder::new().tempdir().unwrap();
    let root = directory.path().join("workspace");
    std::fs::create_dir(&root).unwrap();
    TestWorkspace { _directory: directory, root }
}
fn checkpoint_store(root: &std::path::Path, run: &str) -> CheckpointStore {
    CheckpointStore::with_storage(root, run, &root.parent().unwrap().join("checkpoint-storage"))
}

#[test]
fn test_history_to_agent_messages() {
    let history = vec![
        ClientHistoryMessage {
            role: "user".to_string(),
            text: "看下项目".to_string(),
            image_data_url: None,
            tool_calls: None,
            tool_call_id: None,
            tool_name: None,
            reasoning: None,
            native: None,
        },
        ClientHistoryMessage {
            role: "assistant".to_string(),
            text: "我先列目录".to_string(),
            image_data_url: None,
            tool_calls: Some(vec![ToolInvocation {
                id: "call-1".to_string(),
                name: "list_directory".to_string(),
                arguments: serde_json::json!({"path": "."}),
            }]),
            tool_call_id: None,
            tool_name: None,
            reasoning: Some("需要检查目录结构".to_string()),
            native: None,
        },
        ClientHistoryMessage {
            role: "tool".to_string(),
            text: "src/".to_string(),
            image_data_url: None,
            tool_calls: None,
            tool_call_id: Some("call-1".to_string()),
            tool_name: Some("list_directory".to_string()),
            reasoning: None,
            native: None,
        },
    ];
    let agent_msgs = history_to_agent_messages(&history);
    assert_eq!(agent_msgs.len(), 3);
    assert!(matches!(&agent_msgs[0], AgentMessage::User { text, .. } if text == "看下项目"));
    match &agent_msgs[1] {
        AgentMessage::Assistant { text, reasoning, tool_calls, .. } => {
            assert_eq!(text, "我先列目录");
            assert_eq!(reasoning, "需要检查目录结构");
            assert_eq!(tool_calls.len(), 1);
            assert_eq!(tool_calls[0].name, "list_directory");
        }
        _ => panic!("expected Assistant"),
    }
    assert!(matches!(&agent_msgs[2], AgentMessage::ToolResult { tool_call_id, name, content }
        if tool_call_id == "call-1" && name == "list_directory" && content == "src/"));
}

#[test]
fn test_openai_agent_body_structure() {
    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: None },
        AgentMessage::Assistant {
            text: "好的".to_string(),
            reasoning: String::new(), native: Vec::new(),
            tool_calls: vec![ToolInvocation {
                id: "call-1".to_string(),
                name: "read_file".to_string(),
                arguments: serde_json::json!({"path": "a.rs"}),
            }],
        },
        AgentMessage::ToolResult {
            tool_call_id: "call-1".to_string(),
            name: "read_file".to_string(),
            content: "fn main() {}".to_string(),
        },
    ];
    let tools = vec![serde_json::json!({
        "type": "function",
        "function": {"name": "read_file", "description": "read", "parameters": {"type": "object", "properties": {}}}
    })];
    let body = build_openai_agent_body(ProviderId::Openai, None, "test-model", &messages, "系统提示", &tools);
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["tool_choice"], "auto");
    assert_eq!(body["tools"].as_array().unwrap().len(), 1);
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs[0]["role"], "system");
    assert_eq!(msgs[1]["role"], "user");
    assert_eq!(msgs[2]["role"], "assistant");
    assert_eq!(msgs[2]["tool_calls"][0]["function"]["name"], "read_file");
    assert_eq!(msgs[2]["tool_calls"][0]["function"]["arguments"], "{\"path\":\"a.rs\"}");
    assert_eq!(msgs[3]["role"], "tool");
    assert_eq!(msgs[3]["tool_call_id"], "call-1");
    assert!(msgs[2].get("reasoning_content").is_none());
    assert!(body.get("max_tokens").is_none());
}

#[test]
fn test_deepseek_agent_body_replays_reasoning_and_sets_output_budget() {
    let call = |id: &str| ToolInvocation {
        id: id.to_string(),
        name: "read_file".to_string(),
        arguments: serde_json::json!({"path": "a.rs"}),
    };
    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: None },
        // 客户端重放的上一轮工具调用不含思维链
        AgentMessage::Assistant { text: String::new(), reasoning: String::new(), native: Vec::new(), tool_calls: vec![call("call-0")] },
        AgentMessage::ToolResult { tool_call_id: "call-0".to_string(), name: "read_file".to_string(), content: "旧".to_string() },
        AgentMessage::Assistant { text: "读过了".to_string(), reasoning: String::new(), native: Vec::new(), tool_calls: vec![] },
        AgentMessage::User { text: "再读一次".to_string(), image_data_url: None },
        AgentMessage::Assistant { text: String::new(), reasoning: "需要重新读取".to_string(), tool_calls: vec![call("call-1")], native: Vec::new() },
        AgentMessage::ToolResult { tool_call_id: "call-1".to_string(), name: "read_file".to_string(), content: "新".to_string() },
    ];
    let body = build_openai_agent_body(ProviderId::Deepseek, None, "deepseek-v4-flash", &messages, "系统提示", &[]);
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs[2]["reasoning_content"], "");
    assert_eq!(msgs[4]["reasoning_content"], "");
    assert_eq!(msgs[6]["reasoning_content"], "需要重新读取");
    assert_eq!(body["max_tokens"], 256_000);
}

#[test]
fn test_openai_tool_call_delta_extraction_and_aggregation() {
    let chunk1 = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-1","function":{"name":"write_file","arguments":""}}]}}]}"#;
    let delta1 = extract_openai_delta(chunk1).expect("should parse tool delta");
    assert_eq!(delta1.tool_calls.len(), 1);

    let chunk2 = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"path\":"}}]}}]}"#;
    let delta2 = extract_openai_delta(chunk2).expect("should parse args fragment");

    let chunk3 = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"a.rs\",\"content\":\"hi\"}"}}]}}]}"#;
    let delta3 = extract_openai_delta(chunk3).expect("should parse args tail");

    let mut agg = ToolCallAggregator::new();
    agg.push(&delta1.tool_calls[0]);
    agg.push(&delta2.tool_calls[0]);
    agg.push(&delta3.tool_calls[0]);
    let calls = agg.finish();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].parse_error, None);
    assert_eq!(calls[0].call.id, "call-1");
    assert_eq!(calls[0].call.name, "write_file");
    assert_eq!(calls[0].call.arguments["path"], "a.rs");
}

#[test]
fn test_aggregator_assigns_id_for_gemini_calls() {
    use yachiyo_desktop_lib::types::ToolCallStreamDelta;
    let mut agg = ToolCallAggregator::new();
    agg.push(&ToolCallStreamDelta::Gemini {
        call: ToolInvocation {
            id: String::new(),
            name: "read_file".to_string(),
            arguments: serde_json::json!({"path": "x"}),
        },
    });
    let calls = agg.finish();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].parse_error, None);
    assert!(!calls[0].call.id.is_empty());
}

#[test]
fn test_anthropic_agent_body_structure() {
    use yachiyo_desktop_lib::gateway::providers::anthropic::build_anthropic_agent_body;

    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: None },
        AgentMessage::Assistant {
            text: "好的".to_string(),
            reasoning: String::new(), native: Vec::new(),
            tool_calls: vec![ToolInvocation {
                id: "toolu_1".to_string(),
                name: "read_file".to_string(),
                arguments: serde_json::json!({"path": "a.rs"}),
            }],
        },
        AgentMessage::ToolResult {
            tool_call_id: "toolu_1".to_string(),
            name: "read_file".to_string(),
            content: "fn main() {}".to_string(),
        },
    ];
    let tools = vec![serde_json::json!({
        "type": "function",
        "function": {"name": "read_file", "description": "read", "parameters": {"type": "object", "properties": {}}}
    })];
    let body = build_anthropic_agent_body("claude-sonnet-5", &messages, "系统提示", &tools);

    assert_eq!(body["model"], "claude-sonnet-5");
    assert_eq!(body["system"], "系统提示");
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs[0]["role"], "user");
    assert_eq!(msgs[1]["role"], "assistant");
    assert_eq!(msgs[1]["content"][1]["type"], "tool_use");
    assert_eq!(msgs[1]["content"][1]["id"], "toolu_1");
    assert_eq!(msgs[1]["content"][1]["input"]["path"], "a.rs");
    assert_eq!(msgs[2]["role"], "user");
    assert_eq!(msgs[2]["content"][0]["type"], "tool_result");
    assert_eq!(msgs[2]["content"][0]["tool_use_id"], "toolu_1");
    assert_eq!(body["tools"][0]["name"], "read_file");
    assert!(body["tools"][0].get("input_schema").is_some());
}

#[test]
fn test_anthropic_tool_use_stream_extraction() {
    use yachiyo_desktop_lib::gateway::providers::anthropic::extract_anthropic_delta;

    let start = r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"write_file"}}"#;
    let args1 = r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a"}}"#;
    let args2 = r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":".rs\"}"}}"#;
    let stop = r#"{"type":"content_block_stop","index":1}"#;

    let mut agg = ToolCallAggregator::new();
    for chunk in [start, args1, args2, stop] {
        if let Some(delta) = extract_anthropic_delta(chunk) {
            for tc in &delta.tool_calls {
                agg.push(tc);
            }
        }
    }
    let calls = agg.finish();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].parse_error, None);
    assert_eq!(calls[0].call.id, "toolu_1");
    assert_eq!(calls[0].call.name, "write_file");
    assert_eq!(calls[0].call.arguments["path"], "a.rs");
}

#[test]
fn test_gemini_agent_body_structure() {
    use yachiyo_desktop_lib::gateway::providers::gemini::build_gemini_agent_body;

    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: None },
        AgentMessage::Assistant {
            text: "好的".to_string(),
            reasoning: String::new(), native: Vec::new(),
            tool_calls: vec![ToolInvocation {
                id: "call-gemini-0".to_string(),
                name: "read_file".to_string(),
                arguments: serde_json::json!({"path": "a.rs"}),
            }],
        },
        AgentMessage::ToolResult {
            tool_call_id: "call-gemini-0".to_string(),
            name: "read_file".to_string(),
            content: "fn main() {}".to_string(),
        },
    ];
    let tools = vec![serde_json::json!({
        "type": "function",
        "function": {"name": "read_file", "description": "read", "parameters": {"type": "object", "properties": {}}}
    })];
    let body = build_gemini_agent_body("gemini-3.7-flash", &messages, "系统提示", &tools);

    assert_eq!(body["systemInstruction"]["parts"][0]["text"], "系统提示");
    let contents = body["contents"].as_array().unwrap();
    assert_eq!(contents[0]["role"], "user");
    assert_eq!(contents[1]["role"], "model");
    assert_eq!(contents[1]["parts"][1]["functionCall"]["name"], "read_file");
    assert_eq!(contents[1]["parts"][1]["functionCall"]["args"]["path"], "a.rs");
    assert_eq!(contents[2]["role"], "user");
    assert_eq!(contents[2]["parts"][0]["functionResponse"]["name"], "read_file");
    assert_eq!(
        contents[2]["parts"][0]["functionResponse"]["response"]["result"],
        "fn main() {}"
    );
    assert_eq!(body["tools"][0]["functionDeclarations"][0]["name"], "read_file");
}

#[test]
fn test_gemini_function_call_extraction() {
    use yachiyo_desktop_lib::gateway::providers::gemini::extract_gemini_delta;

    let chunk = r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"list_directory","args":{"path":"."}}}]}}]}"#;
    let delta = extract_gemini_delta(chunk).expect("should parse functionCall");
    assert_eq!(delta.tool_calls.len(), 1);
    match &delta.tool_calls[0] {
        yachiyo_desktop_lib::types::ToolCallStreamDelta::Gemini { call } => {
            assert_eq!(call.name, "list_directory");
            assert_eq!(call.arguments["path"], ".");
        }
        _ => panic!("expected Gemini delta"),
    }
}

#[tokio::test]
async fn test_approval_registry_flow() {
    use yachiyo_desktop_lib::gateway::agent::permission::{ApprovalDecision, ApprovalRegistry};

    let registry = ApprovalRegistry::new();
    let rx = registry.register("req-1");
    assert!(registry.resolve(
        "req-1",
        ApprovalDecision::once(true)
    ));
    let decision = rx.await.expect("should receive decision");
    assert!(decision.approved);
    assert!(!registry.resolve("req-1", ApprovalDecision::deny()));
    assert!(!registry.resolve("req-404", ApprovalDecision::once(true)));
}

#[tokio::test]
async fn test_approval_registry_cancel() {
    use yachiyo_desktop_lib::gateway::agent::permission::ApprovalRegistry;

    let registry = ApprovalRegistry::new();
    let rx = registry.register("req-2");
    registry.cancel("req-2");
    assert!(rx.await.is_err(), "cancelled receiver should error");
}

#[test]
fn test_checkpoint_backup_and_rollback() {

    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    let original = "原内容 v1";
    std::fs::write(root.join("a.txt"), original).unwrap();

    let mut store = checkpoint_store(root, "run-test-1");
    assert!(store.backup_before_write("a.txt").unwrap());
    assert_eq!(store.entries().len(), 1);

    std::fs::write(root.join("a.txt"), "被改坏的内容").unwrap();

    let restored = store.rollback_all().unwrap();
    assert_eq!(restored, 1);
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), original);
}

#[test]
fn test_checkpoint_captures_new_files_and_protects_storage() {

    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    let mut store = checkpoint_store(root, "run-test-2");
    assert!(store.backup_before_write("new-file.txt").unwrap());
    assert!(store.backup_before_write(".yachiyo/checkpoints/x.txt").is_err());
    assert_eq!(store.entries().len(), 1);
}

#[test]
fn test_checkpoint_does_not_modify_gitignore() {

    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let mut store = checkpoint_store(root, "run-test-3");
    store.capture_turn(1).unwrap();
    assert!(!root.join(".gitignore").exists());
}

/// 脚本化执行器：按序返回预编排轮次，并记录收到的消息序列
struct ScriptedExecutor {
    turns: Mutex<Vec<TurnOutcome>>,
    seen: Mutex<Vec<Vec<AgentMessage>>>,
}

impl ScriptedExecutor {
    fn new(turns: Vec<TurnOutcome>) -> Self {
        Self { turns: Mutex::new(turns), seen: Mutex::new(Vec::new()) }
    }
}

impl TurnExecutor for ScriptedExecutor {
    fn execute(
        &self,
        messages: &[AgentMessage],
        _sink: &yachiyo_desktop_lib::gateway::agent::runtime::EventSink,
    ) -> futures::future::BoxFuture<'_, Result<TurnOutcome, String>> {
        self.seen.lock().unwrap().push(messages.to_vec());
        let next = self.turns.lock().unwrap().remove(0);
        Box::pin(async move { Ok(next) })
    }
}

fn collector() -> (yachiyo_desktop_lib::gateway::agent::runtime::EventSink, Arc<Mutex<Vec<ClientStreamEvent>>>) {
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

fn read_call(id: &str, path: &str) -> TurnOutcome {
    TurnOutcome {
        reasoning: String::new(), native: Vec::new(),
        text: "我先读文件".to_string(),
        tool_calls: vec![ToolInvocation {
            id: id.to_string(),
            name: "read_file".to_string(),
            arguments: serde_json::json!({ "path": path }),
        }],
        usage: None,
    }
}

#[tokio::test]
async fn test_loop_plain_text_completion() {
    let dir = temp_workspace();
    let executor = ScriptedExecutor::new(vec![TurnOutcome {
        reasoning: String::new(), native: Vec::new(),
        text: "任务完成".to_string(),
        tool_calls: vec![],
        usage: None,
    }]);
    let (sink, events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-1"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "hi".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    assert!(events.lock().unwrap().iter().all(|ev| !matches!(ev, ClientStreamEvent::ToolCall { .. })));
    assert_eq!(executor.seen.lock().unwrap()[0].len(), 1);
}

#[tokio::test]
async fn test_loop_multi_turn_chain() {
    let dir = temp_workspace();
    std::fs::write(dir.path().join("a.txt"), "内容").unwrap();
    let executor = ScriptedExecutor::new(vec![
        read_call("call-1", "a.txt"),
        TurnOutcome { reasoning: String::new(), native: Vec::new(), text: "读完了".to_string(), tool_calls: vec![], usage: None },
    ]);
    let (sink, events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-2"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "读 a.txt".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    let all = events.lock().unwrap();
    assert!(all.iter().any(|ev| matches!(ev, ClientStreamEvent::ToolCall { name, .. } if name == "read_file")));
    assert!(all.iter().any(|ev| matches!(ev, ClientStreamEvent::ToolResult { is_error: false, .. })));
    let second = &executor.seen.lock().unwrap()[1];
    assert_eq!(second.len(), 3);
    assert!(matches!(&second[2], AgentMessage::ToolResult { content, .. } if content.contains("内容")));
}

fn tool_call(id: &str, name: &str, arguments: serde_json::Value) -> ToolInvocation {
    ToolInvocation { id: id.to_string(), name: name.to_string(), arguments }
}

fn tool_event_order(events: &[ClientStreamEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|ev| match ev {
            ClientStreamEvent::ToolCall { id, .. } => Some(format!("call:{id}")),
            ClientStreamEvent::ToolResult { id, .. } => Some(format!("result:{id}")),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn test_loop_runs_independent_reads_concurrently_in_call_order() {
    let dir = temp_workspace();
    std::fs::write(dir.path().join("a.txt"), "甲").unwrap();
    std::fs::write(dir.path().join("b.txt"), "乙").unwrap();
    let executor = ScriptedExecutor::new(vec![
        TurnOutcome {
            reasoning: String::new(), native: Vec::new(),
            text: String::new(),
            tool_calls: vec![
                tool_call("call-a", "read_file", serde_json::json!({ "path": "a.txt" })),
                tool_call("call-b", "read_file", serde_json::json!({ "path": "b.txt" })),
                tool_call("call-ls", "list_directory", serde_json::json!({ "path": "." })),
            ],
            usage: None,
        },
        done_turn("读完了"),
    ]);
    let (sink, events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-concurrent"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "读两个文件".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    // 整段先全部标为执行中，再按调用顺序回填结果
    assert_eq!(
        tool_event_order(&events.lock().unwrap()),
        ["call:call-a", "call:call-b", "call:call-ls", "result:call-a", "result:call-b", "result:call-ls"]
    );
    let second = &executor.seen.lock().unwrap()[1];
    assert_eq!(second.len(), 5);
    assert!(matches!(&second[2], AgentMessage::ToolResult { tool_call_id, content, .. } if tool_call_id == "call-a" && content.contains('甲')));
    assert!(matches!(&second[3], AgentMessage::ToolResult { tool_call_id, content, .. } if tool_call_id == "call-b" && content.contains('乙')));
    assert!(matches!(&second[4], AgentMessage::ToolResult { tool_call_id, content, .. } if tool_call_id == "call-ls" && content.contains("a.txt")));
}

#[tokio::test]
async fn test_loop_reads_after_write_in_same_turn_see_new_content() {
    let dir = temp_workspace();
    std::fs::write(dir.path().join("a.txt"), "甲").unwrap();
    std::fs::write(dir.path().join("b.txt"), "乙").unwrap();
    let executor = ScriptedExecutor::new(vec![
        TurnOutcome {
            reasoning: String::new(), native: Vec::new(),
            text: String::new(),
            tool_calls: vec![
                tool_call("read-1", "read_file", serde_json::json!({ "path": "a.txt" })),
                tool_call("edit", "edit_file", serde_json::json!({ "path": "a.txt", "old_string": "甲", "new_string": "丙" })),
                tool_call("read-2", "read_file", serde_json::json!({ "path": "a.txt" })),
                tool_call("read-3", "read_file", serde_json::json!({ "path": "b.txt" })),
            ],
            usage: None,
        },
        done_turn("改好了"),
    ]);
    let (sink, events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-write-barrier"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();
    let mut config = AgentLoopConfig::default();
    config.execution_mode = AgentExecutionMode::FullAuto;

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "改 a.txt".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        config,
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    // 写操作是并发段的边界：之前的读取先完成，之后的读取等写入落地再一起并发
    assert_eq!(
        tool_event_order(&events.lock().unwrap()),
        ["call:read-1", "result:read-1", "call:edit", "result:edit", "call:read-2", "call:read-3", "result:read-2", "result:read-3"]
    );
    let second = &executor.seen.lock().unwrap()[1];
    assert!(matches!(&second[3], AgentMessage::ToolResult { tool_call_id, content, .. } if tool_call_id == "edit" && !content.contains("FS_")));
    assert!(matches!(&second[4], AgentMessage::ToolResult { tool_call_id, content, .. } if tool_call_id == "read-2" && content.contains('丙')));
    assert!(matches!(&second[5], AgentMessage::ToolResult { tool_call_id, content, .. } if tool_call_id == "read-3" && content.contains('乙')));
}

#[tokio::test]
async fn test_loop_carries_turn_reasoning_into_next_request() {
    let dir = temp_workspace();
    std::fs::write(dir.path().join("a.txt"), "内容").unwrap();
    let mut first = read_call("call-1", "a.txt");
    first.reasoning = "先读文件确认现状".to_string();
    first.native = vec![serde_json::json!({ "type": "thinking", "thinking": "", "signature": "sig-1" })];
    let executor = ScriptedExecutor::new(vec![
        first,
        TurnOutcome { reasoning: String::new(), native: Vec::new(), text: "读完了".to_string(), tool_calls: vec![], usage: None },
    ]);
    let (sink, _events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-reasoning"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    run_agent_loop(
        vec![AgentMessage::User { text: "读 a.txt".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();

    let second = &executor.seen.lock().unwrap()[1];
    assert!(matches!(&second[1], AgentMessage::Assistant { reasoning, .. } if reasoning == "先读文件确认现状"));
    assert!(matches!(&second[1], AgentMessage::Assistant { native, .. } if native.len() == 1 && native[0]["signature"] == "sig-1"));
}

#[tokio::test]
async fn test_loop_write_permission_denied() {
    let dir = temp_workspace();
    let executor = ScriptedExecutor::new(vec![
        TurnOutcome {
            reasoning: String::new(), native: Vec::new(),
            text: "我要写文件".to_string(),
            tool_calls: vec![ToolInvocation {
                id: "call-w".to_string(),
                name: "write_file".to_string(),
                arguments: serde_json::json!({ "path": "out.txt", "content": "x" }),
            }],
            usage: None,
        },
        TurnOutcome { reasoning: String::new(), native: Vec::new(), text: "好的，那我不写了".to_string(), tool_calls: vec![], usage: None },
    ]);
    let (sink, events) = collector();
    let gate = Arc::new(ApprovalRegistry::new());
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-3"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let gate_ref = Arc::clone(&gate);
    let handle = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        gate_ref.resolve("run-3-call-w", ApprovalDecision::deny());
    });

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "写 out.txt".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();
    handle.abort();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    let all = events.lock().unwrap();
    assert!(all.iter().any(|ev| matches!(ev, ClientStreamEvent::PermissionRequest { .. })));
    let result = all.iter().find(|ev| matches!(ev, ClientStreamEvent::ToolResult { .. })).unwrap();
    assert!(matches!(result, ClientStreamEvent::ToolResult { is_error: true, declined: true, .. }));
    assert!(yachiyo_desktop_lib::gateway::stream::encode_client_event(result).contains("\"declined\":true"), "界面据此显示“已拒绝”而不是失败");
    assert!(!dir.path().join("out.txt").exists());
}

#[tokio::test]
async fn test_loop_remembered_file_permission_does_not_approve_other_paths() {
    let dir = temp_workspace();
    let write_call = |id: &str| TurnOutcome {
        reasoning: String::new(), native: Vec::new(),
        text: "写".to_string(),
        tool_calls: vec![ToolInvocation {
            id: id.to_string(),
            name: "write_file".to_string(),
            arguments: serde_json::json!({ "path": format!("{}.txt", id), "content": "x" }),
        }],
        usage: None,
    };
    let executor = ScriptedExecutor::new(vec![
        write_call("w1"),
        write_call("w2"),
        TurnOutcome { reasoning: String::new(), native: Vec::new(), text: "完成".to_string(), tool_calls: vec![], usage: None },
    ]);
    let (sink, events) = collector();
    let gate = Arc::new(ApprovalRegistry::new());
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-4"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let gate_ref = Arc::clone(&gate);
    let approver = tokio::spawn(async move {
        for _ in 0..2 {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            gate_ref.resolve("run-4-w1", ApprovalDecision::session());
            gate_ref.resolve("run-4-w2", ApprovalDecision::session());
        }
    });

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "写两个文件".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();
    approver.abort();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    let all = events.lock().unwrap();
    let permission_count = all
        .iter()
        .filter(|ev| matches!(ev, ClientStreamEvent::PermissionRequest { .. }))
        .count();
    assert_eq!(permission_count, 2, "批准某文件不应放行其他文件路径");
    assert!(dir.path().join("w1.txt").exists());
    assert!(dir.path().join("w2.txt").exists());
}

#[tokio::test]
async fn test_loop_permission_timeout_treated_as_denied() {
    let dir = temp_workspace();
    let executor = ScriptedExecutor::new(vec![
        TurnOutcome {
            reasoning: String::new(), native: Vec::new(),
            text: "写".to_string(),
            tool_calls: vec![ToolInvocation {
                id: "w1".to_string(),
                name: "write_file".to_string(),
                arguments: serde_json::json!({ "path": "t.txt", "content": "x" }),
            }],
            usage: None,
        },
        TurnOutcome { reasoning: String::new(), native: Vec::new(), text: "超时了".to_string(), tool_calls: vec![], usage: None },
    ]);
    let (sink, events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-5"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "写".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig { max_turns: Some(12), permission_timeout_secs: 1, ..AgentLoopConfig::default() },
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    assert!(events.lock().unwrap().iter().any(|ev| matches!(ev, ClientStreamEvent::ToolResult { is_error: true, declined: false, .. })), "没人回应不等于用户拒绝");
    assert!(!dir.path().join("t.txt").exists());
}

#[tokio::test]
async fn test_loop_cancel_between_turns() {
    let dir = temp_workspace();
    let executor = ScriptedExecutor::new(vec![read_call("c1", ".")]);
    let (sink, _events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-6"));
    let cancelled = AtomicBool::new(true);
    let http = reqwest::Client::new();

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "列目录".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();
    assert!(matches!(outcome, LoopOutcome::Cancelled { .. }));
}

#[tokio::test]
async fn test_loop_usage_accumulates() {
    let dir = temp_workspace();
    let executor = ScriptedExecutor::new(vec![TurnOutcome {
        reasoning: String::new(), native: Vec::new(),
        text: "a".to_string(),
        tool_calls: vec![],
        usage: Some(TokenUsage {
            prompt_tokens: Some(10),
            completion_tokens: Some(5),
            total_tokens: Some(15),
            ..Default::default()
        }),
    }]);
    let (sink, _events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-7"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "hi".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();
    match outcome {
        LoopOutcome::Completed { usage } => assert_eq!(usage.total_tokens, Some(15)),
        _ => panic!("expected Completed"),
    }
}

#[tokio::test]
async fn test_loop_without_workspace_plain_completion() {
    // 无工作区时（无项目），模型直接输出文本回答（如“你能长任务运行吗”），Agent 模式应平滑完成
    let executor = ScriptedExecutor::new(vec![TurnOutcome {
        reasoning: String::new(), native: Vec::new(),
        text: "我当然可以帮你执行长任务啦～".to_string(),
        tool_calls: vec![],
        usage: Some(TokenUsage {
            prompt_tokens: Some(20),
            completion_tokens: Some(15),
            total_tokens: Some(35),
            ..Default::default()
        }),
    }]);
    let (sink, events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = None;
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "你能长任务运行吗".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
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

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    let evs = events.lock().unwrap();
    assert!(evs.iter().any(|ev| matches!(ev, ClientStreamEvent::Turn { index: 1, .. })));
    assert!(evs.iter().all(|ev| !matches!(ev, ClientStreamEvent::ToolCall { .. })));
}

#[tokio::test]
async fn test_loop_without_workspace_tool_interception() {
    // 无工作区时相对路径落在临时项目中，读取不存在的文件应安全返回工具错误，而不是导致系统崩溃
    let executor = ScriptedExecutor::new(vec![
        read_call("call-no-ws", "yachiyo-missing/package.json"),
        TurnOutcome {
            reasoning: String::new(), native: Vec::new(),
            text: "彩叶，请先在上方打开工作区文件夹哦～".to_string(),
            tool_calls: vec![],
            usage: None,
        },
    ]);
    let (sink, events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = None;
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "读 package.json".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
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

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    let evs = events.lock().unwrap();
    let has_tool_err = evs.iter().any(|ev| match ev {
        ClientStreamEvent::ToolResult { is_error, output, .. } => {
            *is_error && output.contains("package.json")
        }
        _ => false,
    });
    assert!(has_tool_err, "无工作区时读取临时项目中不存在的文件应安全返回错误");
}

#[tokio::test]
async fn test_loop_without_workspace_run_command_allowed_in_full_auto() {
    let executor = ScriptedExecutor::new(vec![
        TurnOutcome {
            reasoning: String::new(), native: Vec::new(),
            text: "我来查看系统状态～".to_string(),
            tool_calls: vec![ToolInvocation {
                id: "cmd1".to_string(),
                name: "run_command".to_string(),
                arguments: serde_json::json!({ "command": "echo 'system check ok'" }),
            }],
            usage: None,
        },
        TurnOutcome {
            reasoning: String::new(), native: Vec::new(),
            text: "系统检查完成啦！".to_string(),
            tool_calls: vec![],
            usage: None,
        },
    ]);
    let (sink, events) = collector();
    let gate = Arc::new(ApprovalRegistry::new());
    let mut checkpoint = None;
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let mut config = AgentLoopConfig::default();
    config.execution_mode = AgentExecutionMode::FullAuto;

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "帮我看看系统".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        config,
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

    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    let evs = events.lock().unwrap();
    let has_tool_success = evs.iter().any(|ev| match ev {
        ClientStreamEvent::ToolResult { is_error, output, .. } => {
            !*is_error && output.contains("system check ok")
        }
        _ => false,
    });
    assert!(has_tool_success, "无工作区全自动模式下应允许直接执行系统命令并获得输出");
}


fn read_tools() -> Vec<serde_json::Value> {
    vec![serde_json::json!({
        "type": "function",
        "function": {"name": "read_file", "description": "read", "parameters": {"type": "object", "properties": {}}}
    })]
}

#[test]
fn test_anthropic_agent_body_replays_native_blocks_with_caching() {
    use yachiyo_desktop_lib::gateway::providers::anthropic::build_anthropic_agent_body;

    let native = vec![
        serde_json::json!({ "type": "thinking", "thinking": "先看文件", "signature": "sig-1" }),
        serde_json::json!({ "type": "tool_use", "id": "toolu_1", "name": "read_file", "input": { "path": "a.rs" } }),
    ];
    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: None },
        AgentMessage::Assistant {
            text: String::new(),
            reasoning: String::new(),
            tool_calls: vec![ToolInvocation {
                id: "toolu_1".to_string(),
                name: "read_file".to_string(),
                arguments: serde_json::json!({ "path": "a.rs" }),
            }],
            native: native.clone(),
        },
        AgentMessage::ToolResult { tool_call_id: "toolu_1".to_string(), name: "read_file".to_string(), content: "fn main() {}".to_string() },
    ];
    let body = build_anthropic_agent_body("claude-opus-5-5", &messages, "角色设定\n\n<runtime>\n时间\n</runtime>", &read_tools());

    assert_eq!(body["messages"][1]["content"], serde_json::Value::Array(native));
    assert_eq!(body["cache_control"]["type"], "ephemeral");
    assert_eq!(body["system"][0]["text"], "角色设定");
    assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(body["system"][1]["text"], "<runtime>\n时间\n</runtime>");
    assert_eq!(body["max_tokens"], 64_000);
    assert_eq!(body["thinking"], serde_json::json!({ "type": "adaptive", "display": "summarized" }));
    assert!(body.get("output_config").is_none());
    assert_eq!(body["fallbacks"], "default");

    let legacy = build_anthropic_agent_body("claude-haiku-4-5", &messages, "系统提示", &read_tools());
    assert!(legacy.get("thinking").is_none());
    assert!(legacy.get("fallbacks").is_none());
}

#[test]
fn test_anthropic_turn_collector_rebuilds_blocks_and_drops_pre_fallback_reasoning() {
    use yachiyo_desktop_lib::gateway::providers::anthropic::AnthropicTurnCollector;

    let mut collector = AnthropicTurnCollector::new();
    for event in [
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"先读"}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-1"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
        r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"我看看"}}"#,
        r#"{"type":"content_block_stop","index":1}"#,
        r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_1","name":"read_file","input":{}}}"#,
        r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}"#,
        r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"a.rs\"}"}}"#,
        r#"{"type":"content_block_stop","index":2}"#,
    ] {
        collector.push(event);
    }
    let (blocks, calls) = collector.finish();
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0], serde_json::json!({ "type": "thinking", "thinking": "先读", "signature": "sig-1" }));
    assert_eq!(blocks[1]["text"], "我看看");
    assert_eq!(blocks[2]["input"]["path"], "a.rs");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].parse_error, None);
    assert_eq!(calls[0].call.id, "toolu_1");
    assert_eq!(calls[0].call.arguments["path"], "a.rs");

    let mut collector = AnthropicTurnCollector::new();
    for event in [
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":"sig-0"}}"#,
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":"部分回答"}}"#,
        r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_0","name":"read_file","input":{}}}"#,
        r#"{"type":"content_block_start","index":3,"content_block":{"type":"fallback","from":{"model":"claude-opus-5-5"},"to":{"model":"claude-opus-4-8"}}}"#,
        r#"{"type":"content_block_stop","index":3}"#,
        r#"{"type":"content_block_start","index":4,"content_block":{"type":"text","text":"续写"}}"#,
    ] {
        collector.push(event);
    }
    let (blocks, calls) = collector.finish();
    assert_eq!(blocks, vec![
        serde_json::json!({ "type": "text", "text": "部分回答" }),
        serde_json::json!({ "type": "text", "text": "续写" }),
    ]);
    assert!(calls.is_empty());
}

#[test]
fn test_gemini_turn_collector_keeps_function_call_signatures() {
    use yachiyo_desktop_lib::gateway::providers::gemini::{build_gemini_agent_body, GeminiTurnCollector};

    let mut collector = GeminiTurnCollector::new();
    collector.push(r#"{"candidates":[{"content":{"parts":[{"text":"思考摘要","thought":true}]}}]}"#);
    collector.push(r#"{"candidates":[{"content":{"parts":[{"text":"我先"}]}}]}"#);
    collector.push(r#"{"candidates":[{"content":{"parts":[{"text":"看看"},{"functionCall":{"name":"read_file","args":{"path":"a.rs"}},"thoughtSignature":"sig-g"}]}}]}"#);
    let parts = collector.finish();
    assert_eq!(parts, vec![
        serde_json::json!({ "text": "我先看看" }),
        serde_json::json!({ "functionCall": { "name": "read_file", "args": { "path": "a.rs" } }, "thoughtSignature": "sig-g" }),
    ]);

    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: None },
        AgentMessage::Assistant { text: "我先看看".to_string(), reasoning: String::new(), tool_calls: vec![], native: parts.clone() },
    ];
    let body = build_gemini_agent_body("gemini-3.8-flash", &messages, "系统提示", &read_tools());
    assert_eq!(body["contents"][1]["parts"], serde_json::Value::Array(parts));
    assert_eq!(body["generationConfig"]["thinkingConfig"]["includeThoughts"], true);
}

#[test]
fn test_openai_responses_agent_body_maps_history_and_replays_items() {
    use yachiyo_desktop_lib::gateway::providers::openai_responses::build_openai_responses_agent_body;

    let reasoning_item = serde_json::json!({ "type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "enc" });
    let call_item = serde_json::json!({ "type": "function_call", "id": "fc_1", "call_id": "call_2", "name": "read_file", "arguments": "{\"path\":\"b.rs\"}" });
    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: Some("data:image/png;base64,AAAA".to_string()) },
        // 客户端重放的历史轮次没有原生输出项，按 function_call 重建
        AgentMessage::Assistant {
            text: "好的".to_string(),
            reasoning: String::new(),
            tool_calls: vec![ToolInvocation { id: "call_1".to_string(), name: "read_file".to_string(), arguments: serde_json::json!({ "path": "a.rs" }) }],
            native: Vec::new(),
        },
        AgentMessage::ToolResult { tool_call_id: "call_1".to_string(), name: "read_file".to_string(), content: "旧".to_string() },
        AgentMessage::Assistant {
            text: String::new(),
            reasoning: String::new(),
            tool_calls: vec![],
            native: vec![reasoning_item.clone(), call_item.clone()],
        },
        AgentMessage::ToolResult { tool_call_id: "call_2".to_string(), name: "read_file".to_string(), content: "新".to_string() },
    ];
    let body = build_openai_responses_agent_body("gpt-6.1-sol", &messages, "系统提示", &read_tools());

    assert_eq!(body["instructions"], "系统提示");
    assert_eq!(body["store"], false);
    assert_eq!(body["include"], serde_json::json!(["reasoning.encrypted_content"]));
    assert_eq!(body["tools"][0], serde_json::json!({ "type": "function", "name": "read_file", "description": "read", "parameters": { "type": "object", "properties": {} } }));
    let input = body["input"].as_array().unwrap();
    assert_eq!(input[0]["content"][1], serde_json::json!({ "type": "input_image", "image_url": "data:image/png;base64,AAAA" }));
    assert_eq!(input[1], serde_json::json!({ "role": "assistant", "content": "好的" }));
    assert_eq!(input[2], serde_json::json!({ "type": "function_call", "call_id": "call_1", "name": "read_file", "arguments": "{\"path\":\"a.rs\"}" }));
    assert_eq!(input[3], serde_json::json!({ "type": "function_call_output", "call_id": "call_1", "output": "旧" }));
    assert_eq!(input[4], reasoning_item);
    assert_eq!(input[5], call_item);
    assert_eq!(input[6]["call_id"], "call_2");

    let legacy = build_openai_responses_agent_body("gpt-4.1", &messages, "系统提示", &read_tools());
    assert!(legacy.get("include").is_none());
}

#[test]
fn test_openai_responses_stream_extraction_and_collection() {
    use yachiyo_desktop_lib::gateway::providers::openai_responses::{extract_openai_responses_delta, ResponsesTurnCollector};

    let events = [
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"rs_1","summary":[]}}"#,
        r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"enc"}}"#,
        r#"{"type":"response.output_text.delta","output_index":1,"delta":"我先读"}"#,
        r#"{"type":"response.output_item.added","output_index":2,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"read_file","arguments":""}}"#,
        r#"{"type":"response.function_call_arguments.delta","output_index":2,"item_id":"fc_1","delta":"{\"path\":"}"#,
        r#"{"type":"response.function_call_arguments.delta","output_index":2,"item_id":"fc_1","delta":"\"a.rs\"}"}"#,
        r#"{"type":"response.output_item.done","output_index":2,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"read_file","arguments":"{\"path\":\"a.rs\"}"}}"#,
        r#"{"type":"response.completed","response":{"usage":{"input_tokens":120,"output_tokens":30,"total_tokens":150}}}"#,
    ];
    let mut agg = ToolCallAggregator::new();
    let mut collector = ResponsesTurnCollector::new();
    let mut text = String::new();
    let mut usage = None;
    for event in events {
        collector.push(event);
        if let Some(delta) = extract_openai_responses_delta(event) {
            if let Some(content) = delta.content { text.push_str(&content); }
            if delta.usage.is_some() { usage = delta.usage; }
            for tc in &delta.tool_calls { agg.push(tc); }
        }
    }
    assert_eq!(text, "我先读");
    assert_eq!(usage.and_then(|u| u.total_tokens), Some(150));
    let calls = agg.finish();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].parse_error, None);
    assert_eq!(calls[0].call.id, "call_1");
    assert_eq!(calls[0].call.arguments["path"], "a.rs");
    let items = collector.finish().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["encrypted_content"], "enc");
    assert_eq!(items[1]["call_id"], "call_1");

    let mut failed = ResponsesTurnCollector::new();
    failed.push(r#"{"type":"response.failed","response":{"error":{"code":"server_error","message":"boom"}}}"#);
    assert!(failed.finish().is_err());
}

#[test]
fn test_glm_agent_body_enables_preserved_thinking() {
    let call = ToolInvocation { id: "call-1".to_string(), name: "read_file".to_string(), arguments: serde_json::json!({ "path": "a.rs" }) };
    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: None },
        AgentMessage::Assistant { text: "上一轮".to_string(), reasoning: String::new(), tool_calls: vec![], native: Vec::new() },
        AgentMessage::User { text: "再读".to_string(), image_data_url: None },
        AgentMessage::Assistant { text: String::new(), reasoning: "需要读取".to_string(), tool_calls: vec![call], native: Vec::new() },
        AgentMessage::ToolResult { tool_call_id: "call-1".to_string(), name: "read_file".to_string(), content: "内容".to_string() },
    ];
    let body = build_openai_agent_body(ProviderId::Glm, None, "glm-5.3", &messages, "系统提示", &[]);
    assert_eq!(body["thinking"], serde_json::json!({ "type": "enabled", "clear_thinking": false }));
    let msgs = body["messages"].as_array().unwrap();
    assert!(msgs[2].get("reasoning_content").is_none());
    assert_eq!(msgs[4]["reasoning_content"], "需要读取");

    let hybrid = build_openai_agent_body(ProviderId::Glm, None, "glm-4.6", &messages, "系统提示", &[]);
    assert!(hybrid.get("thinking").is_none());
    assert!(hybrid["messages"][4].get("reasoning_content").is_none());
}

#[test]
fn test_third_party_agent_bodies_replay_reasoning_per_vendor() {
    let call = ToolInvocation { id: "call-1".to_string(), name: "read_file".to_string(), arguments: serde_json::json!({ "path": "a.rs" }) };
    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: None },
        AgentMessage::Assistant { text: "上一轮".to_string(), reasoning: String::new(), tool_calls: vec![], native: Vec::new() },
        AgentMessage::User { text: "再读".to_string(), image_data_url: None },
        AgentMessage::Assistant { text: String::new(), reasoning: "需要读取".to_string(), tool_calls: vec![call], native: Vec::new() },
        AgentMessage::ToolResult { tool_call_id: "call-1".to_string(), name: "read_file".to_string(), content: "内容".to_string() },
    ];

    let kimi = build_openai_agent_body(ProviderId::Openai, Some("https://api.moonshot.cn/v1"), "kimi-k3", &messages, "系统提示", &[]);
    assert_eq!(kimi["messages"][2]["reasoning_content"], "");
    assert_eq!(kimi["messages"][4]["reasoning_content"], "需要读取");
    assert!(kimi.get("reasoning_effort").is_none());

    let qwen = build_openai_agent_body(ProviderId::Openai, Some("https://dashscope.aliyuncs.com/compatible-mode/v1"), "qwen3.8-flash", &messages, "系统提示", &[]);
    assert!(qwen["messages"][2].get("reasoning_content").is_none());
    assert_eq!(qwen["messages"][4]["reasoning_content"], "需要读取");

    let minimax = build_openai_agent_body(ProviderId::Openai, Some("https://api.minimax.io/v1"), "MiniMax-M3", &messages, "系统提示", &[]);
    assert_eq!(minimax["reasoning_split"], true);
    assert!(minimax["messages"][2].get("reasoning_details").is_none());
    assert_eq!(minimax["messages"][4]["reasoning_details"][0]["text"], "需要读取");
    assert_eq!(minimax["messages"][4]["reasoning_details"][0]["format"], "MiniMax-response-v1");
    assert!(minimax["messages"][4].get("reasoning_content").is_none());

    let plain = build_openai_agent_body(ProviderId::Openai, Some("https://example.com/v1"), "kimi-k3", &messages, "系统提示", &[]);
    assert!(plain["messages"][4].get("reasoning_content").is_none());
}

#[test]
fn test_wire_protocol_uses_chat_completions_for_custom_openai_endpoints() {
    use yachiyo_desktop_lib::gateway::agent::runtime::WireProtocol;

    assert_eq!(WireProtocol::resolve(ProviderId::Openai, None), WireProtocol::Responses);
    assert_eq!(WireProtocol::resolve(ProviderId::Openai, Some("https://api.moonshot.cn/v1")), WireProtocol::ChatCompletions);
    assert_eq!(WireProtocol::resolve(ProviderId::Deepseek, None), WireProtocol::ChatCompletions);
    assert_eq!(WireProtocol::resolve(ProviderId::Claude, None), WireProtocol::Anthropic);
    assert_eq!(WireProtocol::resolve(ProviderId::Gemini, None), WireProtocol::Gemini);
}

fn done_turn(text: &str) -> TurnOutcome {
    TurnOutcome { reasoning: String::new(), native: Vec::new(), text: text.to_string(), tool_calls: vec![], usage: None }
}

#[tokio::test]
async fn test_loop_has_no_turn_cap_while_making_progress() {
    let dir = temp_workspace();
    let mut turns: Vec<TurnOutcome> = (0..20).map(|i| read_call(&format!("call-{i}"), &format!("file-{i}.txt"))).collect();
    turns.push(done_turn("读完了"));
    let executor = ScriptedExecutor::new(turns);
    let (sink, _events) = collector();
    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "逐个读".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &ApprovalRegistry::new(),
        &mut None,
        &AtomicBool::new(false),
        &sink,
        Some(dir.path()),
        &reqwest::Client::new(),
    )
    .await
    .unwrap();
    assert!(matches!(outcome, LoopOutcome::Completed { .. }));
    assert_eq!(executor.seen.lock().unwrap().len(), 21);
}

#[tokio::test]
async fn test_identical_tool_turns_are_nudged_then_stopped() {
    let dir = temp_workspace();
    std::fs::write(dir.path().join("a.txt"), "内容").unwrap();
    let turns: Vec<TurnOutcome> = (0..10).map(|i| read_call(&format!("call-{i}"), "a.txt")).collect();
    let executor = ScriptedExecutor::new(turns);
    let (sink, _events) = collector();
    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "读 a.txt".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &executor,
        &ApprovalRegistry::new(),
        &mut None,
        &AtomicBool::new(false),
        &sink,
        Some(dir.path()),
        &reqwest::Client::new(),
    )
    .await
    .unwrap();

    assert!(matches!(outcome, LoopOutcome::LoopDetected { .. }));
    let seen = executor.seen.lock().unwrap();
    // 第 3 轮后提醒、计数清零，再重复 3 轮后停止
    assert_eq!(seen.len(), 6);
    let nudged = seen[3].iter().any(|message| matches!(message, AgentMessage::ToolResult { content, .. } if content.contains("[循环提醒]")));
    assert!(nudged, "第 4 次请求应带上循环提醒");
    assert!(!seen[2].iter().any(|message| matches!(message, AgentMessage::ToolResult { content, .. } if content.contains("[循环提醒]"))));
}

struct RepetitionExecutor;

impl TurnExecutor for RepetitionExecutor {
    fn execute(
        &self,
        _messages: &[AgentMessage],
        _sink: &yachiyo_desktop_lib::gateway::agent::runtime::EventSink,
    ) -> futures::future::BoxFuture<'_, Result<TurnOutcome, String>> {
        Box::pin(async { Err(yachiyo_desktop_lib::gateway::agent::loop_guard::REPETITION_LOOP_DETECTED.to_string()) })
    }
}

#[tokio::test]
async fn test_stream_repetition_ends_the_run_as_loop_detected() {
    let (sink, _events) = collector();
    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "hi".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &RepetitionExecutor,
        &ApprovalRegistry::new(),
        &mut None,
        &AtomicBool::new(false),
        &sink,
        None,
        &reqwest::Client::new(),
    )
    .await
    .unwrap();
    assert!(matches!(outcome, LoopOutcome::LoopDetected { .. }));
}

/// 模拟一轮迟迟不结束的上游请求（长时间思考或超长输出），记录其 Future 是否被丢弃
struct HangingExecutor {
    dropped: Arc<AtomicBool>,
}

struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl TurnExecutor for HangingExecutor {
    fn execute(
        &self,
        _messages: &[AgentMessage],
        _sink: &yachiyo_desktop_lib::gateway::agent::runtime::EventSink,
    ) -> futures::future::BoxFuture<'_, Result<TurnOutcome, String>> {
        let flag = DropFlag(Arc::clone(&self.dropped));
        Box::pin(async move {
            let _flag = flag;
            futures::future::pending::<Result<TurnOutcome, String>>().await
        })
    }
}

#[tokio::test]
async fn test_cancel_drops_in_flight_upstream_turn() {
    let (sink, _events) = collector();
    let dropped = Arc::new(AtomicBool::new(false));
    let executor = HangingExecutor { dropped: Arc::clone(&dropped) };
    let cancelled = Arc::new(AtomicBool::new(false));
    let trigger = Arc::clone(&cancelled);
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        trigger.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        run_agent_loop(
            vec![AgentMessage::User { text: "hi".to_string(), image_data_url: None }],
            get_agent_tools_schema(),
            AgentLoopConfig::default(),
            &executor,
            &ApprovalRegistry::new(),
            &mut None,
            &cancelled,
            &sink,
            None,
            &reqwest::Client::new(),
        ),
    )
    .await
    .expect("取消后应立即结束，而不是等上游这一轮跑完")
    .unwrap();
    assert!(matches!(outcome, LoopOutcome::Cancelled { .. }));
    assert!(dropped.load(std::sync::atomic::Ordering::SeqCst), "进行中的上游请求 Future 必须被丢弃以断开连接");
}

#[test]
fn test_tool_loop_detector_catches_short_cycles_only() {
    use yachiyo_desktop_lib::gateway::agent::loop_guard::{ToolLoopDetector, ToolLoopVerdict};

    let call = |path: &str| vec![ToolInvocation { id: "x".to_string(), name: "read_file".to_string(), arguments: serde_json::json!({ "path": path }) }];
    let mut detector = ToolLoopDetector::default();
    let output = |text: &str| vec![text.to_string()];
    // A、B 两步交替且结果不变：第 3 个周期结束时判定为循环
    let sequence = ["a", "b", "a", "b", "a"];
    for path in sequence {
        assert_eq!(detector.record(&call(path), &output(path)), ToolLoopVerdict::Progressing);
    }
    assert_eq!(detector.record(&call("b"), &output("b")), ToolLoopVerdict::Nudge);

    // 结果在变化时连续轮询 20 次才提醒。
    let mut polling = ToolLoopDetector::default();
    for round in 0..19 {
        assert_eq!(polling.record(&call("status"), &output(&format!("第 {round} 次"))), ToolLoopVerdict::Progressing);
    }
    assert_eq!(polling.record(&call("status"), &output("第 19 次")), ToolLoopVerdict::Nudge);
}

#[test]
fn test_repetition_detector_flags_degenerate_output_only() {
    use yachiyo_desktop_lib::gateway::agent::loop_guard::RepetitionDetector;

    let mut looping = RepetitionDetector::default();
    let sentence = "我需要再检查一下这个文件的内容，确认配置项是否正确。";
    let tripped = (0..40).any(|_| looping.push(sentence));
    assert!(tripped);

    let mut normal = RepetitionDetector::default();
    let tripped = (0..400).any(|i| normal.push(&format!("第 {i} 步：读取模块 {} 并记录它导出的接口。", i * 7)));
    assert!(!tripped);

    let mut divider = RepetitionDetector::default();
    assert!(!(0..200).any(|_| divider.push("==========\n")));

    // 不同字符很少的短周期复读不满足样本规则，靠末尾的严格周期规则兜住
    let mut short_period = RepetitionDetector::default();
    assert!(!(0..300).any(|_| short_period.push("好的")));
    assert!((0..2000).any(|_| short_period.push("好的")));
}

#[test]
fn test_ark_agent_body_replays_encrypted_thinking_within_the_run() {
    let call = ToolInvocation { id: "call-1".to_string(), name: "read_file".to_string(), arguments: serde_json::json!({ "path": "a.rs" }) };
    let messages = vec![
        AgentMessage::User { text: "读 a.rs".to_string(), image_data_url: None },
        AgentMessage::Assistant { text: String::new(), reasoning: "思考摘要".to_string(), tool_calls: vec![call.clone()], native: vec![serde_json::json!({ "encrypted_content": "密文-abc" })] },
        AgentMessage::ToolResult { tool_call_id: "call-1".to_string(), name: "read_file".to_string(), content: "内容".to_string() },
    ];
    let ark = build_openai_agent_body(ProviderId::Openai, Some("https://ark.cn-beijing.volces.com/api/v3"), "doubao-seed-2-1-pro-260915", &messages, "系统提示", &[]);
    assert_eq!(ark["messages"][2]["encrypted_content"], "密文-abc");
    assert_eq!(ark["messages"][2]["reasoning_content"], "思考摘要");

    // 其他厂商不带加密块；客户端重放的历史没有 native，也不带
    let other = build_openai_agent_body(ProviderId::Openai, Some("https://api.moonshot.cn/v1"), "kimi-k3", &messages, "系统提示", &[]);
    assert!(other["messages"][2].get("encrypted_content").is_none());
    let replayed = vec![
        AgentMessage::User { text: "x".to_string(), image_data_url: None },
        AgentMessage::Assistant { text: String::new(), reasoning: String::new(), tool_calls: vec![call], native: Vec::new() },
    ];
    let body = build_openai_agent_body(ProviderId::Openai, Some("https://ark.cn-beijing.volces.com/api/v3"), "doubao-seed-2-1-pro-260915", &replayed, "系统提示", &[]);
    assert!(body["messages"][2].get("encrypted_content").is_none());
}

#[test]
fn test_hunyuan_and_qianfan_agent_bodies_replay_non_empty_reasoning() {
    let call = ToolInvocation { id: "call-1".to_string(), name: "read_file".to_string(), arguments: serde_json::json!({}) };
    let messages = vec![
        AgentMessage::User { text: "读".to_string(), image_data_url: None },
        AgentMessage::Assistant { text: String::new(), reasoning: "需要读取".to_string(), tool_calls: vec![call.clone()], native: Vec::new() },
        AgentMessage::ToolResult { tool_call_id: "call-1".to_string(), name: "read_file".to_string(), content: "内容".to_string() },
        AgentMessage::Assistant { text: String::new(), reasoning: String::new(), tool_calls: vec![call], native: Vec::new() },
    ];
    for (url, model) in [("https://tokenhub.tencentmaas.com/v1", "hy3"), ("https://qianfan.baidubce.com/v2", "ernie-5.1")] {
        let body = build_openai_agent_body(ProviderId::Openai, Some(url), model, &messages, "系统提示", &[]);
        assert_eq!(body["messages"][2]["reasoning_content"], "需要读取", "{model}");
        assert!(body["messages"][4].get("reasoning_content").is_none(), "{model}");
    }
}

#[test]
fn screenshot_messages_keep_only_the_latest_image() {
    use yachiyo_desktop_lib::gateway::agent::runtime::{attach_screenshot, SCREENSHOT_MESSAGE};
    let mut messages = vec![AgentMessage::User { text: "看看游戏".to_string(), image_data_url: None }];
    attach_screenshot(&mut messages, "data:image/png;base64,AAAA".to_string());
    attach_screenshot(&mut messages, "data:image/png;base64,BBBB".to_string());
    let images: Vec<Option<&str>> = messages
        .iter()
        .map(|message| match message {
            AgentMessage::User { image_data_url, .. } => image_data_url.as_deref(),
            _ => None,
        })
        .collect();
    assert_eq!(images, vec![None, None, Some("data:image/png;base64,BBBB")]);
    assert!(matches!(&messages[1], AgentMessage::User { text, .. } if text.starts_with(SCREENSHOT_MESSAGE) && text.contains("已省略")));
}

#[test]
fn anthropic_merges_screenshot_into_tool_result_turn() {
    use yachiyo_desktop_lib::gateway::providers::anthropic::build_anthropic_agent_body;
    let messages = vec![
        AgentMessage::User { text: "看看画面".to_string(), image_data_url: None },
        AgentMessage::Assistant {
            text: String::new(),
            reasoning: String::new(),
            tool_calls: vec![ToolInvocation { id: "c1".to_string(), name: "mcp__windows_mcp__look".to_string(), arguments: serde_json::json!({}) }],
            native: Vec::new(),
        },
        AgentMessage::ToolResult { tool_call_id: "c1".to_string(), name: "mcp__windows_mcp__look".to_string(), content: "已截取".to_string() },
        AgentMessage::User { text: "【系统附图】".to_string(), image_data_url: Some("data:image/png;base64,AAAA".to_string()) },
    ];
    let body = build_anthropic_agent_body("claude-sonnet-5-5", &messages, "system", &[]);
    let turns = body["messages"].as_array().unwrap();
    assert_eq!(turns.len(), 3, "截图并入工具结果所在的用户消息");
    let last = turns[2]["content"].as_array().unwrap();
    assert_eq!(last[0]["type"], "tool_result");
    assert_eq!(last.last().unwrap()["type"], "image");
}

/// 本地假上游：带 reasoning_effort 的请求返回 400，其余返回一段正常的流式回复；记录每次请求体
async fn effort_rejecting_upstream() -> (String, Arc<Mutex<Vec<serde_json::Value>>>) {
    use axum::{body::Body, extract::State, http::StatusCode, response::Response, routing::post, Json, Router};
    let seen: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
    async fn handle(State(seen): State<Arc<Mutex<Vec<serde_json::Value>>>>, Json(body): Json<serde_json::Value>) -> Response {
        let rejected = body.get("reasoning_effort").is_some();
        seen.lock().unwrap().push(body);
        if rejected {
            return Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(Body::from(r#"{"error":{"message":"Unsupported value: reasoning_effort"}}"#))
                .unwrap();
        }
        let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"好的\"}}]}\n\ndata: [DONE]\n\n";
        Response::builder().header("content-type", "text/event-stream").body(Body::from(sse)).unwrap()
    }
    let app = Router::new().route("/chat/completions", post(handle)).with_state(Arc::clone(&seen));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), seen)
}

#[tokio::test]
async fn test_rejected_reasoning_effort_retries_without_it_and_notifies() {
    use yachiyo_desktop_lib::gateway::agent::runtime::{HttpTurnExecutor, NOTICE_REASONING_EFFORT_REJECTED};

    let (base_url, seen) = effort_rejecting_upstream().await;
    let executor = HttpTurnExecutor {
        client: reqwest::Client::new(),
        fallback_client: None,
        provider_id: ProviderId::Openai,
        base_url: Some(base_url),
        api_key: "test-key".to_string(),
        model: "test-model".to_string(),
        system_prompt: "system".to_string(),
        tools_schema: Vec::new(),
        reasoning_effort: Some("max"),
        effort_rejected: Arc::new(AtomicBool::new(false)),
        markerless: Arc::default(),
        tools_disabled: false,
        custom_model: None,
    };
    let (sink, events) = collector();
    let messages = vec![AgentMessage::User { text: "hi".to_string(), image_data_url: None }];

    let outcome = executor.execute(&messages, &sink).await.expect("档位被拒后应去掉强度字段重发成功");
    assert_eq!(outcome.text, "好的");
    assert!(events.lock().unwrap().iter().any(|event| matches!(event,
        ClientStreamEvent::Notice { code } if code == NOTICE_REASONING_EFFORT_REJECTED)));
    {
        let requests = seen.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[0]["reasoning_effort"], "max");
        assert!(requests[1].get("reasoning_effort").is_none());
    }

    // 同一运行的后续轮次不再携带被拒的档位，也不再重复提示
    events.lock().unwrap().clear();
    executor.execute(&messages, &sink).await.unwrap();
    assert_eq!(seen.lock().unwrap().len(), 3);
    assert!(seen.lock().unwrap()[2].get("reasoning_effort").is_none());
    assert!(events.lock().unwrap().iter().all(|event| !matches!(event, ClientStreamEvent::Notice { .. })));
}

struct TruncatedExecutor;

impl TurnExecutor for TruncatedExecutor {
    fn execute(
        &self,
        _messages: &[AgentMessage],
        _sink: &yachiyo_desktop_lib::gateway::agent::runtime::EventSink,
    ) -> futures::future::BoxFuture<'_, Result<TurnOutcome, String>> {
        Box::pin(async { Err(yachiyo_desktop_lib::gateway::agent::runtime::OUTPUT_TRUNCATED.to_string()) })
    }
}

#[tokio::test]
async fn test_truncated_turn_ends_the_run_as_truncated() {
    let (sink, _events) = collector();
    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "hi".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig::default(),
        &TruncatedExecutor,
        &ApprovalRegistry::new(),
        &mut None,
        &AtomicBool::new(false),
        &sink,
        None,
        &reqwest::Client::new(),
    )
    .await
    .unwrap();
    assert!(matches!(outcome, LoopOutcome::Truncated { .. }));
}

#[test]
fn test_output_limit_stop_detection_per_protocol() {
    use yachiyo_desktop_lib::gateway::agent::runtime::{is_output_limit_stop, WireProtocol};

    assert!(is_output_limit_stop(WireProtocol::ChatCompletions, r#"{"choices":[{"delta":{},"finish_reason":"length"}]}"#));
    assert!(!is_output_limit_stop(WireProtocol::ChatCompletions, r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#));
    assert!(!is_output_limit_stop(WireProtocol::ChatCompletions, r#"{"choices":[{"delta":{"content":"\"length\""}}]}"#));
    assert!(is_output_limit_stop(WireProtocol::Anthropic, r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#));
    assert!(is_output_limit_stop(WireProtocol::Gemini, r#"{"candidates":[{"finishReason":"MAX_TOKENS"}]}"#));
    assert!(is_output_limit_stop(
        WireProtocol::Responses,
        r#"{"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}}"#,
    ));
}

#[test]
fn test_upstream_error_summary_prefers_upstream_message() {
    use yachiyo_desktop_lib::gateway::agent::runtime::upstream_error_summary;

    assert_eq!(
        upstream_error_summary(r#"上游返回错误 400 Bad Request: {"error":{"message":"Invalid reasoning_effort","type":"invalid_request_error"}}"#),
        "上游返回错误 400 Bad Request：Invalid reasoning_effort",
    );
    assert_eq!(upstream_error_summary("上游网络错误: connection refused"), "上游网络错误: connection refused");
    let long = format!("上游返回错误 500: {}", "界".repeat(400));
    let summary = upstream_error_summary(&long);
    assert_eq!(summary.chars().count(), 301);
    assert!(summary.ends_with('…'));
}

/// 本地假上游（Anthropic Messages 协议）：记录请求路径、鉴权头与请求体，返回一段正常的流式回复
async fn anthropic_upstream() -> (String, Arc<Mutex<Vec<(String, Option<String>, serde_json::Value)>>>) {
    use axum::{body::Body, extract::State, http::{HeaderMap, Uri}, response::Response, routing::post, Json, Router};
    type Seen = Arc<Mutex<Vec<(String, Option<String>, serde_json::Value)>>>;
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    async fn handle(State(seen): State<Seen>, uri: Uri, headers: HeaderMap, Json(body): Json<serde_json::Value>) -> Response {
        let key = headers.get("x-api-key").and_then(|v| v.to_str().ok()).map(String::from);
        seen.lock().unwrap().push((uri.path().to_string(), key, body));
        let sse = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"好的\"}}\n\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
        );
        Response::builder().header("content-type", "text/event-stream").body(Body::from(sse)).unwrap()
    }
    let app = Router::new().route("/v1/messages", post(handle)).with_state(Arc::clone(&seen));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}/v1"), seen)
}

#[tokio::test]
async fn test_custom_model_agent_turn_uses_selected_anthropic_format() {
    use yachiyo_desktop_lib::gateway::agent::runtime::HttpTurnExecutor;
    use yachiyo_desktop_lib::types::CustomModelOptions;

    let (base_url, seen) = anthropic_upstream().await;
    let custom: CustomModelOptions = serde_json::from_value(serde_json::json!({
        "apiFormat": "anthropic_messages",
        "maxOutputTokens": 4000,
        "thinking": "on",
        "temperature": 0.4,
        "topP": 0.9
    }))
    .unwrap();
    let executor = HttpTurnExecutor {
        client: reqwest::Client::new(),
        fallback_client: None,
        provider_id: ProviderId::Openai,
        base_url: Some(base_url),
        api_key: "test-key".to_string(),
        model: "relay-claude".to_string(),
        system_prompt: "system".to_string(),
        tools_schema: Vec::new(),
        reasoning_effort: None,
        effort_rejected: Arc::new(AtomicBool::new(false)),
        markerless: Arc::default(),
        tools_disabled: false,
        custom_model: Some(custom),
    };
    let (sink, _events) = collector();
    let messages = vec![AgentMessage::User { text: "hi".to_string(), image_data_url: None }];

    let outcome = executor.execute(&messages, &sink).await.expect("自定义 Anthropic 格式应按 Messages 协议解析");
    assert_eq!(outcome.text, "好的");
    // message_start 只带输入、message_delta 只带输出，合并后两者都在
    let usage = outcome.usage.expect("应汇总本轮用量");
    assert_eq!((usage.prompt_tokens, usage.completion_tokens), (Some(5), Some(2)));
    let requests = seen.lock().unwrap();
    let (path, key, body) = &requests[0];
    assert_eq!(path, "/v1/messages");
    assert_eq!(key.as_deref(), Some("test-key"));
    assert_eq!(body["max_tokens"], 4000);
    assert_eq!(body["thinking"], serde_json::json!({ "type": "enabled", "budget_tokens": 2000 }));
    assert_eq!(body["top_p"], 0.9);
    // 开启思考时不再发送 temperature，也不带官方 Claude 专属的 effort 与服务端回退
    assert!(body.get("temperature").is_none());
    assert!(body.get("output_config").is_none());
    assert!(body.get("fallbacks").is_none());
}

#[test]
fn test_malformed_tool_json_rejected_without_silent_empty_fallback() {
    use yachiyo_desktop_lib::gateway::providers::anthropic::AnthropicTurnCollector;
    use yachiyo_desktop_lib::types::ToolCallStreamDelta;

    // 1. ToolCallAggregator 对残缺 JSON 与非对象 JSON 显式返回 parse_error
    let mut agg = ToolCallAggregator::new();
    agg.push(&ToolCallStreamDelta::Openai {
        index: 0,
        id: Some("call-bad".to_string()),
        name: Some("write_file".to_string()),
        arguments_fragment: Some("{\"path\":\"a.rs\"".to_string()),
    });
    agg.push(&ToolCallStreamDelta::Openai {
        index: 1,
        id: Some("call-array".to_string()),
        name: Some("list_directory".to_string()),
        arguments_fragment: Some("[1,2]".to_string()),
    });
    agg.push(&ToolCallStreamDelta::Openai {
        index: 2,
        id: Some("call-empty".to_string()),
        name: Some("git_status".to_string()),
        arguments_fragment: Some(String::new()),
    });
    let calls = agg.finish();
    assert_eq!(calls.len(), 3);
    assert!(calls[0].parse_error.is_some());
    assert!(calls[1].parse_error.is_some());
    assert_eq!(calls[2].parse_error, None);
    assert_eq!(calls[2].call.arguments, serde_json::json!({}));

    // 2. AnthropicTurnCollector 对断流未收到 stop 的残缺 JSON 同样显式报错，且 native 保留合法对象外壳
    let mut collector = AnthropicTurnCollector::new();
    collector.push(r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_bad","name":"write_file","input":{}}}"#);
    collector.push(r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"x"}}"#);
    let (blocks, anthropic_calls) = collector.finish();
    assert_eq!(anthropic_calls.len(), 1);
    assert!(anthropic_calls[0].parse_error.is_some());
    assert!(blocks[0]["input"].is_object());
}

#[tokio::test]
async fn test_loop_returns_json_error_without_executing_and_melts_down() {
    use yachiyo_desktop_lib::gateway::agent::runtime::CheckedTurnOutcome;

    struct MalformedExecutor;
    impl TurnExecutor for MalformedExecutor {
        fn execute(
            &self,
            _: &[AgentMessage],
            _: &yachiyo_desktop_lib::gateway::agent::runtime::EventSink,
        ) -> futures::future::BoxFuture<'_, Result<TurnOutcome, String>> {
            Box::pin(async { unreachable!() })
        }

        fn execute_checked(
            &self,
            _: &[AgentMessage],
            _: &yachiyo_desktop_lib::gateway::agent::runtime::EventSink,
        ) -> futures::future::BoxFuture<'_, Result<CheckedTurnOutcome, String>> {
            Box::pin(async {
                let mut tool_errors = std::collections::HashMap::new();
                tool_errors.insert(0, "工具参数 JSON 解析失败: EOF".to_string());
                Ok(CheckedTurnOutcome {
                    outcome: TurnOutcome {
                        text: String::new(),
                        reasoning: String::new(),
                        tool_calls: vec![ToolInvocation {
                            id: "bad-write".to_string(),
                            name: "write_file".to_string(),
                            arguments: serde_json::json!({}),
                        }],
                        usage: None,
                        native: Vec::new(),
                    },
                    tool_errors,
                })
            })
        }
    }

    let dir = temp_workspace();
    let (sink, events) = collector();
    let gate = ApprovalRegistry::new();
    let mut checkpoint = Some(checkpoint_store(dir.path(), "run-bad-json"));
    let cancelled = AtomicBool::new(false);
    let http = reqwest::Client::new();

    let outcome = run_agent_loop(
        vec![AgentMessage::User { text: "写文件".to_string(), image_data_url: None }],
        get_agent_tools_schema(),
        AgentLoopConfig { max_turns: Some(10), ..AgentLoopConfig::default() },
        &MalformedExecutor,
        &gate,
        &mut checkpoint,
        &cancelled,
        &sink,
        Some(dir.path()),
        &http,
    )
    .await
    .unwrap();

    // 连续 3 轮触发 Nudge，再次连续 3 轮触发 LoopDetected 熔断
    assert!(matches!(outcome, LoopOutcome::LoopDetected { .. }));
    let all = events.lock().unwrap();
    assert!(!all.iter().any(|ev| matches!(ev, ClientStreamEvent::PermissionRequest { .. })), "参数 JSON 失败不得触发权限弹窗");
    assert!(all.iter().any(|ev| matches!(ev, ClientStreamEvent::ToolResult { is_error: true, output, .. } if output.contains("参数 JSON 校验失败"))));
}

#[test]
fn test_retry_after_parsing_and_exponential_jitter_bounds() {
    use std::time::{Duration, UNIX_EPOCH};
    use yachiyo_desktop_lib::gateway::agent::runtime::{
        compute_retry_delay, exponential_backoff_bounds_ms, parse_retry_after_value,
        UPSTREAM_MAX_RETRY_AFTER_SECS,
    };

    let now = UNIX_EPOCH + Duration::from_secs(1_445_412_400); // 2015-10-21 07:26:40 GMT
    assert_eq!(parse_retry_after_value("0", now), Some(Duration::ZERO));
    assert_eq!(parse_retry_after_value(" 12 ", now), Some(Duration::from_secs(12)));
    assert_eq!(parse_retry_after_value("1.5", now), Some(Duration::from_millis(1500)));
    assert_eq!(parse_retry_after_value("-1", now), None);
    assert_eq!(parse_retry_after_value("NaN", now), None);
    // Wed, 21 Oct 2015 07:28:00 GMT == 1_445_412_480 (80 秒之后)
    assert_eq!(
        parse_retry_after_value("Wed, 21 Oct 2015 07:28:00 GMT", now),
        Some(Duration::from_secs(80))
    );
    // 过期时间收敛为 0
    assert_eq!(
        parse_retry_after_value("Wed, 21 Oct 2015 07:20:00 GMT", now),
        Some(Duration::ZERO)
    );

    // 指数退避随 attempt 增长且带 ±25% 抖动
    let (min1, max1) = exponential_backoff_bounds_ms(1);
    let (min2, max2) = exponential_backoff_bounds_ms(2);
    let (min3, max3) = exponential_backoff_bounds_ms(3);
    assert!(max1 < min2 && max2 < min3, "退避区间应严格递增: {min1}..{max1}, {min2}..{max2}, {min3}..{max3}");
    for attempt in 1..=3 {
        let (min_ms, max_ms) = exponential_backoff_bounds_ms(attempt);
        let d = compute_retry_delay(attempt, None).unwrap();
        assert!(d.as_millis() as u64 >= min_ms && d.as_millis() as u64 <= max_ms);
    }

    // 显式 Retry-After <= 上限时保留下界 + 正向抖动；超出上限时熔断返回 None
    let d_ra = compute_retry_delay(1, Some(Duration::from_secs(2))).unwrap();
    assert!(d_ra >= Duration::from_secs(2) && d_ra <= Duration::from_millis(2250));
    assert!(compute_retry_delay(1, Some(Duration::from_secs(UPSTREAM_MAX_RETRY_AFTER_SECS + 1))).is_none());
}

#[tokio::test]
async fn only_a_local_service_that_is_not_running_is_reported_without_retrying() {
    use yachiyo_desktop_lib::gateway::agent::runtime::is_transient_send_error;

    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let url = format!("http://127.0.0.1:{port}/v1/chat/completions");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let refused = client.post(&url).send().await.unwrap_err();
    assert!(!is_transient_send_error(&refused, &url));
    // 远程服务连不上多半是网络一时不稳
    assert!(is_transient_send_error(&refused, "https://api.example.com/v1/chat/completions"));

    // 本机服务已经接受连接、中途断开，可能正在加载模型
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/chat/completions", listener.local_addr().unwrap());
    tokio::spawn(async move { drop(listener.accept().await) });
    let dropped = client.post(&url).send().await.unwrap_err();
    assert!(is_transient_send_error(&dropped, &url));
}

#[tokio::test]
async fn test_http_429_respects_retry_after_and_circuit_breaks_excessive_wait() {
    use axum::{body::Body, extract::State, http::StatusCode, response::Response, routing::post, Router};
    use std::sync::atomic::AtomicUsize;
    use yachiyo_desktop_lib::gateway::agent::runtime::HttpTurnExecutor;

    #[derive(Clone)]
    struct MockState {
        calls: Arc<AtomicUsize>,
        retry_after: &'static str,
    }

    async fn spawn_429(retry_after: &'static str) -> (String, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let state = MockState { calls: Arc::clone(&calls), retry_after };
        async fn handle(State(state): State<MockState>) -> Response {
            let n = state.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                return Response::builder()
                    .status(StatusCode::TOO_MANY_REQUESTS)
                    .header("retry-after", state.retry_after)
                    .body(Body::from(r#"{"error":{"message":"rate limited"}}"#))
                    .unwrap();
            }
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"恢复成功\"}}]}\n\ndata: [DONE]\n\n";
            Response::builder()
                .header("content-type", "text/event-stream")
                .body(Body::from(sse))
                .unwrap()
        }
        let app = Router::new().route("/chat/completions", post(handle)).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), calls)
    }

    let make_exec = |base_url: String| HttpTurnExecutor {
        client: reqwest::Client::new(),
        fallback_client: None,
        provider_id: ProviderId::Openai,
        base_url: Some(base_url),
        api_key: "test-key".to_string(),
        model: "test-model".to_string(),
        system_prompt: "system".to_string(),
        tools_schema: Vec::new(),
        reasoning_effort: None,
        effort_rejected: Arc::new(AtomicBool::new(false)),
        markerless: Arc::default(),
        tools_disabled: false,
        custom_model: None,
    };

    // 1. 短 Retry-After（1 秒）等待后成功重试
    let (url_ok, calls_ok) = spawn_429("1").await;
    let (sink, _) = collector();
    let msgs = vec![AgentMessage::User { text: "hi".to_string(), image_data_url: None }];
    let started = std::time::Instant::now();
    let out = make_exec(url_ok).execute(&msgs, &sink).await.expect("429 后应按 Retry-After 重试恢复");
    assert_eq!(out.text, "恢复成功");
    assert_eq!(calls_ok.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(started.elapsed() >= std::time::Duration::from_millis(900));

    // 2. 超长 Retry-After（3600 秒）立即熔断返回错误，不空等
    let (url_break, calls_break) = spawn_429("3600").await;
    let started = std::time::Instant::now();
    let err = make_exec(url_break).execute(&msgs, &sink).await.err().expect("超长 Retry-After 应立即熔断");
    assert!(err.contains("429"));
    assert_eq!(calls_break.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
}

#[tokio::test]
async fn test_thought_text_and_unfinished_tool_disconnects_recover() {
    use axum::{body::Body, extract::State, response::Response, routing::post, Router};
    use futures::stream;
    use std::sync::atomic::AtomicUsize;
    use yachiyo_desktop_lib::gateway::agent::runtime::HttpTurnExecutor;

    #[derive(Clone, Copy)]
    enum FirstAttemptMode {
        PureThoughtError,
        PureThoughtEarlyEof,
        TextThenError,
        ToolCallThenError,
    }

    async fn spawn_flaky(mode: FirstAttemptMode) -> (String, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        let state = (Arc::clone(&calls), mode);
        async fn handle(State((calls, mode)): State<(Arc<AtomicUsize>, FirstAttemptMode)>) -> Response {
            let n = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if n == 0 {
                let first_chunk = match mode {
                    FirstAttemptMode::PureThoughtError | FirstAttemptMode::PureThoughtEarlyEof => {
                        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"正在思考\"}}]}\n\n"
                    }
                    FirstAttemptMode::TextThenError => {
                        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"想\"}},{\"delta\":{}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"已有正文\"}}]}\n\n"
                    }
                    FirstAttemptMode::ToolCallThenError => {
                        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"想\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\"\"}}]}}]}\n\n"
                    }
                };
                if matches!(mode, FirstAttemptMode::PureThoughtEarlyEof) {
                    return Response::builder()
                        .header("content-type", "text/event-stream")
                        .body(Body::from(first_chunk))
                        .unwrap();
                }
                let s = stream::unfold(0u8, move |stage| async move {
                    match stage {
                        0 => Some((
                            Ok::<_, std::io::Error>(axum::body::Bytes::from(first_chunk)),
                            1,
                        )),
                        1 => {
                            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                            Some((
                                Err(std::io::Error::new(std::io::ErrorKind::ConnectionReset, "boom")),
                                2,
                            ))
                        }
                        _ => None,
                    }
                });
                return Response::builder()
                    .header("content-type", "text/event-stream")
                    .body(Body::from_stream(s))
                    .unwrap();
            }
            let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"完整思考\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"最终结论\"}}]}\n\ndata: [DONE]\n\n";
            Response::builder()
                .header("content-type", "text/event-stream")
                .body(Body::from(sse))
                .unwrap()
        }
        let app = Router::new().route("/chat/completions", post(handle)).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), calls)
    }

    let msgs = vec![AgentMessage::User { text: "hi".to_string(), image_data_url: None }];
    for mode in [FirstAttemptMode::PureThoughtError, FirstAttemptMode::PureThoughtEarlyEof] {
        let (url, calls) = spawn_flaky(mode).await;
        let exec = HttpTurnExecutor {
            client: reqwest::Client::new(),
            fallback_client: None,
            provider_id: ProviderId::Openai,
            base_url: Some(url),
            api_key: "k".to_string(),
            model: "m".to_string(),
            system_prompt: "sys".to_string(),
            tools_schema: Vec::new(),
            reasoning_effort: None,
            effort_rejected: Arc::new(AtomicBool::new(false)),
            markerless: Arc::default(),
            tools_disabled: false,
            custom_model: None,
        };
        let (sink, events) = collector();
        let checked = exec.execute_checked(&msgs, &sink).await.expect("纯思考断流应可恢复重试");
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(checked.outcome.reasoning, "完整思考");
        assert_eq!(checked.outcome.text, "最终结论");
        assert!(events.lock().unwrap().iter().any(|ev| matches!(ev, ClientStreamEvent::Thought { text } if text.contains("正在重试"))));
    }

    for mode in [FirstAttemptMode::TextThenError, FirstAttemptMode::ToolCallThenError] {
        let (url, calls) = spawn_flaky(mode).await;
        let exec = HttpTurnExecutor {
            client: reqwest::Client::new(),
            fallback_client: None,
            provider_id: ProviderId::Openai,
            base_url: Some(url),
            api_key: "k".to_string(),
            model: "m".to_string(),
            system_prompt: "sys".to_string(),
            tools_schema: Vec::new(),
            reasoning_effort: None,
            effort_rejected: Arc::new(AtomicBool::new(false)),
            markerless: Arc::default(),
            tools_disabled: false,
            custom_model: None,
        };
        let (sink, _) = collector();
        let outcome = exec.execute_checked(&msgs, &sink).await.unwrap().outcome;
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(outcome.tool_calls.is_empty());
        assert_eq!(outcome.reasoning, "完整思考");
        let expected = if matches!(mode, FirstAttemptMode::TextThenError) { "已有正文最终结论" } else { "最终结论" };
        assert_eq!(outcome.text, expected);
    }
}

#[test]
fn reliability_new_results_reset_warning_but_alternation_does_not() {
    use yachiyo_desktop_lib::gateway::agent::loop_guard::{ToolLoopDetector, ToolLoopVerdict::*};
    let mut detector = ToolLoopDetector::default();
    let mut record = |path: &str| detector.record(&read_call("x", path).tool_calls, &[path.to_owned()]);
    for path in ["a", "a", "a", "b", "b", "b"] {
        assert_ne!(record(path), Stop);
    }
    let mut detector = ToolLoopDetector::default();
    let mut record = |path: &str| detector.record(&read_call("x", path).tool_calls, &[path.to_owned()]);
    for i in 0..2 {
        for path in ["a", "b", "a", "b", "a"] {
            assert_eq!(record(path), Progressing);
        }
        assert_eq!(record("b"), if i == 0 { Nudge } else { Stop });
    }
}

#[test]
fn reliability_changing_poll_has_a_wider_limit() {
    use yachiyo_desktop_lib::gateway::agent::loop_guard::{ToolLoopDetector, ToolLoopVerdict::*};
    let mut detector = ToolLoopDetector::default();
    for i in 1..=40 {
        let verdict = detector.record(&read_call("x", "status").tool_calls, &[i.to_string()]);
        assert_eq!(verdict, match i { 20 => Nudge, 40 => Stop, _ => Progressing });
    }
}

use yachiyo_desktop_lib::gateway::agent::runtime::HttpTurnExecutor;

const END: &str = "data: [DONE]\n\n";
const READ: &str = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\\\"path\\\":\\\"a.txt\\\"}\"}}]}}]}\n\n";

fn fragment(text: &str) -> String {
    format!("data: {}\n\n", serde_json::json!({"choices":[{"delta":{"content":text}}]}))
}

async fn scripted_sse(replies: Vec<String>) -> (HttpTurnExecutor, Arc<Mutex<Vec<serde_json::Value>>>) {
    use futures::StreamExt;
    use axum::{body::Body, routing::post, Json, Router};
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    let app = Router::new().route("/chat/completions", post(move |Json(body): Json<serde_json::Value>| {
        let mut log = seen.lock().unwrap();
        let reply = replies[log.len().min(replies.len() - 1)].clone();
        log.push(body);
        async move {
            if reply == "挂起" {
                return std::future::pending().await;
            }
            if let Some(part) = reply.strip_suffix("断开") {
                let chunk = axum::body::Bytes::copy_from_slice(part.as_bytes());
                let stream = futures::stream::iter([Ok(chunk)]).chain(futures::stream::once(async {
                    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                    Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset))
                }));
                Body::from_stream(stream)
            } else {
                Body::from(reply)
            }
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (HttpTurnExecutor {
        client: reqwest::Client::new(), fallback_client: None, provider_id: ProviderId::Openai,
        base_url: Some(format!("http://{addr}")), api_key: "k".into(), model: "m".into(),
        system_prompt: "sys".into(), tools_schema: get_agent_tools_schema(), reasoning_effort: None,
        effort_rejected: Arc::new(AtomicBool::new(false)),
        markerless: Arc::default(),
        tools_disabled: false, custom_model: None,
    }, requests)
}

fn task_messages() -> Vec<AgentMessage> {
    vec![AgentMessage::User { text: "读文件".into(), image_data_url: None }]
}

async fn run_script(exec: &HttpTurnExecutor, cancel: &AtomicBool, sink: &yachiyo_desktop_lib::gateway::agent::runtime::EventSink) -> LoopOutcome {
    let dir = temp_workspace();
    std::fs::write(dir.path().join("a.txt"), "内容").unwrap();
    run_agent_loop(task_messages(), get_agent_tools_schema(), AgentLoopConfig::default(),
        exec, &ApprovalRegistry::new(), &mut None, cancel, sink, Some(dir.path()), &exec.client).await.unwrap()
}

#[tokio::test]
async fn reliability_loop_summary_is_streamed_and_cannot_run_tools() {
    let mut replies = vec![format!("{READ}{END}"); 6];
    replies.push(format!("{}{READ}data: {{\"usage\":{{\"completion_tokens\":9}},\"choices\":[]}}\n\n{END}", fragment("读完，等待指示")));
    let (exec, log) = scripted_sse(replies).await;
    let (sink, events) = collector();
    let result = run_script(&exec, &AtomicBool::new(false), &sink).await;
    assert_eq!(log.lock().unwrap().len(), 7);
    assert_eq!(log.lock().unwrap()[6]["tool_choice"], "none");
    assert!(matches!(result, LoopOutcome::LoopDetected { usage } if usage.completion_tokens == Some(9)));
    let events = events.lock().unwrap();
    assert!(events.iter().any(|ev| matches!(ev, ClientStreamEvent::Delta {text} if text == "读完，等待指示")));
    assert_eq!(events.iter().filter(|ev| matches!(ev, ClientStreamEvent::ToolResult {..})).count(), 6);
}

#[tokio::test]
async fn reliability_resume_stitches_stream_and_history() {
    let (exec, log) = scripted_sse(vec![
        fragment("先读取配置，再") + "断开",
        fragment("读取配置，再") + &fragment("启动服务") + "断开",
        fragment("先读取") + &fragment("配置，再启动服务，最后验证") + READ + END,
        fragment("完成") + END,
    ]).await;
    let (sink, events) = collector();
    assert!(matches!(run_script(&exec, &AtomicBool::new(false), &sink).await, LoopOutcome::Completed { .. }));
    let log = log.lock().unwrap();
    assert_eq!(log.len(), 4);
    assert!(log[1].to_string().contains("先读取配置，再"));
    assert!(log[3].to_string().contains("先读取配置，再启动服务，最后验证"));
    let events = events.lock().unwrap();
    let text: String = events.iter().filter_map(|e| match e {
        ClientStreamEvent::Delta {text} => Some(text.as_str()), _ => None,
    }).collect();
    assert_eq!(text, "先读取配置，再启动服务，最后验证完成");
    assert!(events.iter().any(|e| matches!(e, ClientStreamEvent::RunNote {kind,detail} if kind=="upstream_resumed" && detail["attempt"]==1)));
}

/// 重发到一半又断开时，暂存的片段还分不清是新内容还是重发，要等下一次响应重新给出
#[tokio::test]
async fn reliability_repeated_disconnects_do_not_duplicate_resent_text() {
    let (exec, log) = scripted_sse(vec![
        fragment("先读取配置，再启动") + "断开",
        fragment("先读取配置") + "断开",
        fragment("先读取配置，再启动服务") + END,
    ]).await;
    let (sink, events) = collector();
    assert_eq!(exec.execute(&task_messages(), &sink).await.unwrap().text, "先读取配置，再启动服务");
    assert_eq!(log.lock().unwrap().len(), 3);
    let shown: String = events.lock().unwrap().iter().filter_map(|event| match event {
        ClientStreamEvent::Delta { text } => Some(text.as_str()), _ => None,
    }).collect();
    assert_eq!(shown, "先读取配置，再启动服务");
}

#[tokio::test]
async fn reliability_markerless_endpoint_is_probed_once() {
    let (exec, log) = scripted_sse(vec![fragment("前"), fragment("后"), fragment("下一轮")]).await;
    let (sink, _) = collector();
    assert_eq!(exec.execute(&task_messages(), &sink).await.unwrap().text, "前后");
    assert_eq!(exec.execute(&task_messages(), &sink).await.unwrap().text, "下一轮");
    assert_eq!(log.lock().unwrap().len(), 3);
}

/// 连接两次都在中途干净地关闭：第二次只重发了开头，既不能接在正文后面，也不能当作已经说完
#[tokio::test]
async fn reliability_partly_resent_answer_is_asked_for_again() {
    let resent = || fragment("先读取配置");
    let (exec, log) = scripted_sse(vec![fragment("先读取配置，再启动"), resent(), fragment("先读取配置，再启动服务") + END]).await;
    let (sink, _) = collector();
    assert_eq!(exec.execute(&task_messages(), &sink).await.unwrap().text, "先读取配置，再启动服务");
    assert_eq!(log.lock().unwrap().len(), 3);

    // 重试用完时保留已有的正文
    let (exec, log) = scripted_sse(vec![fragment("先读取配置，再启动"), resent(), resent()]).await;
    let (sink, _) = collector();
    assert_eq!(exec.execute(&task_messages(), &sink).await.unwrap().text, "先读取配置，再启动");
    assert_eq!(log.lock().unwrap().len(), 3);
}

/// 续写的内容恰好在前文出现过，却不是从某一行或某一句重新写起：那是新内容，不能当作重发丢掉
#[tokio::test]
async fn reliability_a_value_that_occurred_before_is_kept() {
    let (exec, log) = scripted_sse(vec![fragment("A=12345，B="), fragment("12345"), fragment("12345")]).await;
    let (sink, _) = collector();
    assert_eq!(exec.execute(&task_messages(), &sink).await.unwrap().text, "A=12345，B=12345");
    assert_eq!(log.lock().unwrap().len(), 2);
}

fn note_kinds(events: &Mutex<Vec<ClientStreamEvent>>) -> Vec<String> {
    events.lock().unwrap().iter().filter_map(|event| match event {
        ClientStreamEvent::RunNote { kind, .. } => Some(kind.clone()),
        _ => None,
    }).collect()
}

#[tokio::test]
async fn reliability_markerless_endpoint_keeps_a_finished_answer() {
    // 端点从不发送结束标记，首答其实已经完整：续写得不到新内容时，不能把它判成失败
    let (exec, log) = scripted_sse(vec![fragment("完整答复"), String::new()]).await;
    let (sink, events) = collector();
    assert_eq!(exec.execute(&task_messages(), &sink).await.unwrap().text, "完整答复");
    assert_eq!(log.lock().unwrap().len(), 2);
    assert!(note_kinds(&events).is_empty());
}

#[tokio::test]
async fn reliability_failed_recovery_is_not_reported_as_resumed() {
    let (exec, log) = scripted_sse(vec![fragment("半句") + "断开", String::from("断开")]).await;
    let (sink, events) = collector();
    assert!(exec.execute(&task_messages(), &sink).await.is_err());
    assert_eq!(log.lock().unwrap().len(), 3);
    assert!(note_kinds(&events).is_empty());
}

#[tokio::test]
async fn reliability_empty_stream_is_an_error() {
    let (exec, log) = scripted_sse(vec![String::new()]).await;
    let (sink, _) = collector();
    assert!(exec.execute(&task_messages(), &sink).await.is_err());
    assert_eq!(log.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn reliability_empty_finished_turn_gets_one_more_chance() {
    for reply in [END.to_string(), fragment("答复") + END] {
        let (exec, log) = scripted_sse(vec![END.into(), reply.clone()]).await;
        let (sink, events) = collector();
        let outcome = exec.execute(&task_messages(), &sink).await.unwrap();
        assert_eq!(log.lock().unwrap().len(), 2);
        assert_eq!(outcome.text, if reply == END { "" } else { "答复" });
        // 连接没有断过，说明里不能写成断线恢复
        assert_eq!(note_kinds(&events), if reply == END { vec![] } else { vec!["answer_requested"] });
    }
}

#[tokio::test]
async fn reliability_cancel_during_recovery() {
    let (exec, log) = scripted_sse(vec![fragment("半句") + "断开"]).await;
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let sink: yachiyo_desktop_lib::gateway::agent::runtime::EventSink = Arc::new(move |e| {
        if matches!(e, LoopEmit::Event(ClientStreamEvent::Delta {..})) {
            let flag = flag.clone();
            // 正文到达 30ms 后连接断开，300ms 时必然处在重试前的等待里
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            });
        }
    });
    let result = tokio::time::timeout(std::time::Duration::from_secs(1), run_script(&exec, &cancel, &sink)).await.unwrap();
    assert!(matches!(result, LoopOutcome::Cancelled {..}));
    assert_eq!(log.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn reliability_tool_fragment_is_discarded() {
    let partial = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"broken\",\"function\":{\"name\":\"read_file\",\"arguments\":\"{\"}}]}}]}\n\n";
    for suffix in ["断开", ""] {
        let (exec, log) = scripted_sse(vec![partial.to_owned() + suffix, READ.to_owned() + END]).await;
        let (sink, _) = collector();
        let checked = exec.execute_checked(&task_messages(), &sink).await.unwrap();
        assert!(checked.tool_errors.is_empty());
        assert_eq!(checked.outcome.tool_calls.len(), 1);
        assert_eq!(checked.outcome.tool_calls[0].id, "c1");
        assert!(!log.lock().unwrap()[1].to_string().contains("broken"));
    }
}

#[tokio::test]
async fn reliability_empty_or_failed_summary_preserves_stop_reason() {
    for reply in [END.to_string(), String::from("断开")] {
        let mut replies = vec![format!("{READ}{END}"); 6];
        replies.push(reply);
        let (exec, log) = scripted_sse(replies).await;
        let (sink, _) = collector();
        let result = run_script(&exec, &AtomicBool::new(false), &sink).await;
        assert_eq!(log.lock().unwrap().len(), 7);
        assert!(matches!(result, LoopOutcome::LoopDetected { .. }));
    }
}

#[tokio::test]
async fn reliability_persistent_disconnect_has_a_hard_limit() {
    let (exec, log) = scripted_sse(vec![
        fragment("甲") + "断开", fragment("乙") + "断开", fragment("丙") + "断开",
    ]).await;
    let (sink, _) = collector();
    assert!(exec.execute(&task_messages(), &sink).await.is_err());
    assert_eq!(log.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn reliability_eof_resumes_without_replaying_partial_thoughts() {
    let first = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"残缺思考\"}}]}\n\n";
    let (exec, log) = scripted_sse(vec![
        first.to_owned() + &fragment("前半"), fragment("后半") + END,
        fragment("另"), fragment("一句") + END,
    ]).await;
    let (sink, _) = collector();
    let outcome = exec.execute(&task_messages(), &sink).await.unwrap();
    assert_eq!(outcome.text, "前半后半");
    assert!(outcome.reasoning.is_empty());
    assert!(outcome.native.is_empty());
    assert!(!log.lock().unwrap()[1].to_string().contains("残缺思考"));
    assert_eq!(exec.execute(&task_messages(), &sink).await.unwrap().text, "另一句");
}

#[tokio::test]
async fn reliability_unfinished_tool_name_is_not_an_empty_argument_call() {
    let name_only = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"broken\",\"function\":{\"name\":\"read_file\",\"arguments\":\"\"}}]}}]}\n\n";
    let (exec, _) = scripted_sse(vec![name_only.to_owned(), READ.to_owned() + END]).await;
    let (sink, _) = collector();
    let outcome = exec.execute(&task_messages(), &sink).await.unwrap();
    assert_eq!(outcome.tool_calls.len(), 1);
    assert_eq!(outcome.tool_calls[0].arguments["path"], "a.txt");
}

#[test]
fn reliability_changing_poll_gets_wait_advice_after_static_warning() {
    use yachiyo_desktop_lib::gateway::agent::loop_guard::{ToolLoopDetector, ToolLoopVerdict::*};
    let mut detector = ToolLoopDetector::default();
    let calls = read_call("x", "status").tool_calls;
    for expected in [Progressing, Progressing, Nudge] {
        assert_eq!(detector.record(&calls, &["排队中".into()]), expected);
    }
    for i in 1..=20 {
        assert_eq!(detector.record(&calls, &[i.to_string()]), if i == 20 { Nudge } else { Progressing });
    }
}

#[tokio::test]
async fn reliability_cancelling_summary_preserves_stop_reason() {
    let mut replies = vec![format!("{READ}{END}"); 6];
    replies.push("挂起".into());
    let (exec, log) = scripted_sse(replies).await;
    let (sink, _) = collector();
    let cancel = AtomicBool::new(false);
    let cancel_summary = async {
        while log.lock().unwrap().len() < 7 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    };
    let (result, _) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::join!(run_script(&exec, &cancel, &sink), cancel_summary)
    }).await.unwrap();
    assert!(matches!(result, LoopOutcome::LoopDetected { .. }));
}
