use crate::computer;
use crate::mcp::client::{
    build_streaming_http_client, fetch_server_tools, McpCallError, McpSession, McpSessionEvent,
    STDERR_RING_CAPACITY,
};
use crate::mcp::types::{
    ClaudeDesktopConfig, ClaudeDesktopServerEntry, McpConnectionState, McpServerConfig,
    McpServerStatus, McpTool, McpTransportConfig,
};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, RwLock as StdRwLock, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use tracing::{debug, error, warn};

const MAX_AUTO_RECONNECT_ATTEMPTS: u32 = 3;
const RECONNECT_BASE_DELAY_MS: u64 = 500;

static POOL_SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_pool_session_id() -> u64 {
    POOL_SESSION_COUNTER.fetch_add(1, Ordering::SeqCst)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Serialize, Deserialize, Default)]
pub struct McpStorageData {
    pub servers: Vec<McpServerConfig>,
}

#[derive(Debug, Clone)]
struct ServerRuntimeState {
    state: McpConnectionState,
    config_hash: Option<String>,
    active_session_id: Option<u64>,
    session: Option<Arc<McpSession>>,
    tools: Vec<McpTool>,
    last_error: Option<String>,
    stderr_logs: VecDeque<String>,
    reconnect_attempts: u32,
    last_connected_at: Option<u64>,
}

impl ServerRuntimeState {
    fn new_for_config(config: &McpServerConfig) -> Self {
        if config.id == computer::BUILTIN_SERVER_ID {
            let tools = computer::tools();
            return Self {
                state: if !config.enabled {
                    McpConnectionState::Disabled
                } else if computer::is_supported() {
                    McpConnectionState::Connected
                } else {
                    McpConnectionState::Error
                },
                config_hash: Some(config.transport.connection_hash(&config.id)),
                active_session_id: None,
                session: None,
                tools,
                last_error: if config.enabled {
                    computer::availability().err()
                } else {
                    None
                },
                stderr_logs: VecDeque::new(),
                reconnect_attempts: 0,
                last_connected_at: None,
            };
        }

        Self {
            state: if config.enabled {
                McpConnectionState::Error
            } else {
                McpConnectionState::Disabled
            },
            config_hash: Some(config.transport.connection_hash(&config.id)),
            active_session_id: None,
            session: None,
            tools: Vec::new(),
            last_error: None,
            stderr_logs: VecDeque::with_capacity(STDERR_RING_CAPACITY),
            reconnect_attempts: 0,
            last_connected_at: None,
        }
    }

    fn push_stderr(&mut self, line: String) {
        if self.stderr_logs.len() >= STDERR_RING_CAPACITY {
            self.stderr_logs.pop_front();
        }
        self.stderr_logs.push_back(line);
    }
}

struct McpManagerInner {
    storage_path: PathBuf,
    http_client: reqwest::Client,
    sse_client: reqwest::Client,
    servers: StdRwLock<Vec<McpServerConfig>>,
    runtime: StdRwLock<HashMap<String, ServerRuntimeState>>,
    connect_locks: StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    event_tx: mpsc::UnboundedSender<McpSessionEvent>,
    event_rx: StdMutex<Option<mpsc::UnboundedReceiver<McpSessionEvent>>>,
    event_loop_task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
    shutting_down: AtomicBool,
}

impl McpManagerInner {
    fn get_connect_lock(&self, id: &str) -> Arc<AsyncMutex<()>> {
        let mut locks = self.connect_locks.lock().unwrap();
        locks
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    fn force_shutdown_sync(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.event_loop_task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
        if let Ok(mut rt) = self.runtime.write() {
            for entry in rt.values_mut() {
                if let Some(session) = entry.session.take() {
                    session.force_kill_sync();
                }
            }
        }
    }
}

impl Drop for McpManagerInner {
    fn drop(&mut self) {
        self.force_shutdown_sync();
    }
}

pub struct McpManager {
    inner: Arc<McpManagerInner>,
}

impl McpManager {
    pub fn new(custom_path: Option<PathBuf>, http_client: reqwest::Client) -> Self {
        let is_custom = custom_path.is_some();
        let storage_path = custom_path.unwrap_or_else(|| {
            let mut p = default_storage_dir();
            fs::create_dir_all(&p).ok();
            p.push("mcp_servers.json");
            p
        });

        let initial_servers = if !storage_path.exists() {
            if is_custom {
                Vec::new()
            } else {
                vec![Self::default_windows_mcp_config()]
            }
        } else {
            Self::load_servers_from_disk(&storage_path)
        };

        let mut initial_runtime = HashMap::new();
        for server in &initial_servers {
            initial_runtime.insert(
                server.id.clone(),
                ServerRuntimeState::new_for_config(server),
            );
        }

        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let sse_client = build_streaming_http_client();

        let inner = Arc::new(McpManagerInner {
            storage_path,
            http_client,
            sse_client,
            servers: StdRwLock::new(initial_servers),
            runtime: StdRwLock::new(initial_runtime),
            connect_locks: StdMutex::new(HashMap::new()),
            event_tx,
            event_rx: StdMutex::new(Some(event_rx)),
            event_loop_task: StdMutex::new(None),
            shutting_down: AtomicBool::new(false),
        });

        ensure_event_loop(&inner);

        Self { inner }
    }

    /// 内置桌面控制的服务条目：执行由 `computer` 模块在进程内完成，transport 仅为保持配置格式兼容
    pub fn default_windows_mcp_config() -> McpServerConfig {
        McpServerConfig {
            id: computer::BUILTIN_SERVER_ID.to_string(),
            name: "Windows 桌面控制 (Windows MCP)".to_string(),
            description: Some(
                "内置桌面控制：启动与切换应用、模拟鼠标键盘、列出窗口与截图，无需额外安装"
                    .to_string(),
            ),
            enabled: true,
            transport: McpTransportConfig::Stdio {
                command: "npx".to_string(),
                args: vec![
                    "-y".to_string(),
                    "@modelcontextprotocol/server-windows".to_string(),
                ],
                env: HashMap::new(),
            },
        }
    }

    fn load_servers_from_disk(path: &PathBuf) -> Vec<McpServerConfig> {
        if !path.exists() {
            return Vec::new();
        }
        match fs::read_to_string(path) {
            Ok(content) => match serde_json::from_str::<McpStorageData>(&content) {
                Ok(data) => data.servers,
                Err(e) => {
                    warn!("读取 MCP 配置文件失败，尝试以兼容格式解析: {}", e);
                    if let Ok(claude_cfg) = serde_json::from_str::<ClaudeDesktopConfig>(&content) {
                        convert_claude_config(claude_cfg)
                    } else {
                        Vec::new()
                    }
                }
            },
            Err(e) => {
                error!("无法读取 MCP 配置文件 {}: {}", path.display(), e);
                Vec::new()
            }
        }
    }

    fn save_servers_to_disk(&self) -> Result<(), String> {
        let servers = self
            .inner
            .servers
            .read()
            .map_err(|e| e.to_string())?
            .clone();
        let data = McpStorageData { servers };
        let content = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;

        if let Some(parent) = self.inner.storage_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::write(&self.inner.storage_path, content).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_servers(&self) -> Vec<McpServerConfig> {
        self.inner.servers.read().unwrap().clone()
    }

    pub fn get_server(&self, id: &str) -> Option<McpServerConfig> {
        self.inner
            .servers
            .read()
            .unwrap()
            .iter()
            .find(|s| s.id == id)
            .cloned()
    }

    pub fn save_server(&self, config: McpServerConfig) -> Result<(), String> {
        if config.id.trim().is_empty() {
            return Err("服务 ID 不能为空".to_string());
        }
        if !config
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err("服务 ID 仅能包含英文字母、数字、下划线与连字符".to_string());
        }

        let new_hash = config.transport.connection_hash(&config.id);
        let mut stale_session: Option<Arc<McpSession>> = None;

        {
            let mut list = self.inner.servers.write().map_err(|e| e.to_string())?;
            if let Some(pos) = list.iter().position(|s| s.id == config.id) {
                list[pos] = config.clone();
            } else {
                list.push(config.clone());
            }
        }

        {
            let mut rt = self.inner.runtime.write().map_err(|e| e.to_string())?;
            let entry = rt
                .entry(config.id.clone())
                .or_insert_with(|| ServerRuntimeState::new_for_config(&config));
            let hash_changed = entry.config_hash.as_deref() != Some(new_hash.as_str());
            if hash_changed || !config.enabled {
                stale_session = entry.session.take();
                entry.active_session_id = None;
                entry.config_hash = Some(new_hash);
                if hash_changed {
                    entry.tools.clear();
                    entry.stderr_logs.clear();
                    entry.last_error = None;
                    entry.reconnect_attempts = 0;
                    entry.last_connected_at = None;
                }
                if config.id == computer::BUILTIN_SERVER_ID {
                    entry.tools = computer::tools();
                    entry.state = if !config.enabled {
                        McpConnectionState::Disabled
                    } else if computer::is_supported() {
                        McpConnectionState::Connected
                    } else {
                        McpConnectionState::Error
                    };
                    entry.last_error = if config.enabled {
                        computer::availability().err()
                    } else {
                        None
                    };
                } else {
                    entry.state = if config.enabled {
                        McpConnectionState::Error
                    } else {
                        McpConnectionState::Disabled
                    };
                }
            }
        }

        if let Some(session) = stale_session {
            schedule_session_close(session);
        }

        self.save_servers_to_disk()?;
        Ok(())
    }

    pub fn delete_server(&self, id: &str) -> Result<(), String> {
        {
            let mut list = self.inner.servers.write().map_err(|e| e.to_string())?;
            let len_before = list.len();
            list.retain(|s| s.id != id);
            if list.len() == len_before {
                return Err(format!("未找到 ID 为 '{}' 的服务", id));
            }
        }

        let stale_session = self
            .inner
            .runtime
            .write()
            .ok()
            .and_then(|mut rt| rt.remove(id))
            .and_then(|mut entry| entry.session.take());

        if let Some(session) = stale_session {
            schedule_session_close(session);
        }

        self.save_servers_to_disk()?;
        Ok(())
    }

    pub fn toggle_server(&self, id: &str, enabled: bool) -> Result<(), String> {
        {
            let mut list = self.inner.servers.write().map_err(|e| e.to_string())?;
            if let Some(item) = list.iter_mut().find(|s| s.id == id) {
                item.enabled = enabled;
            } else {
                return Err(format!("未找到 ID 为 '{}' 的服务", id));
            }
        }

        let mut stale_session = None;
        if let Ok(mut rt) = self.inner.runtime.write() {
            if let Some(entry) = rt.get_mut(id) {
                if !enabled {
                    stale_session = entry.session.take();
                    entry.active_session_id = None;
                    entry.state = McpConnectionState::Disabled;
                    entry.last_error = None;
                    entry.reconnect_attempts = 0;
                } else if id == computer::BUILTIN_SERVER_ID {
                    entry.state = if computer::is_supported() {
                        McpConnectionState::Connected
                    } else {
                        McpConnectionState::Error
                    };
                    entry.last_error = computer::availability().err();
                } else if entry.session.is_none() {
                    entry.state = McpConnectionState::Error;
                }
            }
        }

        if let Some(session) = stale_session {
            schedule_session_close(session);
        }

        self.save_servers_to_disk()?;
        Ok(())
    }

    /// 电脑控制插件是否启用；条目被删除过时视为关闭
    pub fn computer_control_enabled(&self) -> bool {
        self.get_server(computer::BUILTIN_SERVER_ID)
            .is_some_and(|server| server.enabled)
    }

    /// 电脑控制插件开关：条目缺失时按内置默认配置补回
    pub fn set_computer_control_enabled(&self, enabled: bool) -> Result<(), String> {
        let mut config = self
            .get_server(computer::BUILTIN_SERVER_ID)
            .unwrap_or_else(Self::default_windows_mcp_config);
        config.enabled = enabled;
        self.save_server(config)
    }

    /// 启动后非阻塞异步预热全部已启用外部 MCP 服务
    pub fn warmup_enabled_servers(&self) {
        ensure_event_loop(&self.inner);
        let ids: Vec<String> = self
            .list_servers()
            .into_iter()
            .filter(|s| s.enabled && s.id != computer::BUILTIN_SERVER_ID)
            .map(|s| s.id)
            .collect();

        for id in ids {
            self.warmup_server(&id);
        }
    }

    /// 异步预热单个外部 MCP 服务，不阻塞调用方线程或请求链路
    pub fn warmup_server(&self, id: &str) {
        ensure_event_loop(&self.inner);
        let Some(cfg) = self.get_server(id) else {
            return;
        };
        if !cfg.enabled || cfg.id == computer::BUILTIN_SERVER_ID {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if let Ok(mut rt) = self.inner.runtime.write() {
            let entry = rt
                .entry(cfg.id.clone())
                .or_insert_with(|| ServerRuntimeState::new_for_config(&cfg));
            if entry.state == McpConnectionState::Connecting
                || entry.session.as_ref().is_some_and(|s| s.is_alive())
            {
                return;
            }
            entry.state = McpConnectionState::Connecting;
            entry.last_error = None;
        }

        let weak = Arc::downgrade(&self.inner);
        let server_id = cfg.id;
        handle.spawn(async move {
            if let Some(inner) = weak.upgrade() {
                let _ = connect_or_reuse_session(&inner, &server_id, false, true).await;
            }
        });
    }

    /// 测试连接指定服务配置并返回其工具列表；
    /// 若与已保存且已启用的配置一致，复用/刷新连接池并同步状态；否则走隔离一次性探测
    pub async fn test_server_connection(
        &self,
        config: &McpServerConfig,
    ) -> Result<Vec<McpTool>, String> {
        ensure_event_loop(&self.inner);
        if config.id == computer::BUILTIN_SERVER_ID {
            computer::availability()?;
            return Ok(computer::tools());
        }

        if let Some(saved) = self.get_server(&config.id) {
            if saved.enabled
                && saved.transport.connection_hash(&saved.id)
                    == config.transport.connection_hash(&config.id)
            {
                let session =
                    connect_or_reuse_session(&self.inner, &config.id, false, true).await?;
                match session.list_tools().await {
                    Ok(tools) => {
                        update_cached_tools(&self.inner, &config.id, session.session_id(), &tools);
                        return Ok(tools);
                    }
                    Err(err) => {
                        return Err(err);
                    }
                }
            }
        }

        fetch_server_tools(config, &self.inner.http_client).await
    }

    /// 强制重连指定服务并刷新工具清单，始终返回最新运行态（含失败原因与 stderr 日志）
    pub async fn reconnect_server(&self, id: &str) -> Result<McpServerStatus, String> {
        ensure_event_loop(&self.inner);
        let config = self
            .get_server(id)
            .ok_or_else(|| format!("未找到服务 '{}'", id))?;

        if config.id == computer::BUILTIN_SERVER_ID || !config.enabled {
            return self.get_server_status(id).await;
        }

        let _ = connect_or_reuse_session(&self.inner, id, true, true).await;
        self.get_server_status(id).await
    }

    /// 刷新指定服务的工具列表（若连接已断开则先重建连接）
    pub async fn refresh_server_tools(&self, id: &str) -> Result<McpServerStatus, String> {
        ensure_event_loop(&self.inner);
        let config = self
            .get_server(id)
            .ok_or_else(|| format!("未找到服务 '{}'", id))?;

        if config.id == computer::BUILTIN_SERVER_ID || !config.enabled {
            return self.get_server_status(id).await;
        }

        let session = match connect_or_reuse_session(&self.inner, id, false, true).await {
            Ok(s) => s,
            Err(_) => return self.get_server_status(id).await,
        };

        match session.list_tools().await {
            Ok(tools) => {
                update_cached_tools(&self.inner, id, session.session_id(), &tools);
            }
            Err(err) => {
                if !session.is_alive() {
                    if let Ok(session2) =
                        connect_or_reuse_session(&self.inner, id, true, true).await
                    {
                        if let Ok(tools) = session2.list_tools().await {
                            update_cached_tools(&self.inner, id, session2.session_id(), &tools);
                        }
                    }
                } else if let Ok(mut rt) = self.inner.runtime.write() {
                    if let Some(entry) = rt.get_mut(id) {
                        if entry.active_session_id == Some(session.session_id()) {
                            entry.last_error = Some(err);
                        }
                    }
                }
            }
        }

        self.get_server_status(id).await
    }

    /// 非阻塞读取单个服务当前状态快照、已缓存工具与 stderr 诊断日志
    pub async fn get_server_status(&self, id: &str) -> Result<McpServerStatus, String> {
        let config = self
            .get_server(id)
            .ok_or_else(|| format!("未找到服务 '{}'", id))?;
        Ok(build_server_status(&self.inner, config))
    }

    /// 非阻塞读取全部已配置服务的状态快照，供设置界面一次性渲染
    pub fn list_server_statuses(&self) -> Vec<McpServerStatus> {
        self.list_servers()
            .into_iter()
            .map(|cfg| build_server_status(&self.inner, cfg))
            .collect()
    }

    /// 导出为 Claude Desktop 兼容的 JSON 配置格式
    pub fn export_claude_config(&self) -> Result<String, String> {
        let servers = self.inner.servers.read().map_err(|e| e.to_string())?;
        let mut map = HashMap::new();

        // 内置电脑控制在进程内执行，其 transport 只为保持格式兼容，导出给其他客户端没有意义
        for s in servers.iter().filter(|s| s.id != computer::BUILTIN_SERVER_ID) {
            let entry = match &s.transport {
                McpTransportConfig::Stdio { command, args, env } => ClaudeDesktopServerEntry {
                    transport_type: None,
                    command: Some(command.clone()),
                    args: Some(args.clone()),
                    env: if env.is_empty() {
                        None
                    } else {
                        Some(env.clone())
                    },
                    url: None,
                    headers: None,
                    disabled: if s.enabled { None } else { Some(true) },
                },
                McpTransportConfig::Sse { url, headers } => ClaudeDesktopServerEntry {
                    transport_type: Some("sse".to_string()),
                    command: None,
                    args: None,
                    env: None,
                    url: Some(url.clone()),
                    headers: if headers.is_empty() {
                        None
                    } else {
                        Some(headers.clone())
                    },
                    disabled: if s.enabled { None } else { Some(true) },
                },
                McpTransportConfig::StreamableHttp { url, headers } => ClaudeDesktopServerEntry {
                    transport_type: Some("streamable_http".to_string()),
                    command: None,
                    args: None,
                    env: None,
                    url: Some(url.clone()),
                    headers: if headers.is_empty() {
                        None
                    } else {
                        Some(headers.clone())
                    },
                    disabled: if s.enabled { None } else { Some(true) },
                },
            };
            map.insert(s.id.clone(), entry);
        }

        let cfg = ClaudeDesktopConfig { mcp_servers: map };
        serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())
    }

    /// 导入 Claude Desktop 兼容的 JSON 配置
    pub fn import_claude_config(&self, json_str: &str) -> Result<usize, String> {
        let parsed = serde_json::from_str::<ClaudeDesktopConfig>(json_str)
            .map_err(|e| format!("配置 JSON 格式不合法: {}", e))?;

        let imported_servers = convert_claude_config(parsed);
        let count = imported_servers.len();
        let mut stale_sessions = Vec::new();

        {
            let mut list = self.inner.servers.write().map_err(|e| e.to_string())?;
            let mut rt = self.inner.runtime.write().map_err(|e| e.to_string())?;
            for item in imported_servers {
                let new_hash = item.transport.connection_hash(&item.id);
                if let Some(pos) = list.iter().position(|s| s.id == item.id) {
                    list[pos] = item.clone();
                } else {
                    list.push(item.clone());
                }
                let entry = rt
                    .entry(item.id.clone())
                    .or_insert_with(|| ServerRuntimeState::new_for_config(&item));
                let hash_changed = entry.config_hash.as_deref() != Some(new_hash.as_str());
                if hash_changed || !item.enabled {
                    if let Some(sess) = entry.session.take() {
                        stale_sessions.push(sess);
                    }
                    entry.active_session_id = None;
                    entry.config_hash = Some(new_hash);
                    if hash_changed {
                        entry.tools.clear();
                        entry.stderr_logs.clear();
                        entry.last_error = None;
                        entry.reconnect_attempts = 0;
                        entry.last_connected_at = None;
                    }
                    entry.state = if item.enabled {
                        McpConnectionState::Error
                    } else {
                        McpConnectionState::Disabled
                    };
                }
            }
        }

        for sess in stale_sessions {
            schedule_session_close(sess);
        }

        self.save_servers_to_disk()?;
        Ok(count)
    }

    /// 读取已就绪内存缓存组装 Agent 工具 Schema；不阻塞 `/api/chat` 首字响应
    pub async fn get_agent_tools_schema(&self) -> Vec<serde_json::Value> {
        let active_servers: Vec<McpServerConfig> = self
            .inner
            .servers
            .read()
            .map(|list| list.iter().filter(|s| s.enabled).cloned().collect())
            .unwrap_or_default();

        let mut all_schemas = Vec::new();

        for server in active_servers {
            let tools = if server.id == computer::BUILTIN_SERVER_ID {
                computer::tools()
            } else {
                self.inner
                    .runtime
                    .read()
                    .ok()
                    .and_then(|rt| rt.get(&server.id).map(|entry| entry.tools.clone()))
                    .unwrap_or_default()
            };

            for tool in tools {
                let func_name = format!("mcp__{}__{}", server.id, tool.name);
                let desc = format!(
                    "[MCP: {}] {}",
                    server.name,
                    tool.description.as_deref().unwrap_or(&tool.name)
                );

                all_schemas.push(serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": func_name,
                        "description": desc,
                        "parameters": tool.input_schema
                    }
                }));
            }
        }

        all_schemas
    }

    /// 判断工具名称是否为 MCP 工具
    pub fn is_mcp_tool(name: &str) -> bool {
        name.starts_with("mcp__")
    }

    /// 通过持久连接池执行 MCP 工具调用；仅在执行前连接已失效或远端会话过期时透明重连重试一次
    pub async fn execute_tool(
        &self,
        full_name: &str,
        args: &serde_json::Value,
    ) -> Result<String, String> {
        ensure_event_loop(&self.inner);
        let parts: Vec<&str> = full_name.splitn(3, "__").collect();
        if parts.len() < 3 || parts[0] != "mcp" {
            return Err(format!("非法的 MCP 工具名称: {}", full_name));
        }

        let server_id = parts[1];
        let tool_name = parts[2];

        let server = self
            .get_server(server_id)
            .ok_or_else(|| format!("未找到 MCP 服务 '{}'", server_id))?;

        if !server.enabled {
            return Err(format!("MCP 服务 '{}' 当前已被禁用", server.name));
        }

        if server_id == computer::BUILTIN_SERVER_ID {
            return computer::execute(tool_name, args).await;
        }

        let session = connect_or_reuse_session(&self.inner, server_id, false, true).await?;
        let call_outcome = match session.call_tool(tool_name, args).await {
            Ok(res) => Ok(res),
            Err(McpCallError::SessionReset(_)) => {
                let fresh = connect_or_reuse_session(&self.inner, server_id, true, true).await?;
                fresh
                    .call_tool(tool_name, args)
                    .await
                    .map_err(McpCallError::into_message)
            }
            Err(McpCallError::Fatal(msg)) => {
                if !session.is_alive() {
                    if let Ok(mut rt) = self.inner.runtime.write() {
                        if let Some(entry) = rt.get_mut(server_id) {
                            if entry.active_session_id == Some(session.session_id()) {
                                entry.session = None;
                                entry.state = McpConnectionState::Error;
                                entry.last_error = Some(msg.clone());
                            }
                        }
                    }
                }
                Err(msg)
            }
        }?;

        if call_outcome.is_error {
            Err(call_outcome.to_plain_text())
        } else {
            Ok(call_outcome.to_plain_text())
        }
    }

    /// 优雅关闭全部活动 MCP 会话（应用退出时调用，防止残留僵尸子进程）
    pub async fn shutdown_all(&self) {
        self.inner.shutting_down.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.inner.event_loop_task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }

        let sessions: Vec<Arc<McpSession>> = {
            let mut rt = match self.inner.runtime.write() {
                Ok(g) => g,
                Err(_) => return,
            };
            let mut collected = Vec::new();
            for entry in rt.values_mut() {
                entry.active_session_id = None;
                if let Some(s) = entry.session.take() {
                    collected.push(s);
                }
            }
            collected
        };

        join_all(sessions.into_iter().map(|s| async move { s.close().await })).await;
    }

    /// 同步强制终止全部活动 MCP 会话的兜底入口
    pub fn shutdown_all_sync(&self) {
        self.inner.force_shutdown_sync();
    }
}

fn ensure_event_loop(inner: &Arc<McpManagerInner>) {
    if inner.shutting_down.load(Ordering::SeqCst) {
        return;
    }
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let rx = {
        let Ok(mut rx_guard) = inner.event_rx.lock() else {
            return;
        };
        rx_guard.take()
    };
    let Some(rx) = rx else {
        return;
    };
    let weak = Arc::downgrade(inner);
    let task = handle.spawn(run_event_loop(weak, rx));
    if let Ok(mut task_guard) = inner.event_loop_task.lock() {
        *task_guard = Some(task);
    }
}

fn schedule_session_close(session: Arc<McpSession>) {
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            session.close().await;
        });
    } else {
        session.force_kill_sync();
    }
}

fn update_cached_tools(
    inner: &Arc<McpManagerInner>,
    server_id: &str,
    session_id: u64,
    tools: &[McpTool],
) {
    if let Ok(mut rt) = inner.runtime.write() {
        if let Some(entry) = rt.get_mut(server_id) {
            if entry.active_session_id == Some(session_id) {
                entry.tools = tools.to_vec();
                entry.state = McpConnectionState::Connected;
                entry.last_error = None;
            }
        }
    }
}

fn build_server_status(inner: &Arc<McpManagerInner>, config: McpServerConfig) -> McpServerStatus {
    if config.id == computer::BUILTIN_SERVER_ID {
        let tools = computer::tools();
        let supported = computer::is_supported();
        let state = if !config.enabled {
            McpConnectionState::Disabled
        } else if supported {
            McpConnectionState::Connected
        } else {
            McpConnectionState::Error
        };
        return McpServerStatus {
            tool_count: tools.len(),
            tools,
            state,
            is_online: state == McpConnectionState::Connected,
            last_error: if config.enabled {
                computer::availability().err()
            } else {
                None
            },
            stderr_logs: Vec::new(),
            reconnect_attempts: 0,
            last_connected_at: None,
            config,
        };
    }

    let snapshot = inner
        .runtime
        .read()
        .ok()
        .and_then(|rt| rt.get(&config.id).cloned());

    match snapshot {
        Some(entry) => {
            let live_connected = entry
                .session
                .as_ref()
                .is_some_and(|s| s.is_alive());
            let state = if !config.enabled {
                McpConnectionState::Disabled
            } else if live_connected {
                McpConnectionState::Connected
            } else if entry.state == McpConnectionState::Connected {
                // 进程在状态查询瞬间刚退出但尚未消费 Disconnected 事件时，立即反映真实状态
                McpConnectionState::Error
            } else {
                entry.state
            };

            let stderr_logs = if let Some(sess) = entry.session.as_ref() {
                let live_logs = sess.stderr_logs();
                if live_logs.is_empty() {
                    entry.stderr_logs.iter().cloned().collect()
                } else {
                    live_logs
                }
            } else {
                entry.stderr_logs.iter().cloned().collect()
            };

            McpServerStatus {
                tool_count: entry.tools.len(),
                tools: entry.tools,
                state,
                is_online: state == McpConnectionState::Connected,
                last_error: if config.enabled {
                    entry.last_error
                } else {
                    None
                },
                stderr_logs,
                reconnect_attempts: entry.reconnect_attempts,
                last_connected_at: entry.last_connected_at,
                config,
            }
        }
        None => {
            let state = if config.enabled {
                McpConnectionState::Error
            } else {
                McpConnectionState::Disabled
            };
            McpServerStatus {
                tool_count: 0,
                tools: Vec::new(),
                state,
                is_online: false,
                last_error: None,
                stderr_logs: Vec::new(),
                reconnect_attempts: 0,
                last_connected_at: None,
                config,
            }
        }
    }
}

async fn connect_or_reuse_session(
    inner: &Arc<McpManagerInner>,
    server_id: &str,
    force_reconnect: bool,
    reset_reconnect_attempts: bool,
) -> Result<Arc<McpSession>, String> {
    if inner.shutting_down.load(Ordering::SeqCst) {
        return Err("MCP Host 正在关闭".to_string());
    }

    let lock = inner.get_connect_lock(server_id);
    let _guard = lock.lock().await;

    let config = inner
        .servers
        .read()
        .ok()
        .and_then(|list| list.iter().find(|s| s.id == server_id).cloned())
        .ok_or_else(|| format!("未找到 MCP 服务 '{}'", server_id))?;

    if !config.enabled {
        let old = inner.runtime.write().ok().and_then(|mut rt| {
            rt.get_mut(server_id).and_then(|e| {
                e.state = McpConnectionState::Disabled;
                e.active_session_id = None;
                e.session.take()
            })
        });
        if let Some(s) = old {
            s.close().await;
        }
        return Err(format!("MCP 服务 '{}' 当前已被禁用", config.name));
    }

    let hash = config.transport.connection_hash(&config.id);

    if !force_reconnect {
        let existing = inner.runtime.read().ok().and_then(|rt| {
            rt.get(server_id).and_then(|e| {
                if e.config_hash.as_deref() == Some(hash.as_str()) {
                    e.session.clone()
                } else {
                    None
                }
            })
        });
        if let Some(sess) = existing {
            if sess.is_alive() {
                return Ok(sess);
            }
        }
    }

    let next_sid = next_pool_session_id();
    let old_session = {
        let mut rt = inner.runtime.write().map_err(|e| e.to_string())?;
        let entry = rt
            .entry(server_id.to_string())
            .or_insert_with(|| ServerRuntimeState::new_for_config(&config));
        let old = entry.session.take();
        if entry.config_hash.as_deref() != Some(hash.as_str()) {
            entry.stderr_logs.clear();
            entry.tools.clear();
        }
        entry.config_hash = Some(hash.clone());
        entry.active_session_id = Some(next_sid);
        entry.state = McpConnectionState::Connecting;
        entry.last_error = None;
        if reset_reconnect_attempts {
            entry.reconnect_attempts = 0;
        }
        old
    };

    if let Some(old) = old_session {
        old.close().await;
    }

    let connected = McpSession::connect(
        &config,
        &inner.http_client,
        &inner.sse_client,
        Some(inner.event_tx.clone()),
    )
    .await;

    let session = match connected {
        Ok(sess) => Arc::new(sess),
        Err(err) => {
            if let Ok(mut rt) = inner.runtime.write() {
                if let Some(entry) = rt.get_mut(server_id) {
                    if entry.active_session_id == Some(next_sid) {
                        entry.state = McpConnectionState::Error;
                        entry.last_error = Some(err.clone());
                        entry.session = None;
                        entry.active_session_id = None;
                    }
                }
            }
            return Err(err);
        }
    };

    let real_sid = session.session_id();

    // 在拉取 tools/list 前确认配置未在建连期间被删除或禁用
    let still_valid = inner
        .servers
        .read()
        .ok()
        .and_then(|list| list.iter().find(|s| s.id == server_id).cloned())
        .is_some_and(|c| c.enabled && c.transport.connection_hash(&c.id) == hash);

    if !still_valid || inner.shutting_down.load(Ordering::SeqCst) {
        session.close().await;
        return Err("MCP 服务配置在建连过程中已变更或关闭".to_string());
    }

    // 把 StdioSession 自己生成的 session_id 与池中状态对齐，保证后续事件精准匹配
    if let Ok(mut rt) = inner.runtime.write() {
        if let Some(entry) = rt.get_mut(server_id) {
            if entry.active_session_id == Some(next_sid) {
                entry.active_session_id = Some(real_sid);
                for line in session.stderr_logs() {
                    if !entry.stderr_logs.contains(&line) {
                        entry.push_stderr(line);
                    }
                }
            }
        }
    }

    match session.list_tools().await {
        Ok(tools) => {
            if let Ok(mut rt) = inner.runtime.write() {
                if let Some(entry) = rt.get_mut(server_id) {
                    if entry.active_session_id == Some(real_sid) {
                        entry.state = McpConnectionState::Connected;
                        entry.session = Some(Arc::clone(&session));
                        entry.tools = tools;
                        entry.last_error = None;
                        entry.reconnect_attempts = 0;
                        entry.last_connected_at = Some(now_ms());
                    }
                }
            }
            Ok(session)
        }
        Err(err) => {
            let tail = session.stderr_logs();
            session.close().await;
            if let Ok(mut rt) = inner.runtime.write() {
                if let Some(entry) = rt.get_mut(server_id) {
                    if entry.active_session_id == Some(real_sid) {
                        entry.state = McpConnectionState::Error;
                        entry.session = None;
                        entry.active_session_id = None;
                        entry.last_error = Some(err.clone());
                        for line in tail {
                            if !entry.stderr_logs.contains(&line) {
                                entry.push_stderr(line);
                            }
                        }
                    }
                }
            }
            Err(err)
        }
    }
}

async fn run_event_loop(
    weak_inner: Weak<McpManagerInner>,
    mut rx: mpsc::UnboundedReceiver<McpSessionEvent>,
) {
    while let Some(event) = rx.recv().await {
        let Some(inner) = weak_inner.upgrade() else {
            break;
        };
        if inner.shutting_down.load(Ordering::SeqCst) {
            break;
        }

        match event {
            McpSessionEvent::StderrLine {
                server_id,
                session_id,
                line,
            } => {
                if let Ok(mut rt) = inner.runtime.write() {
                    if let Some(entry) = rt.get_mut(&server_id) {
                        // 允许在建连握手过程中或当前会话生命周期内收集 stderr
                        let accepts = entry.active_session_id == Some(session_id)
                            || entry.state == McpConnectionState::Connecting;
                        if accepts {
                            entry.push_stderr(line);
                        }
                    }
                }
            }
            McpSessionEvent::ToolsListChanged {
                server_id,
                session_id,
            } => {
                let session_opt = inner.runtime.read().ok().and_then(|rt| {
                    rt.get(&server_id).and_then(|e| {
                        if e.active_session_id == Some(session_id) {
                            e.session.clone()
                        } else {
                            None
                        }
                    })
                });
                if let Some(session) = session_opt {
                    let weak_ref = Arc::downgrade(&inner);
                    tokio::spawn(async move {
                        let Ok(tools) = session.list_tools().await else {
                            return;
                        };
                        if let Some(inner_ref) = weak_ref.upgrade() {
                            update_cached_tools(&inner_ref, &server_id, session_id, &tools);
                            debug!(server_id = %server_id, tool_count = tools.len(), "响应 tools/list_changed 已刷新工具缓存");
                        }
                    });
                }
            }
            McpSessionEvent::Disconnected {
                server_id,
                session_id,
                reason,
            } => {
                let should_reconnect = {
                    let enabled = inner
                        .servers
                        .read()
                        .ok()
                        .and_then(|list| list.iter().find(|s| s.id == server_id).map(|s| s.enabled))
                        .unwrap_or(false);

                    let mut rt = match inner.runtime.write() {
                        Ok(g) => g,
                        Err(_) => continue,
                    };
                    let Some(entry) = rt.get_mut(&server_id) else {
                        continue;
                    };
                    if entry.active_session_id != Some(session_id) {
                        continue;
                    }

                    entry.session = None;
                    entry.active_session_id = None;
                    if !enabled {
                        entry.state = McpConnectionState::Disabled;
                        entry.last_error = None;
                        false
                    } else {
                        entry.state = McpConnectionState::Error;
                        entry.last_error = Some(reason.clone());
                        entry.reconnect_attempts == 0
                    }
                };

                if should_reconnect {
                    let weak_ref = Arc::downgrade(&inner);
                    tokio::spawn(async move {
                        for attempt in 1..=MAX_AUTO_RECONNECT_ATTEMPTS {
                            let delay_ms = RECONNECT_BASE_DELAY_MS * (1u64 << (attempt - 1));
                            tokio::time::sleep(Duration::from_millis(delay_ms)).await;

                            let Some(inner_ref) = weak_ref.upgrade() else {
                                return;
                            };
                            if inner_ref.shutting_down.load(Ordering::SeqCst) {
                                return;
                            }

                            let can_retry = {
                                let enabled = inner_ref
                                    .servers
                                    .read()
                                    .ok()
                                    .and_then(|list| {
                                        list.iter().find(|s| s.id == server_id).map(|s| s.enabled)
                                    })
                                    .unwrap_or(false);
                                if !enabled {
                                    false
                                } else if let Ok(mut rt) = inner_ref.runtime.write() {
                                    if let Some(entry) = rt.get_mut(&server_id) {
                                        if entry.session.as_ref().is_some_and(|s| s.is_alive()) {
                                            return;
                                        }
                                        entry.reconnect_attempts = attempt;
                                        true
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                }
                            };

                            if !can_retry {
                                return;
                            }

                            debug!(server_id = %server_id, attempt, "MCP 连接异常断开，执行指数退避自动重连");
                            if connect_or_reuse_session(&inner_ref, &server_id, true, false)
                                .await
                                .is_ok()
                            {
                                return;
                            }
                        }
                    });
                }
            }
        }
    }
}

fn convert_claude_config(cfg: ClaudeDesktopConfig) -> Vec<McpServerConfig> {
    let mut list = Vec::new();
    for (id, entry) in cfg.mcp_servers {
        let enabled = !entry.disabled.unwrap_or(false);
        if let Some(cmd) = entry.command {
            list.push(McpServerConfig {
                id: id.clone(),
                name: id.clone(),
                description: None,
                enabled,
                transport: McpTransportConfig::Stdio {
                    command: cmd,
                    args: entry.args.unwrap_or_default(),
                    env: entry.env.unwrap_or_default(),
                },
            });
        } else if let Some(url) = entry.url {
            let headers = entry.headers.unwrap_or_default();
            let transport = match entry
                .transport_type
                .as_deref()
                .map(|t| t.trim().to_ascii_lowercase())
                .as_deref()
            {
                Some("streamable_http" | "streamable-http" | "streamablehttp" | "http") => {
                    McpTransportConfig::StreamableHttp { url, headers }
                }
                Some("sse") => McpTransportConfig::Sse { url, headers },
                _ => {
                    let path_part = url
                        .split(['?', '#'])
                        .next()
                        .unwrap_or(&url)
                        .trim_end_matches('/');
                    if path_part.to_ascii_lowercase().ends_with("/mcp") {
                        McpTransportConfig::StreamableHttp { url, headers }
                    } else {
                        McpTransportConfig::Sse { url, headers }
                    }
                }
            };
            list.push(McpServerConfig {
                id: id.clone(),
                name: id.clone(),
                description: None,
                enabled,
                transport,
            });
        }
    }
    list
}

fn default_storage_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(app_data) = std::env::var("APPDATA") {
            let mut p = PathBuf::from(app_data);
            p.push("cn.amtale.yachiyo.desktop");
            return p;
        }
    }

    if let Ok(home) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let mut p = PathBuf::from(home);
        p.push(".yachiyo-desktop");
        return p;
    }

    PathBuf::from(".yachiyo-desktop")
}
