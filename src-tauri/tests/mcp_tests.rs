use axum::{
    body::Body,
    extract::State as AxumState,
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicBool, AtomicU32, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tempfile::tempdir;
use tokio::sync::mpsc;
use yachiyo_desktop_lib::mcp::types::{
    McpConnectionState, McpContentItem, McpServerConfig, McpToolCallResult, McpTransportConfig,
};
use yachiyo_desktop_lib::mcp::McpManager;

#[test]
fn test_mcp_config_serialization() {
    let config = McpServerConfig {
        id: "sqlite".to_string(),
        name: "SQLite Database".to_string(),
        description: Some("本地数据库查询".to_string()),
        enabled: true,
        transport: McpTransportConfig::Stdio {
            command: "uvx".to_string(),
            args: vec!["mcp-server-sqlite".to_string(), "--db-path".to_string(), "app.db".to_string()],
            env: HashMap::from([("ENV_VAR".to_string(), "val".to_string())]),
        },
    };

    let json = serde_json::to_string_pretty(&config).expect("serialize");
    let deserialized: McpServerConfig = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(deserialized.id, "sqlite");
    assert_eq!(deserialized.name, "SQLite Database");
    assert!(deserialized.enabled);
    match deserialized.transport {
        McpTransportConfig::Stdio { command, args, env } => {
            assert_eq!(command, "uvx");
            assert_eq!(args.len(), 3);
            assert_eq!(env.get("ENV_VAR").unwrap(), "val");
        }
        _ => panic!("Expected stdio transport"),
    }
}

#[test]
fn test_mcp_tool_result_to_plain_text() {
    let result = McpToolCallResult {
        content: vec![
            McpContentItem::Text { text: "查询返回 2 条记录".to_string() },
            McpContentItem::Image {
                data: "abc".to_string(),
                mime_type: "image/png".to_string(),
            },
        ],
        is_error: false,
    };
    let text = result.to_plain_text();
    assert!(text.contains("查询返回 2 条记录"));
    assert!(text.contains("[二进制图片数据: image/png]"));
}

#[tokio::test]
async fn test_mcp_manager_crud_and_persistence() {
    let dir = tempdir().expect("tempdir");
    let storage_file = dir.path().join("mcp_servers.json");
    let http = reqwest::Client::new();

    let manager = McpManager::new(Some(storage_file.clone()), http.clone());
    assert_eq!(manager.list_servers().len(), 0);

    // 1. 添加
    let server1 = McpServerConfig {
        id: "git_ext".to_string(),
        name: "Git 扩展".to_string(),
        description: Some("高级 Git 操作".to_string()),
        enabled: true,
        transport: McpTransportConfig::Stdio {
            command: "npx".to_string(),
            args: vec!["-y".to_string(), "@modelcontextprotocol/server-git".to_string()],
            env: HashMap::new(),
        },
    };
    assert!(manager.save_server(server1.clone()).is_ok());
    assert_eq!(manager.list_servers().len(), 1);

    // 2. 状态切换
    assert!(manager.toggle_server("git_ext", false).is_ok());
    assert!(!manager.get_server("git_ext").unwrap().enabled);

    // 3. 校验非法 ID
    let invalid_server = McpServerConfig {
        id: "git ext with spaces!".to_string(),
        name: "Invalid".to_string(),
        description: None,
        enabled: true,
        transport: McpTransportConfig::Sse {
            url: "http://localhost:8080/sse".to_string(),
            headers: HashMap::new(),
        },
    };
    assert!(manager.save_server(invalid_server).is_err());

    // 4. 重载验证落盘
    let manager2 = McpManager::new(Some(storage_file.clone()), http);
    let list = manager2.list_servers();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "git_ext");
    assert!(!list[0].enabled);

    // 5. 删除
    assert!(manager2.delete_server("git_ext").is_ok());
    assert_eq!(manager2.list_servers().len(), 0);
}

#[tokio::test]
async fn test_mcp_claude_desktop_import_export() {
    let dir = tempdir().expect("tempdir");
    let storage_file = dir.path().join("mcp_servers.json");
    let http = reqwest::Client::new();
    let manager = McpManager::new(Some(storage_file), http);

    let claude_json = r#"{
        "mcpServers": {
            "fetch": {
                "command": "uvx",
                "args": ["mcp-server-fetch"]
            },
            "remote_db": {
                "url": "http://127.0.0.1:9000/sse"
            }
        }
    }"#;

    let imported_count = manager.import_claude_config(claude_json).expect("import");
    assert_eq!(imported_count, 2);

    let servers = manager.list_servers();
    assert_eq!(servers.len(), 2);

    let fetch_server = manager.get_server("fetch").expect("fetch exists");
    match fetch_server.transport {
        McpTransportConfig::Stdio { command, args, .. } => {
            assert_eq!(command, "uvx");
            assert_eq!(args, vec!["mcp-server-fetch"]);
        }
        _ => panic!("Expected stdio"),
    }

    let remote_server = manager.get_server("remote_db").expect("remote_db exists");
    match remote_server.transport {
        McpTransportConfig::Sse { url, .. } => {
            assert_eq!(url, "http://127.0.0.1:9000/sse");
        }
        _ => panic!("Expected sse"),
    }

    let exported = manager.export_claude_config().expect("export");
    assert!(exported.contains("fetch"));
    assert!(exported.contains("remote_db"));
}

#[tokio::test]
async fn test_mcp_tool_execution_guards() {
    let dir = tempdir().expect("tempdir");
    let storage_file = dir.path().join("mcp_servers.json");
    let http = reqwest::Client::new();
    let manager = McpManager::new(Some(storage_file), http);

    // 非法名称格式
    assert!(manager.execute_tool("invalid_tool", &serde_json::json!({})).await.is_err());

    // 未知服务
    assert!(manager.execute_tool("mcp__nonexistent__query", &serde_json::json!({})).await.is_err());

    // 服务被禁用
    let disabled_server = McpServerConfig {
        id: "test_disabled".to_string(),
        name: "Disabled Server".to_string(),
        description: None,
        enabled: false,
        transport: McpTransportConfig::Sse {
            url: "http://127.0.0.1:9999/sse".to_string(),
            headers: HashMap::new(),
        },
    };
    manager.save_server(disabled_server).unwrap();
    let res = manager.execute_tool("mcp__test_disabled__do_something", &serde_json::json!({})).await;
    assert!(res.is_err());
    assert!(res.unwrap_err().contains("已被禁用"));
}

#[test]
fn test_default_windows_mcp_config() {
    let cfg = McpManager::default_windows_mcp_config();
    assert_eq!(cfg.id, "windows_mcp");
    assert!(cfg.enabled);
    match cfg.transport {
        McpTransportConfig::Stdio { command, args, .. } => {
            assert_eq!(command, "npx");
            assert!(args.contains(&"@modelcontextprotocol/server-windows".to_string()));
        }
        _ => panic!("Expected stdio transport"),
    }
}

#[tokio::test]
async fn test_builtin_desktop_control_never_spawns_transport() {
    let dir = tempdir().expect("tempdir");
    let manager = McpManager::new(Some(dir.path().join("mcp_servers.json")), reqwest::Client::new());
    // transport 指向不存在的命令：内置服务若仍去拉起外部进程，这里会得到进程启动错误而不是平台判定
    let mut builtin = McpManager::default_windows_mcp_config();
    builtin.transport = McpTransportConfig::Stdio {
        command: "yachiyo-command-that-does-not-exist".to_string(),
        args: vec![],
        env: HashMap::new(),
    };
    manager.save_server(builtin.clone()).unwrap();

    let schema = manager.get_agent_tools_schema().await;
    let names: Vec<&str> = schema.iter().filter_map(|t| t["function"]["name"].as_str()).collect();
    let status = manager.get_server_status("windows_mcp").await.unwrap();
    let tested = manager.test_server_connection(&builtin).await;
    let executed = manager.execute_tool("mcp__windows_mcp__snapshot", &serde_json::json!({})).await;

    if cfg!(windows) {
        assert!(names.contains(&"mcp__windows_mcp__click"));
        assert!(names.contains(&"mcp__windows_mcp__right_click"));
        assert!(names.contains(&"mcp__windows_mcp__move"));
        assert!(names.contains(&"mcp__windows_mcp__scroll"));
        assert!(names.contains(&"mcp__windows_mcp__drag"));
        assert!(names.contains(&"mcp__windows_mcp__wait"));
        assert!(status.is_online);
        assert_eq!(tested.unwrap().len(), status.tool_count);
        let snap_text = executed.unwrap();
        assert!(snap_text.contains("Per-Monitor V2 DPI"));
        let waited = manager
            .execute_tool("mcp__windows_mcp__wait", &serde_json::json!({ "duration_ms": 50 }))
            .await
            .unwrap();
        assert!(waited.contains("50"));
    } else {
        assert!(names.is_empty());
        assert!(!status.is_online);
        assert!(status.last_error.unwrap().contains("仅支持 Windows"));
        assert!(tested.unwrap_err().contains("仅支持 Windows"));
        assert!(executed.unwrap_err().contains("仅支持 Windows"));
    }
}

#[test]
fn test_computer_control_toggle_restores_missing_builtin_and_is_not_exported() {
    let dir = tempdir().expect("tempdir");
    let manager = McpManager::new(Some(dir.path().join("mcp_servers.json")), reqwest::Client::new());
    // 自定义路径不预置内置条目，相当于用户曾在 MCP 面板删除过它
    assert!(!manager.computer_control_enabled());

    manager.set_computer_control_enabled(true).unwrap();
    assert!(manager.computer_control_enabled());
    assert_eq!(manager.get_server("windows_mcp").unwrap().name, McpManager::default_windows_mcp_config().name);

    manager.set_computer_control_enabled(false).unwrap();
    assert!(!manager.computer_control_enabled());
    let reloaded = McpManager::new(Some(dir.path().join("mcp_servers.json")), reqwest::Client::new());
    assert!(!reloaded.computer_control_enabled());

    let exported = manager.export_claude_config().unwrap();
    assert!(!exported.contains("windows_mcp"));
}

#[test]
fn test_streamable_http_config_serialization_and_claude_import() {
    let dir = tempdir().expect("tempdir");
    let manager = McpManager::new(Some(dir.path().join("mcp_servers.json")), reqwest::Client::new());

    let cfg = McpServerConfig {
        id: "remote_http".to_string(),
        name: "Remote HTTP".to_string(),
        description: None,
        enabled: true,
        transport: McpTransportConfig::StreamableHttp {
            url: "http://127.0.0.1:8080/mcp".to_string(),
            headers: HashMap::from([("Authorization".to_string(), "Bearer tok".to_string())]),
        },
    };
    let json = serde_json::to_string(&cfg).unwrap();
    assert!(json.contains("\"type\":\"streamable_http\""));
    let parsed: McpServerConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed.transport, cfg.transport);

    let claude_json = r#"{
        "mcpServers": {
            "gateway_mcp": {
                "type": "http",
                "url": "http://127.0.0.1:9100/custom",
                "headers": { "X-Token": "abc" }
            },
            "inferred_mcp": {
                "url": "http://127.0.0.1:9101/mcp"
            }
        }
    }"#;
    let imported = manager.import_claude_config(claude_json).unwrap();
    assert_eq!(imported, 2);

    match manager.get_server("gateway_mcp").unwrap().transport {
        McpTransportConfig::StreamableHttp { url, headers } => {
            assert_eq!(url, "http://127.0.0.1:9100/custom");
            assert_eq!(headers.get("X-Token").map(String::as_str), Some("abc"));
        }
        other => panic!("Expected StreamableHttp, got {:?}", other),
    }

    match manager.get_server("inferred_mcp").unwrap().transport {
        McpTransportConfig::StreamableHttp { url, .. } => {
            assert_eq!(url, "http://127.0.0.1:9101/mcp");
        }
        other => panic!("Expected inferred StreamableHttp, got {:?}", other),
    }
}

fn is_pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        if let Ok(output) = out {
            let text = String::from_utf8_lossy(&output.stdout);
            return text.contains(&format!("\"{pid}\""));
        }
        false
    }
    #[cfg(unix)]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

async fn wait_until<F, Fut>(timeout: Duration, mut pred: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if pred().await {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    false
}

#[tokio::test]
async fn test_persistent_stdio_pool_reuse_stderr_list_changed_and_reconnect() {
    let dir = tempdir().expect("tempdir");
    let script_path = dir.path().join("mock_stdio_mcp.mjs");
    let script = r#"
import readline from "node:readline";

let count = 0;
let unlocked = false;
console.error("stdio-boot pid=" + process.pid);

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  let msg;
  try {
    msg = JSON.parse(trimmed);
  } catch {
    return;
  }
  if (msg.method === "initialize") {
    process.stdout.write(JSON.stringify({
      jsonrpc: "2.0",
      id: msg.id,
      result: {
        protocolVersion: "2024-11-05",
        capabilities: { tools: { listChanged: true } },
        serverInfo: { name: "mock-stdio", version: "1.0.0" }
      }
    }) + "\n");
  } else if (msg.method === "tools/list") {
    const tools = [
      { name: "inc", description: "increment", inputSchema: { type: "object", properties: {} } },
      { name: "unlock", description: "unlock bonus tool", inputSchema: { type: "object", properties: {} } },
      { name: "crash", description: "crash process", inputSchema: { type: "object", properties: {} } }
    ];
    if (unlocked) {
      tools.push({ name: "bonus", description: "dynamic tool", inputSchema: { type: "object", properties: {} } });
    }
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { tools } }) + "\n");
  } else if (msg.method === "tools/call") {
    const name = msg.params?.name;
    if (name === "inc") {
      count += 1;
      console.error("inc-called count=" + count);
      process.stdout.write(JSON.stringify({
        jsonrpc: "2.0",
        id: msg.id,
        result: { content: [{ type: "text", text: "pid=" + process.pid + " count=" + count }], isError: false }
      }) + "\n");
    } else if (name === "unlock") {
      unlocked = true;
      process.stdout.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/tools/list_changed" }) + "\n");
      process.stdout.write(JSON.stringify({
        jsonrpc: "2.0",
        id: msg.id,
        result: { content: [{ type: "text", text: "unlocked" }], isError: false }
      }) + "\n");
    } else if (name === "crash") {
      console.error("intentional-crash pid=" + process.pid);
      process.exit(1);
    }
  }
});
rl.on("close", () => process.exit(0));
"#;
    std::fs::write(&script_path, script).unwrap();

    let manager = McpManager::new(Some(dir.path().join("mcp_servers.json")), reqwest::Client::new());
    manager
        .save_server(McpServerConfig {
            id: "stateful".to_string(),
            name: "Stateful Stdio".to_string(),
            description: None,
            enabled: true,
            transport: McpTransportConfig::Stdio {
                command: "node".to_string(),
                args: vec![script_path.to_string_lossy().to_string()],
                env: HashMap::new(),
            },
        })
        .unwrap();

    // 非阻塞预热，不阻塞调用方
    manager.warmup_enabled_servers();
    let warmed = wait_until(Duration::from_secs(6), || async {
        manager
            .get_server_status("stateful")
            .await
            .is_ok_and(|st| st.state == McpConnectionState::Connected)
    })
    .await;
    assert!(warmed, "Stdio 服务应在预热后进入 Connected 状态");

    // /api/chat 读取缓存的工具清单（非阻塞）
    let schema = manager.get_agent_tools_schema().await;
    assert!(schema.iter().any(|t| t["function"]["name"] == "mcp__stateful__inc"));

    let status = manager.get_server_status("stateful").await.unwrap();
    assert!(status.stderr_logs.iter().any(|l| l.contains("stdio-boot pid=")));

    // 连续两次调用复用同一常驻子进程（同 PID 且内存计数递增）
    let out1 = manager.execute_tool("mcp__stateful__inc", &serde_json::json!({})).await.unwrap();
    let out2 = manager.execute_tool("mcp__stateful__inc", &serde_json::json!({})).await.unwrap();
    assert!(out1.contains("count=1"));
    assert!(out2.contains("count=2"));

    let extract_pid = |text: &str| -> u32 {
        text.split_whitespace()
            .find_map(|p| p.strip_prefix("pid="))
            .unwrap()
            .parse()
            .unwrap()
    };
    let pid1 = extract_pid(&out1);
    let pid2 = extract_pid(&out2);
    assert_eq!(pid1, pid2, "持久连接池必须跨轮复用同一子进程");

    // tools/list_changed 自动刷新内存工具缓存
    let unlock_out = manager
        .execute_tool("mcp__stateful__unlock", &serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(unlock_out, "unlocked");
    let list_updated = wait_until(Duration::from_secs(4), || async {
        let s = manager.get_agent_tools_schema().await;
        s.iter().any(|t| t["function"]["name"] == "mcp__stateful__bonus")
    })
    .await;
    assert!(list_updated, "收到 tools/list_changed 后应异步刷新缓存");

    // 模拟子进程异常崩溃并验证自动重连恢复
    let crash_res = manager.execute_tool("mcp__stateful__crash", &serde_json::json!({})).await;
    assert!(crash_res.is_err());

    let reconnected = wait_until(Duration::from_secs(6), || async {
        manager
            .get_server_status("stateful")
            .await
            .is_ok_and(|st| st.state == McpConnectionState::Connected)
    })
    .await;
    assert!(reconnected, "子进程异常退出后应自动退避重连恢复 Connected");

    let out3 = manager.execute_tool("mcp__stateful__inc", &serde_json::json!({})).await.unwrap();
    let pid3 = extract_pid(&out3);
    assert_ne!(pid1, pid3, "崩溃重连后应为全新子进程");
    assert!(out3.contains("count=1"));

    // 优雅销毁，防止残留僵尸子进程
    manager.shutdown_all().await;
    let dead = wait_until(Duration::from_secs(3), || async { !is_pid_alive(pid3) }).await;
    assert!(dead, "shutdown_all 后应确认子进程已彻底退出");
}

#[tokio::test]
async fn test_stdio_failed_spawn_captures_stderr_diagnostics() {
    let dir = tempdir().expect("tempdir");
    let script_path = dir.path().join("fail_stdio_mcp.mjs");
    std::fs::write(
        &script_path,
        "console.error('missing-required-token'); process.exit(2);",
    )
    .unwrap();

    let manager = McpManager::new(Some(dir.path().join("mcp_servers.json")), reqwest::Client::new());
    manager
        .save_server(McpServerConfig {
            id: "bad_stdio".to_string(),
            name: "Bad Stdio".to_string(),
            description: None,
            enabled: true,
            transport: McpTransportConfig::Stdio {
                command: "node".to_string(),
                args: vec![script_path.to_string_lossy().to_string()],
                env: HashMap::new(),
            },
        })
        .unwrap();

    let st = manager.reconnect_server("bad_stdio").await.unwrap();
    assert_eq!(st.state, McpConnectionState::Error);
    assert!(st.last_error.is_some());
    assert!(
        st.stderr_logs.iter().any(|l| l.contains("missing-required-token")),
        "启动失败时的 stderr 输出必须保留给诊断面板: {:?}",
        st.stderr_logs
    );
}

#[derive(Clone)]
struct MockSseState {
    sse_tx: Arc<Mutex<Option<mpsc::UnboundedSender<String>>>>,
    calls: Arc<AtomicU32>,
    unlocked: Arc<AtomicBool>,
    ping_replied: Arc<AtomicBool>,
}

#[tokio::test]
async fn test_persistent_sse_transport_with_notifications_and_headers() {
    let state = MockSseState {
        sse_tx: Arc::new(Mutex::new(None)),
        calls: Arc::new(AtomicU32::new(0)),
        unlocked: Arc::new(AtomicBool::new(false)),
        ping_replied: Arc::new(AtomicBool::new(false)),
    };

    let get_sse = |AxumState(st): AxumState<MockSseState>, headers: HeaderMap| async move {
        if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some("Bearer sse-secret") {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        let _ = tx.send("event: endpoint\ndata: /messages?sid=s1\n\n".to_string());
        *st.sse_tx.lock().unwrap() = Some(tx);

        let stream = async_stream::stream! {
            while let Some(msg) = rx.recv().await {
                yield Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(msg));
            }
        };
        Response::builder()
            .header(header::CONTENT_TYPE, "text/event-stream")
            .body(Body::from_stream(stream))
            .unwrap()
    };

    let post_msg = |AxumState(st): AxumState<MockSseState>,
                    headers: HeaderMap,
                    axum::extract::Query(q): axum::extract::Query<HashMap<String, String>>,
                    Json(val): Json<serde_json::Value>| async move {
        if headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) != Some("Bearer sse-secret") {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if q.get("sid").map(String::as_str) != Some("s1") {
            return StatusCode::BAD_REQUEST.into_response();
        }

        // 来自客户端对服务端 ping 的回复
        if val.get("method").is_none() && val.get("id").and_then(|v| v.as_str()) == Some("srv-ping-1") {
            st.ping_replied.store(true, Ordering::SeqCst);
            return StatusCode::ACCEPTED.into_response();
        }

        let method = val.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let id = val.get("id").cloned();

        let push_sse = |event_str: String| {
            if let Some(tx) = st.sse_tx.lock().unwrap().as_ref() {
                let _ = tx.send(event_str);
            }
        };

        match method {
            "initialize" => {
                let resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "protocolVersion": "2024-11-05", "capabilities": { "tools": {} } }
                });
                push_sse(format!("event: message\ndata: {}\n\n", resp));
                // 主动发一条服务端 ping，验证客户端长驻 SSE 能自动回复
                let ping = serde_json::json!({ "jsonrpc": "2.0", "id": "srv-ping-1", "method": "ping" });
                push_sse(format!("event: message\ndata: {}\n\n", ping));
            }
            "tools/list" => {
                let mut tools = vec![serde_json::json!({
                    "name": "sse_echo",
                    "description": "SSE stateful echo",
                    "inputSchema": { "type": "object", "properties": {} }
                })];
                if st.unlocked.load(Ordering::SeqCst) {
                    tools.push(serde_json::json!({
                        "name": "sse_bonus",
                        "description": "SSE dynamic tool",
                        "inputSchema": { "type": "object", "properties": {} }
                    }));
                }
                let resp = serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": tools } });
                push_sse(format!("event: message\ndata: {}\n\n", resp));
            }
            "tools/call" => {
                let n = st.calls.fetch_add(1, Ordering::SeqCst) + 1;
                if n == 1 {
                    st.unlocked.store(true, Ordering::SeqCst);
                    let notif = serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" });
                    push_sse(format!("event: message\ndata: {}\n\n", notif));
                }
                let resp = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "content": [{ "type": "text", "text": format!("sse-ok-{n}") }], "isError": false }
                });
                push_sse(format!("event: message\ndata: {}\n\n", resp));
            }
            _ => {}
        }
        StatusCode::ACCEPTED.into_response()
    };

    let app = Router::new()
        .route("/sse", get(get_sse))
        .route("/messages", post(post_msg))
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = tempdir().expect("tempdir");
    let manager = McpManager::new(Some(dir.path().join("mcp_servers.json")), reqwest::Client::new());
    manager
        .save_server(McpServerConfig {
            id: "live_sse".to_string(),
            name: "Live SSE".to_string(),
            description: None,
            enabled: true,
            transport: McpTransportConfig::Sse {
                url: format!("http://{addr}/sse"),
                headers: HashMap::from([("Authorization".to_string(), "Bearer sse-secret".to_string())]),
            },
        })
        .unwrap();

    manager.warmup_enabled_servers();
    assert!(
        wait_until(Duration::from_secs(4), || async {
            manager
                .get_server_status("live_sse")
                .await
                .is_ok_and(|st| st.state == McpConnectionState::Connected)
        })
        .await
    );

    assert!(
        wait_until(Duration::from_secs(2), || async {
            state.ping_replied.load(Ordering::SeqCst)
        })
        .await,
        "长驻 SSE 应自动响应服务端 ping 请求"
    );

    let r1 = manager.execute_tool("mcp__live_sse__sse_echo", &serde_json::json!({})).await.unwrap();
    assert_eq!(r1, "sse-ok-1");

    assert!(
        wait_until(Duration::from_secs(3), || async {
            manager
                .get_agent_tools_schema()
                .await
                .iter()
                .any(|t| t["function"]["name"] == "mcp__live_sse__sse_bonus")
        })
        .await,
        "SSE 收到 notifications/tools/list_changed 后应自动刷新工具清单"
    );

    let r2 = manager.execute_tool("mcp__live_sse__sse_echo", &serde_json::json!({})).await.unwrap();
    assert_eq!(r2, "sse-ok-2");

    manager.shutdown_all().await;
    server.abort();
}

#[derive(Clone)]
struct MockStreamableState {
    session_counter: Arc<AtomicU32>,
    active_session: Arc<Mutex<Option<String>>>,
    expire_next_call: Arc<AtomicBool>,
    deleted_sessions: Arc<Mutex<Vec<String>>>,
}

#[tokio::test]
async fn test_streamable_http_transport_sse_post_and_session_reset() {
    let state = MockStreamableState {
        session_counter: Arc::new(AtomicU32::new(0)),
        active_session: Arc::new(Mutex::new(None)),
        expire_next_call: Arc::new(AtomicBool::new(true)),
        deleted_sessions: Arc::new(Mutex::new(Vec::new())),
    };

    let post_mcp = |AxumState(st): AxumState<MockStreamableState>,
                    headers: HeaderMap,
                    Json(val): Json<serde_json::Value>| async move {
        if headers.get("x-api-key").and_then(|v| v.to_str().ok()) != Some("shttp-key") {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let accept = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).unwrap_or("");
        if !accept.contains("application/json") || !accept.contains("text/event-stream") {
            return StatusCode::NOT_ACCEPTABLE.into_response();
        }

        let method = val.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let id = val.get("id").cloned();

        if method == "initialize" {
            let sid_num = st.session_counter.fetch_add(1, Ordering::SeqCst) + 1;
            let sid = format!("sess-{sid_num}");
            *st.active_session.lock().unwrap() = Some(sid.clone());
            let body = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "protocolVersion": "2025-03-26", "capabilities": { "tools": {} } }
            });
            return Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .header("mcp-session-id", sid)
                .body(Body::from(body.to_string()))
                .unwrap();
        }

        let provided_sid = headers
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let current_sid = st.active_session.lock().unwrap().clone();
        if provided_sid.is_none() || provided_sid != current_sid {
            return (StatusCode::NOT_FOUND, "session expired").into_response();
        }

        if method == "notifications/initialized" {
            return StatusCode::ACCEPTED.into_response();
        }

        if method == "tools/list" {
            let body = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        { "name": "json_echo", "inputSchema": { "type": "object", "properties": {} } },
                        { "name": "stream_echo", "inputSchema": { "type": "object", "properties": {} } },
                        { "name": "expire_once", "inputSchema": { "type": "object", "properties": {} } }
                    ]
                }
            });
            return (StatusCode::OK, Json(body)).into_response();
        }

        if method == "tools/call" {
            let name = val.get("params").and_then(|p| p.get("name")).and_then(|n| n.as_str()).unwrap_or("");
            if name == "json_echo" {
                let body = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "content": [{ "type": "text", "text": format!("json:{}", current_sid.unwrap()) }], "isError": false }
                });
                return (StatusCode::OK, Json(body)).into_response();
            }
            if name == "stream_echo" {
                let payload = format!(
                    "event: message\ndata: {{\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}}\n\nevent: message\ndata: {}\n\n",
                    serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [{ "type": "text", "text": "sse-body-ok" }], "isError": false }
                    })
                );
                return Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "text/event-stream")
                    .body(Body::from(payload))
                    .unwrap();
            }
            if name == "expire_once" {
                if st.expire_next_call.swap(false, Ordering::SeqCst) {
                    *st.active_session.lock().unwrap() = None;
                    return (StatusCode::NOT_FOUND, "expired").into_response();
                }
                let body = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "content": [{ "type": "text", "text": format!("recovered:{}", current_sid.unwrap()) }], "isError": false }
                });
                return (StatusCode::OK, Json(body)).into_response();
            }
        }

        StatusCode::BAD_REQUEST.into_response()
    };

    let delete_mcp = |AxumState(st): AxumState<MockStreamableState>, headers: HeaderMap| async move {
        if let Some(sid) = headers.get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            st.deleted_sessions.lock().unwrap().push(sid.to_string());
        }
        StatusCode::NO_CONTENT
    };

    let app = Router::new()
        .route(
            "/mcp",
            post(post_mcp)
                .get(|| async { StatusCode::METHOD_NOT_ALLOWED })
                .delete(delete_mcp),
        )
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = tempdir().expect("tempdir");
    let manager = McpManager::new(Some(dir.path().join("mcp_servers.json")), reqwest::Client::new());
    manager
        .save_server(McpServerConfig {
            id: "shttp".to_string(),
            name: "Streamable HTTP".to_string(),
            description: None,
            enabled: true,
            transport: McpTransportConfig::StreamableHttp {
                url: format!("http://{addr}/mcp"),
                headers: HashMap::from([("x-api-key".to_string(), "shttp-key".to_string())]),
            },
        })
        .unwrap();

    let status = manager.reconnect_server("shttp").await.unwrap();
    assert_eq!(status.state, McpConnectionState::Connected);
    assert_eq!(status.tool_count, 3);

    // 验证 application/json 响应与会话复用
    let r_json = manager.execute_tool("mcp__shttp__json_echo", &serde_json::json!({})).await.unwrap();
    assert_eq!(r_json, "json:sess-1");

    // 验证 POST 返回 text/event-stream 流式 JSON-RPC 响应
    let r_sse = manager.execute_tool("mcp__shttp__stream_echo", &serde_json::json!({})).await.unwrap();
    assert_eq!(r_sse, "sse-body-ok");

    // 验证服务端返回 404 会话过期时自动重初始化并透明重试成功
    let r_rec = manager.execute_tool("mcp__shttp__expire_once", &serde_json::json!({})).await.unwrap();
    assert_eq!(r_rec, "recovered:sess-2");

    // shutdown_all 发送 DELETE /mcp 注销服务端会话
    manager.shutdown_all().await;
    assert_eq!(
        state.deleted_sessions.lock().unwrap().as_slice(),
        &["sess-2".to_string()]
    );
    server.abort();
}

#[tokio::test]
async fn test_streamable_http_optional_get_stream_triggers_list_changed() {
    let unlocked = Arc::new(AtomicBool::new(false));
    let get_tx_slot: Arc<Mutex<Option<mpsc::UnboundedSender<String>>>> = Arc::new(Mutex::new(None));

    let unlocked_for_post = Arc::clone(&unlocked);
    let get_tx_for_post = Arc::clone(&get_tx_slot);
    let get_tx_for_get = Arc::clone(&get_tx_slot);

    let post_mcp = move |Json(val): Json<serde_json::Value>| {
        let unlocked = Arc::clone(&unlocked_for_post);
        let get_tx = Arc::clone(&get_tx_for_post);
        async move {
            let method = val.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let id = val.get("id").cloned();
            match method {
                "initialize" => Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("mcp-session-id", "opt-get-1")
                    .body(Body::from(
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": { "protocolVersion": "2025-03-26", "capabilities": { "tools": {} } }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
                "notifications/initialized" => StatusCode::ACCEPTED.into_response(),
                "tools/list" => {
                    let mut tools = vec![serde_json::json!({
                        "name": "ping_tool",
                        "inputSchema": { "type": "object", "properties": {} }
                    })];
                    if unlocked.load(Ordering::SeqCst) {
                        tools.push(serde_json::json!({
                            "name": "pushed_tool",
                            "inputSchema": { "type": "object", "properties": {} }
                        }));
                    }
                    (StatusCode::OK, Json(serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": tools } }))).into_response()
                }
                "tools/call" => {
                    unlocked.store(true, Ordering::SeqCst);
                    if let Some(tx) = get_tx.lock().unwrap().as_ref() {
                        let _ = tx.send(format!(
                            "id: evt-1\nevent: message\ndata: {}\n\n",
                            serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/tools/list_changed" })
                        ));
                    }
                    (StatusCode::OK, Json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [{ "type": "text", "text": "triggered" }], "isError": false }
                    }))).into_response()
                }
                _ => StatusCode::BAD_REQUEST.into_response(),
            }
        }
    };

    let get_mcp = move || {
        let get_tx = Arc::clone(&get_tx_for_get);
        async move {
            let (tx, mut rx) = mpsc::unbounded_channel::<String>();
            *get_tx.lock().unwrap() = Some(tx);
            let stream = async_stream::stream! {
                while let Some(msg) = rx.recv().await {
                    yield Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(msg));
                }
            };
            Response::builder()
                .header(header::CONTENT_TYPE, "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap()
        }
    };

    let app = Router::new().route("/mcp", post(post_mcp).get(get_mcp));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let dir = tempdir().expect("tempdir");
    let manager = McpManager::new(Some(dir.path().join("mcp_servers.json")), reqwest::Client::new());
    manager
        .save_server(McpServerConfig {
            id: "shttp_get".to_string(),
            name: "Streamable GET".to_string(),
            description: None,
            enabled: true,
            transport: McpTransportConfig::StreamableHttp {
                url: format!("http://{addr}/mcp"),
                headers: HashMap::new(),
            },
        })
        .unwrap();

    let st = manager.reconnect_server("shttp_get").await.unwrap();
    assert_eq!(st.state, McpConnectionState::Connected);
    assert_eq!(st.tool_count, 1);

    let out = manager.execute_tool("mcp__shttp_get__ping_tool", &serde_json::json!({})).await.unwrap();
    assert_eq!(out, "triggered");

    assert!(
        wait_until(Duration::from_secs(3), || async {
            manager
                .get_agent_tools_schema()
                .await
                .iter()
                .any(|t| t["function"]["name"] == "mcp__shttp_get__pushed_tool")
        })
        .await,
        "Streamable HTTP 可选 GET SSE 流应能触发 tools/list_changed"
    );

    manager.shutdown_all().await;
    server.abort();
}
