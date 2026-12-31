use yachiyo_desktop_lib::crypto::keys::KeyStore;
use yachiyo_desktop_lib::gateway::prompt::build_system_prompt;
use yachiyo_desktop_lib::gateway::providers::anthropic::extract_anthropic_delta;
use yachiyo_desktop_lib::gateway::providers::gemini::extract_gemini_delta;
use yachiyo_desktop_lib::gateway::stream::{encode_client_event, extract_openai_delta, SseDecoder};
use yachiyo_desktop_lib::types::{ChatLocale, ClientStreamEvent, RequestMode, TokenUsage};

#[test]
fn test_build_system_prompt() {
    let zh_prompt = build_system_prompt(ChatLocale::ZhCn, None, false, Some("2026-08-30"));
    assert!(zh_prompt.contains("月见八千代"));
    assert!(zh_prompt.contains("酒寄彩叶"));
    assert!(zh_prompt.contains("简体中文"));

    let ja_prompt = build_system_prompt(ChatLocale::JaJp, None, false, Some("2026-08-30"));
    assert!(ja_prompt.contains("日本語"));

    let summary_prompt = build_system_prompt(ChatLocale::ZhCn, Some(RequestMode::Summary), false, None);
    assert!(summary_prompt.contains("记忆整理"));

    let title_zh = build_system_prompt(ChatLocale::ZhCn, Some(RequestMode::Title), false, None);
    assert!(title_zh.contains("标题生成"));

    let title_ja = build_system_prompt(ChatLocale::JaJp, Some(RequestMode::Title), false, None);
    assert!(title_ja.contains("会話タイトル"));

    // 提交说明写进仓库，不能带上角色语气
    for (locale, expected) in [(ChatLocale::ZhCn, "提交说明"), (ChatLocale::JaJp, "コミットメッセージ")] {
        let commit = build_system_prompt(locale, Some(RequestMode::Commit), true, Some("2026-08-30"));
        assert!(commit.contains(expected));
        assert!(!commit.contains("八千代"));
    }
}

#[test]
fn test_openai_delta_extraction() {
    let normal_chunk = r#"{"choices":[{"delta":{"content":"八千代~"}}]}"#;
    let delta = extract_openai_delta(normal_chunk).expect("Should parse normal chunk");
    assert_eq!(delta.content.as_deref(), Some("八千代~"));

    let thought_chunk = r#"{"choices":[{"delta":{"reasoning_content":"思考中..."}}]}"#;
    let thought_delta = extract_openai_delta(thought_chunk).expect("Should parse thought chunk");
    assert_eq!(thought_delta.thought.as_deref(), Some("思考中..."));

    let usage_chunk = r#"{"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":20,"total_tokens":30}}"#;
    let usage_delta = extract_openai_delta(usage_chunk).expect("Should parse usage chunk");
    assert_eq!(usage_delta.usage.and_then(|u| u.total_tokens), Some(30));
}

#[test]
fn test_anthropic_delta_extraction() {
    let start_chunk = r#"{"type":"message_start","message":{"usage":{"input_tokens":50}}}"#;
    let start_delta = extract_anthropic_delta(start_chunk).expect("Should parse message_start");
    assert_eq!(start_delta.usage.and_then(|u| u.prompt_tokens), Some(50));

    let text_chunk = r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"你好！"}}"#;
    let text_delta = extract_anthropic_delta(text_chunk).expect("Should parse text delta");
    assert_eq!(text_delta.content.as_deref(), Some("你好！"));

    let thinking_chunk = r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"思考中..."}}"#;
    let thinking_delta = extract_anthropic_delta(thinking_chunk).expect("Should parse thinking delta");
    assert_eq!(thinking_delta.thought.as_deref(), Some("思考中..."));
}

#[test]
fn test_gemini_delta_extraction() {
    let gemini_chunk = r#"{"candidates":[{"content":{"parts":[{"text":"星空很美"}]}}],"usageMetadata":{"promptTokenCount":15,"candidatesTokenCount":25,"totalTokenCount":40}}"#;
    let gemini_delta = extract_gemini_delta(gemini_chunk).expect("Should parse gemini chunk");
    assert_eq!(gemini_delta.content.as_deref(), Some("星空很美"));
    assert_eq!(gemini_delta.usage.and_then(|u| u.total_tokens), Some(40));

    let grounding_chunk = r#"{"candidates":[{"content":{"parts":[{"text":"根据搜索"}]},"groundingMetadata":{"groundingChunks":[{"web":{"uri":"https://example.com","title":"示例"}}]}}]}"#;
    let grounding_delta = extract_gemini_delta(grounding_chunk).expect("Should parse grounding chunk");
    assert_eq!(grounding_delta.sources.as_ref().map(|s| s.len()), Some(1));
    assert_eq!(grounding_delta.sources.unwrap()[0].url, "https://example.com");
}

#[test]
fn test_client_event_encoding() {
    let delta_event = ClientStreamEvent::Delta {
        text: "hello".to_string(),
    };
    let encoded = encode_client_event(&delta_event);
    assert_eq!(encoded, "event: delta\ndata: {\"text\":\"hello\"}\n\n");

    let done_event = ClientStreamEvent::Done {
        truncated: false,
        usage: Some(TokenUsage {
            prompt_tokens: Some(10),
            completion_tokens: Some(20),
            total_tokens: Some(30),
            ..Default::default()
        }),
        reason: None,
        unknown: Vec::new(),
    };
    let encoded_done = encode_client_event(&done_event);
    assert!(encoded_done.starts_with("event: done\ndata: "));
    assert!(encoded_done.contains("\"truncated\":false"));
    assert!(!encoded_done.contains("reason"));

    let loop_done = ClientStreamEvent::Done { truncated: false, usage: None, reason: Some("loop_detected".to_string()), unknown: Vec::new() };
    assert_eq!(encode_client_event(&loop_done), "event: done\ndata: {\"truncated\":false,\"reason\":\"loop_detected\"}\n\n");

    let cancelled = ClientStreamEvent::Done {
        truncated: false,
        usage: None,
        reason: Some("cancelled".to_string()),
        unknown: vec![yachiyo_desktop_lib::types::UnknownOperation {
            call_id: "m1".to_string(),
            name: "mcp__fs__write".to_string(),
            detail: "取消后 10 秒内未返回".to_string(),
        }],
    };
    let encoded = encode_client_event(&cancelled);
    assert!(encoded.contains("\"reason\":\"cancelled\""));
    assert!(encoded.contains("\"unknown\":[{\"callId\":\"m1\""));
}

#[test]
fn test_keystore_encrypt_decrypt() {
    let store = KeyStore::new();
    store.set_key("deepseek", "sk-test-key-1234567890").expect("Save key failed");
    let retrieved = store.get_key("deepseek");
    assert_eq!(retrieved.as_deref(), Some("sk-test-key-1234567890"));
    store.delete_key("deepseek").expect("Delete key failed");
    assert_eq!(store.get_key("deepseek"), None);
}

#[test]
fn test_agent_event_encoding() {
    use yachiyo_desktop_lib::types::ClientStreamEvent;

    let tool_call = ClientStreamEvent::ToolCall {
        id: "call-1".to_string(),
        name: "read_file".to_string(),
        arguments: serde_json::json!({"path": "a.rs"}),
    };
    let encoded = encode_client_event(&tool_call);
    assert!(encoded.starts_with("event: tool_call\ndata: "));
    assert!(encoded.contains("\"id\":\"call-1\""));
    assert!(encoded.contains("\"name\":\"read_file\""));
    assert!(encoded.ends_with("\n\n"));

    let tool_result = ClientStreamEvent::ToolResult {
        id: "call-1".to_string(),
        name: "read_file".to_string(),
        output: "fn main() {}".to_string(),
        is_error: false,
        duration_ms: 42,
        command: None,
        declined: false,
    };
    let encoded = encode_client_event(&tool_result);
    assert!(encoded.starts_with("event: tool_result\ndata: "));
    assert!(encoded.contains("\"isError\":false"));
    assert!(encoded.contains("\"durationMs\":42"));
    assert!(!encoded.contains("command") && !encoded.contains("declined"));

    let output = ClientStreamEvent::ToolOutput {
        id: "call-2".to_string(),
        stream: yachiyo_desktop_lib::tools::process::OutputStream::Stderr,
        text: "warning".to_string(),
    };
    assert_eq!(
        encode_client_event(&output),
        "event: tool_output\ndata: {\"id\":\"call-2\",\"stream\":\"stderr\",\"text\":\"warning\"}\n\n"
    );

    let perm_req = ClientStreamEvent::PermissionRequest {
        request_id: "req-9".to_string(),
        tool_name: "write_file".to_string(),
        arguments: serde_json::json!({"path": "b.rs"}),
        call_id: "call-9".to_string(),
        meta: Some(serde_json::json!({"category": "computer_control", "risk": "high"})),
    };
    let encoded = encode_client_event(&perm_req);
    assert!(encoded.starts_with("event: permission_request\ndata: "));
    assert!(encoded.contains("\"requestId\":\"req-9\""));
    assert!(encoded.contains("\"callId\":\"call-9\""));
    assert!(encoded.contains("\"risk\":\"high\""));

    let perm_res = ClientStreamEvent::PermissionResolved {
        request_id: "req-9".to_string(),
        approved: false,
        reason: yachiyo_desktop_lib::types::PermissionOutcome::Timeout,
    };
    let encoded = encode_client_event(&perm_res);
    assert_eq!(
        encoded,
        "event: permission_resolved\ndata: {\"requestId\":\"req-9\",\"approved\":false,\"reason\":\"timeout\"}\n\n"
    );

    let turn = ClientStreamEvent::Turn { index: 3, usage: None };
    let encoded = encode_client_event(&turn);
    assert_eq!(encoded, "event: turn\ndata: {\"index\":3}\n\n");
}

#[test]
fn test_agent_request_deserialization() {
    use yachiyo_desktop_lib::types::ClientChatRequest;

    let raw = r#"{
        "locale": "zh-CN",
        "messages": [
            {"role": "user", "text": "看下这个项目"},
            {"role": "assistant", "text": "好的，我先列目录", "toolCalls": [{"id": "call-1", "name": "list_directory", "arguments": {"path": "."}}]},
            {"role": "tool", "text": "src/ functions/", "toolCallId": "call-1", "toolName": "list_directory"}
        ],
        "agent": {"enabled": true, "maxTurns": 8}
    }"#;
    let req: ClientChatRequest = serde_json::from_str(raw).expect("should parse agent request");
    assert_eq!(req.agent.as_ref().expect("agent config").enabled, true);
    assert_eq!(req.agent.as_ref().unwrap().max_turns, Some(8));
    assert_eq!(req.messages.len(), 3);
    assert_eq!(req.messages[1].tool_calls.as_ref().unwrap()[0].name, "list_directory");
    assert_eq!(req.messages[2].tool_call_id.as_deref(), Some("call-1"));
    assert_eq!(req.messages[2].tool_name.as_deref(), Some("list_directory"));
}

#[test]
fn test_deepseek_auxiliary_requests_disable_thinking() {
    use yachiyo_desktop_lib::gateway::providers::openai_compat::build_openai_compat_body;
    use yachiyo_desktop_lib::gateway::providers::registry::get_provider_config;
    use yachiyo_desktop_lib::types::{ClientChatRequest, ProviderId};

    let request = |mode: &str| -> ClientChatRequest {
        let mode = if mode.is_empty() { String::new() } else { format!(r#","mode":"{}""#, mode) };
        serde_json::from_str(&format!(r#"{{"locale":"zh-CN","messages":[{{"role":"user","text":"你好"}}]{}}}"#, mode)).unwrap()
    };
    let deepseek = get_provider_config(ProviderId::Deepseek);
    for mode in ["title", "summary", "commit"] {
        let body = build_openai_compat_body(&request(mode), "deepseek-v4-flash", deepseek);
        assert_eq!(body["thinking"]["type"], "disabled", "mode {mode}");
    }
    assert_eq!(build_openai_compat_body(&request("commit"), "deepseek-v4-flash", deepseek)["max_tokens"], 4096);
    assert!(build_openai_compat_body(&request(""), "deepseek-v4-flash", deepseek).get("thinking").is_none());
    let stepfun = get_provider_config(ProviderId::Stepfun);
    assert!(build_openai_compat_body(&request("title"), "step-3.7-flash", stepfun).get("thinking").is_none());
}

#[test]
fn test_plain_request_still_parses_without_agent_fields() {
    use yachiyo_desktop_lib::types::ClientChatRequest;

    let raw = r#"{"locale": "zh-CN", "messages": [{"role": "user", "text": "你好"}]}"#;
    let req: ClientChatRequest = serde_json::from_str(raw).expect("legacy request must parse");
    assert!(req.agent.is_none());
    assert!(req.messages[0].tool_calls.is_none());
}

#[test]
fn test_agent_system_prompt() {
    use yachiyo_desktop_lib::gateway::prompt::build_agent_system_prompt;

    let zh = build_agent_system_prompt(ChatLocale::ZhCn, None, false, false);
    assert!(zh.contains("月见八千代"));
    assert!(zh.contains("工具"));
    assert!(zh.contains("彩叶"));
    assert!(!zh.contains("```tool_call"));
    assert!(!zh.contains("输出最多200个Unicode字符"));

    let ja = build_agent_system_prompt(ChatLocale::JaJp, None, false, false);
    assert!(ja.contains("八千代"));
    assert!(!ja.contains("```tool_call"));
}

#[test]
fn test_agent_system_prompt_mentions_desktop_control_only_when_available() {
    use yachiyo_desktop_lib::gateway::prompt::build_agent_system_prompt;

    for locale in [ChatLocale::ZhCn, ChatLocale::JaJp] {
        let without = build_agent_system_prompt(locale, None, false, false);
        let with = build_agent_system_prompt(locale, None, true, false);
        assert!(!without.contains("mcp__windows_mcp__"));
        assert!(with.contains("mcp__windows_mcp__inspect"));
        assert!(with.contains("query"));
    }
}

#[test]
fn test_agent_system_prompt_is_cache_friendly() {
    use yachiyo_desktop_lib::gateway::prompt::{build_agent_system_prompt, build_time_note};

    let zh = build_agent_system_prompt(ChatLocale::ZhCn, None, false, true);
    assert_eq!(zh, build_agent_system_prompt(ChatLocale::ZhCn, None, false, true));
    assert!(!zh.contains("2026-08-30"), "系统提示词不应再带时间戳");
    assert!(!zh.contains("# 完整工具定义与交互契约"));
    assert!(!zh.contains("weather_fetch"));
    assert_eq!(build_time_note(ChatLocale::ZhCn, "2026-10-20 08:00:00 星期二"), "【当前时间：2026-10-20 08:00:00 星期二】\n");
}

#[test]
fn test_agent_system_prompt_keeps_core_and_indexes_on_demand_guidelines() {
    use yachiyo_desktop_lib::gateway::prompt::{build_agent_system_prompt, build_system_prompt};

    let zh = build_agent_system_prompt(ChatLocale::ZhCn, None, false, true);
    for core in ["# 角色设定", "# 拒绝处理与底线防守规范", "# 严苛未成年人保护铁律", "# 全局限制与最高防线"] {
        assert!(zh.contains(core), "常驻章节缺失：{core}");
    }
    for on_demand in ["# 网络检索行为规范", "# 用户身心健康与认知审慎守则", "# 引用标记与溯源指令"] {
        assert!(!zh.contains(on_demand), "按需章节不应常驻：{on_demand}");
    }
    assert!(zh.contains("<guidelines>"));
    assert!(zh.contains("- search_instructions（网络检索行为规范）："));
    assert!(zh.contains("- user_wellbeing（用户身心健康与认知审慎守则）："));
    // 索引属于静态前缀，必须落在 Anthropic 缓存断点之前
    assert!(zh.find("</guidelines>").unwrap() < zh.find("\n\n<runtime>").unwrap());

    // 没有工具循环的纯聊天路径无法按需读取，仍发送完整人设
    let plain = build_system_prompt(ChatLocale::ZhCn, None, false, Some("2026-10-21"));
    assert!(plain.contains("# 网络检索行为规范"));
    assert!(!plain.contains("<guidelines>"));
    assert!(!plain.contains("# 完整工具定义与交互契约"));
}

#[test]
fn test_read_guideline_returns_section_and_lists_names_on_unknown() {
    use yachiyo_desktop_lib::gateway::prompt::{read_guideline, read_guideline_schema};

    let search = read_guideline("search_instructions").unwrap();
    assert!(search.starts_with("# 网络检索行为规范 (search_instructions)"));
    assert!(search.contains("未识别实体铁律"));
    assert!(!search.contains("# 图像检索"));
    assert!(!search.ends_with("---"));

    let error = read_guideline("refusal_handling").unwrap_err();
    assert!(error.contains("search_instructions"));

    let schema = read_guideline_schema().expect("角色提示词含按需章节时下发工具");
    assert_eq!(schema["function"]["name"], "read_guideline");
    let names = schema["function"]["parameters"]["properties"]["name"]["enum"].as_array().unwrap();
    assert_eq!(names.len(), 9);
    for name in names {
        assert!(read_guideline(name.as_str().unwrap()).is_ok());
    }
}

#[test]
fn test_agent_system_prompt_reflects_web_search_switch() {
    use yachiyo_desktop_lib::gateway::prompt::build_agent_system_prompt;

    let on = build_agent_system_prompt(ChatLocale::ZhCn, None, false, true);
    let off = build_agent_system_prompt(ChatLocale::ZhCn, None, false, false);
    assert!(on.contains("【联网搜索已开启】"));
    assert!(off.contains("【联网搜索已关闭】"));
    assert!(!off.contains("【联网搜索已开启】"));
}

#[test]
fn test_agent_system_prompt_with_workspace() {
    use std::path::Path;
    use yachiyo_desktop_lib::gateway::prompt::build_agent_system_prompt;

    let ws = Path::new(env!("CARGO_MANIFEST_DIR"));
    let zh = build_agent_system_prompt(ChatLocale::ZhCn, Some(ws), false, false);
    assert!(zh.contains("当前项目工作区"));
    assert!(zh.contains("项目感知与主动探索准则"));
    assert!(zh.contains("亲自探查先行"));
    assert!(zh.contains("list_directory"));
    assert!(zh.contains("read_file"));
    assert!(zh.contains("src/"));
    assert!(zh.contains("Cargo.toml"));
}

#[test]
fn test_plain_prompt_no_longer_contains_text_tool_protocol() {
    use yachiyo_desktop_lib::gateway::prompt::build_system_prompt;

    let zh = build_system_prompt(ChatLocale::ZhCn, None, false, Some("2026-09-02"));
    assert!(!zh.contains("```tool_call"));
    assert!(zh.contains("输出最多200个Unicode字符"));
}

/// 本地网关的 token 门禁与跨域源白名单的真实 HTTP 行为
#[tokio::test]
async fn test_local_gateway_token_gate_and_cors_allowlist() {
    use std::sync::Arc;
    use yachiyo_desktop_lib::crypto::keys::KeyStore;
    use yachiyo_desktop_lib::mcp::McpManager;
    use yachiyo_desktop_lib::server::http::{
        generate_gateway_token, start_local_server, GATEWAY_TOKEN_HEADER,
    };
    use yachiyo_desktop_lib::tools::WorkspaceManager;

    let temp_dir = tempfile::tempdir().expect("temp dir");
    let mcp_manager = Arc::new(McpManager::new(
        Some(temp_dir.path().join("mcp_servers.json")),
        reqwest::Client::new(),
    ));
    let token = generate_gateway_token();
    // 避开桌面端默认的 28888-28897 区间，防止与本机正在运行的实例互抢
    let (port, _server) = start_local_server(
        Arc::new(KeyStore::new()),
        Arc::new(WorkspaceManager::new(None)),
        Arc::clone(&mcp_manager),
        token.clone(),
        38888,
    )
    .await
    .expect("local gateway should start");

    let client = reqwest::Client::new();
    let session_url = format!("http://127.0.0.1:{port}/api/session");

    let unsigned = client.get(&session_url).send().await.expect("unsigned request");
    assert_eq!(unsigned.status(), reqwest::StatusCode::UNAUTHORIZED);

    let wrong_token = client
        .get(&session_url)
        .header(GATEWAY_TOKEN_HEADER, "0".repeat(token.len()))
        .send()
        .await
        .expect("wrong token request");
    assert_eq!(wrong_token.status(), reqwest::StatusCode::UNAUTHORIZED);

    let signed = client
        .get(&session_url)
        .header(GATEWAY_TOKEN_HEADER, token.as_str())
        .send()
        .await
        .expect("signed request");
    assert_eq!(signed.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = signed.json().await.expect("session json");
    assert_eq!(body["authenticated"], serde_json::json!(true));

    // 静态资源不在 token 门禁内：否则页面本身无法加载（允许 404，但不能是 401）
    let asset = client
        .get(format!("http://127.0.0.1:{port}/index.html"))
        .send()
        .await
        .expect("asset request");
    assert_ne!(asset.status(), reqwest::StatusCode::UNAUTHORIZED);

    let acao = "access-control-allow-origin";
    let evil = client
        .get(&session_url)
        .header("origin", "http://evil.example")
        .send()
        .await
        .expect("evil origin request");
    assert!(
        evil.headers().get(acao).is_none(),
        "非白名单源不得拿到 ACAO: {:?}",
        evil.headers().get(acao)
    );

    let dev = client
        .get(&session_url)
        .header("origin", "http://127.0.0.1:5173")
        .send()
        .await
        .expect("dev origin request");
    assert_eq!(
        dev.headers().get(acao).and_then(|v| v.to_str().ok()),
        Some("http://127.0.0.1:5173")
    );
}

#[test]
fn test_agent_system_prompt_evidence_verification_rule() {
    use yachiyo_desktop_lib::gateway::prompt::build_agent_system_prompt;

    let zh = build_agent_system_prompt(ChatLocale::ZhCn, None, false, false);
    assert!(zh.contains("证据闭环与存疑交叉验证铁律"));
    assert!(zh.contains("严禁依赖 Win32_VideoController.AdapterRAM"));
    assert!(zh.contains("HardwareInformation.qwMemorySize"));
    assert!(zh.contains("nvidia-smi"));

    let ja = build_agent_system_prompt(ChatLocale::JaJp, None, false, false);
    assert!(ja.contains("エビデンス閉ループと疑問点の交差検証原則"));
    assert!(ja.contains("HardwareInformation.qwMemorySize"));
}


fn plain_request(provider: &str, mode: &str) -> yachiyo_desktop_lib::types::ClientChatRequest {
    let mode = if mode.is_empty() { String::new() } else { format!(r#","mode":"{}""#, mode) };
    serde_json::from_str(&format!(
        r#"{{"locale":"zh-CN","provider":"{}","messages":[{{"role":"user","text":"你好"}}]{}}}"#,
        provider, mode
    ))
    .unwrap()
}

#[test]
fn test_openai_official_body_uses_completion_budget_and_reasoning_effort() {
    use yachiyo_desktop_lib::gateway::providers::openai_compat::build_openai_compat_body;
    use yachiyo_desktop_lib::gateway::providers::registry::get_provider_config;
    use yachiyo_desktop_lib::types::ProviderId;

    let openai = get_provider_config(ProviderId::Openai);
    let summary = build_openai_compat_body(&plain_request("openai", "summary"), "gpt-6-luna", openai);
    assert_eq!(summary["max_completion_tokens"], 4096);
    assert!(summary.get("max_tokens").is_none());
    assert_eq!(summary["reasoning_effort"], "low");

    let legacy = build_openai_compat_body(&plain_request("openai", "title"), "gpt-4.1", openai);
    assert_eq!(legacy["max_completion_tokens"], 512);
    assert!(legacy.get("reasoning_effort").is_none());

    let stepfun = get_provider_config(ProviderId::Stepfun);
    let step = build_openai_compat_body(&plain_request("stepfun", "summary"), "step-5-preview", stepfun);
    assert_eq!(step["max_tokens"], 4096);
    assert_eq!(step["reasoning_effort"], "low");
    let glm = get_provider_config(ProviderId::Glm);
    // GLM-5.3 强制思考，不能 disabled，只能把档位降到 low
    let glm_body = build_openai_compat_body(&plain_request("glm", "title"), "glm-5.3", glm);
    assert_eq!(glm_body["reasoning_effort"], "low");
    assert!(glm_body.get("thinking").is_none());
    let legacy_glm = build_openai_compat_body(&plain_request("glm", "title"), "glm-4.7-flash", glm);
    assert!(legacy_glm.get("reasoning_effort").is_none());
}

#[test]
fn test_anthropic_chat_body_caches_role_prompt_and_tunes_thinking() {
    use yachiyo_desktop_lib::gateway::build_upstream_request;
    use yachiyo_desktop_lib::gateway::providers::anthropic::build_anthropic_body;

    let chat = build_anthropic_body(&plain_request("claude", ""), "claude-opus-5-5");
    let system = chat["system"].as_array().expect("chat system splits into cacheable blocks");
    assert_eq!(system[0]["cache_control"]["type"], "ephemeral");
    assert!(system[0]["text"].as_str().unwrap().contains("月见八千代"));
    assert!(system[1]["text"].as_str().unwrap().starts_with("<runtime>"));
    assert!(system[1].get("cache_control").is_none());
    assert_eq!(chat["max_tokens"], 16000);
    assert_eq!(chat["thinking"], serde_json::json!({ "type": "adaptive", "display": "summarized" }));
    assert_eq!(chat["output_config"]["effort"], "low");
    assert_eq!(chat["fallbacks"], "default");

    let title = build_anthropic_body(&plain_request("claude", "title"), "claude-haiku-5-5");
    assert!(title["system"].is_string());
    assert_eq!(title["max_tokens"], 1024);
    assert_eq!(title["thinking"], serde_json::json!({ "type": "adaptive" }));
    assert!(title.get("fallbacks").is_none());

    let legacy = build_anthropic_body(&plain_request("claude", ""), "claude-haiku-4-5");
    assert!(legacy.get("thinking").is_none());
    assert!(legacy.get("output_config").is_none());

    let built = build_upstream_request(&plain_request("claude", ""), "sk-ant-test", "claude-sonnet-5-5").unwrap();
    assert_eq!(built.headers.get("anthropic-beta").unwrap(), "server-side-fallback-2026-07-01");
    let built = build_upstream_request(&plain_request("claude", ""), "sk-ant-test", "claude-haiku-5-5").unwrap();
    assert!(built.headers.get("anthropic-beta").is_none());
}

#[test]
fn test_anthropic_usage_counts_cached_prompt_tokens() {
    let start = r#"{"type":"message_start","message":{"usage":{"input_tokens":12,"cache_creation_input_tokens":300,"cache_read_input_tokens":15000}}}"#;
    let usage = extract_anthropic_delta(start).and_then(|d| d.usage).expect("usage delta");
    assert_eq!(usage.prompt_tokens, Some(15312));
    assert_eq!(usage.cache_read_tokens, Some(15000));
    assert_eq!(usage.cache_write_tokens, Some(300));
}

#[test]
fn test_openai_compatible_usage_reports_cache_hits() {
    for chunk in [
        r#"{"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":10,"prompt_tokens_details":{"cached_tokens":800}}}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":10,"prompt_cache_hit_tokens":800,"prompt_cache_miss_tokens":200}}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":10,"cached_tokens":800}}"#,
    ] {
        let usage = extract_openai_delta(chunk).and_then(|d| d.usage).expect("usage delta");
        assert_eq!((usage.prompt_tokens, usage.cache_read_tokens, usage.cache_write_tokens), (Some(1000), Some(800), None), "{chunk}");
    }
    let plain = r#"{"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":10}}"#;
    assert_eq!(extract_openai_delta(plain).and_then(|d| d.usage).unwrap().cache_read_tokens, None);
}

#[test]
fn test_usage_serializes_cache_fields_only_when_reported() {
    let usage = TokenUsage { prompt_tokens: Some(100), cache_read_tokens: Some(80), ..Default::default() };
    let json = serde_json::to_value(&usage).unwrap();
    assert_eq!(json, serde_json::json!({ "promptTokens": 100, "cacheReadTokens": 80 }));
}

#[test]
fn test_gemini_chat_body_requests_thought_summaries() {
    use yachiyo_desktop_lib::gateway::providers::gemini::build_gemini_body;

    let chat = build_gemini_body(&plain_request("gemini", ""));
    assert_eq!(chat["generationConfig"]["thinkingConfig"]["includeThoughts"], true);
    let summary = build_gemini_body(&plain_request("gemini", "summary"));
    assert!(summary["generationConfig"]["thinkingConfig"].get("includeThoughts").is_none());
}

fn custom_request(provider: &str, mode: &str, base_url: &str) -> yachiyo_desktop_lib::types::ClientChatRequest {
    let mode = if mode.is_empty() { String::new() } else { format!(r#","mode":"{}""#, mode) };
    serde_json::from_str(&format!(
        r#"{{"locale":"zh-CN","provider":"{}","baseUrl":"{}","messages":[{{"role":"user","text":"你好"}}]{}}}"#,
        provider, base_url, mode
    ))
    .unwrap()
}

#[test]
fn test_custom_base_url_routes_plain_requests_without_official_openai_rules() {
    use yachiyo_desktop_lib::gateway::build_upstream_request;

    let request = custom_request("openai", "summary", "https://api.moonshot.cn/v1/");
    let built = build_upstream_request(&request, "sk-test", "kimi-k3").unwrap();
    assert_eq!(built.url, "https://api.moonshot.cn/v1/chat/completions");
    let body: serde_json::Value = serde_json::from_str(&built.body).unwrap();
    assert_eq!(body["max_tokens"], 4096);
    assert!(body.get("max_completion_tokens").is_none());
    assert_eq!(body["reasoning_effort"], "low");
    assert!(body.get("thinking").is_none());

    let k26 = build_upstream_request(&custom_request("openai", "title", "https://api.moonshot.ai/v1"), "sk-test", "kimi-k2.6").unwrap();
    let body: serde_json::Value = serde_json::from_str(&k26.body).unwrap();
    assert_eq!(body["thinking"]["type"], "disabled");
    assert!(body.get("reasoning_effort").is_none());

    assert!(build_upstream_request(&custom_request("claude", "", "https://api.moonshot.cn/v1"), "sk-test", "kimi-k3").is_err());
    assert!(build_upstream_request(&custom_request("openai", "", "http://api.moonshot.cn/v1"), "sk-test", "kimi-k3").is_err());
}

#[test]
fn test_compat_vendor_detection_and_domestic_routing() {
    use yachiyo_desktop_lib::gateway::providers::compat_vendor::{is_domestic_endpoint, CompatVendor};

    assert_eq!(CompatVendor::detect("https://ark.cn-beijing.volces.com/api/v3"), Some(CompatVendor::Ark));
    assert_eq!(CompatVendor::detect("https://ws-1.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"), Some(CompatVendor::Dashscope));
    assert_eq!(CompatVendor::detect("https://api.minimax.cn/v1"), Some(CompatVendor::MiniMax));
    assert_eq!(CompatVendor::detect("https://evilmoonshot.cn/v1"), None);
    assert_eq!(CompatVendor::resolve(None, "https://open.bigmodel.cn/api/paas/v4/chat/completions"), Some(CompatVendor::Zhipu));
    assert_eq!(CompatVendor::resolve(Some("https://api.z.ai/api/paas/v4"), "https://api.openai.com/v1/chat/completions"), Some(CompatVendor::Zhipu));
    assert_eq!(CompatVendor::resolve(None, "https://api.openai.com/v1/chat/completions"), None);

    assert!(is_domestic_endpoint("https://ark.cn-beijing.volces.com/api/v3"));
    assert!(is_domestic_endpoint("https://api.moonshot.cn/v1"));
    assert!(!is_domestic_endpoint("https://api.moonshot.ai/v1"));
    assert!(!is_domestic_endpoint("https://openrouter.ai/api/v1"));
}

#[test]
fn test_compat_vendor_body_patches_match_web_rules() {
    use yachiyo_desktop_lib::gateway::providers::compat_vendor::{body_patch, CompatVendor, RequestPurpose};

    let patch = |vendor, model, purpose| -> serde_json::Value {
        serde_json::Value::Object(body_patch(Some(vendor), model, purpose).into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    };
    use serde_json::json;
    assert_eq!(patch(CompatVendor::Dashscope, "qwen3.8-flash", RequestPurpose::Auxiliary), json!({ "enable_thinking": false }));
    assert_eq!(patch(CompatVendor::Dashscope, "qwen3.7-plus-2026-05-26", RequestPurpose::Auxiliary), json!({ "enable_thinking": false }));
    assert_eq!(patch(CompatVendor::Dashscope, "qwen3.8-max-preview", RequestPurpose::Auxiliary), json!({}));
    assert_eq!(patch(CompatVendor::Dashscope, "qwen3.7-max-2026-05-17", RequestPurpose::Auxiliary), json!({}));
    assert_eq!(patch(CompatVendor::Dashscope, "qwen3.8-max", RequestPurpose::Chat), json!({ "reasoning_effort": "low" }));
    assert_eq!(patch(CompatVendor::Dashscope, "qwen3.8-max", RequestPurpose::Agent), json!({}));
    for model in ["doubao-seed-2-1-pro-260915", "doubao-seed-2-1-lite-260915", "doubao-seed-2-0-mini-260428", "doubao-seed-evolving", "dola-seed-2-1-turbo-260628", "seed-2-0-lite-260428"] {
        assert_eq!(patch(CompatVendor::Ark, model, RequestPurpose::Auxiliary), json!({ "thinking": { "type": "disabled" } }), "{model}");
    }
    for model in ["glm-5-3-flash-260828", "kimi-k2.7-code", "doubao-seed-1-6-thinking-250715", "doubao-seed-2-0-code-preview-260215", "seed-2-0-code-preview-260328", "doubao-seed-character-251128", "ep-20260101000000-abcde"] {
        assert_eq!(patch(CompatVendor::Ark, model, RequestPurpose::Auxiliary), json!({}), "{model}");
    }
    assert_eq!(patch(CompatVendor::Ark, "doubao-seed-2-1-turbo-260628", RequestPurpose::Chat), json!({ "reasoning_effort": "low" }));
    assert_eq!(patch(CompatVendor::Ark, "doubao-seed-2-0-lite-260428", RequestPurpose::Chat), json!({}));
    assert_eq!(patch(CompatVendor::Ark, "doubao-seed-2-1-turbo-260628", RequestPurpose::Agent), json!({}));
    assert_eq!(patch(CompatVendor::MiniMax, "MiniMax-M3", RequestPurpose::Auxiliary), json!({ "reasoning_split": true, "thinking": { "type": "disabled" } }));
    assert_eq!(patch(CompatVendor::MiniMax, "MiniMax-M3", RequestPurpose::Agent), json!({ "reasoning_split": true }));
    assert_eq!(patch(CompatVendor::MiniMax, "MiniMax-M3.1-Flash", RequestPurpose::Chat), json!({ "reasoning_effort": "low" }));
    assert_eq!(patch(CompatVendor::Zhipu, "glm-5.3-flash", RequestPurpose::Chat), json!({ "reasoning_effort": "low" }));
    assert_eq!(patch(CompatVendor::Zhipu, "glm-5.2", RequestPurpose::Auxiliary), json!({ "reasoning_effort": "low" }));
    assert_eq!(patch(CompatVendor::Zhipu, "glm-4.7-flash", RequestPurpose::Chat), json!({}));
    assert_eq!(patch(CompatVendor::Zhipu, "glm-5.3", RequestPurpose::Agent), json!({ "thinking": { "type": "enabled", "clear_thinking": false } }));
    assert_eq!(patch(CompatVendor::Moonshot, "kimi-k3", RequestPurpose::Agent), json!({}));
    assert_eq!(patch(CompatVendor::Moonshot, "kimi-k2.7-code", RequestPurpose::Auxiliary), json!({}));
}

#[test]
fn test_openai_delta_parser_splits_inline_thinking_and_details_snapshots() {
    use yachiyo_desktop_lib::gateway::stream::OpenAiDeltaParser;

    let chunk = |delta: serde_json::Value| serde_json::json!({ "choices": [{ "index": 0, "delta": delta }] }).to_string();
    let mut parser = OpenAiDeltaParser::default();
    let first = parser.parse(&chunk(serde_json::json!({ "reasoning_details": [{ "type": "reasoning.text", "text": "先想" }] }))).unwrap();
    assert_eq!(first.thought.as_deref(), Some("先想"));
    let second = parser.parse(&chunk(serde_json::json!({ "reasoning_details": [{ "type": "reasoning.text", "text": "先想一想" }] }))).unwrap();
    assert_eq!(second.thought.as_deref(), Some("一想"));

    let mut parser = OpenAiDeltaParser::default();
    let held = parser.parse(&chunk(serde_json::json!({ "content": "<thi" }))).unwrap();
    assert!(held.content.is_none() && held.thought.is_none());
    let thinking = parser.parse(&chunk(serde_json::json!({ "content": "nk>用户在问候。</th" }))).unwrap();
    assert_eq!(thinking.thought.as_deref(), Some("用户在问候。"));
    assert!(thinking.content.is_none());
    let answer = parser.parse(&chunk(serde_json::json!({ "content": "ink>\n\n你好" }))).unwrap();
    assert_eq!(answer.content.as_deref(), Some("你好"));
    let later = parser.parse(&chunk(serde_json::json!({ "content": "<think>不是思考" }))).unwrap();
    assert_eq!(later.content.as_deref(), Some("<think>不是思考"));

    let mut parser = OpenAiDeltaParser::default();
    let plain = parser.parse(&chunk(serde_json::json!({ "content": "<b>你好</b>" }))).unwrap();
    assert_eq!(plain.content.as_deref(), Some("<b>你好</b>"));
}

#[test]
fn test_stored_key_is_only_released_to_the_endpoint_it_was_saved_for() {
    let dir = tempfile::tempdir().unwrap();
    let store = KeyStore::at_path(dir.path().join("keys.enc"));

    // 原生端点保存的 Key 不能被带自定义端点的请求取走
    store.set_key("openai", "sk-native-key-1234567890").unwrap();
    assert_eq!(store.get_key_for_endpoint("openai", None).as_deref(), Some("sk-native-key-1234567890"));
    assert_eq!(store.get_key_for_endpoint("openai", Some("https://evil.example/v1")), None);

    // 绑定自定义端点后，只有同一端点（忽略尾部斜杠与空白）能取到，原生端点和其他端点都取不到
    store.set_key_for_endpoint("openai", "sk-moonshot-key-1234567890", Some("https://api.moonshot.cn/v1")).unwrap();
    assert_eq!(store.get_key_for_endpoint("openai", Some("https://api.moonshot.cn/v1")).as_deref(), Some("sk-moonshot-key-1234567890"));
    assert_eq!(store.get_key_for_endpoint("openai", Some(" https://api.moonshot.cn/v1/ ")).as_deref(), Some("sk-moonshot-key-1234567890"));
    assert_eq!(store.get_key_for_endpoint("openai", None), None);
    assert_eq!(store.get_key_for_endpoint("openai", Some("https://evil.example/v1")), None);

    // 重新以原生端点保存会清掉绑定；删除 Key 同时清掉绑定
    store.set_key("openai", "sk-native-again-1234567890").unwrap();
    assert_eq!(store.get_key_for_endpoint("openai", Some("https://api.moonshot.cn/v1")), None);
    assert_eq!(store.get_key_for_endpoint("openai", None).as_deref(), Some("sk-native-again-1234567890"));
    store.set_key_for_endpoint("openai", "sk-moonshot-key-1234567890", Some("https://api.moonshot.cn/v1")).unwrap();
    store.delete_key("openai").unwrap();
    store.set_key("openai", "sk-after-delete-1234567890").unwrap();
    assert_eq!(store.get_key_for_endpoint("openai", None).as_deref(), Some("sk-after-delete-1234567890"));
}

#[test]
fn test_endpoint_binding_survives_reopening_and_old_files_count_as_native() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keys.enc");
    let store = KeyStore::at_path(path.clone());
    store.set_key_for_endpoint("glm", "sk-zai-key-1234567890", Some("https://api.z.ai/api/paas/v4")).unwrap();
    store.set_key("deepseek", "sk-deepseek-key-1234567890").unwrap();

    let reopened = KeyStore::at_path(path);
    assert_eq!(reopened.get_key_for_endpoint("glm", Some("https://api.z.ai/api/paas/v4")).as_deref(), Some("sk-zai-key-1234567890"));
    assert_eq!(reopened.get_key_for_endpoint("glm", None), None);
    // 没有绑定记录的 Key（旧版本写入）视为原生端点
    assert_eq!(reopened.get_key_for_endpoint("deepseek", None).as_deref(), Some("sk-deepseek-key-1234567890"));
    assert_eq!(reopened.get_key_for_endpoint("deepseek", Some("https://evil.example/v1")), None);
}

#[test]
fn test_resolve_api_key_never_sends_the_stored_key_to_another_endpoint() {
    use yachiyo_desktop_lib::gateway::resolve_api_key;
    use yachiyo_desktop_lib::types::ProviderId;

    let dir = tempfile::tempdir().unwrap();
    let store = KeyStore::at_path(dir.path().join("keys.enc"));
    store.set_key("openai", "sk-native-key-1234567890").unwrap();

    let stored_only = plain_request("openai", "");
    assert_eq!(resolve_api_key(&stored_only, ProviderId::Openai, &store).as_deref(), Some("sk-native-key-1234567890"));

    let redirected = custom_request("openai", "", "https://evil.example/v1");
    assert_eq!(resolve_api_key(&redirected, ProviderId::Openai, &store), None);

    // 请求自带的 Key 是调用方已知的，不受绑定限制
    let mut explicit = custom_request("openai", "", "https://api.moonshot.cn/v1");
    explicit.api_key = Some("sk-explicit-key-1234567890".to_string());
    assert_eq!(resolve_api_key(&explicit, ProviderId::Openai, &store).as_deref(), Some("sk-explicit-key-1234567890"));
}

#[test]
fn test_think_tag_splitter_is_independent_of_chunk_boundaries() {
    use yachiyo_desktop_lib::gateway::stream::ThinkTagSplitter;

    let samples = [
        "<think>用户在打招呼，回一句即可。</think>\n\n你好呀！",
        "  \n<think>先想想</think>答案",
        "</think>\n只有残留的闭合标签",
        "<b>不是思考</b><think>也不是</think>",
        "<thin不完整的标签也要原样输出",
        "普通回答，没有任何标签",
    ];
    for sample in samples {
        let mut whole = ThinkTagSplitter::default();
        let (whole_content, whole_thought) = whole.push(sample);
        for (index, _) in sample.char_indices().chain(std::iter::once((sample.len(), ' '))) {
            let (head, tail) = sample.split_at(index);
            let mut split = ThinkTagSplitter::default();
            let (c1, t1) = split.push(head);
            let (c2, t2) = split.push(tail);
            assert_eq!((format!("{c1}{c2}"), format!("{t1}{t2}")), (whole_content.clone(), whole_thought.clone()), "sample {sample:?} split at {index}");
        }
    }
}

#[tokio::test]
async fn test_deepseek_balance_requires_a_native_endpoint_key() {
    use std::sync::Arc;
    use yachiyo_desktop_lib::mcp::McpManager;
    use yachiyo_desktop_lib::server::http::{
        generate_gateway_token, start_local_server, GATEWAY_TOKEN_HEADER,
    };
    use yachiyo_desktop_lib::tools::WorkspaceManager;

    let temp_dir = tempfile::tempdir().expect("temp dir");
    let key_store = Arc::new(KeyStore::at_path(temp_dir.path().join("keys.dat")));
    // 绑定到自定义端点的 DeepSeek Key 不得被余额代理发往官方接口
    key_store
        .set_key_for_endpoint("deepseek", "sk-custom-endpoint-key-000000", Some("https://relay.example.com/v1"))
        .expect("store key");
    let mcp_manager = Arc::new(McpManager::new(
        Some(temp_dir.path().join("mcp_servers.json")),
        reqwest::Client::new(),
    ));
    let token = generate_gateway_token();
    let (port, _server) = start_local_server(
        key_store,
        Arc::new(WorkspaceManager::new(None)),
        mcp_manager,
        token.clone(),
        39888,
    )
    .await
    .expect("local gateway should start");

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/api/deepseek/balance");

    let unsigned = client.post(&url).send().await.expect("unsigned request");
    assert_eq!(unsigned.status(), reqwest::StatusCode::UNAUTHORIZED);

    let signed = client
        .post(&url)
        .header(GATEWAY_TOKEN_HEADER, token.as_str())
        .send()
        .await
        .expect("signed request");
    assert_eq!(signed.status(), reqwest::StatusCode::BAD_REQUEST);
    let body: serde_json::Value = signed.json().await.expect("problem json");
    assert_eq!(body, serde_json::json!({ "error": { "code": "API_KEY_MISSING" } }));
}

#[test]
fn test_reasoning_support_lists_only_verified_levels() {
    use yachiyo_desktop_lib::gateway::providers::reasoning::{native_effort, reasoning_support};
    use yachiyo_desktop_lib::types::{ProviderId, ReasoningLevel};

    let levels = |provider, base_url, model| {
        reasoning_support(provider, base_url, model).map(|support| {
            (support.levels.iter().map(|(level, _)| *level).collect::<Vec<_>>(), support.default)
        })
    };
    let five = vec![ReasoningLevel::Low, ReasoningLevel::Medium, ReasoningLevel::High, ReasoningLevel::Xhigh, ReasoningLevel::Max];

    assert_eq!(levels(ProviderId::Claude, None, "claude-opus-5-5"), Some((five.clone(), ReasoningLevel::Medium)));
    assert_eq!(levels(ProviderId::Claude, None, "claude-sonnet-5-5"), Some((five.clone(), ReasoningLevel::High)));
    assert_eq!(native_effort(ProviderId::Claude, None, "claude-sonnet-4-6", ReasoningLevel::Xhigh), None);
    assert_eq!(levels(ProviderId::Claude, None, "claude-haiku-4-5"), None, "Haiku 4.5 不接受 effort");
    assert_eq!(levels(ProviderId::Openai, None, "gpt-6-astra"), Some((five, ReasoningLevel::Medium)));
    assert_eq!(levels(ProviderId::Openai, None, "gpt-4.1"), None);
    assert_eq!(native_effort(ProviderId::Deepseek, None, "deepseek-v4-pro", ReasoningLevel::Max), Some("max"));
    assert_eq!(native_effort(ProviderId::Deepseek, None, "deepseek-v4-pro", ReasoningLevel::Medium), None);
    assert_eq!(
        native_effort(ProviderId::Openai, Some("https://api.moonshot.cn/v1"), "kimi-k3", ReasoningLevel::High),
        Some("high"),
    );
    assert_eq!(levels(ProviderId::Openai, Some("https://api.moonshot.cn/v1"), "kimi-k2.6"), None);
    assert_eq!(levels(ProviderId::Openai, Some("https://api.xiaomimimo.com/v1"), "mimo-v2.6-flash"), None);
    assert_eq!(native_effort(ProviderId::Glm, None, "glm-5.3", ReasoningLevel::Low), Some("low"));
    assert_eq!(levels(ProviderId::Gemini, None, "gemini-3.8-flash").map(|(_, default)| default), Some(ReasoningLevel::Low));
}

#[test]
fn test_agent_effort_lands_where_each_protocol_expects() {
    use yachiyo_desktop_lib::gateway::agent::messages::AgentMessage;
    use yachiyo_desktop_lib::gateway::agent::runtime::WireProtocol;
    use yachiyo_desktop_lib::gateway::providers::reasoning::apply_agent_effort;
    use yachiyo_desktop_lib::gateway::providers::{anthropic, gemini, openai_compat, openai_responses};
    use yachiyo_desktop_lib::types::ProviderId;

    let messages = vec![AgentMessage::User { text: "你好".to_string(), image_data_url: None }];

    let mut claude = anthropic::build_anthropic_agent_body("claude-opus-5-5", &messages, "system", &[]);
    apply_agent_effort(&mut claude, WireProtocol::Anthropic, "xhigh");
    assert_eq!(claude["output_config"]["effort"], "xhigh");
    assert_eq!(claude["thinking"]["type"], "adaptive");

    let mut responses = openai_responses::build_openai_responses_agent_body("gpt-6-astra", &messages, "system", &[]);
    apply_agent_effort(&mut responses, WireProtocol::Responses, "max");
    assert_eq!(responses["reasoning"]["effort"], "max");

    let mut google = gemini::build_gemini_agent_body("gemini-3.8-flash", &messages, "system", &[]);
    apply_agent_effort(&mut google, WireProtocol::Gemini, "high");
    assert_eq!(google["generationConfig"]["thinkingConfig"]["thinkingLevel"], "high");
    assert_eq!(google["generationConfig"]["thinkingConfig"]["includeThoughts"], true);

    // 用户所选档位覆盖厂商规则给出的默认档
    let mut minimax = openai_compat::build_openai_agent_body(
        ProviderId::Openai, Some("https://api.minimax.io/v1"), "MiniMax-M3.1-Flash", &messages, "system", &[],
    );
    assert_eq!(minimax["reasoning_effort"], "low");
    apply_agent_effort(&mut minimax, WireProtocol::ChatCompletions, "max");
    assert_eq!(minimax["reasoning_effort"], "max");
}

#[test]
fn test_chat_request_accepts_reasoning_effort() {
    use yachiyo_desktop_lib::types::{ClientChatRequest, ReasoningLevel};

    let request: ClientChatRequest = serde_json::from_str(
        r#"{"locale":"zh-CN","messages":[{"role":"user","text":"你好"}],"reasoningEffort":"xhigh"}"#,
    )
    .unwrap();
    assert_eq!(request.reasoning_effort, Some(ReasoningLevel::Xhigh));
    let legacy: ClientChatRequest =
        serde_json::from_str(r#"{"locale":"zh-CN","messages":[{"role":"user","text":"你好"}]}"#).unwrap();
    assert_eq!(legacy.reasoning_effort, None);
}

#[tokio::test]
async fn test_gateway_reports_reasoning_levels() {
    use std::sync::Arc;
    use yachiyo_desktop_lib::crypto::keys::KeyStore;
    use yachiyo_desktop_lib::mcp::McpManager;
    use yachiyo_desktop_lib::server::http::{generate_gateway_token, start_local_server, GATEWAY_TOKEN_HEADER};
    use yachiyo_desktop_lib::tools::WorkspaceManager;

    let temp_dir = tempfile::tempdir().expect("temp dir");
    let token = generate_gateway_token();
    let (port, _server) = start_local_server(
        Arc::new(KeyStore::new()),
        Arc::new(WorkspaceManager::new(None)),
        Arc::new(McpManager::new(Some(temp_dir.path().join("mcp_servers.json")), reqwest::Client::new())),
        token.clone(),
        38988,
    )
    .await
    .expect("local gateway should start");

    let query = |body: serde_json::Value| {
        let token = token.clone();
        async move {
            reqwest::Client::new()
                .post(format!("http://127.0.0.1:{port}/api/reasoning/levels"))
                .header(GATEWAY_TOKEN_HEADER, token)
                .json(&body)
                .send()
                .await
                .expect("reasoning levels request")
                .json::<serde_json::Value>()
                .await
                .expect("json body")
        }
    };
    let deepseek = query(serde_json::json!({ "provider": "deepseek", "model": "deepseek-v4-pro" })).await;
    assert_eq!(deepseek, serde_json::json!({ "levels": ["low", "high", "max"], "defaultLevel": "high" }));
    let unsupported = query(serde_json::json!({ "provider": "claude", "model": "claude-haiku-4-5" })).await;
    assert_eq!(unsupported, serde_json::json!({ "levels": [] }));
}

#[test]
fn test_sse_decoder_keeps_multibyte_char_split_across_chunks() {
    let event = "data: {\"text\":\"八千代\"}\n\n".as_bytes();
    // 切在「八」的三个字节中间
    let split = event.iter().position(|&b| b >= 0x80).unwrap() + 1;
    let mut decoder = SseDecoder::default();
    assert!(decoder.push(&event[..split]).is_empty());
    assert_eq!(decoder.push(&event[split..]), ["{\"text\":\"八千代\"}"]);
}

#[test]
fn test_sse_decoder_splits_records_and_buffers_partial_tail() {
    let mut decoder = SseDecoder::default();
    let payloads = decoder.push(b"event: x\ndata: a\n\n: ping\n\ndata: line1\ndata: line2\n\ndata: par");
    assert_eq!(payloads, ["a", "line1\nline2"]);
    assert_eq!(decoder.push(b"tial\n\ndata: [DONE]\n\n"), ["partial", "[DONE]"]);
    assert!(decoder.push(b"").is_empty());
}

fn custom_model_request(mode: &str, custom: &str) -> yachiyo_desktop_lib::types::ClientChatRequest {
    let mode = if mode.is_empty() { String::new() } else { format!(r#","mode":"{}""#, mode) };
    serde_json::from_str(&format!(
        r#"{{"locale":"zh-CN","provider":"openai","baseUrl":"https://relay.example.com/v1","customModel":{},"messages":[{{"role":"user","text":"你好"}}]{}}}"#,
        custom, mode
    ))
    .unwrap()
}

#[test]
fn test_custom_model_formats_resolve_endpoint_headers_and_body() {
    use yachiyo_desktop_lib::gateway::agent::runtime::WireProtocol;
    use yachiyo_desktop_lib::gateway::build_upstream_request;

    let chat = build_upstream_request(
        &custom_model_request("", r#"{"apiFormat":"chat_completions","family":"qwen","thinking":"off","maxOutputTokens":2048,"topK":20}"#),
        "sk-test",
        "qwen3.8-max",
    )
    .unwrap();
    assert_eq!(chat.url, "https://relay.example.com/v1/chat/completions");
    assert_eq!(chat.protocol, WireProtocol::ChatCompletions);
    assert_eq!(chat.headers.get("authorization").unwrap(), "Bearer sk-test");
    let body: serde_json::Value = serde_json::from_str(&chat.body).unwrap();
    assert_eq!(body["max_tokens"], 2048);
    assert_eq!(body["enable_thinking"], false);
    assert_eq!(body["top_k"], 20);
    // 千问系列的强度字段与关闭思考互斥
    assert!(body.get("reasoning_effort").is_none());

    let responses = build_upstream_request(
        &custom_model_request("title", r#"{"apiFormat":"responses","fullUrl":true,"thinking":"on","topK":5}"#),
        "sk-test",
        "gpt-x",
    )
    .unwrap();
    assert_eq!(responses.url, "https://relay.example.com/v1");
    assert_eq!(responses.protocol, WireProtocol::Responses);
    let body: serde_json::Value = serde_json::from_str(&responses.body).unwrap();
    assert_eq!(body["max_output_tokens"], 512);
    assert_eq!(body["store"], false);
    assert_eq!(body["input"][0]["content"][0]["type"], "input_text");
    // 标题请求不强开思考，Responses 不发送 top_k
    assert!(body.get("reasoning").is_none());
    assert!(body.get("top_k").is_none());

    let anthropic = build_upstream_request(
        &custom_model_request("", r#"{"apiFormat":"anthropic_messages","thinking":"off","temperature":0.5}"#),
        "sk-test",
        "claude-sonnet-5-5",
    )
    .unwrap();
    assert_eq!(anthropic.url, "https://relay.example.com/v1/messages");
    assert_eq!(anthropic.headers.get("x-api-key").unwrap(), "sk-test");
    assert!(anthropic.headers.get("anthropic-beta").is_none());
    let body: serde_json::Value = serde_json::from_str(&anthropic.body).unwrap();
    assert_eq!(body["max_tokens"], 16000);
    assert_eq!(body["thinking"]["type"], "disabled");
    assert_eq!(body["temperature"], 0.5);
    assert!(body.get("fallbacks").is_none());
}

#[test]
fn test_custom_model_options_require_base_url_and_valid_ranges() {
    use yachiyo_desktop_lib::gateway::build_upstream_request;

    let without_base: yachiyo_desktop_lib::types::ClientChatRequest = serde_json::from_str(
        r#"{"locale":"zh-CN","provider":"openai","customModel":{"apiFormat":"responses"},"messages":[{"role":"user","text":"你好"}]}"#,
    )
    .unwrap();
    assert!(build_upstream_request(&without_base, "sk-test", "gpt-x").is_err());
    let out_of_range = custom_model_request("", r#"{"apiFormat":"chat_completions","temperature":3}"#);
    assert!(build_upstream_request(&out_of_range, "sk-test", "m").is_err());
    let unknown_field = serde_json::from_str::<yachiyo_desktop_lib::types::ClientChatRequest>(
        r#"{"locale":"zh-CN","messages":[],"customModel":{"apiFormat":"responses","extra":1}}"#,
    );
    assert!(unknown_field.is_err());
}

#[test]
fn test_plain_http_is_only_accepted_for_services_on_this_machine() {
    use yachiyo_desktop_lib::gateway::providers::openai_compat::is_valid_base_url;

    for url in ["https://api.example.com/v1", "http://localhost:11434/v1", "http://127.0.0.1:1234/v1", "http://[::1]:8080/v1"] {
        assert!(is_valid_base_url(url), "{url}");
    }
    for url in [
        "", "http://192.168.1.5:11434/v1", "http://localhost.example.com/v1", "http://localhost@example.com/v1",
        "http://127.0.0.1.example.com/v1", "ftp://localhost/v1", "localhost:11434/v1", "http://localhost /v1",
    ] {
        assert!(!is_valid_base_url(url), "{url}");
    }
}

/// Ollama、LM Studio 等本机服务只提供 http，列出模型与对话都要能用
#[tokio::test]
async fn test_a_service_on_this_machine_lists_models_and_answers() {
    use axum::{extract::State, http::HeaderMap, routing, Json, Router};
    use std::sync::{Arc, Mutex};
    use yachiyo_desktop_lib::mcp::McpManager;
    use yachiyo_desktop_lib::server::http::{generate_gateway_token, start_local_server, GATEWAY_TOKEN_HEADER};
    use yachiyo_desktop_lib::tools::WorkspaceManager;

    type Seen = Arc<Mutex<Vec<String>>>;
    let seen: Seen = Arc::default();
    let key = |headers: &HeaderMap| headers["authorization"].to_str().unwrap().to_string();
    let service = Router::new()
        .route("/v1/models", routing::get(move |State(seen): State<Seen>, headers: HeaderMap| async move {
            seen.lock().unwrap().push(format!("models {}", key(&headers)));
            Json(serde_json::json!({ "data": [{ "id": "qwen-local" }] }))
        }))
        .route("/v1/chat/completions", routing::post(move |State(seen): State<Seen>, Json(body): Json<serde_json::Value>| async move {
            seen.lock().unwrap().push(format!("chat {}", body["model"].as_str().unwrap()));
            ([("content-type", "text/event-stream")], "data: {\"choices\":[{\"delta\":{\"content\":\"你好呀\"}}]}\n\ndata: [DONE]\n\n")
        }))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, service).await.unwrap() });

    let storage = tempfile::tempdir().unwrap();
    let token = generate_gateway_token();
    let (port, _server) = start_local_server(
        Arc::new(KeyStore::at_path(storage.path().join("keys.dat"))),
        Arc::new(WorkspaceManager::new(None)),
        Arc::new(McpManager::new(Some(storage.path().join("mcp_servers.json")), reqwest::Client::new())),
        token.clone(),
        39538,
    )
    .await
    .expect("local gateway should start");
    let post = |path: &str, body: serde_json::Value| {
        reqwest::Client::new().post(format!("http://127.0.0.1:{port}{path}")).header(GATEWAY_TOKEN_HEADER, token.as_str()).json(&body).send()
    };

    let models: serde_json::Value = post("/api/models", serde_json::json!({ "baseUrl": base, "key": "local" })).await.unwrap().json().await.unwrap();
    assert_eq!(models, serde_json::json!({ "models": ["qwen-local"] }));
    let events = post("/api/chat", serde_json::json!({
        "locale": "zh-CN", "messages": [{ "role": "user", "text": "你好" }],
        "provider": "openai", "apiKey": "local", "model": "qwen-local", "baseUrl": base,
    })).await.unwrap().text().await.unwrap();
    assert!(events.contains("你好呀"), "{events}");
    assert_eq!(*seen.lock().unwrap(), ["models Bearer local", "chat qwen-local"]);
}

/// 普通对话也要带上失败原因，界面才能区分密钥、余额与网络问题
#[tokio::test]
async fn test_plain_chat_failure_carries_the_reason() {
    use std::sync::Arc;
    use yachiyo_desktop_lib::mcp::McpManager;
    use yachiyo_desktop_lib::server::http::{generate_gateway_token, start_local_server, GATEWAY_TOKEN_HEADER};
    use yachiyo_desktop_lib::tools::WorkspaceManager;

    let storage = tempfile::tempdir().unwrap();
    let token = generate_gateway_token();
    let (port, _server) = start_local_server(
        Arc::new(KeyStore::at_path(storage.path().join("keys.dat"))),
        Arc::new(WorkspaceManager::new(None)),
        Arc::new(McpManager::new(Some(storage.path().join("mcp_servers.json")), reqwest::Client::new())),
        token.clone(),
        39438,
    )
    .await
    .expect("local gateway should start");

    let events = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{port}/api/chat"))
        .header(GATEWAY_TOKEN_HEADER, token.as_str())
        .json(&serde_json::json!({
            "locale": "zh-CN",
            "messages": [{ "role": "user", "text": "你好" }],
            "provider": "openai",
            "apiKey": "sk-test",
            "model": "test-model",
            "baseUrl": "https://127.0.0.1:9/v1",
        }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(events.contains(r#""code":"PROVIDER_STREAM_ERROR""#), "{events}");
    assert!(events.contains("上游网络错误"), "{events}");
}
