use crate::mcp::types::{
    JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, McpContentItem, McpServerConfig,
    McpTool, McpToolCallResult, McpTransportConfig,
};
use futures_util::StreamExt;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{oneshot, watch, Mutex as AsyncMutex, RwLock as AsyncRwLock};
use tracing::debug;

static REQUEST_COUNTER: AtomicI64 = AtomicI64::new(1);
static SESSION_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_request_id() -> i64 {
    REQUEST_COUNTER.fetch_add(1, Ordering::SeqCst)
}

fn next_session_id() -> u64 {
    SESSION_COUNTER.fetch_add(1, Ordering::SeqCst)
}

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(35);
const SSE_ENDPOINT_TIMEOUT: Duration = Duration::from_secs(15);
const STREAMABLE_GET_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const GRACEFUL_EXIT_WAIT: Duration = Duration::from_millis(400);
pub const STDERR_RING_CAPACITY: usize = 50;
const MAX_STDERR_LINE_BYTES: usize = 4096;
const MAX_SSE_BUFFER_BYTES: usize = 4 * 1024 * 1024;
const MCP_SESSION_ID_HEADER: &str = "mcp-session-id";
const MCP_PROTOCOL_VERSION_HEADER: &str = "mcp-protocol-version";
const DEFAULT_STDIO_PROTOCOL_VERSION: &str = "2024-11-05";
const STREAMABLE_HTTP_PROTOCOL_VERSION: &str = "2025-03-26";

/// 会话级异步事件，由后台 Reader Task 推送给连接池管理器
#[derive(Debug, Clone)]
pub enum McpSessionEvent {
    ToolsListChanged {
        server_id: String,
        session_id: u64,
    },
    StderrLine {
        server_id: String,
        session_id: u64,
        line: String,
    },
    Disconnected {
        server_id: String,
        session_id: u64,
        reason: String,
    },
}

/// 区分“连接在服务端处理前已失效/过期（可透明重建会话重试一次）”与“普通/执行期错误”
#[derive(Debug, Clone)]
pub enum McpCallError {
    SessionReset(String),
    Fatal(String),
}

impl McpCallError {
    pub fn into_message(self) -> String {
        match self {
            Self::SessionReset(msg) | Self::Fatal(msg) => msg,
        }
    }
}

type PendingMap = Arc<StdMutex<HashMap<i64, oneshot::Sender<Result<serde_json::Value, String>>>>>;

/// 确保异步请求在被外部取消/丢弃时自动从 pending 表移除对应 ID，防止内存泄漏
struct PendingGuard {
    pending: PendingMap,
    req_id: i64,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.pending.lock() {
            map.remove(&self.req_id);
        }
    }
}

/// 为长驻 SSE 流构建无总响应超时限制的 reqwest 客户端，避免默认 120s 总超时在空闲或长连接期间误杀流
pub fn build_streaming_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .build()
        .unwrap_or_default()
}

fn push_stderr_line(ring: &StdMutex<VecDeque<String>>, raw_line: &str) -> Option<String> {
    let trimmed = raw_line.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        return None;
    }
    let truncated = if trimmed.len() > MAX_STDERR_LINE_BYTES {
        let mut end = MAX_STDERR_LINE_BYTES;
        while end > 0 && !trimmed.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…(truncated)", &trimmed[..end])
    } else {
        trimmed.to_string()
    };
    if let Ok(mut buf) = ring.lock() {
        if buf.len() >= STDERR_RING_CAPACITY {
            buf.pop_front();
        }
        buf.push_back(truncated.clone());
    }
    Some(truncated)
}

fn fail_all_pending(pending: &PendingMap, reason: &str) {
    if let Ok(mut map) = pending.lock() {
        for (_, tx) in map.drain() {
            let _ = tx.send(Err(reason.to_string()));
        }
    }
}

fn extract_jsonrpc_id(val: &serde_json::Value) -> Option<i64> {
    if let Some(n) = val.as_i64() {
        return Some(n);
    }
    if let Some(u) = val.as_u64() {
        return i64::try_from(u).ok();
    }
    val.as_str().and_then(|s| s.parse::<i64>().ok())
}

fn build_jsonrpc_response_ok(id: serde_json::Value, result: serde_json::Value) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
    .to_string()
}

fn build_jsonrpc_method_not_found(id: serde_json::Value, method: &str) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": -32601,
            "message": format!("Method not found: {}", method),
        }
    })
    .to_string()
}

fn build_server_reply_payload(id: serde_json::Value, method: &str) -> String {
    match method {
        "ping" => build_jsonrpc_response_ok(id, serde_json::json!({})),
        "roots/list" => build_jsonrpc_response_ok(id, serde_json::json!({ "roots": [] })),
        _ => build_jsonrpc_method_not_found(id, method),
    }
}

enum ParsedJsonRpcMessage {
    Response {
        id: i64,
        result: Result<serde_json::Value, String>,
    },
    ServerRequest {
        id: serde_json::Value,
        method: String,
    },
    Notification {
        method: String,
    },
    Unknown,
}

fn classify_jsonrpc_value(val: serde_json::Value) -> ParsedJsonRpcMessage {
    if let Some(method) = val.get("method").and_then(|m| m.as_str()).map(str::to_string) {
        if let Some(id) = val.get("id").filter(|id| !id.is_null()).cloned() {
            return ParsedJsonRpcMessage::ServerRequest { id, method };
        }
        return ParsedJsonRpcMessage::Notification { method };
    }

    if let Ok(resp) = serde_json::from_value::<JsonRpcResponse>(val) {
        if let Some(id) = resp.id.as_ref().and_then(extract_jsonrpc_id) {
            let outcome = if let Some(err) = resp.error {
                Err(format!("MCP 错误 {}: {}", err.code, err.message))
            } else {
                Ok(resp.result.unwrap_or(serde_json::Value::Null))
            };
            return ParsedJsonRpcMessage::Response { id, result: outcome };
        }
    }

    ParsedJsonRpcMessage::Unknown
}

/// 增量 SSE 帧解析器，正确处理分片 UTF-8 与多行 data 字段
struct SseParser {
    line_buf: Vec<u8>,
    event_name: String,
    data_lines: Vec<String>,
    data_bytes: usize,
    saw_data: bool,
    event_id: Option<String>,
}

#[derive(Debug, Clone)]
struct SseEvent {
    event: String,
    data: String,
    id: Option<String>,
}

impl SseParser {
    fn new() -> Self {
        Self {
            line_buf: Vec::new(),
            event_name: String::new(),
            data_lines: Vec::new(),
            data_bytes: 0,
            saw_data: false,
            event_id: None,
        }
    }

    fn push_bytes(&mut self, chunk: &[u8]) -> Result<Vec<SseEvent>, String> {
        let mut events = Vec::new();
        for &byte in chunk {
            if byte == b'\n' {
                let line_bytes = if self.line_buf.last() == Some(&b'\r') {
                    &self.line_buf[..self.line_buf.len() - 1]
                } else {
                    &self.line_buf[..]
                };
                let line = String::from_utf8_lossy(line_bytes).into_owned();
                self.line_buf.clear();
                if let Some(evt) = self.process_line(&line) {
                    events.push(evt);
                }
            } else {
                if self.line_buf.len() >= MAX_SSE_BUFFER_BYTES {
                    return Err("SSE 单行缓冲区超过上限".to_string());
                }
                self.line_buf.push(byte);
            }
        }
        Ok(events)
    }

    fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.line_buf.is_empty() {
            let line_bytes = if self.line_buf.last() == Some(&b'\r') {
                &self.line_buf[..self.line_buf.len() - 1]
            } else {
                &self.line_buf[..]
            };
            let line = String::from_utf8_lossy(line_bytes).into_owned();
            self.line_buf.clear();
            if let Some(evt) = self.process_line(&line) {
                events.push(evt);
            }
        }
        if let Some(evt) = self.dispatch_event() {
            events.push(evt);
        }
        events
    }

    fn process_line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.dispatch_event();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event_name = value.to_string(),
            "data" => {
                self.saw_data = true;
                let next_bytes = self.data_bytes.saturating_add(value.len());
                if next_bytes <= MAX_SSE_BUFFER_BYTES {
                    self.data_bytes = next_bytes;
                    self.data_lines.push(value.to_string());
                }
            }
            "id" => {
                if !value.contains('\0') {
                    self.event_id = Some(value.to_string());
                }
            }
            _ => {}
        }
        None
    }

    fn dispatch_event(&mut self) -> Option<SseEvent> {
        if !self.saw_data {
            self.event_name.clear();
            return None;
        }
        let event = if self.event_name.is_empty() {
            "message".to_string()
        } else {
            std::mem::take(&mut self.event_name)
        };
        let data = std::mem::take(&mut self.data_lines).join("\n");
        self.data_bytes = 0;
        self.saw_data = false;
        Some(SseEvent {
            event,
            data,
            id: self.event_id.clone(),
        })
    }
}

fn build_header_map(headers_map: &HashMap<String, String>) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    for (k, v) in headers_map {
        let name = HeaderName::from_bytes(k.trim().as_bytes())
            .map_err(|e| format!("无效的 HTTP 请求头名称 '{}': {}", k, e))?;
        let val = HeaderValue::from_str(v)
            .map_err(|e| format!("无效的 HTTP 请求头值 '{}': {}", k, e))?;
        headers.insert(name, val);
    }
    Ok(headers)
}

#[cfg(target_os = "windows")]
mod windows_job {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };

    /// 将 MCP 子进程及其派生的孙进程绑定到 Job Object，会话销毁或宿主异常退出时由内核整树回收
    pub struct Job(HANDLE);

    // SAFETY: 作业对象为 Windows 内核句柄，支持跨线程传递与终止操作
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn assign(child: &tokio::process::Child) -> Option<Self> {
            let process = child.raw_handle()? as HANDLE;
            // SAFETY: 传入有效进程句柄并初始化固定大小结构体，失败时释放局部句柄
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let configured = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    &limits as *const _ as *const core::ffi::c_void,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) != 0;
                if !configured || AssignProcessToJobObject(job, process) == 0 {
                    CloseHandle(job);
                    return None;
                }
                Some(Self(job))
            }
        }

        pub fn terminate(&self) {
            // SAFETY: 句柄在 Job 生命周期内始终有效
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: 句柄仅在 Drop 中关闭一次
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// 持久化的 Stdio MCP 会话：内置独立读写协程、stderr 环形缓冲、异常退出探测与进程树清理
pub struct StdioSession {
    server_id: String,
    session_id: u64,
    pid: Option<u32>,
    child: Arc<AsyncMutex<Option<tokio::process::Child>>>,
    writer: Arc<AsyncMutex<Option<tokio::process::ChildStdin>>>,
    pending: PendingMap,
    alive: Arc<AtomicBool>,
    stderr_ring: Arc<StdMutex<VecDeque<String>>>,
    shutdown_tx: watch::Sender<bool>,
    stdout_task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
    stderr_task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
    #[cfg(target_os = "windows")]
    job: Option<windows_job::Job>,
}

impl StdioSession {
    pub async fn spawn(
        server_id: &str,
        command: &str,
        args: &[String],
        env: &HashMap<String, String>,
        event_tx: Option<tokio::sync::mpsc::UnboundedSender<McpSessionEvent>>,
    ) -> Result<Self, String> {
        let session_id = next_session_id();
        let mut cmd = tokio::process::Command::new(command);
        cmd.args(args);
        for (k, v) in env {
            cmd.env(k, v);
        }

        #[cfg(target_os = "windows")]
        {
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        cmd.stdin(std::process::Stdio::piped());
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());
        cmd.kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("启动 MCP 进程失败 '{}': {}", command, e))?;

        let pid = child.id();
        #[cfg(target_os = "windows")]
        let job = windows_job::Job::assign(&child);

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "无法获取子进程 stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "无法获取子进程 stdout".to_string())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "无法获取子进程 stderr".to_string())?;

        let child_arc = Arc::new(AsyncMutex::new(Some(child)));
        let writer_arc = Arc::new(AsyncMutex::new(Some(stdin)));
        let pending: PendingMap = Arc::new(StdMutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let stderr_ring = Arc::new(StdMutex::new(VecDeque::with_capacity(STDERR_RING_CAPACITY)));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        // 启动 stderr 环形日志采集协程
        let stderr_task = {
            let server_id = server_id.to_string();
            let ring = Arc::clone(&stderr_ring);
            let event_tx = event_tx.clone();
            let mut shutdown = shutdown_rx.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr);
                let mut buf = Vec::with_capacity(512);
                loop {
                    buf.clear();
                    tokio::select! {
                        biased;
                        _ = shutdown.changed() => {
                            if *shutdown.borrow() {
                                break;
                            }
                        }
                        res = reader.read_until(b'\n', &mut buf) => {
                            match res {
                                Ok(0) | Err(_) => break,
                                Ok(_) => {
                                    let text = String::from_utf8_lossy(&buf);
                                    if let Some(line) = push_stderr_line(&ring, &text) {
                                        if let Some(tx) = &event_tx {
                                            let _ = tx.send(McpSessionEvent::StderrLine {
                                                server_id: server_id.clone(),
                                                session_id,
                                                line,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            })
        };

        // 启动 stdout JSON-RPC 消息路由与异常退出检测协程
        let stdout_task = {
            let server_id = server_id.to_string();
            let pending = Arc::clone(&pending);
            let alive = Arc::clone(&alive);
            let writer = Arc::clone(&writer_arc);
            let child_ref = Arc::clone(&child_arc);
            let stderr_ring = Arc::clone(&stderr_ring);
            let event_tx = event_tx.clone();
            let mut shutdown = shutdown_rx;
            tokio::spawn(async move {
                let mut reader = BufReader::new(stdout);
                let mut buf = Vec::with_capacity(4096);
                let exit_reason: String;

                loop {
                    buf.clear();
                    tokio::select! {
                        biased;
                        _ = shutdown.changed() => {
                            if *shutdown.borrow() {
                                return;
                            }
                        }
                        res = reader.read_until(b'\n', &mut buf) => {
                            match res {
                                Ok(0) => {
                                    exit_reason = "MCP 子进程意外退出或关闭了输出流".to_string();
                                    break;
                                }
                                Err(e) => {
                                    exit_reason = format!("读取 MCP 子进程输出失败: {}", e);
                                    break;
                                }
                                Ok(_) => {
                                    let text = String::from_utf8_lossy(&buf);
                                    let trimmed = text.trim();
                                    if trimmed.is_empty() {
                                        continue;
                                    }
                                    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
                                        debug!(server_id = %server_id, "忽略非 JSON-RPC stdout 行: {}", trimmed);
                                        continue;
                                    };
                                    match classify_jsonrpc_value(val) {
                                        ParsedJsonRpcMessage::Response { id, result } => {
                                            if let Ok(mut map) = pending.lock() {
                                                if let Some(tx) = map.remove(&id) {
                                                    let _ = tx.send(result);
                                                }
                                            }
                                        }
                                        ParsedJsonRpcMessage::ServerRequest { id, method } => {
                                            let reply = build_server_reply_payload(id, &method);
                                            let mut line = reply;
                                            line.push('\n');
                                            let mut w = writer.lock().await;
                                            if let Some(stdin) = w.as_mut() {
                                                let _ = stdin.write_all(line.as_bytes()).await;
                                                let _ = stdin.flush().await;
                                            }
                                        }
                                        ParsedJsonRpcMessage::Notification { method } => {
                                            if method == "notifications/tools/list_changed" {
                                                if let Some(tx) = &event_tx {
                                                    let _ = tx.send(McpSessionEvent::ToolsListChanged {
                                                        server_id: server_id.clone(),
                                                        session_id,
                                                    });
                                                }
                                            }
                                        }
                                        ParsedJsonRpcMessage::Unknown => {}
                                    }
                                }
                            }
                        }
                    }
                }

                // 检查子进程退出码并唤醒等待中的请求（不长时间持有 child 锁，防止阻塞 close）
                let mut exit_code: Option<i32> = None;
                for _ in 0..10 {
                    if *shutdown.borrow() {
                        return;
                    }
                    let status_opt = {
                        let mut guard = child_ref.lock().await;
                        guard
                            .as_mut()
                            .and_then(|c| c.try_wait().ok().flatten())
                    };
                    if let Some(status) = status_opt {
                        exit_code = status.code();
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }

                let stderr_tail = stderr_ring
                    .lock()
                    .ok()
                    .and_then(|buf| buf.back().cloned());

                let detailed_reason = match (exit_code, stderr_tail) {
                    (Some(code), Some(last_err)) => {
                        format!("MCP 子进程退出 (code={}): {}", code, last_err)
                    }
                    (Some(code), None) => format!("MCP 子进程异常退出 (code={})", code),
                    (None, Some(last_err)) => format!("{}: {}", exit_reason, last_err),
                    (None, None) => exit_reason,
                };

                alive.store(false, Ordering::SeqCst);
                fail_all_pending(&pending, &detailed_reason);

                if !*shutdown.borrow() {
                    if let Some(tx) = &event_tx {
                        let _ = tx.send(McpSessionEvent::Disconnected {
                            server_id,
                            session_id,
                            reason: detailed_reason,
                        });
                    }
                }
            })
        };

        let session = Self {
            server_id: server_id.to_string(),
            session_id,
            pid,
            child: child_arc,
            writer: writer_arc,
            pending,
            alive,
            stderr_ring,
            shutdown_tx,
            stdout_task: StdMutex::new(Some(stdout_task)),
            stderr_task: StdMutex::new(Some(stderr_task)),
            #[cfg(target_os = "windows")]
            job,
        };

        // 执行 MCP 协议握手；失败时略等 stderr 刷新并确保清理子进程树
        if let Err(err) = session.initialize().await {
            tokio::time::sleep(Duration::from_millis(30)).await;
            let tail = session.stderr_logs();
            session.close().await;
            if tail.is_empty() {
                return Err(err);
            }
            let summary = tail
                .iter()
                .rev()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join(" | ");
            return Err(format!("{} (stderr: {})", err, summary));
        }

        Ok(session)
    }

    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    pub fn is_alive(&self) -> bool {
        if !self.alive.load(Ordering::SeqCst) {
            return false;
        }
        if let Ok(mut guard) = self.child.try_lock() {
            if let Some(ref mut child) = *guard {
                if let Ok(Some(_)) = child.try_wait() {
                    self.alive.store(false, Ordering::SeqCst);
                    return false;
                }
            } else {
                self.alive.store(false, Ordering::SeqCst);
                return false;
            }
        }
        true
    }

    pub fn stderr_logs(&self) -> Vec<String> {
        self.stderr_ring
            .lock()
            .map(|buf| buf.iter().cloned().collect())
            .unwrap_or_default()
    }

    async fn send_request_inner(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, McpCallError> {
        if !self.is_alive() {
            return Err(McpCallError::SessionReset("MCP 子进程未运行".to_string()));
        }

        let req_id = next_request_id();
        let req = JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: serde_json::Value::from(req_id),
            method: method.to_string(),
            params,
        };

        let mut line = serde_json::to_string(&req)
            .map_err(|e| McpCallError::Fatal(e.to_string()))?;
        line.push('\n');

        let (tx, rx) = oneshot::channel();
        {
            let mut map = self
                .pending
                .lock()
                .map_err(|_| McpCallError::Fatal("MCP pending 状态锁异常".to_string()))?;
            map.insert(req_id, tx);
        }
        let _pending_guard = PendingGuard {
            pending: Arc::clone(&self.pending),
            req_id,
        };

        let write_res = {
            let mut w = self.writer.lock().await;
            match w.as_mut() {
                Some(stdin) => match stdin.write_all(line.as_bytes()).await {
                    Ok(()) => stdin.flush().await,
                    Err(e) => Err(e),
                },
                None => Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "stdin 已关闭",
                )),
            }
        };

        if let Err(e) = write_res {
            self.alive.store(false, Ordering::SeqCst);
            return Err(McpCallError::SessionReset(format!(
                "写入 MCP 子进程失败: {}",
                e
            )));
        }

        match tokio::time::timeout(DEFAULT_TIMEOUT, rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(err))) => Err(McpCallError::Fatal(err)),
            Ok(Err(_)) => Err(McpCallError::Fatal("MCP 子进程通道已关闭".to_string())),
            Err(_) => Err(McpCallError::Fatal(format!(
                "MCP 请求 '{}' 超时 ({}s)",
                method,
                DEFAULT_TIMEOUT.as_secs()
            ))),
        }
    }

    pub async fn send_request(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        self.send_request_inner(method, params)
            .await
            .map_err(McpCallError::into_message)
    }

    pub async fn send_notification(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<(), String> {
        let notif = JsonRpcNotification {
            jsonrpc: "2.0".to_string(),
            method: method.to_string(),
            params,
        };
        let mut line = serde_json::to_string(&notif).map_err(|e| e.to_string())?;
        line.push('\n');

        let mut w = self.writer.lock().await;
        let stdin = w
            .as_mut()
            .ok_or_else(|| "MCP 子进程 stdin 已关闭".to_string())?;
        stdin
            .write_all(line.as_bytes())
            .await
            .map_err(|e| format!("写入子进程失败: {}", e))?;
        stdin
            .flush()
            .await
            .map_err(|e| format!("刷新子进程输入流失败: {}", e))?;
        Ok(())
    }

    async fn initialize(&self) -> Result<(), String> {
        let init_params = serde_json::json!({
            "protocolVersion": DEFAULT_STDIO_PROTOCOL_VERSION,
            "capabilities": {
                "tools": {}
            },
            "clientInfo": {
                "name": "yachiyo-chat-desktop",
                "version": "0.1.0"
            }
        });

        let _ = self.send_request("initialize", Some(init_params)).await?;
        self.send_notification("notifications/initialized", None)
            .await?;
        Ok(())
    }

    pub async fn list_tools(&self) -> Result<Vec<McpTool>, String> {
        let res = self
            .send_request("tools/list", Some(serde_json::json!({})))
            .await?;
        parse_tools_list(&res)
    }

    pub async fn call_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
    ) -> Result<McpToolCallResult, McpCallError> {
        let params = serde_json::json!({
            "name": name,
            "arguments": args
        });
        let res = self.send_request_inner("tools/call", Some(params)).await?;
        parse_tool_call_result(&res).map_err(McpCallError::Fatal)
    }

    /// 优雅销毁：先关闭 stdin 等待子进程自行退出，超时后强制终止整棵进程树
    pub async fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let _ = self.shutdown_tx.send(true);
        fail_all_pending(&self.pending, "MCP 会话已关闭");

        // 关闭 stdin，通知遵循规范的 stdio 服务自行收尾退出
        {
            let mut w = self.writer.lock().await;
            *w = None;
        }

        let mut child_opt = self.child.lock().await.take();
        if let Some(ref mut child) = child_opt {
            let exited = tokio::time::timeout(GRACEFUL_EXIT_WAIT, child.wait()).await;
            let still_running = !matches!(exited, Ok(Ok(_)));
            if still_running {
                let _ = child.kill().await;
                #[cfg(target_os = "windows")]
                {
                    if let Some(ref job) = self.job {
                        job.terminate();
                    }
                    if let Some(pid) = self.pid {
                        force_taskkill_tree(pid);
                    }
                }
                let _ = tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
            }
        }

        self.abort_tasks();
        debug!(server_id = %self.server_id, session_id = self.session_id, "Stdio MCP 会话已销毁");
    }

    pub fn force_kill_sync(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let _ = self.shutdown_tx.send(true);
        fail_all_pending(&self.pending, "MCP 会话已终止");
        self.abort_tasks();
        if let Ok(mut w) = self.writer.try_lock() {
            *w = None;
        }
        if let Ok(mut guard) = self.child.try_lock() {
            if let Some(ref mut child) = *guard {
                let _ = child.start_kill();
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Some(ref job) = self.job {
                job.terminate();
            }
            if let Some(pid) = self.pid {
                if self.job.is_none() {
                    force_taskkill_tree(pid);
                }
            }
        }
    }

    fn abort_tasks(&self) {
        if let Ok(mut guard) = self.stdout_task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
        if let Ok(mut guard) = self.stderr_task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
    }
}

impl Drop for StdioSession {
    fn drop(&mut self) {
        self.force_kill_sync();
    }
}

#[cfg(target_os = "windows")]
fn force_taskkill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new("taskkill");
    cmd.args(["/T", "/F", "/PID", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    let _ = cmd.status();
}

/// 解析 tools/list 结果
fn parse_tools_list(res: &serde_json::Value) -> Result<Vec<McpTool>, String> {
    let tools_val = res
        .get("tools")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "响应缺少 'tools' 列表".to_string())?;

    let mut list = Vec::new();
    for item in tools_val {
        if let Ok(tool) = serde_json::from_value::<McpTool>(item.clone()) {
            list.push(tool);
        }
    }
    Ok(list)
}

/// 解析 tools/call 结果（兼容非标准扩展内容项）
fn parse_tool_call_result(res: &serde_json::Value) -> Result<McpToolCallResult, String> {
    if let Ok(result) = serde_json::from_value::<McpToolCallResult>(res.clone()) {
        return Ok(result);
    }

    if let Some(content) = res.get("content").and_then(|v| v.as_array()) {
        let mut items = Vec::new();
        for c in content {
            if let Ok(item) = serde_json::from_value::<McpContentItem>(c.clone()) {
                items.push(item);
            } else if let Some(t) = c.get("text").and_then(|t| t.as_str()) {
                items.push(McpContentItem::Text {
                    text: t.to_string(),
                });
            } else {
                items.push(McpContentItem::Text {
                    text: c.to_string(),
                });
            }
        }
        return Ok(McpToolCallResult {
            content: items,
            is_error: res
                .get("isError")
                .and_then(|b| b.as_bool())
                .unwrap_or(false),
        });
    }

    Ok(McpToolCallResult {
        content: vec![McpContentItem::Text {
            text: res.to_string(),
        }],
        is_error: false,
    })
}

/// 持久化的 HTTP + SSE (2024-11-05 规范) 会话：后台常驻 GET SSE 流接收异步响应与通知
pub struct SseSession {
    server_id: String,
    session_id: u64,
    http_client: reqwest::Client,
    post_url: String,
    headers: HeaderMap,
    pending: PendingMap,
    alive: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
    sse_task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
    event_tx: Option<tokio::sync::mpsc::UnboundedSender<McpSessionEvent>>,
}

impl SseSession {
    pub async fn connect(
        server_id: &str,
        url_str: &str,
        headers_map: &HashMap<String, String>,
        http_client: &reqwest::Client,
        sse_client: &reqwest::Client,
        event_tx: Option<tokio::sync::mpsc::UnboundedSender<McpSessionEvent>>,
    ) -> Result<Self, String> {
        let session_id = next_session_id();
        let headers = build_header_map(headers_map)?;

        let resp = sse_client
            .get(url_str)
            .headers(headers.clone())
            .header(ACCEPT, "text/event-stream")
            .send()
            .await
            .map_err(|e| format!("连接 MCP SSE 端点失败: {}", e))?;

        let status = resp.status();
        if !status.is_success() {
            let err_body = resp.text().await.unwrap_or_default();
            let hint = if status == reqwest::StatusCode::METHOD_NOT_ALLOWED {
                "（服务端不支持 GET SSE，若为 Streamable HTTP 端点请改用 streamable_http 传输）"
            } else {
                ""
            };
            return Err(format!(
                "MCP SSE 握手返回 HTTP {}{}: {}",
                status, hint, err_body
            ));
        }

        let pending: PendingMap = Arc::new(StdMutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let (endpoint_tx, endpoint_rx) = oneshot::channel::<Result<String, String>>();
        let post_url_shared = Arc::new(AsyncRwLock::new(url_str.to_string()));

        let sse_task = {
            let server_id = server_id.to_string();
            let base_url = url_str.to_string();
            let pending = Arc::clone(&pending);
            let alive = Arc::clone(&alive);
            let post_url_shared = Arc::clone(&post_url_shared);
            let post_client = http_client.clone();
            let post_headers = headers.clone();
            let event_tx_for_task = event_tx.clone();
            let mut endpoint_tx = Some(endpoint_tx);

            tokio::spawn(async move {
                let mut parser = SseParser::new();
                let mut stream = resp.bytes_stream();
                let mut disconnect_reason = "MCP SSE 流已关闭".to_string();

                loop {
                    tokio::select! {
                        biased;
                        _ = shutdown_rx.changed() => {
                            if *shutdown_rx.borrow() {
                                return;
                            }
                        }
                        chunk_opt = stream.next() => {
                            let chunk = match chunk_opt {
                                Some(Ok(bytes)) => bytes,
                                Some(Err(e)) => {
                                    disconnect_reason = format!("MCP SSE 流读取错误: {}", e);
                                    break;
                                }
                                None => break,
                            };

                            let events = match parser.push_bytes(&chunk) {
                                Ok(evts) => evts,
                                Err(e) => {
                                    disconnect_reason = e;
                                    break;
                                }
                            };

                            for evt in events {
                                if evt.event == "endpoint" {
                                    let resolved = resolve_endpoint_url(&base_url, evt.data.trim());
                                    match resolved {
                                        Ok(u) => {
                                            *post_url_shared.write().await = u.clone();
                                            if let Some(tx) = endpoint_tx.take() {
                                                let _ = tx.send(Ok(u));
                                            }
                                        }
                                        Err(e) => {
                                            if let Some(tx) = endpoint_tx.take() {
                                                let _ = tx.send(Err(e));
                                            }
                                        }
                                    }
                                    continue;
                                }

                                handle_sse_jsonrpc_event(
                                    &server_id,
                                    session_id,
                                    &evt.data,
                                    &pending,
                                    event_tx_for_task.as_ref(),
                                    Some((&post_client, &post_url_shared, &post_headers)),
                                )
                                .await;
                            }
                        }
                    }
                }

                if let Some(tx) = endpoint_tx.take() {
                    let _ = tx.send(Err(disconnect_reason.clone()));
                }
                alive.store(false, Ordering::SeqCst);
                fail_all_pending(&pending, &disconnect_reason);
                if !*shutdown_rx.borrow() {
                    if let Some(tx) = &event_tx_for_task {
                        let _ = tx.send(McpSessionEvent::Disconnected {
                            server_id,
                            session_id,
                            reason: disconnect_reason,
                        });
                    }
                }
            })
        };

        let post_url = match tokio::time::timeout(SSE_ENDPOINT_TIMEOUT, endpoint_rx).await {
            Ok(Ok(Ok(u))) => u,
            Ok(Ok(Err(e))) => {
                let _ = shutdown_tx.send(true);
                sse_task.abort();
                return Err(e);
            }
            Ok(Err(_)) => {
                let _ = shutdown_tx.send(true);
                sse_task.abort();
                return Err("MCP SSE 握手异常中止".to_string());
            }
            Err(_) => {
                let _ = shutdown_tx.send(true);
                sse_task.abort();
                return Err(format!(
                    "MCP SSE 握手超时 ({}s)：未收到服务端 endpoint 事件",
                    SSE_ENDPOINT_TIMEOUT.as_secs()
                ));
            }
        };

        let session = Self {
            server_id: server_id.to_string(),
            session_id,
            http_client: http_client.clone(),
            post_url,
            headers,
            pending,
            alive,
            shutdown_tx,
            sse_task: StdMutex::new(Some(sse_task)),
            event_tx,
        };

        if let Err(err) = session.initialize().await {
            session.close().await;
            return Err(err);
        }

        Ok(session)
    }

    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    async fn send_request_inner(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, McpCallError> {
        if !self.is_alive() {
            return Err(McpCallError::SessionReset("MCP SSE 长连接已断开".to_string()));
        }

        let req_id = next_request_id();
        let req = JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: serde_json::Value::from(req_id),
            method: method.to_string(),
            params,
        };

        let (tx, rx) = oneshot::channel();
        {
            let mut map = self
                .pending
                .lock()
                .map_err(|_| McpCallError::Fatal("MCP pending 状态锁异常".to_string()))?;
            map.insert(req_id, tx);
        }
        let _pending_guard = PendingGuard {
            pending: Arc::clone(&self.pending),
            req_id,
        };

        let res = self
            .http_client
            .post(&self.post_url)
            .headers(self.headers.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .json(&req)
            .timeout(DEFAULT_TIMEOUT)
            .send()
            .await;

        let resp = match res {
            Ok(r) => r,
            Err(e) => {
                if e.is_connect() {
                    self.alive.store(false, Ordering::SeqCst);
                    return Err(McpCallError::SessionReset(format!(
                        "MCP SSE 服务连接中断: {}",
                        e
                    )));
                }
                return Err(McpCallError::Fatal(format!("发送 MCP SSE POST 请求失败: {}", e)));
            }
        };

        let status = resp.status();
        if !status.is_success() {
            let err_text = resp.text().await.unwrap_or_default();
            if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
                self.alive.store(false, Ordering::SeqCst);
                return Err(McpCallError::SessionReset(format!(
                    "MCP SSE 会话已失效 (HTTP {}): {}",
                    status, err_text
                )));
            }
            return Err(McpCallError::Fatal(format!(
                "MCP 服务端返回 HTTP {}: {}",
                status, err_text
            )));
        }

        // 部分兼容服务在 POST 响应体内直接返回 JSON 或 SSE，而标准 SSE 服务返回 202 并经长驻 GET 流回传
        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if status != reqwest::StatusCode::ACCEPTED && content_type.contains("application/json") {
            let body_bytes = resp
                .bytes()
                .await
                .map_err(|e| McpCallError::Fatal(format!("读取 MCP JSON 响应失败: {}", e)))?;
            if !body_bytes.is_empty() {
                if let Some(direct) = extract_direct_jsonrpc_result(&body_bytes, req_id)? {
                    return direct.map_err(McpCallError::Fatal);
                }
            }
        } else if status != reqwest::StatusCode::ACCEPTED
            && content_type.contains("text/event-stream")
        {
            let outcome = read_sse_response_for_id(
                resp,
                req_id,
                &self.server_id,
                self.session_id,
                self.event_tx.as_ref(),
            )
            .await;
            return outcome.map_err(McpCallError::Fatal);
        }

        match tokio::time::timeout(DEFAULT_TIMEOUT, rx).await {
            Ok(Ok(Ok(val))) => Ok(val),
            Ok(Ok(Err(err))) => Err(McpCallError::Fatal(err)),
            Ok(Err(_)) => Err(McpCallError::Fatal("MCP SSE 响应通道已关闭".to_string())),
            Err(_) => Err(McpCallError::Fatal(format!(
                "MCP 请求 '{}' 超时 ({}s)",
                method,
                DEFAULT_TIMEOUT.as_secs()
            ))),
        }
    }

    async fn send_request(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<serde_json::Value, String> {
        self.send_request_inner(method, params)
            .await
            .map_err(McpCallError::into_message)
    }

    async fn send_notification(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<(), String> {
        let notif = JsonRpcNotification {
            jsonrpc: "2.0".to_string(),
            method: method.to_string(),
            params,
        };

        let resp = self
            .http_client
            .post(&self.post_url)
            .headers(self.headers.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .json(&notif)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("发送 MCP SSE 通知失败: {}", e))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            return Err(format!("MCP 通知返回 HTTP {}: {}", status, err_text));
        }
        Ok(())
    }

    async fn initialize(&self) -> Result<(), String> {
        let init_params = serde_json::json!({
            "protocolVersion": DEFAULT_STDIO_PROTOCOL_VERSION,
            "capabilities": {
                "tools": {}
            },
            "clientInfo": {
                "name": "yachiyo-chat-desktop",
                "version": "0.1.0"
            }
        });

        let _ = self.send_request("initialize", Some(init_params)).await?;
        self.send_notification("notifications/initialized", None)
            .await?;
        Ok(())
    }

    pub async fn list_tools(&self) -> Result<Vec<McpTool>, String> {
        let res = self
            .send_request("tools/list", Some(serde_json::json!({})))
            .await?;
        parse_tools_list(&res)
    }

    pub async fn call_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
    ) -> Result<McpToolCallResult, McpCallError> {
        let params = serde_json::json!({
            "name": name,
            "arguments": args
        });
        let res = self.send_request_inner("tools/call", Some(params)).await?;
        parse_tool_call_result(&res).map_err(McpCallError::Fatal)
    }

    pub async fn close(&self) {
        self.force_kill_sync();
    }

    pub fn force_kill_sync(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let _ = self.shutdown_tx.send(true);
        fail_all_pending(&self.pending, "MCP SSE 会话已关闭");
        if let Ok(mut guard) = self.sse_task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
    }
}

impl Drop for SseSession {
    fn drop(&mut self) {
        self.force_kill_sync();
    }
}

/// 基于 MCP Streamable HTTP (2025-03-26 规范) 的持久化会话
pub struct StreamableHttpSession {
    server_id: String,
    session_id: u64,
    endpoint_url: String,
    http_client: reqwest::Client,
    sse_client: reqwest::Client,
    headers: HeaderMap,
    mcp_session_id: AsyncRwLock<Option<String>>,
    protocol_version: AsyncRwLock<String>,
    last_event_id: Arc<StdMutex<Option<String>>>,
    alive: Arc<AtomicBool>,
    shutdown_tx: watch::Sender<bool>,
    get_task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
    event_tx: Option<tokio::sync::mpsc::UnboundedSender<McpSessionEvent>>,
}

impl StreamableHttpSession {
    pub async fn connect(
        server_id: &str,
        url_str: &str,
        headers_map: &HashMap<String, String>,
        http_client: &reqwest::Client,
        sse_client: &reqwest::Client,
        event_tx: Option<tokio::sync::mpsc::UnboundedSender<McpSessionEvent>>,
    ) -> Result<Self, String> {
        let session_id = next_session_id();
        let headers = build_header_map(headers_map)?;
        let (shutdown_tx, _shutdown_rx) = watch::channel(false);

        let session = Self {
            server_id: server_id.to_string(),
            session_id,
            endpoint_url: url_str.to_string(),
            http_client: http_client.clone(),
            sse_client: sse_client.clone(),
            headers,
            mcp_session_id: AsyncRwLock::new(None),
            protocol_version: AsyncRwLock::new(STREAMABLE_HTTP_PROTOCOL_VERSION.to_string()),
            last_event_id: Arc::new(StdMutex::new(None)),
            alive: Arc::new(AtomicBool::new(true)),
            shutdown_tx,
            get_task: StdMutex::new(None),
            event_tx,
        };

        if let Err(err) = session.initialize().await {
            session.close().await;
            return Err(err);
        }

        // 规范允许服务端可选提供 GET SSE 通知流，不支持时返回 405/404/406/501 应视为正常
        session.try_open_get_stream().await?;
        Ok(session)
    }

    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    async fn apply_session_headers(&self, mut builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        builder = builder.headers(self.headers.clone());
        if let Some(sid) = self.mcp_session_id.read().await.as_deref() {
            builder = builder.header(MCP_SESSION_ID_HEADER, sid);
        }
        let proto = self.protocol_version.read().await.clone();
        builder = builder.header(MCP_PROTOCOL_VERSION_HEADER, proto);
        builder
    }

    async fn initialize(&self) -> Result<(), String> {
        let init_params = serde_json::json!({
            "protocolVersion": STREAMABLE_HTTP_PROTOCOL_VERSION,
            "capabilities": {
                "tools": {}
            },
            "clientInfo": {
                "name": "yachiyo-chat-desktop",
                "version": "0.1.0"
            }
        });

        let result = self
            .send_request_inner("initialize", Some(init_params), true)
            .await
            .map_err(McpCallError::into_message)?;

        if let Some(negotiated) = result.get("protocolVersion").and_then(|v| v.as_str()) {
            if !negotiated.trim().is_empty() {
                *self.protocol_version.write().await = negotiated.to_string();
            }
        }

        self.send_notification("notifications/initialized", None)
            .await?;
        Ok(())
    }

    async fn try_open_get_stream(&self) -> Result<(), String> {
        let mut builder = self
            .sse_client
            .get(&self.endpoint_url)
            .header(ACCEPT, "text/event-stream");
        builder = self.apply_session_headers(builder).await;
        if let Ok(guard) = self.last_event_id.lock() {
            if let Some(last_id) = guard.as_deref() {
                builder = builder.header("Last-Event-ID", last_id);
            }
        }

        let send_fut = builder.send();
        let resp = match tokio::time::timeout(STREAMABLE_GET_PROBE_TIMEOUT, send_fut).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) | Err(_) => return Ok(()),
        };

        let status = resp.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(format!("MCP Streamable HTTP GET 鉴权失败: HTTP {}", status));
        }
        if matches!(
            status,
            reqwest::StatusCode::METHOD_NOT_ALLOWED
                | reqwest::StatusCode::NOT_FOUND
                | reqwest::StatusCode::NOT_ACCEPTABLE
                | reqwest::StatusCode::NOT_IMPLEMENTED
        ) || !status.is_success()
        {
            return Ok(());
        }

        let is_sse = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));
        if !is_sse {
            return Ok(());
        }

        let mut shutdown_rx = self.shutdown_tx.subscribe();
        let server_id = self.server_id.clone();
        let session_id = self.session_id;
        let last_event_id = Arc::clone(&self.last_event_id);
        let event_tx = self.event_tx.clone();
        let endpoint_url = self.endpoint_url.clone();
        let http_client = self.http_client.clone();
        let headers = self.headers.clone();
        let mcp_session_id = self.mcp_session_id.read().await.clone();
        let protocol_version = self.protocol_version.read().await.clone();

        let handle = tokio::spawn(async move {
            let mut parser = SseParser::new();
            let mut stream = resp.bytes_stream();
            let pending: PendingMap = Arc::new(StdMutex::new(HashMap::new()));

            loop {
                tokio::select! {
                    biased;
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            return;
                        }
                    }
                    chunk_opt = stream.next() => {
                        let chunk = match chunk_opt {
                            Some(Ok(bytes)) => bytes,
                            Some(Err(e)) => {
                                debug!(server_id = %server_id, "Streamable HTTP GET SSE 流读取结束: {}", e);
                                break;
                            }
                            None => break,
                        };
                        let Ok(events) = parser.push_bytes(&chunk) else {
                            break;
                        };
                        for evt in events {
                            if let Some(eid) = evt.id {
                                if let Ok(mut guard) = last_event_id.lock() {
                                    *guard = Some(eid);
                                }
                            }
                            if evt.event == "message" || evt.event.is_empty() {
                                let trimmed = evt.data.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
                                    continue;
                                };
                                match classify_jsonrpc_value(val) {
                                    ParsedJsonRpcMessage::Notification { method } => {
                                        if method == "notifications/tools/list_changed" {
                                            if let Some(tx) = &event_tx {
                                                let _ = tx.send(McpSessionEvent::ToolsListChanged {
                                                    server_id: server_id.clone(),
                                                    session_id,
                                                });
                                            }
                                        }
                                    }
                                    ParsedJsonRpcMessage::ServerRequest { id, method } => {
                                        let reply = build_server_reply_payload(id, &method);
                                        let mut builder = http_client
                                            .post(&endpoint_url)
                                            .headers(headers.clone())
                                            .header(CONTENT_TYPE, "application/json")
                                            .header(ACCEPT, "application/json, text/event-stream")
                                            .header(MCP_PROTOCOL_VERSION_HEADER, &protocol_version)
                                            .body(reply)
                                            .timeout(Duration::from_secs(5));
                                        if let Some(sid) = mcp_session_id.as_deref() {
                                            builder = builder.header(MCP_SESSION_ID_HEADER, sid);
                                        }
                                        let _ = builder.send().await;
                                    }
                                    ParsedJsonRpcMessage::Response { id, result } => {
                                        if let Ok(mut map) = pending.lock() {
                                            if let Some(tx) = map.remove(&id) {
                                                let _ = tx.send(result);
                                            }
                                        }
                                    }
                                    ParsedJsonRpcMessage::Unknown => {}
                                }
                            }
                        }
                    }
                }
            }
        });

        if let Ok(mut guard) = self.get_task.lock() {
            *guard = Some(handle);
        }
        Ok(())
    }

    async fn send_request_inner(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
        is_initialize: bool,
    ) -> Result<serde_json::Value, McpCallError> {
        if !is_initialize && !self.is_alive() {
            return Err(McpCallError::SessionReset(
                "MCP Streamable HTTP 会话已失效".to_string(),
            ));
        }

        let req_id = next_request_id();
        let req = JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            id: serde_json::Value::from(req_id),
            method: method.to_string(),
            params,
        };

        let mut builder = self
            .http_client
            .post(&self.endpoint_url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream");
        if is_initialize {
            builder = builder.headers(self.headers.clone());
        } else {
            builder = self.apply_session_headers(builder).await;
        }

        let resp = builder
            .json(&req)
            .timeout(DEFAULT_TIMEOUT)
            .send()
            .await
            .map_err(|e| {
                if !is_initialize && e.is_connect() {
                    self.alive.store(false, Ordering::SeqCst);
                    McpCallError::SessionReset(format!("MCP Streamable HTTP 连接中断: {}", e))
                } else {
                    McpCallError::Fatal(format!("发送 MCP Streamable HTTP 请求失败: {}", e))
                }
            })?;

        if let Some(sid_hdr) = resp.headers().get(MCP_SESSION_ID_HEADER) {
            if let Ok(sid) = sid_hdr.to_str() {
                let sid = sid.trim();
                if !sid.is_empty() {
                    *self.mcp_session_id.write().await = Some(sid.to_string());
                }
            }
        }

        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND && !is_initialize {
            let has_session = self.mcp_session_id.read().await.is_some();
            if has_session {
                self.alive.store(false, Ordering::SeqCst);
                *self.mcp_session_id.write().await = None;
                return Err(McpCallError::SessionReset(
                    "MCP Streamable HTTP 会话已在服务端过期 (HTTP 404)".to_string(),
                ));
            }
        }

        if !status.is_success() {
            let err_text = resp.text().await.unwrap_or_default();
            return Err(McpCallError::Fatal(format!(
                "MCP 服务端返回 HTTP {}: {}",
                status, err_text
            )));
        }

        let content_type = resp
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if content_type.contains("text/event-stream") {
            return read_sse_response_for_id(
                resp,
                req_id,
                &self.server_id,
                self.session_id,
                self.event_tx.as_ref(),
            )
            .await
            .map_err(McpCallError::Fatal);
        }

        let body_bytes = resp
            .bytes()
            .await
            .map_err(|e| McpCallError::Fatal(format!("读取 MCP Streamable HTTP 响应失败: {}", e)))?;
        if body_bytes.is_empty() {
            return Err(McpCallError::Fatal(format!(
                "MCP 请求 '{}' 返回了空响应体 (HTTP {})",
                method, status
            )));
        }

        match extract_direct_jsonrpc_result(&body_bytes, req_id)? {
            Some(outcome) => outcome.map_err(McpCallError::Fatal),
            None => Err(McpCallError::Fatal(format!(
                "MCP 响应中未找到请求 id={} 的结果",
                req_id
            ))),
        }
    }

    async fn send_notification(
        &self,
        method: &str,
        params: Option<serde_json::Value>,
    ) -> Result<(), String> {
        let notif = JsonRpcNotification {
            jsonrpc: "2.0".to_string(),
            method: method.to_string(),
            params,
        };

        let builder = self
            .http_client
            .post(&self.endpoint_url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream");
        let builder = self.apply_session_headers(builder).await;

        let resp = builder
            .json(&notif)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("发送 MCP Streamable HTTP 通知失败: {}", e))?;

        let status = resp.status();
        if !status.is_success() {
            let err_text = resp.text().await.unwrap_or_default();
            return Err(format!("MCP 通知返回 HTTP {}: {}", status, err_text));
        }
        Ok(())
    }

    pub async fn list_tools(&self) -> Result<Vec<McpTool>, String> {
        let res = self
            .send_request_inner("tools/list", Some(serde_json::json!({})), false)
            .await
            .map_err(McpCallError::into_message)?;
        parse_tools_list(&res)
    }

    pub async fn call_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
    ) -> Result<McpToolCallResult, McpCallError> {
        let params = serde_json::json!({
            "name": name,
            "arguments": args
        });
        let res = self
            .send_request_inner("tools/call", Some(params), false)
            .await?;
        parse_tool_call_result(&res).map_err(McpCallError::Fatal)
    }

    pub async fn close(&self) {
        self.force_kill_sync();
        let sid = self.mcp_session_id.write().await.take();
        if let Some(sid) = sid {
            let _ = self
                .http_client
                .delete(&self.endpoint_url)
                .headers(self.headers.clone())
                .header(MCP_SESSION_ID_HEADER, sid)
                .timeout(Duration::from_secs(3))
                .send()
                .await;
        }
    }

    pub fn force_kill_sync(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let _ = self.shutdown_tx.send(true);
        if let Ok(mut guard) = self.get_task.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
    }
}

impl Drop for StreamableHttpSession {
    fn drop(&mut self) {
        self.force_kill_sync();
    }
}

fn resolve_endpoint_url(base_url: &str, endpoint_data: &str) -> Result<String, String> {
    if endpoint_data.is_empty() {
        return Err("MCP SSE endpoint 事件数据为空".to_string());
    }
    if endpoint_data.starts_with("http://") || endpoint_data.starts_with("https://") {
        return Ok(endpoint_data.to_string());
    }
    let base = url::Url::parse(base_url)
        .map_err(|e| format!("解析 SSE 基础 URL '{}' 失败: {}", base_url, e))?;
    base.join(endpoint_data)
        .map(|u| u.to_string())
        .map_err(|e| format!("拼接 SSE endpoint '{}' 失败: {}", endpoint_data, e))
}

fn extract_direct_jsonrpc_result(
    bytes: &[u8],
    target_id: i64,
) -> Result<Option<Result<serde_json::Value, String>>, McpCallError> {
    let value: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| McpCallError::Fatal(format!("解析 MCP JSON-RPC 响应失败: {}", e)))?;

    let items = if let Some(arr) = value.as_array() {
        arr.clone()
    } else {
        vec![value]
    };

    for item in items {
        if let ParsedJsonRpcMessage::Response { id, result } = classify_jsonrpc_value(item) {
            if id == target_id {
                return Ok(Some(result));
            }
        }
    }
    Ok(None)
}

async fn handle_sse_jsonrpc_event(
    server_id: &str,
    session_id: u64,
    data: &str,
    pending: &PendingMap,
    event_tx: Option<&tokio::sync::mpsc::UnboundedSender<McpSessionEvent>>,
    reply_ctx: Option<(&reqwest::Client, &Arc<AsyncRwLock<String>>, &HeaderMap)>,
) {
    let trimmed = data.trim();
    if trimmed.is_empty() {
        return;
    }
    let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        debug!(server_id = %server_id, "忽略非 JSON-RPC SSE 数据: {}", trimmed);
        return;
    };

    let items = if let Some(arr) = val.as_array() {
        arr.clone()
    } else {
        vec![val]
    };

    for item in items {
        match classify_jsonrpc_value(item) {
            ParsedJsonRpcMessage::Response { id, result } => {
                if let Ok(mut map) = pending.lock() {
                    if let Some(tx) = map.remove(&id) {
                        let _ = tx.send(result);
                    }
                }
            }
            ParsedJsonRpcMessage::Notification { method } => {
                if method == "notifications/tools/list_changed" {
                    if let Some(tx) = event_tx {
                        let _ = tx.send(McpSessionEvent::ToolsListChanged {
                            server_id: server_id.to_string(),
                            session_id,
                        });
                    }
                }
            }
            ParsedJsonRpcMessage::ServerRequest { id, method } => {
                if let Some((client, post_url_lock, headers)) = reply_ctx {
                    let post_url = post_url_lock.read().await.clone();
                    let reply = build_server_reply_payload(id, &method);
                    let _ = client
                        .post(post_url)
                        .headers(headers.clone())
                        .header(CONTENT_TYPE, "application/json")
                        .body(reply)
                        .timeout(Duration::from_secs(5))
                        .send()
                        .await;
                }
            }
            ParsedJsonRpcMessage::Unknown => {}
        }
    }
}

async fn read_sse_response_for_id(
    resp: reqwest::Response,
    target_id: i64,
    server_id: &str,
    session_id: u64,
    event_tx: Option<&tokio::sync::mpsc::UnboundedSender<McpSessionEvent>>,
) -> Result<serde_json::Value, String> {
    let mut parser = SseParser::new();
    let mut stream = resp.bytes_stream();

    let fut = async {
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|e| format!("读取 MCP SSE 响应流失败: {}", e))?;
            let events = parser.push_bytes(&chunk)?;
            for evt in events {
                let trimmed = evt.data.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) else {
                    continue;
                };
                let items = if let Some(arr) = val.as_array() {
                    arr.clone()
                } else {
                    vec![val]
                };
                for item in items {
                    match classify_jsonrpc_value(item) {
                        ParsedJsonRpcMessage::Response { id, result } if id == target_id => {
                            return result;
                        }
                        ParsedJsonRpcMessage::Notification { method }
                            if method == "notifications/tools/list_changed" =>
                        {
                            if let Some(tx) = event_tx {
                                let _ = tx.send(McpSessionEvent::ToolsListChanged {
                                    server_id: server_id.to_string(),
                                    session_id,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        for evt in parser.finish() {
            let trimmed = evt.data.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                if let ParsedJsonRpcMessage::Response { id, result } = classify_jsonrpc_value(val) {
                    if id == target_id {
                        return result;
                    }
                }
            }
        }
        Err(format!("MCP SSE 响应流结束但未返回请求 id={} 的结果", target_id))
    };

    match tokio::time::timeout(DEFAULT_TIMEOUT, fut).await {
        Ok(res) => res,
        Err(_) => Err(format!(
            "等待 MCP SSE 响应超时 ({}s)",
            DEFAULT_TIMEOUT.as_secs()
        )),
    }
}

/// 统一封装三种传输层的长连接会话接口
pub enum McpSession {
    Stdio(StdioSession),
    Sse(SseSession),
    StreamableHttp(StreamableHttpSession),
}

impl std::fmt::Debug for McpSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stdio(s) => f
                .debug_struct("McpSession::Stdio")
                .field("session_id", &s.session_id)
                .finish(),
            Self::Sse(s) => f
                .debug_struct("McpSession::Sse")
                .field("session_id", &s.session_id)
                .finish(),
            Self::StreamableHttp(s) => f
                .debug_struct("McpSession::StreamableHttp")
                .field("session_id", &s.session_id)
                .finish(),
        }
    }
}

impl McpSession {
    pub async fn connect(
        config: &McpServerConfig,
        http_client: &reqwest::Client,
        sse_client: &reqwest::Client,
        event_tx: Option<tokio::sync::mpsc::UnboundedSender<McpSessionEvent>>,
    ) -> Result<Self, String> {
        match &config.transport {
            McpTransportConfig::Stdio { command, args, env } => {
                let s = StdioSession::spawn(&config.id, command, args, env, event_tx).await?;
                Ok(Self::Stdio(s))
            }
            McpTransportConfig::Sse { url, headers } => {
                let s = SseSession::connect(
                    &config.id,
                    url,
                    headers,
                    http_client,
                    sse_client,
                    event_tx,
                )
                .await?;
                Ok(Self::Sse(s))
            }
            McpTransportConfig::StreamableHttp { url, headers } => {
                let s = StreamableHttpSession::connect(
                    &config.id,
                    url,
                    headers,
                    http_client,
                    sse_client,
                    event_tx,
                )
                .await?;
                Ok(Self::StreamableHttp(s))
            }
        }
    }

    pub fn session_id(&self) -> u64 {
        match self {
            Self::Stdio(s) => s.session_id(),
            Self::Sse(s) => s.session_id(),
            Self::StreamableHttp(s) => s.session_id(),
        }
    }

    pub fn is_alive(&self) -> bool {
        match self {
            Self::Stdio(s) => s.is_alive(),
            Self::Sse(s) => s.is_alive(),
            Self::StreamableHttp(s) => s.is_alive(),
        }
    }

    pub fn stderr_logs(&self) -> Vec<String> {
        match self {
            Self::Stdio(s) => s.stderr_logs(),
            Self::Sse(_) | Self::StreamableHttp(_) => Vec::new(),
        }
    }

    pub async fn list_tools(&self) -> Result<Vec<McpTool>, String> {
        match self {
            Self::Stdio(s) => s.list_tools().await,
            Self::Sse(s) => s.list_tools().await,
            Self::StreamableHttp(s) => s.list_tools().await,
        }
    }

    pub async fn call_tool(
        &self,
        name: &str,
        args: &serde_json::Value,
    ) -> Result<McpToolCallResult, McpCallError> {
        match self {
            Self::Stdio(s) => s.call_tool(name, args).await,
            Self::Sse(s) => s.call_tool(name, args).await,
            Self::StreamableHttp(s) => s.call_tool(name, args).await,
        }
    }

    pub async fn close(&self) {
        match self {
            Self::Stdio(s) => s.close().await,
            Self::Sse(s) => s.close().await,
            Self::StreamableHttp(s) => s.close().await,
        }
    }

    pub fn force_kill_sync(&self) {
        match self {
            Self::Stdio(s) => s.force_kill_sync(),
            Self::Sse(s) => s.force_kill_sync(),
            Self::StreamableHttp(s) => s.force_kill_sync(),
        }
    }
}

/// 一次性探测指定配置并列出工具（用于保存前表单测试，不污染持久连接池）
pub async fn fetch_server_tools(
    config: &McpServerConfig,
    http_client: &reqwest::Client,
) -> Result<Vec<McpTool>, String> {
    let sse_client = build_streaming_http_client();
    let session = McpSession::connect(config, http_client, &sse_client, None).await?;
    let tools_res = session.list_tools().await;
    session.close().await;
    tools_res
}

/// 执行单次工具调用（一次性临时会话；常规业务优先通过 McpManager 连接池复用会话）
pub async fn execute_server_tool(
    config: &McpServerConfig,
    tool_name: &str,
    args: &serde_json::Value,
    http_client: &reqwest::Client,
) -> Result<McpToolCallResult, String> {
    let sse_client = build_streaming_http_client();
    let session = McpSession::connect(config, http_client, &sse_client, None).await?;
    let res = session
        .call_tool(tool_name, args)
        .await
        .map_err(McpCallError::into_message);
    session.close().await;
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_parser_handles_chunk_boundaries_and_multiline_data() {
        let mut parser = SseParser::new();
        let part1 = b": keepalive\r\nevent: endpoint\r\ndata: /msg?s=";
        let part2 = b"123\r\n\r\ndata: {\"jsonrpc\":\"2.0\",";
        let part3 = b"\"id\":1}\ndata: line2\n\n";

        assert!(parser.push_bytes(part1).unwrap().is_empty());
        let evts2 = parser.push_bytes(part2).unwrap();
        assert_eq!(evts2.len(), 1);
        assert_eq!(evts2[0].event, "endpoint");
        assert_eq!(evts2[0].data, "/msg?s=123");

        let evts3 = parser.push_bytes(part3).unwrap();
        assert_eq!(evts3.len(), 1);
        assert_eq!(evts3[0].event, "message");
        assert_eq!(evts3[0].data, "{\"jsonrpc\":\"2.0\",\"id\":1}\nline2");
    }

    #[test]
    fn stderr_ring_caps_at_capacity_and_truncates_long_lines() {
        let ring = StdMutex::new(VecDeque::with_capacity(STDERR_RING_CAPACITY));
        for i in 0..(STDERR_RING_CAPACITY + 15) {
            push_stderr_line(&ring, &format!("line-{i}\n"));
        }
        let guard = ring.lock().unwrap();
        assert_eq!(guard.len(), STDERR_RING_CAPACITY);
        assert_eq!(guard.front().unwrap(), "line-15");
        assert_eq!(
            guard.back().unwrap(),
            &format!("line-{}", STDERR_RING_CAPACITY + 14)
        );
        drop(guard);

        let huge = "a".repeat(MAX_STDERR_LINE_BYTES + 200);
        let stored = push_stderr_line(&ring, &huge).unwrap();
        assert!(stored.ends_with("…(truncated)"));
        assert!(stored.len() <= MAX_STDERR_LINE_BYTES + 32);
    }

    #[test]
    fn classify_jsonrpc_distinguishes_responses_requests_and_notifications() {
        assert!(matches!(
            classify_jsonrpc_value(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 42,
                "result": { "ok": true }
            })),
            ParsedJsonRpcMessage::Response { id: 42, result: Ok(_) }
        ));
        assert!(matches!(
            classify_jsonrpc_value(serde_json::json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "ping"
            })),
            ParsedJsonRpcMessage::ServerRequest { method, .. } if method == "ping"
        ));
        assert!(matches!(
            classify_jsonrpc_value(serde_json::json!({
                "jsonrpc": "2.0",
                "method": "notifications/tools/list_changed"
            })),
            ParsedJsonRpcMessage::Notification { method } if method == "notifications/tools/list_changed"
        ));
    }
}
