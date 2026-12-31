//! 内置桌面控制。对外沿用 `windows_mcp` 服务 ID 与 `mcp__windows_mcp__*` 工具名，
//! 权限键、提示词与前端的电脑控制判定都不受影响；执行在进程内通过 Win32 完成，不拉起外部 MCP 进程。

// 编码与按键规划只被 Windows 执行层调用，其他平台保留以便单元测试覆盖
#[cfg_attr(not(windows), allow(dead_code))]
mod bmp;
#[cfg_attr(not(windows), allow(dead_code))]
mod input;
pub mod risk;
#[cfg(windows)]
mod uia;
pub mod vision;
#[cfg(windows)]
mod win;

use crate::mcp::McpTool;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use input::Key;

/// 内置桌面控制在 MCP 服务列表中的 ID，启停由设置「插件」页的电脑控制开关写入该条目
pub const BUILTIN_SERVER_ID: &str = "windows_mcp";

/// 暴露给模型的工具名前缀（`mcp__{服务 ID}__`），用于判断本次运行是否带有桌面控制
pub const TOOL_PREFIX: &str = "mcp__windows_mcp__";

/// 全屏控制遮罩窗口标题（与 tauri.conf.json 中 control_overlay 一致）
pub const OVERLAY_WINDOW_TITLE: &str = "Yachiyo Computer Control";
/// 独立悬浮控制条窗口标题（与 tauri.conf.json 中 control_hud 一致）
pub const HUD_WINDOW_TITLE: &str = "Yachiyo Control HUD";

pub const UIPI_BLOCKED_PREFIX: &str = "UIPI_BLOCKED: ";
pub const EMERGENCY_ABORTED_PREFIX: &str = "CONTROL_EMERGENCY_STOPPED: ";

const UNSUPPORTED: &str = "桌面控制目前仅支持 Windows";
const MAX_TYPE_CHARS: usize = 5000;
const DEFAULT_WAIT_MS: u64 = 500;
const MIN_WAIT_MS: u64 = 50;
const MAX_WAIT_MS: u64 = 10_000;
/// 第二层接管防抖阈值：物理鼠标位移超过 24px 即判定人工接管
pub const TAKEOVER_DISTANCE_THRESHOLD_PX: i32 = 24;

pub fn is_supported() -> bool {
    cfg!(windows)
}

static INPUT_GUARD_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
/// 正在被合成按下的鼠标键位掩码（bit0=Left, bit1=Right, bit2=Middle），供急停精确释放
static ACTIVE_MOUSE_MASK: AtomicU8 = AtomicU8::new(0);

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 是否处于合成输入期间（含收尾余量）；全局 Esc 与 20ms 鼠标接管检测据此过滤程序自身动作
pub fn synthetic_input_active() -> bool {
    now_ms() < INPUT_GUARD_UNTIL_MS.load(Ordering::SeqCst)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn hold_input_guard(duration: Duration) {
    INPUT_GUARD_UNTIL_MS.fetch_max(now_ms() + duration.as_millis() as u64, Ordering::SeqCst);
}

/// 动作完成后把保护窗收紧为短余量，使 20ms 接管检测能立刻响应用户操作
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn set_input_guard_margin(duration: Duration) {
    INPUT_GUARD_UNTIL_MS.store(now_ms() + duration.as_millis() as u64, Ordering::SeqCst);
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn clear_input_guard() {
    INPUT_GUARD_UNTIL_MS.store(0, Ordering::SeqCst);
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn mark_mouse_button_held(button: MouseButton, down: bool) {
    let bit = match button {
        MouseButton::Left => 1 << 0,
        MouseButton::Right => 1 << 1,
        MouseButton::Middle => 1 << 2,
    };
    if down {
        ACTIVE_MOUSE_MASK.fetch_or(bit, Ordering::SeqCst);
    } else {
        ACTIVE_MOUSE_MASK.fetch_and(!bit, Ordering::SeqCst);
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn take_active_mouse_button(vk: u16) -> bool {
    let bit = match vk {
        0x01 => 1 << 0,
        0x02 => 1 << 1,
        0x04 => 1 << 2,
        _ => return false,
    };
    (ACTIVE_MOUSE_MASK.fetch_and(!bit, Ordering::SeqCst) & bit) != 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlHudStatus {
    #[default]
    Idle,
    Running,
    PausedPermission,
    PausedTakeover,
    PausedUipi,
    PausedStalled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssistPauseKind {
    Uipi,
    Stalled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AssistPauseState {
    kind: AssistPauseKind,
    detail: String,
    request_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ControlGateSnapshot {
    pub active: bool,
    pub paused: bool,
    pub status: ControlHudStatus,
    pub pause_reason: Option<String>,
    pub detail: Option<String>,
    pub action_summary: String,
    pub session_auto_approve: bool,
    pub active_conversation_id: Option<String>,
}

#[derive(Debug, Default)]
struct ControlGateInner {
    active: bool,
    permission_paused: bool,
    takeover_paused: bool,
    assist_pause: Option<AssistPauseState>,
    action_summary: String,
    session_auto_approve: bool,
    active_conversation_id: Option<String>,
}

impl ControlGateInner {
    fn snapshot(&self) -> ControlGateSnapshot {
        let status = if !self.active {
            ControlHudStatus::Idle
        } else if let Some(ref assist) = self.assist_pause {
            match assist.kind {
                AssistPauseKind::Uipi => ControlHudStatus::PausedUipi,
                AssistPauseKind::Stalled => ControlHudStatus::PausedStalled,
            }
        } else if self.takeover_paused {
            ControlHudStatus::PausedTakeover
        } else if self.permission_paused {
            ControlHudStatus::PausedPermission
        } else {
            ControlHudStatus::Running
        };

        let pause_reason = match status {
            ControlHudStatus::PausedPermission => Some("permission".to_string()),
            ControlHudStatus::PausedTakeover => Some("takeover".to_string()),
            ControlHudStatus::PausedUipi => Some("uipi".to_string()),
            ControlHudStatus::PausedStalled => Some("stalled".to_string()),
            ControlHudStatus::Idle | ControlHudStatus::Running => None,
        };

        ControlGateSnapshot {
            active: self.active,
            paused: !matches!(status, ControlHudStatus::Idle | ControlHudStatus::Running),
            status,
            pause_reason,
            detail: self.assist_pause.as_ref().map(|a| a.detail.clone()),
            action_summary: self.action_summary.clone(),
            session_auto_approve: self.session_auto_approve,
            active_conversation_id: self.active_conversation_id.clone(),
        }
    }

    fn is_execution_blocked(&self) -> bool {
        self.takeover_paused || self.assist_pause.is_some()
    }
}

#[derive(Debug, Clone)]
pub enum ControlGateEvent {
    StateChanged(ControlGateSnapshot),
    CursorRipple { phys_x: i32, phys_y: i32 },
}

pub type ControlGateObserver = Arc<dyn Fn(ControlGateEvent) + Send + Sync>;

/// 跨运行与悬浮窗共享的物理刹车与人工接管状态机
pub struct ControlGate {
    inner: Mutex<ControlGateInner>,
    observer: Mutex<Option<ControlGateObserver>>,
    notify: tokio::sync::Notify,
    emergency_stopped: AtomicBool,
    risk_context_override: Mutex<Option<risk::RiskContext>>,
}

impl Default for ControlGate {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for ControlGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlGate")
            .field("snapshot", &self.snapshot())
            .field("emergency_stopped", &self.emergency_stopped.load(Ordering::SeqCst))
            .finish()
    }
}

impl ControlGate {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(ControlGateInner::default()),
            observer: Mutex::new(None),
            notify: tokio::sync::Notify::new(),
            emergency_stopped: AtomicBool::new(false),
            risk_context_override: Mutex::new(None),
        }
    }

    /// 供测试注入隔离的屏幕/窗口风控上下文，避免单元测试依赖实时桌面焦点状态
    pub fn set_risk_context_override(&self, ctx: Option<risk::RiskContext>) {
        if let Ok(mut guard) = self.risk_context_override.lock() {
            *guard = ctx;
        }
    }

    pub fn override_risk_context(
        &self,
        session_authorized: bool,
        session_auto_enabled: bool,
    ) -> Option<risk::RiskContext> {
        let mut ctx = self.risk_context_override.lock().ok()?.clone()?;
        ctx.session_authorized = session_authorized;
        ctx.session_auto_enabled = session_auto_enabled;
        Some(ctx)
    }

    pub fn set_observer(&self, observer: Option<ControlGateObserver>) {
        if let Ok(mut guard) = self.observer.lock() {
            *guard = observer;
        }
    }

    fn emit_observer(&self, event: ControlGateEvent) {
        let cb = self.observer.lock().ok().and_then(|g| g.clone());
        if let Some(cb) = cb {
            cb(event);
        }
    }

    pub fn emit_cursor_ripple(&self, phys_x: i32, phys_y: i32) {
        self.emit_observer(ControlGateEvent::CursorRipple { phys_x, phys_y });
    }

    pub fn snapshot(&self) -> ControlGateSnapshot {
        self.inner.lock().unwrap().snapshot()
    }

    pub fn is_emergency_stopped(&self) -> bool {
        self.emergency_stopped.load(Ordering::SeqCst)
    }

    pub fn clear_emergency_stop(&self) {
        self.emergency_stopped.store(false, Ordering::SeqCst);
    }

    pub fn set_run_context(&self, conversation_id: Option<String>, session_auto_approve: bool) {
        let snap = {
            let mut inner = self.inner.lock().unwrap();
            inner.active_conversation_id = conversation_id;
            inner.session_auto_approve = session_auto_approve;
            inner.snapshot()
        };
        self.emit_observer(ControlGateEvent::StateChanged(snap));
    }

    pub fn set_session_auto_approve(&self, enabled: bool) -> ControlGateSnapshot {
        let snap = {
            let mut inner = self.inner.lock().unwrap();
            inner.session_auto_approve = enabled;
            inner.snapshot()
        };
        self.emit_observer(ControlGateEvent::StateChanged(snap.clone()));
        snap
    }

    pub fn set_action_summary(&self, summary: impl Into<String>) -> ControlGateSnapshot {
        let snap = {
            let mut inner = self.inner.lock().unwrap();
            inner.action_summary = summary.into();
            inner.snapshot()
        };
        self.emit_observer(ControlGateEvent::StateChanged(snap.clone()));
        snap
    }

    /// 同步前端推导的遮罩开关与审批暂停态；不会覆盖尚未恢复的人工接管/熔断状态
    pub fn set_overlay_presence(&self, active: bool, permission_paused: bool) -> ControlGateSnapshot {
        let snap = {
            let mut inner = self.inner.lock().unwrap();
            if !active {
                inner.active = false;
                inner.permission_paused = false;
                inner.takeover_paused = false;
                inner.assist_pause = None;
                inner.action_summary.clear();
            } else {
                inner.active = true;
                inner.permission_paused = permission_paused;
            }
            inner.snapshot()
        };
        self.notify.notify_waiters();
        self.emit_observer(ControlGateEvent::StateChanged(snap.clone()));
        snap
    }

    pub fn trigger_takeover(&self) -> ControlGateSnapshot {
        let snap = {
            let mut inner = self.inner.lock().unwrap();
            inner.active = true;
            inner.takeover_paused = true;
            inner.snapshot()
        };
        self.notify.notify_waiters();
        self.emit_observer(ControlGateEvent::StateChanged(snap.clone()));
        snap
    }

    pub fn trigger_assist_pause(
        &self,
        kind: AssistPauseKind,
        detail: impl Into<String>,
        request_id: Option<String>,
    ) -> ControlGateSnapshot {
        let snap = {
            let mut inner = self.inner.lock().unwrap();
            inner.active = true;
            inner.assist_pause = Some(AssistPauseState {
                kind,
                detail: detail.into(),
                request_id,
            });
            inner.snapshot()
        };
        self.notify.notify_waiters();
        self.emit_observer(ControlGateEvent::StateChanged(snap.clone()));
        snap
    }

    pub fn clear_assist_pause(&self) -> ControlGateSnapshot {
        let snap = {
            let mut inner = self.inner.lock().unwrap();
            inner.assist_pause = None;
            inner.snapshot()
        };
        self.notify.notify_waiters();
        self.emit_observer(ControlGateEvent::StateChanged(snap.clone()));
        snap
    }

    /// 人工点击「继续」或按下恢复热键：解除接管/协助暂停并放行等待中的动作，返回关联待决审批 ID
    pub fn resume(&self) -> (ControlGateSnapshot, Option<String>) {
        let (snap, pending_req) = {
            let mut inner = self.inner.lock().unwrap();
            inner.takeover_paused = false;
            let pending_req = inner.assist_pause.take().and_then(|a| a.request_id);
            (inner.snapshot(), pending_req)
        };
        // 短暂抑制恢复瞬间的点击抬起抖动，防止刚点继续又立刻误判鼠标接管
        hold_input_guard(Duration::from_millis(240));
        self.notify.notify_waiters();
        self.emit_observer(ControlGateEvent::StateChanged(snap.clone()));
        (snap, pending_req)
    }

    /// 紧急急停/中止：置位急停标志、清空暂停并返回关联审批 ID 以便立即拒绝
    pub fn trigger_emergency_stop(&self) -> (ControlGateSnapshot, Option<String>) {
        self.emergency_stopped.store(true, Ordering::SeqCst);
        let (snap, pending_req) = {
            let mut inner = self.inner.lock().unwrap();
            inner.active = false;
            inner.permission_paused = false;
            inner.takeover_paused = false;
            let pending_req = inner.assist_pause.take().and_then(|a| a.request_id);
            inner.action_summary.clear();
            (inner.snapshot(), pending_req)
        };
        self.notify.notify_waiters();
        self.emit_observer(ControlGateEvent::StateChanged(snap.clone()));
        (snap, pending_req)
    }

    /// 挂起当前工具调用直到控制恢复或被急停/运行取消
    pub async fn wait_until_ready(&self, cancelled: &AtomicBool) -> Result<(), String> {
        loop {
            if cancelled.load(Ordering::Relaxed) || self.is_emergency_stopped() {
                return Err(format!("{EMERGENCY_ABORTED_PREFIX}控制会话已急停中止"));
            }
            let blocked = self.inner.lock().unwrap().is_execution_blocked();
            if !blocked {
                return Ok(());
            }
            let notified = self.notify.notified();
            let _ = tokio::time::timeout(Duration::from_millis(120), notified).await;
        }
    }
}

static GLOBAL_CONTROL_GATE: OnceLock<Arc<ControlGate>> = OnceLock::new();

pub fn global_control_gate() -> &'static Arc<ControlGate> {
    GLOBAL_CONTROL_GATE.get_or_init(|| Arc::new(ControlGate::new()))
}

pub fn trigger_emergency_stop_now() -> (ControlGateSnapshot, Option<String>) {
    clear_input_guard();
    #[cfg(windows)]
    win::release_pressed_inputs();
    global_control_gate().trigger_emergency_stop()
}

pub fn emergency_stop_requested() -> bool {
    global_control_gate().is_emergency_stopped()
}

/// 20ms 物理鼠标接管检测器：结合 `INPUT_GUARD` 过滤 AI 自身轨迹，区分小幅抖动与真实人工移动/点击
#[derive(Debug, Clone, Default)]
pub struct TakeoverDetector {
    anchor: Option<(i32, i32)>,
}

impl TakeoverDetector {
    pub fn reset(&mut self) {
        self.anchor = None;
    }

    /// 每次 20ms 轮询调用；返回 true 表示人类接管鼠标（位移超过防抖阈值或主动按下鼠标键）
    pub fn poll(
        &mut self,
        cursor_x: i32,
        cursor_y: i32,
        mouse_button_down: bool,
        synthetic_active: bool,
        already_paused: bool,
    ) -> bool {
        if already_paused {
            self.anchor = None;
            return false;
        }
        if synthetic_active {
            // 合成输入期间持续同步最新坐标作为后续基准，避免 AI 自身大跨度移动在保护窗结束后误触发接管
            self.anchor = Some((cursor_x, cursor_y));
            return false;
        }
        if mouse_button_down {
            self.anchor = None;
            return true;
        }
        let Some((ax, ay)) = self.anchor else {
            self.anchor = Some((cursor_x, cursor_y));
            return false;
        };
        let dx = i64::from(cursor_x - ax);
        let dy = i64::from(cursor_y - ay);
        let limit = i64::from(TAKEOVER_DISTANCE_THRESHOLD_PX);
        if dx * dx + dy * dy > limit * limit {
            self.anchor = None;
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HotkeySnapshot {
    pub escape: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub backspace: bool,
    pub space: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlobalControlHotkey {
    EmergencyStop,
    Resume,
}

pub fn normalize_shortcut_key(raw: &str) -> String {
    let mut parts: Vec<String> = raw
        .split('+')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .map(|s| match s.as_str() {
            "control" => "ctrl".to_string(),
            "option" => "alt".to_string(),
            "super" | "meta" | "cmd" | "windows" => "win".to_string(),
            "back" => "backspace".to_string(),
            "esc" => "escape".to_string(),
            other => other.to_string(),
        })
        .collect();
    parts.sort();
    parts.dedup();
    parts.join("+")
}

/// 判定全局物理热键：支持 Esc 与 Ctrl+Alt+Backspace 一键急停、暂停态 Ctrl+Shift+Space 恢复，并主动避开 Quick Entry 快捷键
pub fn detect_global_control_hotkey(
    keys: HotkeySnapshot,
    synthetic_active: bool,
    is_paused: bool,
    quick_entry_shortcut: Option<&str>,
) -> Option<GlobalControlHotkey> {
    let qe = quick_entry_shortcut.map(normalize_shortcut_key);
    if !synthetic_active && keys.escape && !keys.ctrl && !keys.shift && !keys.alt {
        return Some(GlobalControlHotkey::EmergencyStop);
    }
    let stop_conflicts = qe.as_deref() == Some("alt+backspace+ctrl");
    if !stop_conflicts && keys.ctrl && keys.alt && keys.backspace && !keys.shift {
        return Some(GlobalControlHotkey::EmergencyStop);
    }
    let resume_conflicts = qe.as_deref() == Some("ctrl+shift+space");
    if is_paused && !resume_conflicts && keys.ctrl && keys.shift && keys.space && !keys.alt {
        return Some(GlobalControlHotkey::Resume);
    }
    None
}

/// 在 Windows 上采样当前物理鼠标位置、鼠标按键与热键状态
pub fn sample_hardware_state() -> Option<(i32, i32, bool, HotkeySnapshot)> {
    #[cfg(windows)]
    {
        Some(win::sample_hardware_state())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// 计算物理屏幕坐标在所属显示器内的局部 CSS 逻辑坐标，并返回目标显示器索引与边界，供多屏 HUD 对齐
pub fn cursor_to_logical_monitor(phys_x: i32, phys_y: i32) -> Option<(vision::DisplayMonitorInfo, vision::LogicalScreenPoint)> {
    #[cfg(windows)]
    {
        let layout = vision::ScreenLayout {
            virtual_screen: win::virtual_screen(),
            monitors: win::enumerate_monitors(),
        };
        let point = layout.phys_to_logical(phys_x, phys_y).ok()?;
        let monitor = *layout.monitors.get(point.monitor_index)?;
        Some((monitor, point))
    }
    #[cfg(not(windows))]
    {
        let _ = (phys_x, phys_y);
        None
    }
}

/// 为指定原生窗口应用 `WDA_EXCLUDEFROMCAPTURE`（截屏隐身）与无焦点/穿透标志
pub fn configure_hud_window(hwnd_raw: isize, click_through: bool) -> bool {
    #[cfg(windows)]
    {
        win::configure_hud_window(hwnd_raw, click_through)
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd_raw, click_through);
        false
    }
}

/// 把目标窗口放置到指定物理位置并保持置顶且不抢占当前窗口焦点
pub fn position_hud_window(hwnd_raw: isize, left: i32, top: i32, width: i32, height: i32, topmost_above: Option<isize>) {
    #[cfg(windows)]
    {
        win::position_hud_window(hwnd_raw, left, top, width, height, topmost_above);
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd_raw, left, top, width, height, topmost_above);
    }
}

/// 采样当前风控评估上下文（前台窗口、目标点提权/密码属性等）
pub fn collect_risk_context(
    tool_name: &str,
    args: &serde_json::Value,
    session_authorized: bool,
    session_auto_enabled: bool,
) -> risk::RiskContext {
    let snapshot = vision::last_snapshot();
    #[cfg(windows)]
    {
        let fg = win::foreground_window_meta();
        let target_pt = risk::preview_target_coordinates(tool_name, args, snapshot.as_ref());
        let pt_meta = target_pt.and_then(|(x, y)| win::point_window_meta(x, y));
        let action = risk::strip_windows_mcp_prefix(tool_name).unwrap_or(tool_name);
        let point_is_password = if matches!(action, "click" | "right_click" | "type") {
            target_pt.is_some_and(|(x, y)| uia::is_point_password(x, y))
        } else {
            false
        };
        let focused_is_password = if action == "type" && target_pt.is_none() {
            uia::is_focused_password()
        } else {
            false
        };
        risk::RiskContext {
            session_authorized,
            session_auto_enabled,
            snapshot,
            foreground_window_title: fg.as_ref().map(|m| m.title.clone()),
            foreground_process_exe: fg.as_ref().map(|m| m.exe.clone()),
            foreground_class_name: fg.as_ref().map(|m| m.class_name.clone()),
            foreground_elevated: fg.as_ref().is_some_and(|m| m.elevated),
            target_point_window_title: pt_meta.as_ref().map(|m| m.title.clone()),
            target_point_process_exe: pt_meta.as_ref().map(|m| m.exe.clone()),
            target_point_elevated: pt_meta.as_ref().is_some_and(|m| m.elevated),
            focused_is_password,
            point_is_password,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (tool_name, args);
        risk::RiskContext {
            session_authorized,
            session_auto_enabled,
            snapshot,
            ..Default::default()
        }
    }
}

/// 公开当前进程与屏幕坐标的 DPI 感知状态初始化入口（非 Windows 为空操作）
#[allow(dead_code)]
pub fn ensure_dpi_awareness() {
    #[cfg(windows)]
    win::ensure_per_monitor_dpi_aware();
}

/// 控制期间把系统光标换成空白，屏幕上只留遮罩绘制的八千代光标；重复调用无副作用
pub fn hide_system_cursor() {
    #[cfg(windows)]
    if !CURSOR_HIDDEN.swap(true, Ordering::SeqCst) {
        win::hide_system_cursor();
    }
}

#[cfg(windows)]
static CURSOR_HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 恢复用户的系统光标方案；未隐藏时不做任何事
pub fn restore_system_cursor() {
    #[cfg(windows)]
    if CURSOR_HIDDEN.swap(false, Ordering::SeqCst) {
        win::reload_system_cursors();
    }
}

/// 启动时无条件重载光标方案：上次若在控制中途被强制结束，系统光标会一直是空白
pub fn recover_system_cursor() {
    #[cfg(windows)]
    win::reload_system_cursors();
}

/// 用户是否按下了物理 Esc；合成输入期间一律视为未按，避免模型自己发送的 Esc 把运行停掉
pub fn escape_pressed() -> bool {
    #[cfg(windows)]
    {
        !synthetic_input_active() && win::escape_key_down()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppMode {
    Launch,
    Focus,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypeMode {
    #[default]
    Auto,
    Paste,
    Keystrokes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPoint {
    pub x: i32,
    pub y: i32,
    pub element_id: Option<u32>,
    pub element_label: Option<String>,
    pub is_password: bool,
}

impl ResolvedPoint {
    pub fn from_coords(x: i32, y: i32) -> Self {
        Self {
            x,
            y,
            element_id: None,
            element_label: None,
            is_password: false,
        }
    }

    pub fn from_som(elem: &vision::SomElement) -> Self {
        let label = if elem.name.is_empty() {
            format!("[{}] {}", elem.id, elem.role)
        } else {
            format!("[{}] {}「{}」", elem.id, elem.role, elem.name)
        };
        Self {
            x: elem.center.0,
            y: elem.center.1,
            element_id: Some(elem.id),
            element_label: Some(label),
            is_password: elem.is_password,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    App { name: String, mode: AppMode },
    /// target 为空表示在光标当前位置点击
    Click { target: Option<ResolvedPoint>, button: MouseButton, clicks: u32 },
    Move { target: ResolvedPoint },
    Scroll { target: Option<ResolvedPoint>, direction: ScrollDirection, amount: u32 },
    Drag { from: ResolvedPoint, to: ResolvedPoint, button: MouseButton },
    Type { target: Option<ResolvedPoint>, text: String, mode: TypeMode },
    Shortcut { label: String, keys: Vec<Key> },
    Wait { duration: Duration },
    Screenshot,
    /// 截取画面交给模型查看；window 为前台窗口，否则为整个屏幕
    Look { window: bool },
    Snapshot,
    /// 枚举前台窗口的可点击元素及其中心坐标，供模型据此精确点击；query 按名称筛选
    Inspect { query: Option<String> },
}

fn read_number(args: &serde_json::Value, field: &str) -> Result<Option<f64>, String> {
    match args.get(field) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_f64()
            .filter(|v| v.is_finite())
            .map(Some)
            .ok_or_else(|| format!("参数 '{}' 必须是有效数字", field)),
    }
}

fn read_element_id(args: &serde_json::Value, field: &str) -> Result<Option<u32>, String> {
    match args.get(field) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => {
            let num = value
                .as_f64()
                .filter(|v| v.is_finite() && v.fract() == 0.0 && *v >= 1.0 && *v <= u32::MAX as f64)
                .ok_or_else(|| format!("参数 '{}' 必须是正整数（如 1、2、3）", field))?;
            Ok(Some(num as u32))
        }
    }
}

fn resolve_som_from_runtime(element_id: u32) -> Result<vision::SomElement, String> {
    #[cfg(windows)]
    {
        let vs = win::virtual_screen();
        vision::resolve_som_element_with(element_id, now_ms(), Some(vs), win::is_window_active_target)
    }
    #[cfg(not(windows))]
    {
        vision::resolve_som_element_with(element_id, now_ms(), None, |_| true)
    }
}

/// 统一解析目标定位参数：支持 `element_id`、`image_x/image_y` 或 `x/y`（带可选前缀 `from_` / `to_`）
fn parse_target_with<F>(
    args: &serde_json::Value,
    prefix: &str,
    resolve_element: &F,
) -> Result<Option<ResolvedPoint>, String>
where
    F: Fn(u32) -> Result<vision::SomElement, String>,
{
    let eid_key = format!("{}element_id", prefix);
    let x_key = format!("{}x", prefix);
    let y_key = format!("{}y", prefix);
    let ix_key = format!("{}image_x", prefix);
    let iy_key = format!("{}image_y", prefix);

    let element_id = read_element_id(args, &eid_key)?;
    let raw_x = read_number(args, &x_key)?.map(|v| v.round() as i32);
    let raw_y = read_number(args, &y_key)?.map(|v| v.round() as i32);
    let img_x = read_number(args, &ix_key)?;
    let img_y = read_number(args, &iy_key)?;

    let has_xy = raw_x.is_some() || raw_y.is_some();
    let has_img = img_x.is_some() || img_y.is_some();
    let modes_count = usize::from(element_id.is_some()) + usize::from(has_xy) + usize::from(has_img);
    if modes_count > 1 {
        return Err(format!(
            "定位参数冲突：{eid_key}、{x_key}/{y_key} 与 {ix_key}/{iy_key} 只能选用一种"
        ));
    }

    if let Some(id) = element_id {
        let elem = resolve_element(id)?;
        return Ok(Some(ResolvedPoint::from_som(&elem)));
    }

    match (raw_x, raw_y) {
        (Some(x), Some(y)) => return Ok(Some(ResolvedPoint::from_coords(x, y))),
        (None, None) => {}
        _ => return Err(format!("{x_key} 与 {y_key} 需要同时提供")),
    }

    match (img_x, img_y) {
        (Some(ix), Some(iy)) => {
            let mapping = vision::last_capture()
                .ok_or_else(|| "还没有截图可供换算，请先用 look 查看画面".to_string())?;
            let (sx, sy) = mapping.to_screen(ix, iy).ok_or_else(|| {
                format!(
                    "图上坐标 ({}, {}) 超出最近一次截图范围 {}x{}",
                    ix, iy, mapping.image_width, mapping.image_height
                )
            })?;
            Ok(Some(ResolvedPoint::from_coords(sx, sy)))
        }
        (None, None) => Ok(None),
        _ => Err(format!("{ix_key} 与 {iy_key} 需要同时提供")),
    }
}

fn parse_mouse_button(args: &serde_json::Value) -> Result<MouseButton, String> {
    let raw = args
        .get("button")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or_default();
    match raw {
        "" | "left" => Ok(MouseButton::Left),
        "right" => Ok(MouseButton::Right),
        "middle" => Ok(MouseButton::Middle),
        other => Err(format!(
            "不支持的鼠标按键 '{}'，可选 left / right / middle",
            other
        )),
    }
}

/// 把工具参数解析为动作；参数错误在此统一返回给模型，Win32 层只处理已校验的输入
pub fn parse_action(tool: &str, args: &serde_json::Value) -> Result<Action, String> {
    parse_action_with(tool, args, resolve_som_from_runtime)
}

pub fn parse_action_with<F>(
    tool: &str,
    args: &serde_json::Value,
    resolve_element: F,
) -> Result<Action, String>
where
    F: Fn(u32) -> Result<vision::SomElement, String>,
{
    let text_arg = |field: &str| {
        args.get(field)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default()
    };
    match tool {
        "app" => {
            let name = text_arg("name");
            if name.is_empty() {
                return Err("缺少应用名称 'name'".to_string());
            }
            let mode = match text_arg("action") {
                "" | "launch" => AppMode::Launch,
                "focus" => AppMode::Focus,
                "close" => AppMode::Close,
                other => {
                    return Err(format!(
                        "不支持的 action '{}'，可选 launch / focus / close",
                        other
                    ))
                }
            };
            Ok(Action::App {
                name: name.to_string(),
                mode,
            })
        }
        "click" => {
            let target = parse_target_with(args, "", &resolve_element)?;
            let button = parse_mouse_button(args)?;
            let clicks = match args.get("clicks").and_then(|v| v.as_f64()) {
                None => 1,
                Some(n) if n.is_finite() && (1.0..=3.0).contains(&n) => n.round() as u32,
                Some(n) => return Err(format!("clicks 取值 1-3，收到 {}", n)),
            };
            Ok(Action::Click {
                target,
                button,
                clicks,
            })
        }
        "right_click" => {
            let target = parse_target_with(args, "", &resolve_element)?;
            Ok(Action::Click {
                target,
                button: MouseButton::Right,
                clicks: 1,
            })
        }
        "move" => {
            let target = parse_target_with(args, "", &resolve_element)?.ok_or_else(|| {
                "move 必须提供目标位置：element_id、image_x/image_y 或 x/y".to_string()
            })?;
            Ok(Action::Move { target })
        }
        "scroll" => {
            let target = parse_target_with(args, "", &resolve_element)?;
            let direction = match text_arg("direction") {
                "" | "down" => ScrollDirection::Down,
                "up" => ScrollDirection::Up,
                "left" => ScrollDirection::Left,
                "right" => ScrollDirection::Right,
                other => {
                    return Err(format!(
                        "不支持的滚动方向 '{}'，可选 up / down / left / right",
                        other
                    ))
                }
            };
            let amount = match args.get("amount").and_then(|v| v.as_f64()) {
                None => 3,
                Some(n) if n.is_finite() && (1.0..=20.0).contains(&n) => n.round() as u32,
                Some(n) => return Err(format!("amount 取值 1-20，收到 {}", n)),
            };
            Ok(Action::Scroll {
                target,
                direction,
                amount,
            })
        }
        "drag" => {
            let from = parse_target_with(args, "from_", &resolve_element)?.ok_or_else(|| {
                "drag 必须提供起点位置：from_element_id、from_image_x/from_image_y 或 from_x/from_y"
                    .to_string()
            })?;
            let to = parse_target_with(args, "to_", &resolve_element)?.ok_or_else(|| {
                "drag 必须提供终点位置：to_element_id、to_image_x/to_image_y 或 to_x/to_y"
                    .to_string()
            })?;
            let button = parse_mouse_button(args)?;
            Ok(Action::Drag { from, to, button })
        }
        "type" => {
            let text = args.get("text").and_then(|v| v.as_str()).unwrap_or_default();
            if text.is_empty() {
                return Err("缺少文本内容 'text'".to_string());
            }
            if text.chars().count() > MAX_TYPE_CHARS {
                return Err(format!(
                    "单次键入不超过 {} 个字符，请分段输入",
                    MAX_TYPE_CHARS
                ));
            }
            let target = parse_target_with(args, "", &resolve_element)?;
            let mode = match text_arg("mode") {
                "" | "auto" => TypeMode::Auto,
                "paste" => TypeMode::Paste,
                "keystrokes" => TypeMode::Keystrokes,
                other => {
                    return Err(format!(
                        "不支持的输入模式 '{}'，可选 auto / paste / keystrokes",
                        other
                    ))
                }
            };
            Ok(Action::Type {
                target,
                text: text.to_string(),
                mode,
            })
        }
        "shortcut" => {
            let label = text_arg("shortcut");
            let keys = input::parse_shortcut(label)?;
            Ok(Action::Shortcut {
                label: label.to_string(),
                keys,
            })
        }
        "wait" => {
            let ms = match read_number(args, "duration_ms")? {
                None => DEFAULT_WAIT_MS,
                Some(v) if (MIN_WAIT_MS as f64..=MAX_WAIT_MS as f64).contains(&v) => {
                    v.round() as u64
                }
                Some(v) => {
                    return Err(format!(
                        "duration_ms 取值 {}-{} 毫秒，收到 {}",
                        MIN_WAIT_MS, MAX_WAIT_MS, v
                    ))
                }
            };
            Ok(Action::Wait {
                duration: Duration::from_millis(ms),
            })
        }
        "screenshot" => Ok(Action::Screenshot),
        "look" => match text_arg("scope") {
            "" | "window" => Ok(Action::Look { window: true }),
            "screen" => Ok(Action::Look { window: false }),
            other => Err(format!(
                "不支持的 scope '{}'，可选 window / screen",
                other
            )),
        },
        "snapshot" => Ok(Action::Snapshot),
        "inspect" => {
            let query = text_arg("query");
            Ok(Action::Inspect {
                query: (!query.is_empty()).then(|| query.to_string()),
            })
        }
        other => Err(format!("未知的桌面控制工具: {}", other)),
    }
}

/// 动作完成后的等待：给目标窗口时间完成启动、切换或重绘，避免下一步操作落在旧界面上
#[cfg_attr(not(windows), allow(dead_code))]
fn settle_after(action: &Action) -> Duration {
    Duration::from_millis(match action {
        // 启动已在执行层等到新窗口出现
        Action::App {
            mode: AppMode::Launch,
            ..
        } => 0,
        Action::App { .. } => 400,
        Action::Click { .. }
        | Action::Move { .. }
        | Action::Scroll { .. }
        | Action::Drag { .. }
        | Action::Type { .. }
        | Action::Shortcut { .. } => 150,
        Action::Wait { .. }
        | Action::Screenshot
        | Action::Look { .. }
        | Action::Snapshot
        | Action::Inspect { .. } => 0,
    })
}

tokio::task_local! {
    // MCP 调用在取消后仍可能等待收尾，窗口切换只在所属运行存活时允许抢焦点。
    pub(crate) static FOCUS_CANCELLED: Arc<AtomicBool>;
}

pub async fn execute(tool: &str, args: &serde_json::Value) -> Result<String, String> {
    if emergency_stop_requested() {
        return Err(format!("{EMERGENCY_ABORTED_PREFIX}控制会话已急停中止"));
    }
    let action = parse_action(tool, args)?;
    #[cfg(windows)]
    {
        if let Action::Wait { duration } = action {
            let mut remaining = duration;
            let step = Duration::from_millis(20);
            while !remaining.is_zero() {
                if emergency_stop_requested() {
                    return Err(format!("{EMERGENCY_ABORTED_PREFIX}等待期间触发急停中止"));
                }
                if global_control_gate().snapshot().paused {
                    return Err("等待期间检测到人工接管或暂停，请等待恢复后重新观察屏幕".to_string());
                }
                let slice = remaining.min(step);
                tokio::time::sleep(slice).await;
                remaining = remaining.saturating_sub(slice);
            }
            return Ok(format!("已等待 {} 毫秒", duration.as_millis()));
        }
        let settle = settle_after(&action);
        let cancelled = FOCUS_CANCELLED.try_with(Arc::clone).ok();
        let output = tokio::task::spawn_blocking(move || win::perform(action, cancelled.as_deref()))
            .await
            .map_err(|e| format!("桌面控制执行中断: {}", e))??;
        if !settle.is_zero() && !emergency_stop_requested() {
            tokio::time::sleep(settle).await;
        }
        Ok(output)
    }
    #[cfg(not(windows))]
    {
        let _ = action;
        Err(UNSUPPORTED.to_string())
    }
}

/// 不支持的平台返回错误，插件页据此显示不可用原因
pub fn availability() -> Result<(), String> {
    if is_supported() {
        Ok(())
    } else {
        Err(UNSUPPORTED.to_string())
    }
}

/// 工具声明；非 Windows 平台不向模型暴露
pub fn tools() -> Vec<McpTool> {
    if !is_supported() {
        return Vec::new();
    }
    let tool = |name: &str, description: &str, input_schema: serde_json::Value| McpTool {
        name: name.to_string(),
        description: Some(description.to_string()),
        input_schema,
    };
    vec![
        tool(
            "app",
            "启动、切换到或关闭桌面应用。launch 时若已有匹配窗口则直接切到前台，否则启动并等到新窗口出现；结果会回报当前前台窗口。focus/close 按可执行文件名或窗口标题匹配（先用 snapshot 查看）",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "launch 时为程序名、可执行文件或路径（如 notepad、msedge、C:\\\\Program Files\\\\Tencent\\\\QQ\\\\QQ.exe）；focus/close 时为进程名或窗口标题片段" },
                    "action": { "type": "string", "enum": ["launch", "focus", "close"], "description": "默认 launch" }
                },
                "required": ["name"]
            }),
        ),
        tool(
            "look",
            "截取前台窗口（或整个屏幕）的画面交给你查看，同时在图上叠加高对比度 [1]..[N] SoM 控件编号并附带控件清单。优先按图中编号传 element_id 给 click/right_click/type/move/scroll/drag 操作；遇自绘界面或超时无编号时平滑降级为纯视觉图，可用 image_x/image_y 兜底点击。",
            json!({
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["window", "screen"], "description": "默认 window（前台窗口）；screen 为整个屏幕" }
                }
            }),
        ),
        tool(
            "inspect",
            "纯文本枚举前台窗口的可点击元素（支持按 query 筛选名称），返回物理像素坐标。不能看图或只需精确关键词搜索控件时使用；坐标可用于 click 的 x/y",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "可选，只返回名称包含该文字的元素（不区分大小写），如 发送、搜索" }
                }
            }),
        ),
        tool(
            "click",
            "点击鼠标。定位方式三选一：element_id（最推荐，使用最近一次 look 图像标注的控件编号）、image_x/image_y（look 截图上的像素位置）、x/y（inspect 返回的屏幕物理像素）。都省略时在光标当前位置点击",
            json!({
                "type": "object",
                "properties": {
                    "element_id": { "type": "integer", "description": "最近一次 look 截图上的 SoM 控件编号（正整数，优先使用）" },
                    "image_x": { "type": "number", "description": "最近一次 look 截图上的 X（图片像素）" },
                    "image_y": { "type": "number", "description": "最近一次 look 截图上的 Y（图片像素）" },
                    "x": { "type": "number", "description": "屏幕物理像素坐标 X（来自 inspect）" },
                    "y": { "type": "number", "description": "屏幕物理像素坐标 Y（来自 inspect）" },
                    "button": { "type": "string", "enum": ["left", "right", "middle"], "description": "默认 left" },
                    "clicks": { "type": "integer", "description": "点击次数 1-3，2 为双击，默认 1" }
                }
            }),
        ),
        tool(
            "right_click",
            "右键单击鼠标（用于打开上下文菜单）。支持 element_id、image_x/image_y 或 x/y；全省略则在当前位置右键",
            json!({
                "type": "object",
                "properties": {
                    "element_id": { "type": "integer", "description": "最近一次 look 截图上的 SoM 控件编号" },
                    "image_x": { "type": "number", "description": "最近一次 look 截图上的 X" },
                    "image_y": { "type": "number", "description": "最近一次 look 截图上的 Y" },
                    "x": { "type": "number", "description": "屏幕物理像素坐标 X" },
                    "y": { "type": "number", "description": "屏幕物理像素坐标 Y" }
                }
            }),
        ),
        tool(
            "move",
            "移动鼠标光标到指定元素或坐标（用于悬停触发子菜单、Tooltip 提示等）。必须提供 element_id、image_x/image_y 或 x/y 之一",
            json!({
                "type": "object",
                "properties": {
                    "element_id": { "type": "integer", "description": "最近一次 look 截图上的 SoM 控件编号" },
                    "image_x": { "type": "number", "description": "最近一次 look 截图上的 X" },
                    "image_y": { "type": "number", "description": "最近一次 look 截图上的 Y" },
                    "x": { "type": "number", "description": "屏幕物理像素坐标 X" },
                    "y": { "type": "number", "description": "屏幕物理像素坐标 Y" }
                }
            }),
        ),
        tool(
            "scroll",
            "发送鼠标滚轮滚动。可选提供 element_id / image_x,image_y / x,y 先将光标移到目标滚动区域，省略则在当前光标处滚动",
            json!({
                "type": "object",
                "properties": {
                    "direction": { "type": "string", "enum": ["up", "down", "left", "right"], "description": "滚动方向，默认 down" },
                    "amount": { "type": "integer", "description": "滚动格数 1-20，默认 3" },
                    "element_id": { "type": "integer", "description": "可选，滚动目标区域的 SoM 控件编号" },
                    "image_x": { "type": "number", "description": "可选，最近一次 look 截图上的 X" },
                    "image_y": { "type": "number", "description": "可选，最近一次 look 截图上的 Y" },
                    "x": { "type": "number", "description": "可选，屏幕物理像素坐标 X" },
                    "y": { "type": "number", "description": "可选，屏幕物理像素坐标 Y" }
                }
            }),
        ),
        tool(
            "drag",
            "从起点拖拽鼠标到终点（用于滑块、框选、拖放文件/窗口等）。起点与终点均支持 element_id、image_x/image_y 或 x/y",
            json!({
                "type": "object",
                "properties": {
                    "from_element_id": { "type": "integer", "description": "起点 SoM 控件编号" },
                    "from_image_x": { "type": "number", "description": "起点 look 截图 X" },
                    "from_image_y": { "type": "number", "description": "起点 look 截图 Y" },
                    "from_x": { "type": "number", "description": "起点物理像素 X" },
                    "from_y": { "type": "number", "description": "起点物理像素 Y" },
                    "to_element_id": { "type": "integer", "description": "终点 SoM 控件编号" },
                    "to_image_x": { "type": "number", "description": "终点 look 截图 X" },
                    "to_image_y": { "type": "number", "description": "终点 look 截图 Y" },
                    "to_x": { "type": "number", "description": "终点物理像素 X" },
                    "to_y": { "type": "number", "description": "终点物理像素 Y" },
                    "button": { "type": "string", "enum": ["left", "right", "middle"], "description": "默认 left" }
                }
            }),
        ),
        tool(
            "type",
            "向当前焦点或指定输入框键入文本（默认自动采用无视中文输入法的剪贴板快照无损还原链路，完整支持中文与 Emoji）。若传入 element_id / image_x,image_y / x,y 会先点击聚焦目标再输入；密码框自动退回逐键安全输入。前台是八千代自身窗口时会被拒绝",
            json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string", "description": "要输入的文本，单次不超过 5000 字符" },
                    "element_id": { "type": "integer", "description": "可选，先点击聚焦该 SoM 控件编号再输入" },
                    "image_x": { "type": "number", "description": "可选，先点击聚焦该截图 X" },
                    "image_y": { "type": "number", "description": "可选，先点击聚焦该截图 Y" },
                    "x": { "type": "number", "description": "可选，先点击聚焦该物理坐标 X" },
                    "y": { "type": "number", "description": "可选，先点击聚焦该物理坐标 Y" },
                    "mode": { "type": "string", "enum": ["auto", "paste", "keystrokes"], "description": "默认 auto（安全剪贴板粘贴，密码框逐键）；paste 强制剪贴板；keystrokes 强制逐键模拟" }
                },
                "required": ["text"]
            }),
        ),
        tool(
            "shortcut",
            "向当前前台窗口发送组合键，按键用 + 连接，如 enter、ctrl+v、ctrl+shift+t、alt+f4、win+d",
            json!({
                "type": "object",
                "properties": {
                    "shortcut": { "type": "string", "description": "组合键，修饰键在前：ctrl / shift / alt / win" }
                },
                "required": ["shortcut"]
            }),
        ),
        tool(
            "wait",
            "等待指定毫秒数（50-10000ms，默认 500ms），供页面加载、动画过渡或异步响应完成后再截图核对",
            json!({
                "type": "object",
                "properties": {
                    "duration_ms": { "type": "integer", "description": "等待毫秒数（50-10000，默认 500）" }
                }
            }),
        ),
        tool(
            "screenshot",
            "把整个桌面截图保存为本地 BMP 文件并返回路径与分辨率，供彩叶查看；这个工具不会把画面交给你，需要自己看画面请用 look",
            json!({ "type": "object", "properties": {} }),
        ),
        tool(
            "snapshot",
            "列出虚拟桌面物理范围、各显示器分辨率与 DPI 缩放比、光标位置与可见窗口（标题、进程、位置与大小，前台窗口在前）",
            json!({ "type": "object", "properties": {} }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_som(id: u32, x: i32, y: i32, is_password: bool) -> vision::SomElement {
        vision::SomElement {
            id,
            role: if is_password { "编辑框" } else { "按钮" },
            name: format!("控件{}", id),
            automation_id: format!("id_{}", id),
            rect: vision::ScreenRect {
                left: x - 20,
                top: y - 10,
                right: x + 20,
                bottom: y + 10,
            },
            center: (x, y),
            is_password,
        }
    }

    #[test]
    fn parses_app_actions() {
        assert_eq!(
            parse_action("app", &json!({ "name": " QQ " })).unwrap(),
            Action::App {
                name: "QQ".to_string(),
                mode: AppMode::Launch
            }
        );
        assert_eq!(
            parse_action("app", &json!({ "name": "wechat", "action": "close" })).unwrap(),
            Action::App {
                name: "wechat".to_string(),
                mode: AppMode::Close
            }
        );
        assert!(parse_action("app", &json!({})).is_err());
        assert!(parse_action("app", &json!({ "name": "qq", "action": "kill" })).is_err());
    }

    #[test]
    fn parses_click_right_click_move_scroll_drag_and_wait() {
        assert_eq!(
            parse_action("click", &json!({ "x": 100.4, "y": 200.6, "clicks": 2, "button": "right" })).unwrap(),
            Action::Click {
                target: Some(ResolvedPoint::from_coords(100, 201)),
                button: MouseButton::Right,
                clicks: 2
            }
        );
        assert_eq!(
            parse_action("click", &json!({})).unwrap(),
            Action::Click {
                target: None,
                button: MouseButton::Left,
                clicks: 1
            }
        );
        assert_eq!(
            parse_action("right_click", &json!({ "x": 50, "y": 60 })).unwrap(),
            Action::Click {
                target: Some(ResolvedPoint::from_coords(50, 60)),
                button: MouseButton::Right,
                clicks: 1
            }
        );
        assert_eq!(
            parse_action("move", &json!({ "x": 10, "y": 20 })).unwrap(),
            Action::Move {
                target: ResolvedPoint::from_coords(10, 20)
            }
        );
        assert!(parse_action("move", &json!({})).is_err());
        assert_eq!(
            parse_action("scroll", &json!({ "direction": "up", "amount": 5 })).unwrap(),
            Action::Scroll {
                target: None,
                direction: ScrollDirection::Up,
                amount: 5
            }
        );
        assert!(parse_action("scroll", &json!({ "direction": "diag" })).is_err());
        assert!(parse_action("scroll", &json!({ "amount": 99 })).is_err());
        assert_eq!(
            parse_action("drag", &json!({ "from_x": 1, "from_y": 2, "to_x": 30, "to_y": 40 })).unwrap(),
            Action::Drag {
                from: ResolvedPoint::from_coords(1, 2),
                to: ResolvedPoint::from_coords(30, 40),
                button: MouseButton::Left
            }
        );
        assert!(parse_action("drag", &json!({ "from_x": 1, "from_y": 2 })).is_err());
        assert_eq!(
            parse_action("wait", &json!({ "duration_ms": 250 })).unwrap(),
            Action::Wait {
                duration: Duration::from_millis(250)
            }
        );
        assert!(parse_action("wait", &json!({ "duration_ms": 10 })).is_err());
        assert!(parse_action("click", &json!({ "x": 10 })).is_err());
        assert!(parse_action("click", &json!({ "x": "10", "y": 5 })).is_err());
        assert!(parse_action("click", &json!({ "x": 1, "y": 1, "clicks": 5 })).is_err());
    }

    #[test]
    fn resolves_element_id_and_rejects_conflicts_or_stale_ids() {
        let resolver = |id: u32| -> Result<vision::SomElement, String> {
            match id {
                3 => Ok(sample_som(3, 500, 300, false)),
                7 => Ok(sample_som(7, -400, 200, true)),
                _ => Err(format!("element_id={} 已过期或不存在，请重新截屏", id)),
            }
        };

        let click = parse_action_with("click", &json!({ "element_id": 3 }), resolver).unwrap();
        assert_eq!(
            click,
            Action::Click {
                target: Some(ResolvedPoint {
                    x: 500,
                    y: 300,
                    element_id: Some(3),
                    element_label: Some("[3] 按钮「控件3」".to_string()),
                    is_password: false,
                }),
                button: MouseButton::Left,
                clicks: 1
            }
        );

        let typed = parse_action_with("type", &json!({ "element_id": 7, "text": "secret" }), resolver).unwrap();
        assert_eq!(
            typed,
            Action::Type {
                target: Some(ResolvedPoint {
                    x: -400,
                    y: 200,
                    element_id: Some(7),
                    element_label: Some("[7] 编辑框「控件7」".to_string()),
                    is_password: true,
                }),
                text: "secret".to_string(),
                mode: TypeMode::Auto
            }
        );

        let dragged = parse_action_with(
            "drag",
            &json!({ "from_element_id": 3, "to_element_id": 7 }),
            resolver,
        )
        .unwrap();
        assert!(matches!(dragged, Action::Drag { .. }));

        // 不存在或过期 ID 返回明确提示重新截屏的错误
        let stale_err = parse_action_with("click", &json!({ "element_id": 99 }), resolver).unwrap_err();
        assert!(stale_err.contains("重新截屏"));

        // 0、小数与定位参数冲突均拒绝
        assert!(parse_action_with("click", &json!({ "element_id": 0 }), resolver).is_err());
        assert!(parse_action_with("click", &json!({ "element_id": 1.5 }), resolver).is_err());
        assert!(parse_action_with("click", &json!({ "element_id": 3, "x": 10, "y": 20 }), resolver).is_err());
    }

    #[test]
    fn validates_typed_text_and_shortcuts() {
        assert!(parse_action("type", &json!({ "text": "" })).is_err());
        assert!(parse_action("type", &json!({ "text": "a".repeat(MAX_TYPE_CHARS + 1) })).is_err());
        assert_eq!(
            parse_action("type", &json!({ "text": "你好", "mode": "paste" })).unwrap(),
            Action::Type {
                target: None,
                text: "你好".to_string(),
                mode: TypeMode::Paste
            }
        );
        assert!(parse_action("type", &json!({ "text": "你好", "mode": "invalid" })).is_err());
        assert!(matches!(
            parse_action("shortcut", &json!({ "shortcut": "alt+f4" })).unwrap(),
            Action::Shortcut { ref keys, .. } if keys.len() == 2
        ));
        assert!(parse_action("shortcut", &json!({})).is_err());
        assert!(parse_action("powershell", &json!({})).is_err());
        assert_eq!(parse_action("inspect", &json!({})).unwrap(), Action::Inspect { query: None });
        assert_eq!(
            parse_action("inspect", &json!({ "query": " 发送 " })).unwrap(),
            Action::Inspect {
                query: Some("发送".to_string())
            }
        );
    }

    #[test]
    fn converts_look_coordinates_for_click() {
        let _guard = vision::test_snapshot_lock();
        assert_eq!(parse_action("look", &json!({})).unwrap(), Action::Look { window: true });
        assert_eq!(
            parse_action("look", &json!({ "scope": "screen" })).unwrap(),
            Action::Look { window: false }
        );
        assert!(parse_action("look", &json!({ "scope": "desk" })).is_err());

        vision::remember_capture(vision::CaptureMapping {
            left: 0,
            top: 0,
            width: 2560,
            height: 1440,
            image_width: 1280,
            image_height: 720,
        });
        assert_eq!(
            parse_action("click", &json!({ "image_x": 100, "image_y": 50 })).unwrap(),
            Action::Click {
                target: Some(ResolvedPoint::from_coords(201, 101)),
                button: MouseButton::Left,
                clicks: 1
            }
        );
        assert!(parse_action("click", &json!({ "image_x": 2000, "image_y": 50 })).is_err());
        assert!(parse_action("click", &json!({ "image_x": 10 })).is_err());
        assert!(parse_action("click", &json!({ "x": 1, "y": 1, "image_x": 1, "image_y": 1 })).is_err());

        // 绑定带 SoM 元素的快照并测试真实全局解析与失效后报错
        #[cfg(windows)]
        let vs = win::virtual_screen();
        #[cfg(not(windows))]
        let vs = vision::VirtualScreenBounds {
            left: 0,
            top: 0,
            width: 2560,
            height: 1440,
        };
        vision::remember_snapshot(vision::CaptureSnapshot {
            sequence: 0,
            mapping: vision::CaptureMapping {
                left: vs.left,
                top: vs.top,
                width: vs.width as u32,
                height: vs.height as u32,
                image_width: 1280,
                image_height: 720,
            },
            virtual_screen: vs,
            monitors: Vec::new(),
            target_hwnd: None,
            window_title: None,
            elements: vec![sample_som(1, vs.left + 120, vs.top + 80, false)],
            som_degraded_reason: None,
            captured_at_ms: now_ms(),
            fingerprint: None,
        });
        let som_click = parse_action("click", &json!({ "element_id": 1 })).unwrap();
        assert_eq!(
            som_click,
            Action::Click {
                target: Some(ResolvedPoint {
                    x: vs.left + 120,
                    y: vs.top + 80,
                    element_id: Some(1),
                    element_label: Some("[1] 按钮「控件1」".to_string()),
                    is_password: false,
                }),
                button: MouseButton::Left,
                clicks: 1
            }
        );
        assert!(parse_action("click", &json!({ "element_id": 88 })).is_err());
        vision::invalidate_capture();
        assert!(parse_action("click", &json!({ "element_id": 1 })).is_err());
    }

    #[test]
    fn input_guard_expires() {
        hold_input_guard(Duration::from_millis(200));
        assert!(synthetic_input_active());
        INPUT_GUARD_UNTIL_MS.store(0, Ordering::SeqCst);
        assert!(!synthetic_input_active());
    }

    #[test]
    fn overlay_and_hud_titles_match_window_config() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).expect("tauri.conf.json");
        let overlay = config["app"]["windows"]
            .as_array()
            .and_then(|windows| windows.iter().find(|w| w["label"] == "control_overlay"))
            .expect("control_overlay window");
        assert_eq!(overlay["title"], OVERLAY_WINDOW_TITLE);

        let hud = config["app"]["windows"]
            .as_array()
            .and_then(|windows| windows.iter().find(|w| w["label"] == "control_hud"))
            .expect("control_hud window");
        assert_eq!(hud["title"], HUD_WINDOW_TITLE);
    }

    #[test]
    fn takeover_detector_filters_input_guard_and_catches_real_takeover() {
        let mut detector = TakeoverDetector::default();

        // 1. 合成输入窗口期内大幅位移不触发接管，且锚点同步到新落点
        assert!(!detector.poll(100, 100, false, true, false));
        assert!(!detector.poll(900, 600, true, true, false));

        // 2. 保护窗刚结束时保持静止或 ±3px 传感器抖动不误报
        assert!(!detector.poll(900, 600, false, false, false));
        assert!(!detector.poll(903, 598, false, false, false));

        // 3. 平滑连续移动超过 24px 阈值时触发人工接管（例如每 20ms 移动 10px）
        assert!(!detector.poll(910, 600, false, false, false));
        assert!(!detector.poll(920, 600, false, false, false));
        assert!(detector.poll(930, 600, false, false, false));

        // 4. 暂停期间不重复触发且清空锚点，恢复后重新采样新起点
        assert!(!detector.poll(200, 200, true, false, true));
        assert!(!detector.poll(200, 200, false, false, false));

        // 5. 静止状态下人类主动按下鼠标物理按键立即接管
        assert!(detector.poll(200, 200, true, false, false));
    }

    #[test]
    fn emergency_and_resume_hotkeys_avoid_quick_entry_conflicts() {
        // Esc 仅在非合成输入窗口期触发急停
        let esc = HotkeySnapshot {
            escape: true,
            ..Default::default()
        };
        assert_eq!(
            detect_global_control_hotkey(esc, false, false, Some("Alt+Space")),
            Some(GlobalControlHotkey::EmergencyStop)
        );
        assert_eq!(
            detect_global_control_hotkey(esc, true, false, Some("Alt+Space")),
            None
        );

        // Quick Entry 默认热键 Alt+Space 不触发任何急停或恢复
        let alt_space = HotkeySnapshot {
            alt: true,
            space: true,
            ..Default::default()
        };
        assert_eq!(
            detect_global_control_hotkey(alt_space, false, true, Some("Alt+Space")),
            None
        );

        // Ctrl+Alt+Backspace 全局硬急停，但若用户把 Quick Entry 设为同一快捷键则让步避免冲突
        let ctrl_alt_back = HotkeySnapshot {
            ctrl: true,
            alt: true,
            backspace: true,
            ..Default::default()
        };
        assert_eq!(
            detect_global_control_hotkey(ctrl_alt_back, true, false, Some("Alt+Space")),
            Some(GlobalControlHotkey::EmergencyStop)
        );
        assert_eq!(
            detect_global_control_hotkey(ctrl_alt_back, false, false, Some("Ctrl+Alt+Backspace")),
            None
        );

        // Ctrl+Shift+Space 仅在暂停态恢复控制
        let resume_chord = HotkeySnapshot {
            ctrl: true,
            shift: true,
            space: true,
            ..Default::default()
        };
        assert_eq!(
            detect_global_control_hotkey(resume_chord, false, false, Some("Alt+Space")),
            None
        );
        assert_eq!(
            detect_global_control_hotkey(resume_chord, false, true, Some("Alt+Space")),
            Some(GlobalControlHotkey::Resume)
        );
        assert_eq!(
            detect_global_control_hotkey(resume_chord, false, true, Some("Ctrl+Shift+Space")),
            None
        );
    }

    #[tokio::test]
    async fn control_gate_suspends_on_takeover_and_resumes_or_aborts() {
        let gate = Arc::new(ControlGate::new());
        gate.set_overlay_presence(true, false);
        gate.trigger_takeover();
        assert_eq!(gate.snapshot().status, ControlHudStatus::PausedTakeover);
        assert!(gate.snapshot().paused);

        let cancelled = Arc::new(AtomicBool::new(false));
        let g2 = Arc::clone(&gate);
        let c2 = Arc::clone(&cancelled);
        let waiter = tokio::spawn(async move { g2.wait_until_ready(&c2).await });

        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(!waiter.is_finished(), "接管暂停期间后续动作必须保持挂起");

        let (resumed_snap, _) = gate.resume();
        assert_eq!(resumed_snap.status, ControlHudStatus::Running);
        assert!(waiter.await.unwrap().is_ok());

        // 触发人工协助暂停并在急停时立即拒绝唤醒
        gate.trigger_assist_pause(
            AssistPauseKind::Uipi,
            "目标窗口以管理员权限运行",
            Some("req-uipi-1".to_string()),
        );
        assert_eq!(gate.snapshot().status, ControlHudStatus::PausedUipi);
        let g3 = Arc::clone(&gate);
        let c3 = Arc::clone(&cancelled);
        let waiter2 = tokio::spawn(async move { g3.wait_until_ready(&c3).await });
        tokio::time::sleep(Duration::from_millis(40)).await;

        let (stopped_snap, req_id) = gate.trigger_emergency_stop();
        assert_eq!(stopped_snap.status, ControlHudStatus::Idle);
        assert_eq!(req_id.as_deref(), Some("req-uipi-1"));
        assert!(waiter2.await.unwrap().unwrap_err().contains(EMERGENCY_ABORTED_PREFIX));
    }

    #[test]
    fn exposes_tools_only_on_windows() {
        assert_eq!(tools().is_empty(), !cfg!(windows));
        assert_eq!(availability().is_ok(), cfg!(windows));
        if cfg!(windows) {
            let names: Vec<String> = tools().into_iter().map(|t| t.name).collect();
            for expected in [
                "app",
                "look",
                "inspect",
                "click",
                "right_click",
                "move",
                "scroll",
                "drag",
                "type",
                "shortcut",
                "wait",
                "screenshot",
                "snapshot",
            ] {
                assert!(names.iter().any(|n| n == expected), "缺少工具 {}", expected);
            }
        }
    }
}
