//! 任务结束或等待审批时的系统通知。主窗口在前台时不发送；点击通知会唤回主窗口，
//! 并让界面打开对应的对话。

use crate::main_window;
use tauri::{AppHandle, Emitter, EventTarget, Manager, UserAttentionType};
use tauri_plugin_notification::NotificationExt;

const OPENED: &str = "run-notice-opened";
const CONVERSATION: &str = "conversation";

pub fn setup(app: &AppHandle) -> tauri_plugin_notification::Result<()> {
    let handle = app.clone();
    app.notification().on_action(move |action| {
        let conversation = action.notification().and_then(|notice| notice.extra().get(CONVERSATION)?.as_str());
        if let (Some(id), true) = (conversation, main_window::show(&handle)) {
            let _ = handle.emit_to(EventTarget::webview_window(main_window::LABEL), OPENED, id);
        }
    })
}

/// urgent 表示任务停下来等用户决定，任务栏图标持续闪烁到窗口回到前台
#[tauri::command]
pub fn notify_run(app: AppHandle, title: String, body: String, conversation_id: String, urgent: bool) -> Result<(), String> {
    // 对话和应用内提示已经看得到
    if main_window::in_foreground(&app) {
        return Ok(());
    }
    if let Some(window) = app.get_webview_window(main_window::LABEL) {
        let attention = if urgent { UserAttentionType::Critical } else { UserAttentionType::Informational };
        let _ = window.request_user_attention(Some(attention));
    }
    app.notification()
        .builder()
        .title(title)
        .body(body)
        .extra(CONVERSATION, conversation_id)
        .show()
        .map_err(|error| error.to_string())
}
