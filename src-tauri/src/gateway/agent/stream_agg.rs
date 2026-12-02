use crate::types::{ToolCallStreamDelta, ToolInvocation};

enum RawArgs {
    Text(String),
    Value(serde_json::Value),
}

struct AggSlot {
    id: String,
    name: String,
    arguments: RawArgs,
}

/// 聚合器产出的单条工具调用：保留合法参数或显式记录 JSON 校验错误，绝不静默降级为空对象
#[derive(Debug, Clone)]
pub struct CollectedToolCall {
    pub call: ToolInvocation,
    pub parse_error: Option<String>,
}

fn json_type_name(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// 校验工具参数已解析值必须为 JSON 对象
pub fn validate_tool_arguments_value(value: serde_json::Value) -> Result<serde_json::Value, String> {
    if value.is_object() {
        Ok(value)
    } else {
        Err(format!(
            "工具参数必须是 JSON 对象，实际得到 {}",
            json_type_name(&value)
        ))
    }
}

/// 解析流式拼接后的工具参数 JSON；空字符串仅视作无参空对象，非空串解析失败或非对象一律报错
pub fn parse_tool_arguments(raw: &str) -> Result<serde_json::Value, String> {
    if raw.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    let parsed: serde_json::Value = serde_json::from_str(raw)
        .map_err(|error| format!("工具参数 JSON 解析失败: {error}"))?;
    validate_tool_arguments_value(parsed)
}

/// 流式工具调用增量聚合器：跨 SSE chunk 按 index 拼接 id/name/arguments
#[derive(Default)]
pub struct ToolCallAggregator {
    slots: Vec<AggSlot>,
    next_synthetic_id: u32,
}

impl ToolCallAggregator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, delta: &ToolCallStreamDelta) {
        match delta {
            ToolCallStreamDelta::Openai {
                index,
                id,
                name,
                arguments_fragment,
            } => {
                let slot = self.slot_at(*index);
                if let Some(id) = id {
                    if !id.is_empty() {
                        slot.id = id.clone();
                    }
                }
                if let Some(name) = name {
                    if !name.is_empty() {
                        slot.name = name.clone();
                    }
                }
                if let Some(fragment) = arguments_fragment {
                    slot.push_text(fragment);
                }
            }
            ToolCallStreamDelta::AnthropicStart {
                index,
                block_id,
                name,
            } => {
                let slot = self.slot_at(*index);
                slot.id = block_id.clone();
                slot.name = name.clone();
            }
            ToolCallStreamDelta::AnthropicArgs {
                index,
                partial_json,
            } => {
                self.slot_at(*index).push_text(partial_json);
            }
            ToolCallStreamDelta::AnthropicStop { .. } => {}
            ToolCallStreamDelta::Gemini { call } => {
                // Gemini functionCall 完整出现；provider 不返回 id，由聚合器分配
                let synthetic_id = format!("call-gemini-{}", self.next_synthetic_id);
                self.next_synthetic_id += 1;
                self.slots.push(AggSlot {
                    id: if call.id.is_empty() {
                        synthetic_id
                    } else {
                        call.id.clone()
                    },
                    name: call.name.clone(),
                    arguments: RawArgs::Value(call.arguments.clone()),
                });
            }
        }
    }

    fn slot_at(&mut self, index: usize) -> &mut AggSlot {
        while self.slots.len() <= index {
            self.slots.push(AggSlot {
                id: format!("call-{}", self.slots.len()),
                name: String::new(),
                arguments: RawArgs::Text(String::new()),
            });
        }
        &mut self.slots[index]
    }

    /// 收尾：严格解析累积的 arguments JSON，保持插入顺序；解析失败不静默降级为 `{}`
    pub fn finish(self) -> Vec<CollectedToolCall> {
        self.slots
            .into_iter()
            .filter(|slot| !slot.name.is_empty())
            .map(|slot| {
                let parsed = match slot.arguments {
                    RawArgs::Text(raw) => parse_tool_arguments(&raw),
                    RawArgs::Value(val) => validate_tool_arguments_value(val),
                };
                match parsed {
                    Ok(arguments) => CollectedToolCall {
                        call: ToolInvocation {
                            id: slot.id,
                            name: slot.name,
                            arguments,
                        },
                        parse_error: None,
                    },
                    Err(error) => CollectedToolCall {
                        call: ToolInvocation {
                            id: slot.id,
                            name: slot.name,
                            arguments: serde_json::json!({}),
                        },
                        parse_error: Some(error),
                    },
                }
            })
            .collect()
    }
}

impl AggSlot {
    fn push_text(&mut self, fragment: &str) {
        match &mut self.arguments {
            RawArgs::Text(buf) => buf.push_str(fragment),
            RawArgs::Value(existing) => {
                let mut buf = existing.to_string();
                buf.push_str(fragment);
                self.arguments = RawArgs::Text(buf);
            }
        }
    }
}
