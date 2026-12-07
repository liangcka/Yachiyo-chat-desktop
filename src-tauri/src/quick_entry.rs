use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{
    AppHandle, Emitter, EventTarget, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

pub const WINDOW: &str = "quick_entry";
const DEFAULT_SHORTCUT: &str = "Alt+Space";
const SUBMIT_EVENT: &str = "quick-entry-submit";
const FOCUS_EVENT: &str = "quick-entry-focus";
const MAX_PROMPT_BYTES: usize = 96 * 1024;

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub enabled: bool,
    pub shortcut: String,
    pub clipboard: bool,
    pub window_title: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: true,
            shortcut: DEFAULT_SHORTCUT.into(),
            clipboard: false,
            window_title: false,
        }
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Context {
    clipboard: Option<String>,
    window_title: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    preferences: Preferences,
    active_shortcut: Option<String>,
    issue: Option<&'static str>,
    context_supported: bool,
}

struct Submission {
    id: u32,
    prompt: Option<String>,
    result: tokio::sync::oneshot::Sender<bool>,
}

#[derive(Default)]
struct WindowState {
    preferences: Preferences,
    registered: Option<(Shortcut, String)>,
    issue: Option<&'static str>,
    plugin_ready: bool,
    context: Context,
    context_revision: u32,
    #[cfg(windows)]
    clipboard_reading: bool,
    next_id: u32,
    submission: Option<Submission>,
}

#[derive(Default)]
pub struct QuickEntry(Mutex<WindowState>);

impl WindowState {
    fn status(&self) -> Status {
        Status {
            preferences: self.preferences.clone(),
            active_shortcut: self.registered.as_ref().map(|(_, label)| label.clone()),
            issue: self.issue,
            context_supported: cfg!(windows),
        }
    }

    fn apply(&mut self, app: &AppHandle) {
        self.issue = None;
        if !self.plugin_ready {
            self.issue = self.preferences.enabled.then_some("unavailable");
            return;
        }
        let desired = self
            .preferences
            .enabled
            .then(|| parse_shortcut(&self.preferences.shortcut));
        let next = match desired.transpose() {
            Ok(next) => next,
            Err(()) => {
                self.issue = Some("invalid");
                return;
            }
        };
        let previous = self.registered.as_ref().map(|(key, _)| *key);
        if previous == next {
            if let Some((_, label)) = &mut self.registered {
                label.clone_from(&self.preferences.shortcut);
            }
            return;
        }

        let shortcuts = app.global_shortcut();
        if let Some(key) = next {
            if shortcuts.register(key).is_err() {
                self.issue = Some("conflict");
                log::warn!(target: "yachiyo_diagnostics", "quick_entry.shortcut_registration_failed");
                return;
            }
        }
        if let Some(key) = previous {
            if shortcuts.unregister(key).is_err() {
                if let Some(key) = next {
                    let _ = shortcuts.unregister(key);
                }
                self.issue = Some("unavailable");
                return;
            }
        }
        self.registered = next.map(|key| (key, self.preferences.shortcut.clone()));
    }
}

fn parse_shortcut(value: &str) -> Result<Shortcut, ()> {
    let shortcut: Shortcut = value.parse().map_err(|_| ())?;
    let registration_modifiers = Modifiers::ALT | Modifiers::CONTROL | Modifiers::SUPER;
    if value.len() > 80 || !shortcut.mods.intersects(registration_modifiers) {
        return Err(());
    }
    Ok(shortcut)
}

fn preferences_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("quick-entry.json"))
        .map_err(|_| "storage".into())
}

pub fn setup(app: &AppHandle) {
    let state = app.state::<QuickEntry>();
    let preferences = preferences_path(app)
        .ok()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let window_ready =
        WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("quick-entry.html".into()))
            .title("Yachiyo Quick Entry")
            .inner_size(640.0, 216.0)
            .center()
            .resizable(false)
            .decorations(false)
            .transparent(cfg!(not(target_os = "macos")))
            .always_on_top(true)
            .skip_taskbar(true)
            .visible(false)
            .focused(false)
            .build()
            .is_ok();
    let plugin_ready = window_ready
        && app
            .plugin(
                tauri_plugin_global_shortcut::Builder::new()
                    .with_handler(|app, shortcut, event| {
                        if event.state == ShortcutState::Pressed {
                            let handle = app.clone();
                            let shortcut = *shortcut;
                            let _ = app.run_on_main_thread(move || {
                                let state = handle.state::<QuickEntry>();
                                let active = {
                                    let current = state.0.lock().unwrap();
                                    current.preferences.enabled
                                        && current
                                            .registered
                                            .as_ref()
                                            .is_some_and(|(key, _)| *key == shortcut)
                                };
                                if active {
                                    let _ = toggle(&handle);
                                }
                            });
                        }
                    })
                    .build(),
            )
            .is_ok();
    let mut current = state.0.lock().unwrap();
    current.preferences = preferences;
    current.plugin_ready = plugin_ready;
    current.apply(app);
}

pub fn window_event(window: &tauri::Window, event: &WindowEvent) {
    if window.label() != WINDOW {
        return;
    }
    match event {
        WindowEvent::CloseRequested { api, .. } => api.prevent_close(),
        WindowEvent::Focused(false) => {}
        _ => return,
    }
    hide(window.app_handle());
}

pub fn toggle(app: &AppHandle) -> Result<(), String> {
    let window = app.get_webview_window(WINDOW).ok_or("unavailable")?;
    if window.is_visible().unwrap_or(false) {
        hide(app);
        return Ok(());
    }
    let state = app.state::<QuickEntry>();
    let preferences = state.0.lock().unwrap().preferences.clone();
    let _ = window.center();
    {
        let mut current = state.0.lock().unwrap();
        current.context_revision = current.context_revision.wrapping_add(1);
        current.context = Context {
            window_title: preferences.window_title.then(foreground_title).flatten(),
            clipboard: None,
        };
    }
    if window.show().and_then(|_| window.set_focus()).is_err() {
        hide(app);
        return Err("unavailable".into());
    }
    let _ = app.emit_to(EventTarget::webview_window(WINDOW), FOCUS_EVENT, ());
    #[cfg(windows)]
    if preferences.clipboard {
        read_clipboard(app);
    }
    Ok(())
}

fn hide(app: &AppHandle) {
    let state = app.state::<QuickEntry>();
    {
        let mut current = state.0.lock().unwrap();
        current.context_revision = current.context_revision.wrapping_add(1);
        current.context = Context::default();
    }
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.hide();
    }
}

#[cfg(not(windows))]
fn foreground_title() -> Option<String> {
    None
}

#[cfg(windows)]
fn read_clipboard(app: &AppHandle) {
    let state = app.state::<QuickEntry>();
    let revision = {
        let mut current = state.0.lock().unwrap();
        if current.clipboard_reading {
            return;
        }
        current.clipboard_reading = true;
        current.context_revision
    };
    let app = app.clone();
    // 延迟渲染的剪贴板数据可能等待来源程序，读取过程独立于窗口事件循环。
    tauri::async_runtime::spawn_blocking(move || {
        let clipboard = clipboard_text();
        let state = app.state::<QuickEntry>();
        {
            let mut current = state.0.lock().unwrap();
            current.clipboard_reading = false;
            if current.context_revision != revision || clipboard.is_none() {
                return;
            }
            current.context.clipboard = clipboard;
        }
        let _ = app.emit_to(EventTarget::webview_window(WINDOW), FOCUS_EVENT, ());
    });
}

#[cfg(windows)]
fn clipboard_text() -> Option<String> {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let data = GetClipboardData(u32::from(CF_UNICODETEXT));
        let value = if data.is_null() {
            None
        } else {
            let count = (GlobalSize(data) / std::mem::size_of::<u16>()).min(8192);
            let ptr = GlobalLock(data).cast::<u16>();
            if ptr.is_null() {
                None
            } else {
                let units = std::slice::from_raw_parts(ptr, count);
                let end = units.iter().position(|&c| c == 0).unwrap_or(units.len());
                let text = String::from_utf16_lossy(&units[..end]);
                GlobalUnlock(data);
                (!text.trim().is_empty()).then_some(text)
            }
        };
        CloseClipboard();
        value
    }
}

pub fn active_shortcut_label(app: &AppHandle) -> Option<String> {
    let state = app.state::<QuickEntry>();
    let current = state.0.lock().ok()?;
    if !current.preferences.enabled {
        return None;
    }
    current
        .registered
        .as_ref()
        .map(|(_, label)| label.clone())
        .or_else(|| Some(current.preferences.shortcut.clone()))
}

#[cfg(windows)]
fn foreground_title() -> Option<String> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut process_id = 0;
        GetWindowThreadProcessId(hwnd, &mut process_id);
        if process_id == std::process::id() {
            return None;
        }
        let mut units = [0u16; 513];
        let len = GetWindowTextW(hwnd, units.as_mut_ptr(), units.len() as i32);
        (len > 0).then(|| String::from_utf16_lossy(&units[..len as usize]))
    }
}

#[tauri::command]
pub fn get_quick_entry_status(app: AppHandle) -> Status {
    app.state::<QuickEntry>().0.lock().unwrap().status()
}

#[tauri::command]
pub fn set_quick_entry_preferences(
    app: AppHandle,
    mut preferences: Preferences,
) -> Result<Status, String> {
    use std::io::Write;
    preferences.shortcut = preferences.shortcut.trim().to_owned();
    parse_shortcut(&preferences.shortcut).map_err(|_| "invalid")?;
    let path = preferences_path(&app)?;
    let dir = path.parent().ok_or("storage")?;
    let state = app.state::<QuickEntry>();
    let mut current = state.0.lock().unwrap();
    let save = || -> Result<(), Box<dyn std::error::Error>> {
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&serde_json::to_vec(&preferences)?)?;
        file.as_file().sync_all()?;
        file.persist(&path)?;
        Ok(())
    };
    save().map_err(|_| "storage")?;
    current.preferences = preferences;
    current.apply(&app);
    Ok(current.status())
}

#[tauri::command]
pub fn open_quick_entry(app: AppHandle) -> Result<(), String> {
    toggle(&app)
}

#[tauri::command]
pub fn get_quick_entry_context(window: WebviewWindow) -> Result<Context, String> {
    if window.label() != WINDOW {
        return Err("unavailable".into());
    }
    Ok(window
        .state::<QuickEntry>()
        .0
        .lock()
        .unwrap()
        .context
        .clone())
}

#[tauri::command]
pub fn hide_quick_entry(window: WebviewWindow) -> Result<(), String> {
    if window.label() != WINDOW {
        return Err("unavailable".into());
    }
    hide(window.app_handle());
    Ok(())
}

#[tauri::command]
pub async fn submit_quick_entry(window: WebviewWindow, prompt: String) -> Result<(), String> {
    if window.label() != WINDOW || prompt.trim().is_empty() || prompt.len() > MAX_PROMPT_BYTES {
        return Err("invalid".into());
    }
    let app = window.app_handle();
    let main = app.get_webview_window("main").ok_or("unavailable")?;
    let state = app.state::<QuickEntry>();
    let (result, receiver) = tokio::sync::oneshot::channel();
    let id = {
        let mut current = state.0.lock().unwrap();
        if current.submission.is_some() {
            return Err("busy".into());
        }
        current.next_id = current.next_id.wrapping_add(1);
        let id = current.next_id;
        current.submission = Some(Submission {
            id,
            prompt: Some(prompt),
            result,
        });
        id
    };
    let accepted = if app
        .emit_to(EventTarget::webview_window("main"), SUBMIT_EVENT, id)
        .is_ok()
    {
        matches!(
            tokio::time::timeout(std::time::Duration::from_secs(2), receiver).await,
            Ok(Ok(true))
        )
    } else {
        false
    };
    let mut current = state.0.lock().unwrap();
    if current
        .submission
        .as_ref()
        .is_some_and(|item| item.id == id)
    {
        current.submission = None;
    }
    drop(current);
    if !accepted {
        return Err("busy".into());
    }
    let _ = main.show();
    let _ = main.unminimize();
    let _ = main.set_focus();
    hide(app);
    Ok(())
}

#[tauri::command]
pub fn take_quick_entry(window: WebviewWindow, id: u32) -> Option<String> {
    if window.label() != "main" {
        return None;
    }
    let state = window.state::<QuickEntry>();
    let mut current = state.0.lock().unwrap();
    current
        .submission
        .as_mut()
        .filter(|item| item.id == id)?
        .prompt
        .take()
}

#[tauri::command]
pub fn finish_quick_entry(window: WebviewWindow, id: u32, accepted: bool) {
    if window.label() != "main" {
        return;
    }
    let state = window.state::<QuickEntry>();
    let mut current = state.0.lock().unwrap();
    if current
        .submission
        .as_ref()
        .is_some_and(|item| item.id == id && item.prompt.is_none())
    {
        if let Some(item) = current.submission.take() {
            let _ = item.result.send(accepted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_an_explicit_global_modifier() {
        assert!(parse_shortcut(DEFAULT_SHORTCUT).is_ok());
        assert!(parse_shortcut("Ctrl+Shift+K").is_ok());
        assert!(parse_shortcut("K").is_err());
        assert!(parse_shortcut("Shift+K").is_err());
        assert!(parse_shortcut("Ctrl+").is_err());
    }
}
