//! 主窗口的唤回与退出。托盘、重复启动与快速提问都从这里把主窗口带到前面。界面在有未保存的
//! 文件或正在运行的任务时打开守卫，此后无论从标题栏、Alt+F4、任务栏还是托盘退出，都先交给
//! 界面询问；没有需要确认的内容时直接退出。

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State, Window, WindowEvent};
#[cfg(windows)]
use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

pub const LABEL: &str = "main";
const EXIT_REQUESTED: &str = "exit-requested";
/// 界面这么久没有回应就当作已经卡死，再次请求时直接退出，不能让用户关不掉应用
const UNRESPONSIVE: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Guard {
    active: bool,
    /// 界面尚未回应的退出请求从什么时候开始
    asked: Option<Instant>,
}

#[derive(Default)]
pub struct ExitGuard(Mutex<Guard>);

impl ExitGuard {
    fn lock(&self) -> MutexGuard<'_, Guard> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, active: bool) {
        *self.lock() = Guard { active, asked: None };
    }

    /// 这次退出要不要先问界面
    fn should_ask(&self, now: Instant) -> bool {
        let mut guard = self.lock();
        guard.active && now.duration_since(*guard.asked.get_or_insert(now)) < UNRESPONSIVE
    }
}

/// 界面收到退出请求后会再次调用，表示它仍在响应
#[tauri::command]
pub fn set_exit_guard(guard: State<'_, ExitGuard>, active: bool) {
    guard.set(active);
}

/// 退出并完全关闭桌面端应用（销毁窗口并终止后台进程）；confirmed 表示用户已经在界面上确认
#[tauri::command]
pub fn exit_app(app: AppHandle, confirmed: Option<bool>) {
    if confirmed == Some(true) {
        app.exit(0);
    } else {
        request_exit(&app);
    }
}

pub fn request_exit(app: &AppHandle) {
    let ask = app.state::<ExitGuard>().should_ask(Instant::now());
    if !(ask && show(app) && app.emit_to(LABEL, EXIT_REQUESTED, ()).is_ok()) {
        app.exit(0);
    }
}

/// 把主窗口带到前面；窗口不存在时返回 false
pub fn show(app: &AppHandle) -> bool {
    let Some(window) = app.get_webview_window(LABEL) else {
        return false;
    };
    let _ = window.show();
    // 最小化的窗口必须先还原，否则 set_focus 不起作用
    let _ = window.unminimize();
    let _ = window.set_focus();
    true
}

/// 用户是不是正在看主窗口。网页的 document.hasFocus() 不能作准：应用在后台启动、还没被激活过时，
/// 网页会一直以为自己有焦点，最小化之后也一样
pub fn in_foreground(app: &AppHandle) -> bool {
    app.get_webview_window(LABEL).is_some_and(|window| {
        #[cfg(windows)]
        let foreground = window.hwnd().is_ok_and(|handle| handle.0 == unsafe { GetForegroundWindow() });
        #[cfg(not(windows))]
        let foreground = window.is_focused().unwrap_or(false);
        foreground
    })
}

pub fn window_event(window: &Window, event: &WindowEvent) {
    // 托盘只能唤回已有的主窗口。只销毁窗口会留下一个再也打不开界面的后台进程，所以关闭它就是退出
    if let (LABEL, WindowEvent::CloseRequested { api, .. }) = (window.label(), event) {
        api.prevent_close();
        request_exit(window.app_handle());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_only_while_guarded_and_never_traps_the_user() {
        let guard = ExitGuard::default();
        let start = Instant::now();
        assert!(!guard.should_ask(start));

        guard.set(true);
        assert!(guard.should_ask(start));
        // 连点两下关闭不算没有回应
        assert!(guard.should_ask(start + Duration::from_millis(300)));
        assert!(!guard.should_ask(start + UNRESPONSIVE));

        // 界面回应过的请求不再计时
        guard.set(true);
        assert!(guard.should_ask(start + UNRESPONSIVE));

        guard.set(false);
        assert!(!guard.should_ask(start));
    }
}
