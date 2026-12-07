use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};

/// MCP 传输层配置类型
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum McpTransportConfig {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: HashMap<String, String>,
    },
    Sse {
        url: String,
        #[serde(default)]
        headers: HashMap<String, String>,
    },
    #[serde(
        rename = "streamable_http",
        alias = "streamableHttp",
        alias = "streamable-http",
        alias = "http"
    )]
    StreamableHttp {
        url: String,
        #[serde(default)]
        headers: HashMap<String, String>,
    },
}

impl McpTransportConfig {
    /// 生成包含 server_id 与全部连接关键参数的确定性摘要，用于连接池键与配置变更判定
    pub fn connection_hash(&self, server_id: &str) -> String {
        let mut hasher = Sha256::new();
        let feed = |h: &mut Sha256, part: &str| {
            h.update((part.len() as u64).to_le_bytes());
            h.update(part.as_bytes());
        };
        feed(&mut hasher, server_id);
        match self {
            Self::Stdio { command, args, env } => {
                feed(&mut hasher, "stdio");
                feed(&mut hasher, command);
                hasher.update((args.len() as u64).to_le_bytes());
                for arg in args {
                    feed(&mut hasher, arg);
                }
                let sorted: BTreeMap<&str, &str> =
                    env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                hasher.update((sorted.len() as u64).to_le_bytes());
                for (k, v) in sorted {
                    feed(&mut hasher, k);
                    feed(&mut hasher, v);
                }
            }
            Self::Sse { url, headers } => {
                feed(&mut hasher, "sse");
                feed(&mut hasher, url);
                let sorted: BTreeMap<&str, &str> =
                    headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                hasher.update((sorted.len() as u64).to_le_bytes());
                for (k, v) in sorted {
                    feed(&mut hasher, k);
                    feed(&mut hasher, v);
                }
            }
            Self::StreamableHttp { url, headers } => {
                feed(&mut hasher, "streamable_http");
                feed(&mut hasher, url);
                let sorted: BTreeMap<&str, &str> =
                    headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                hasher.update((sorted.len() as u64).to_le_bytes());
                for (k, v) in sorted {
                    feed(&mut hasher, k);
                    feed(&mut hasher, v);
                }
            }
        }
        let digest = hasher.finalize();
        digest.iter().map(|b| format!("{b:02x}")).collect()
    }
}

/// 单个 MCP Server 配置实体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub transport: McpTransportConfig,
}

fn default_true() -> bool {
    true
}

/// Claude Desktop 兼容格式的外部服务项
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaudeDesktopServerEntry {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub transport_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
}

/// Claude Desktop 兼容配置文件格式
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ClaudeDesktopConfig {
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: HashMap<String, ClaudeDesktopServerEntry>,
}

/// JSON-RPC 2.0 请求
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: serde_json::Value,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
}

/// JSON-RPC 2.0 通知（无 id）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcNotification {
    pub jsonrpc: String,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<serde_json::Value>,
}

/// JSON-RPC 2.0 响应
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Option<serde_json::Value>,
    #[serde(default)]
    pub result: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<JsonRpcError>,
}

/// JSON-RPC 2.0 错误
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
}

/// MCP 声明的工具定义
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpTool {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(rename = "inputSchema", default = "default_schema")]
    pub input_schema: serde_json::Value,
}

fn default_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "properties": {}
    })
}

/// MCP 工具调用内容项
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum McpContentItem {
    Text {
        text: String,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
    Resource {
        resource: serde_json::Value,
    },
}

/// MCP tools/call 返回的载荷
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct McpToolCallResult {
    #[serde(default)]
    pub content: Vec<McpContentItem>,
    #[serde(default, rename = "isError")]
    pub is_error: bool,
}

impl McpToolCallResult {
    /// 将 content 格式化为给大模型消费的纯文本
    pub fn to_plain_text(&self) -> String {
        if self.content.is_empty() {
            return if self.is_error {
                "MCP 工具执行失败（无输出）".to_string()
            } else {
                "执行完成（无输出）".to_string()
            };
        }

        let mut out = String::new();
        for item in &self.content {
            match item {
                McpContentItem::Text { text } => {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(text);
                }
                McpContentItem::Image { mime_type, .. } => {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&format!("[二进制图片数据: {}]", mime_type));
                }
                McpContentItem::Resource { resource } => {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&format!("[资源数据: {}]", resource));
                }
            }
        }
        out
    }
}

/// MCP 服务连接生命周期状态
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum McpConnectionState {
    Connected,
    Connecting,
    Error,
    Disabled,
}

/// 前端展示的服务器状态汇总
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerStatus {
    pub config: McpServerConfig,
    pub state: McpConnectionState,
    pub is_online: bool,
    pub tool_count: usize,
    #[serde(default)]
    pub tools: Vec<McpTool>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub stderr_logs: Vec<String>,
    #[serde(default)]
    pub reconnect_attempts: u32,
    #[serde(default)]
    pub last_connected_at: Option<u64>,
}
