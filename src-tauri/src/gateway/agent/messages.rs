use crate::types::{ClientHistoryMessage, ToolInvocation};

/// Agent 循环内的统一消息表示（与具体 provider 格式解耦）
#[derive(Debug, Clone)]
pub enum AgentMessage {
    User {
        text: String,
        image_data_url: Option<String>,
    },
    Assistant {
        text: String,
        /// 本轮思维链原文；DeepSeek 思考模式要求工具轮次回传，客户端历史不携带时为空
        reasoning: String,
        tool_calls: Vec<ToolInvocation>,
        /// 本轮厂商原生输出（Anthropic 内容块、Responses 输出项、Gemini parts），
        /// 携带思考签名等不可重建的字段，同一运行内原样回传；客户端历史不携带时为空
        native: Vec<serde_json::Value>,
    },
    ToolResult {
        tool_call_id: String,
        name: String,
        content: String,
    },
}

/// 客户端历史（含 tool 角色消息）转换为循环内部表示
pub fn history_to_agent_messages(history: &[ClientHistoryMessage]) -> Vec<AgentMessage> {
    history
        .iter()
        .map(|msg| match msg.role.as_str() {
            "tool" => AgentMessage::ToolResult {
                tool_call_id: msg.tool_call_id.clone().unwrap_or_default(),
                name: msg.tool_name.clone().unwrap_or_default(),
                content: msg.text.clone(),
            },
            "assistant" => AgentMessage::Assistant {
                text: msg.text.clone(),
                reasoning: msg.reasoning.clone().unwrap_or_default(),
                tool_calls: msg.tool_calls.clone().unwrap_or_default(),
                native: msg.native.clone().unwrap_or_default(),
            },
            _ => AgentMessage::User {
                text: msg.text.clone(),
                image_data_url: msg.image_data_url.clone(),
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_reasoning_and_native_blocks_from_client_history() {
        let native_parts = vec![serde_json::json!({
            "functionCall": { "name": "read_file", "args": { "path": "src/main.rs" } },
            "thoughtSignature": "sig-turn-1"
        })];
        let history = vec![ClientHistoryMessage {
            role: "assistant".to_string(),
            text: "读取文件中".to_string(),
            image_data_url: None,
            tool_calls: Some(vec![ToolInvocation {
                id: "call-1".to_string(),
                name: "read_file".to_string(),
                arguments: serde_json::json!({ "path": "src/main.rs" }),
            }]),
            tool_call_id: None,
            tool_name: None,
            reasoning: Some("先读取入口文件确认结构".to_string()),
            native: Some(native_parts.clone()),
        }];

        let converted = history_to_agent_messages(&history);
        assert_eq!(converted.len(), 1);
        match &converted[0] {
            AgentMessage::Assistant { text, reasoning, tool_calls, native } => {
                assert_eq!(text, "读取文件中");
                assert_eq!(reasoning, "先读取入口文件确认结构");
                assert_eq!(tool_calls.len(), 1);
                assert_eq!(native, &native_parts);
            }
            _ => panic!("expected AgentMessage::Assistant"),
        }
    }
}
