//! 全屏电脑控制边框遮罩 + 独立紧凑悬浮控制条（双窗穿透/点击分离）：
//! - `control_overlay`：全屏鼠标穿透边框与虚拟光标/点击涟漪（始终 `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`）；
//! - `control_hud`：顶部居中紧凑胶囊控制条（非穿透，可点击「急停 / 继续 / 中止 / 模式切换」）；
//! - 两者在 Windows 下均施加 `SetWindowDisplayAffinity(..., WDA_EXCLUDEFROMCAPTURE)` 实现截屏隐身，
//!   且同时被 `computer::win::is_own_window` 隔离保护；
//! - 20ms 轮询线程同步驱动全局硬急停热键（避让 Quick Entry）与 `INPUT_GUARD` 过滤的物理鼠标接管检测。

use crate::computer::{
    self, ControlGate, ControlGateEvent, ControlGateSnapshot, ControlHudStatus,
    GlobalControlHotkey, TakeoverDetector,
};
use crate::gateway::agent::permission::{ApprovalDecision, ApprovalRegistry};
use crate::gateway::agent::run_registry::RunRegistry;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

pub const OVERLAY_LABEL: &str = "control_overlay";
pub const HUD_LABEL: &str = "control_hud";
const MAIN_LABEL: &str = "main";
const STATE_EVENT: &str = "control_state_change";
const EMERGENCY_STOP_EVENT: &str = "emergency_stop_control";
/// 后端把显示器局部坐标推给全屏遮罩，驱动八千代光标
const CURSOR_EVENT: &str = "control_cursor_move";
/// 后端把点击/拖拽落点推给全屏遮罩，驱动点击圆环涟漪动画
const CURSOR_ACTION_EVENT: &str = "control_cursor_action";
/// 20ms 高频轮询：同时满足物理鼠标接管实时感知与毫秒级硬急停热键响应
const TRACK_INTERVAL: Duration = Duration::from_millis(20);
/// 光标静止时的保底重发周期（25 ticks ≈ 500ms）
const CURSOR_RESEND_TICKS: u32 = 25;

/// 遮罩与控制条共享的前端同步载荷（保持 `active` / `paused` 必填以向后兼容）
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ControlOverlayPayload {
    pub active: bool,
    pub paused: bool,
    #[serde(default)]
    pub status: ControlHudStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub action_summary: String,
    #[serde(default)]
    pub session_auto_approve: bool,
}

impl ControlOverlayPayload {
    pub fn from_gate(snap: &ControlGateSnapshot) -> Self {
        Self {
            active: snap.active,
            paused: snap.paused,
            status: snap.status,
            pause_reason: snap.pause_reason.clone(),
            detail: snap.detail.clone(),
            action_summary: snap.action_summary.clone(),
            session_auto_approve: snap.session_auto_approve,
        }
    }
}

/// 遮罩客户区内的光标位置（包含物理相对坐标与按显示器 DPI 换算后的精确 CSS 逻辑坐标）
#[derive(Serialize, Clone, Copy, Debug)]
#[serde(rename_all = "camelCase")]
struct CursorPosition {
    x: f64,
    y: f64,
    logical_x: f64,
    logical_y: f64,
}

pub struct ControlOverlayState {
    payload: Mutex<ControlOverlayPayload>,
    tracking: AtomicBool,
    gate: Arc<ControlGate>,
    runs: Mutex<Option<Arc<RunRegistry>>>,
    approvals: Mutex<Option<Arc<ApprovalRegistry>>>,
    last_monitor_rect: Mutex<Option<(i32, i32, i32, i32)>>,
}

impl Default for ControlOverlayState {
    fn default() -> Self {
        Self {
            payload: Mutex::new(ControlOverlayPayload::default()),
            tracking: AtomicBool::new(false),
            gate: Arc::clone(computer::global_control_gate()),
            runs: Mutex::new(None),
            approvals: Mutex::new(None),
            last_monitor_rect: Mutex::new(None),
        }
    }
}

impl ControlOverlayState {
    pub fn bind_runtime(&self, runs: Arc<RunRegistry>, approvals: Arc<ApprovalRegistry>) {
        if let Ok(mut g) = self.runs.lock() {
            *g = Some(runs);
        }
        if let Ok(mut g) = self.approvals.lock() {
            *g = Some(approvals);
        }
    }

    fn current(&self) -> ControlOverlayPayload {
        self.payload.lock().map(|p| p.clone()).unwrap_or_default()
    }

    /// 写入新状态；与当前状态相同时返回 false，跳过重复的事件与窗口操作
    fn replace(&self, next: ControlOverlayPayload) -> bool {
        match self.payload.lock() {
            Ok(mut current) if *current != next => {
                *current = next;
                true
            }
            _ => false,
        }
    }
}

/// 绑定 `AppHandle` 到全局 `ControlGate`，使 Agent 运行循环更新动作摘要/协助暂停/点击涟漪时立即同步到 HUD
pub fn setup_overlay_observer(app: &AppHandle) {
    let app_handle = app.clone();
    computer::global_control_gate().set_observer(Some(Arc::new(move |event| match event {
        ControlGateEvent::StateChanged(snap) => {
            let state = app_handle.state::<ControlOverlayState>();
            let next = ControlOverlayPayload::from_gate(&snap);
            sync_system_cursor(&next);
            if state.replace(next.clone()) {
                publish(&app_handle, &next);
                sync_hud_windows(&app_handle, &state, &next);
            }
        }
        ControlGateEvent::CursorRipple { phys_x, phys_y } => {
            if let Some((monitor, logical)) = computer::cursor_to_logical_monitor(phys_x, phys_y) {
                if let Some(overlay) = app_handle.get_webview_window(OVERLAY_LABEL) {
                    let _ = overlay.emit(
                        CURSOR_ACTION_EVENT,
                        CursorPosition {
                            x: (phys_x - monitor.left) as f64,
                            y: (phys_y - monitor.top) as f64,
                            logical_x: logical.local_x,
                            logical_y: logical.local_y,
                        },
                    );
                }
            }
        }
    })));
}

/// 控制进行且未暂停时隐藏系统光标；其余状态一律恢复以便人类接管或审批
fn sync_system_cursor(payload: &ControlOverlayPayload) {
    if payload.active && !payload.paused {
        computer::hide_system_cursor();
    } else {
        computer::restore_system_cursor();
    }
}

fn publish(app: &AppHandle, payload: &ControlOverlayPayload) {
    let _ = app.emit_to(OVERLAY_LABEL, STATE_EVENT, payload);
    let _ = app.emit_to(HUD_LABEL, STATE_EVENT, payload);
    let _ = app.emit_to(MAIN_LABEL, STATE_EVENT, payload);
}

fn quick_entry_shortcut(app: &AppHandle) -> Option<String> {
    #[cfg(desktop)]
    {
        crate::quick_entry::active_shortcut_label(app)
    }
    #[cfg(not(desktop))]
    {
        let _ = app;
        None
    }
}

fn apply_hud_window_styles(app: &AppHandle) {
    if let Some(overlay) = app.get_webview_window(OVERLAY_LABEL) {
        let _ = overlay.set_ignore_cursor_events(true);
        #[cfg(windows)]
        if let Ok(hwnd) = overlay.hwnd() {
            if !computer::configure_hud_window(hwnd.0 as isize, true) {
                tracing::warn!("无法为 control_overlay 设置 WDA_EXCLUDEFROMCAPTURE");
            }
        }
    }
    if let Some(hud) = app.get_webview_window(HUD_LABEL) {
        let _ = hud.set_ignore_cursor_events(false);
        #[cfg(windows)]
        if let Ok(hwnd) = hud.hwnd() {
            if !computer::configure_hud_window(hwnd.0 as isize, false) {
                tracing::warn!("无法为 control_hud 设置 WDA_EXCLUDEFROMCAPTURE");
            }
        }
    }
}

fn position_windows_for_cursor(app: &AppHandle, state: &ControlOverlayState, phys_x: i32, phys_y: i32, force: bool) {
    let Some((monitor, _)) = computer::cursor_to_logical_monitor(phys_x, phys_y) else {
        return;
    };
    let rect = (monitor.left, monitor.top, monitor.width, monitor.height);
    {
        let mut last = state.last_monitor_rect.lock().unwrap();
        if !force && *last == Some(rect) {
            return;
        }
        *last = Some(rect);
    }

    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        apply_hud_window_styles(&app_handle);
        let overlay_hwnd = app_handle
            .get_webview_window(OVERLAY_LABEL)
            .and_then(|w| w.hwnd().ok())
            .map(|h| h.0 as isize);
        if let Some(oh) = overlay_hwnd {
            computer::position_hud_window(oh, monitor.left, monitor.top, monitor.width, monitor.height, None);
        }
        if let Some(hud) = app_handle.get_webview_window(HUD_LABEL) {
            if let Ok(hh) = hud.hwnd() {
                let hud_w = ((640.0 * monitor.scale_x()).round() as i32).clamp(360, (monitor.width - 24).max(360));
                let hud_h = (54.0 * monitor.scale_y()).round() as i32;
                let hud_x = monitor.left + (monitor.width - hud_w) / 2;
                let hud_y = monitor.top + (12.0 * monitor.scale_y()).round() as i32;
                computer::position_hud_window(hh.0 as isize, hud_x, hud_y, hud_w, hud_h, overlay_hwnd);
            }
        }
    });
}

fn sync_hud_windows(app: &AppHandle, state: &ControlOverlayState, payload: &ControlOverlayPayload) {
    let app_handle = app.clone();
    if payload.active {
        let (cx, cy) = computer::sample_hardware_state()
            .map(|(x, y, _, _)| (x, y))
            .unwrap_or((0, 0));
        let _ = app.run_on_main_thread(move || {
            apply_hud_window_styles(&app_handle);
            if let Some(overlay) = app_handle.get_webview_window(OVERLAY_LABEL) {
                let _ = overlay.show();
                let _ = overlay.set_always_on_top(true);
            }
            if let Some(hud) = app_handle.get_webview_window(HUD_LABEL) {
                let _ = hud.show();
                let _ = hud.set_always_on_top(true);
            }
            apply_hud_window_styles(&app_handle);
        });
        position_windows_for_cursor(app, state, cx, cy, true);
    } else {
        *state.last_monitor_rect.lock().unwrap() = None;
        let _ = app.run_on_main_thread(move || {
            if let Some(hud) = app_handle.get_webview_window(HUD_LABEL) {
                let _ = hud.hide();
            }
            if let Some(overlay) = app_handle.get_webview_window(OVERLAY_LABEL) {
                let _ = overlay.hide();
            }
        });
    }
}

fn resolve_pending_assist(state: &ControlOverlayState, request_id: Option<String>, approved: bool) {
    let Some(req_id) = request_id else { return };
    if let Ok(guard) = state.approvals.lock() {
        if let Some(approvals) = guard.as_ref() {
            let decision = if approved {
                ApprovalDecision::once(true)
            } else {
                ApprovalDecision::deny()
            };
            approvals.resolve(&req_id, decision);
        }
    }
}

/// 紧急急停：毫秒级释放按下修饰键/鼠标键、直接取消活跃 Run、拒绝待决协助审批并隐藏双窗 HUD
pub fn emergency_stop(app: &AppHandle, state: &ControlOverlayState) {
    let (snap, pending_req) = computer::trigger_emergency_stop_now();
    computer::restore_system_cursor();
    resolve_pending_assist(state, pending_req, false);
    if let Ok(guard) = state.runs.lock() {
        if let Some(runs) = guard.as_ref() {
            runs.cancel_all();
        }
    }
    let payload = ControlOverlayPayload::from_gate(&snap);
    if state.replace(payload.clone()) {
        publish(app, &payload);
        sync_hud_windows(app, state, &payload);
    }
    let _ = app.emit(EMERGENCY_STOP_EVENT, ());
}

pub fn resume_control(app: &AppHandle, state: &ControlOverlayState) {
    let (snap, pending_req) = state.gate.resume();
    resolve_pending_assist(state, pending_req, true);
    let payload = ControlOverlayPayload::from_gate(&snap);
    sync_system_cursor(&payload);
    if state.replace(payload.clone()) {
        publish(app, &payload);
        sync_hud_windows(app, state, &payload);
    }
}

fn start_tracking(app: AppHandle) {
    if app
        .state::<ControlOverlayState>()
        .tracking
        .swap(true, Ordering::SeqCst)
    {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let mut last_cursor: Option<(i32, i32)> = None;
        let mut ticks_since_emit: u32 = 0;
        let mut takeover = TakeoverDetector::default();
        loop {
            tokio::time::sleep(TRACK_INTERVAL).await;
            let state = app.state::<ControlOverlayState>();
            let gate_snap = state.gate.snapshot();
            if !gate_snap.active {
                break;
            }
            let Some((cx, cy, mouse_down, hotkeys)) = computer::sample_hardware_state() else {
                break;
            };
            let synthetic = computer::synthetic_input_active();
            let qe_shortcut = quick_entry_shortcut(&app);

            // 第一层：全局硬急停 / 暂停恢复热键（避让 Quick Entry）
            if let Some(action) = computer::detect_global_control_hotkey(
                hotkeys,
                synthetic,
                gate_snap.paused,
                qe_shortcut.as_deref(),
            ) {
                match action {
                    GlobalControlHotkey::EmergencyStop => {
                        emergency_stop(&app, &state);
                        break;
                    }
                    GlobalControlHotkey::Resume => {
                        takeover.reset();
                        resume_control(&app, &state);
                        continue;
                    }
                }
            }

            // 第二层：20ms 物理鼠标接管自动暂停（利用 INPUT_GUARD 过滤 AI 注入移动）
            if takeover.poll(cx, cy, mouse_down, synthetic, gate_snap.paused) {
                state.gate.trigger_takeover();
                last_cursor = None;
                continue;
            }

            if gate_snap.paused {
                last_cursor = None;
                continue;
            }

            let Some(overlay) = app.get_webview_window(OVERLAY_LABEL) else {
                break;
            };
            if let Some((monitor, logical)) = computer::cursor_to_logical_monitor(cx, cy) {
                position_windows_for_cursor(&app, &state, cx, cy, false);
                ticks_since_emit += 1;
                if last_cursor != Some((cx, cy)) || ticks_since_emit >= CURSOR_RESEND_TICKS {
                    last_cursor = Some((cx, cy));
                    ticks_since_emit = 0;
                    let _ = overlay.emit(
                        CURSOR_EVENT,
                        CursorPosition {
                            x: (cx - monitor.left) as f64,
                            y: (cy - monitor.top) as f64,
                            logical_x: logical.local_x,
                            logical_y: logical.local_y,
                        },
                    );
                }
            }
        }
        let state = app.state::<ControlOverlayState>();
        state.tracking.store(false, Ordering::SeqCst);
        if state.gate.snapshot().active {
            start_tracking(app.clone());
        }
    });
}

/// 显示遮罩与悬浮控制条；paused 为 true 时代表正在等待审批，系统光标保留给用户
#[tauri::command]
pub fn show_control_overlay(
    app: AppHandle,
    state: State<ControlOverlayState>,
    paused: bool,
) -> Result<(), String> {
    let snap = state.gate.set_overlay_presence(true, paused);
    let payload = ControlOverlayPayload::from_gate(&snap);
    sync_system_cursor(&payload);
    if state.replace(payload.clone()) {
        publish(&app, &payload);
        sync_hud_windows(&app, &state, &payload);
    }
    start_tracking(app);
    Ok(())
}

#[tauri::command]
pub fn hide_control_overlay(app: AppHandle, state: State<ControlOverlayState>) -> Result<(), String> {
    let snap = state.gate.set_overlay_presence(false, false);
    computer::restore_system_cursor();
    let payload = ControlOverlayPayload::from_gate(&snap);
    if state.replace(payload.clone()) {
        publish(&app, &payload);
        sync_hud_windows(&app, &state, &payload);
    }
    Ok(())
}

#[tauri::command]
pub fn get_control_overlay_state(state: State<ControlOverlayState>) -> ControlOverlayPayload {
    state.current()
}

#[tauri::command]
pub fn control_hud_emergency_stop(app: AppHandle, state: State<ControlOverlayState>) -> Result<(), String> {
    emergency_stop(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn control_hud_resume(app: AppHandle, state: State<ControlOverlayState>) -> Result<(), String> {
    resume_control(&app, &state);
    Ok(())
}

#[tauri::command]
pub fn control_hud_abort(app: AppHandle, state: State<ControlOverlayState>) -> Result<(), String> {
    emergency_stop(&app, &state);
    Ok(())
}

/// 切换中风险常规交互审批策略：「每步确认（默认安全档）」 <-> 「本次控制会话自动放行」
#[tauri::command]
pub fn toggle_computer_control_session_auto(
    app: AppHandle,
    state: State<ControlOverlayState>,
    enabled: bool,
) -> Result<bool, String> {
    let conv_id = state.gate.snapshot().active_conversation_id;
    if let Ok(guard) = state.approvals.lock() {
        if let Some(approvals) = guard.as_ref() {
            if enabled {
                approvals.remember_session(
                    conv_id.as_deref(),
                    computer::risk::DESKTOP_MEDIUM_AUTO_KEY,
                )?;
            } else {
                approvals.forget_session(
                    conv_id.as_deref(),
                    computer::risk::DESKTOP_MEDIUM_AUTO_KEY,
                );
            }
        }
    }
    let snap = state.gate.set_session_auto_approve(enabled);
    let payload = ControlOverlayPayload::from_gate(&snap);
    if state.replace(payload.clone()) {
        publish(&app, &payload);
    }
    Ok(enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_reports_only_real_changes() {
        let state = ControlOverlayState::default();
        let running = ControlOverlayPayload {
            active: true,
            paused: false,
            status: ControlHudStatus::Running,
            action_summary: "正在点击保存".to_string(),
            ..Default::default()
        };
        assert!(state.replace(running.clone()));
        assert!(!state.replace(running));
        assert!(state.current().active);
        assert!(state.replace(ControlOverlayPayload {
            active: true,
            paused: true,
            status: ControlHudStatus::PausedTakeover,
            pause_reason: Some("takeover".to_string()),
            ..Default::default()
        }));
        assert!(state.replace(ControlOverlayPayload::default()));
        assert!(!state.current().active);
    }
}
