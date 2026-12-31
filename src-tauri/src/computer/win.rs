//! Win32 执行层：
//! - 强制 Per-Monitor V2 DPI Awareness 与多屏显示器枚举；
//! - 基于 `CaptureMapping` / `VirtualScreenBounds` 的 `MOUSEEVENTF_VIRTUALDESK` 绝对输入；
//! - Z 序穿透自窗口隔离校验（`is_own_window` & `ensure_point_not_self`）；
//! - `look` 集成 UIA+SoM（500ms 硬超时静默降级为纯视觉）；
//! - 剪贴板快照备份 → `CF_UNICODETEXT` → `Ctrl+V`/`Shift+Insert` → 序列号校验无损还原的安全 `type_text`。

use super::input::{plan_text, Key, TypeUnit};
use super::uia::{self, SomCollectionOutcome, SomCollectRequest};
use super::vision::{
    self, CaptureMapping, CaptureSnapshot, DisplayMonitorInfo, ScreenRect, VirtualScreenBounds,
};
use super::{
    bmp, emergency_stop_requested, hold_input_guard, mark_mouse_button_held, set_input_guard_margin,
    take_active_mouse_button, Action, AppMode, HotkeySnapshot, MouseButton, ResolvedPoint,
    ScrollDirection, TypeMode, EMERGENCY_ABORTED_PREFIX, HUD_WINDOW_TITLE, OVERLAY_WINDOW_TITLE,
    UIPI_BLOCKED_PREFIX,
};
use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::core::BOOL;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, GlobalFree, ERROR_ACCESS_DENIED, HANDLE, HWND, LPARAM, POINT, RECT,
};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject,
    EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, ReleaseDC, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HDC, HMONITOR, MONITORINFO, SRCCOPY,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows_sys::Win32::System::Ole::{
    CF_DIB, CF_DIBV5, CF_HDROP, CF_LOCALE, CF_OEMTEXT, CF_TEXT, CF_UNICODETEXT,
};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwareness, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI, PROCESS_PER_MONITOR_DPI_AWARE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS,
    VK_BACK, VK_CONTROL, VK_ESCAPE, VK_INSERT, VK_LBUTTON, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SHIFT,
    VK_SPACE,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateCursor, EnumWindows, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, PostMessageW, SetCursorPos, SetForegroundWindow,
    SetSystemCursor, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindowAsync,
    SystemParametersInfoW, WindowFromPoint, GA_ROOT, GA_ROOTOWNER, GWL_EXSTYLE, HWND_TOPMOST,
    MONITORINFOF_PRIMARY, OCR_APPSTARTING, OCR_CROSS, OCR_HAND, OCR_IBEAM, OCR_NO, OCR_NORMAL,
    OCR_SIZEALL, OCR_SIZENESW, OCR_SIZENS, OCR_SIZENWSE, OCR_SIZEWE, OCR_UP, OCR_WAIT,
    SM_CXSCREEN, SM_CXVIRTUALSCREEN, SM_CYSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN, SPI_SETCURSORS, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOWNORMAL,
    SYSTEM_CURSOR_ID, WDA_EXCLUDEFROMCAPTURE, WHEEL_DELTA, WM_CLOSE, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
};

const MAX_LISTED_WINDOWS: usize = 40;
const MAX_SCREEN_UIA_WINDOWS: usize = 6;
/// 启动应用后等待新窗口出现的上限；多数应用 1—3 秒内出窗，慢的启动器也足够
const LAUNCH_WAIT: Duration = Duration::from_secs(10);
const LAUNCH_POLL: Duration = Duration::from_millis(200);
/// 新窗口出现后再等一小会儿，让它完成首帧绘制与控件树构建，inspect 才读得到元素
const LAUNCH_SETTLE: Duration = Duration::from_millis(400);

const CLIPBOARD_OPEN_RETRIES: usize = 10;
const CLIPBOARD_OPEN_RETRY_INTERVAL: Duration = Duration::from_millis(15);
const CLIPBOARD_RESTORE_DELAY: Duration = Duration::from_millis(160);
const DRAG_INTERPOLATION_STEPS: i32 = 10;

static DPI_AWARE_ONCE: Once = Once::new();

/// 确保进程以 Per-Monitor V2 DPI Awareness 运行，使虚拟桌面、窗口矩形与光标位置均以物理像素对齐
pub fn ensure_per_monitor_dpi_aware() {
    DPI_AWARE_ONCE.call_once(|| unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == 0 {
            let _ = SetProcessDpiAwareness(PROCESS_PER_MONITOR_DPI_AWARE);
        }
    });
}

/// 需要替换为空白的标准系统光标（箭头、文本、手形、等待、缩放等），覆盖鼠标可能显示的全部形态
const SYSTEM_CURSORS: [SYSTEM_CURSOR_ID; 13] = [
    OCR_NORMAL,
    OCR_IBEAM,
    OCR_WAIT,
    OCR_CROSS,
    OCR_UP,
    OCR_SIZENWSE,
    OCR_SIZENESW,
    OCR_SIZEWE,
    OCR_SIZENS,
    OCR_SIZEALL,
    OCR_NO,
    OCR_HAND,
    OCR_APPSTARTING,
];

/// 把所有标准系统光标替换成 32x32 全透明光标（AND 掩码全 1、XOR 掩码全 0）
pub fn hide_system_cursor() {
    let and_mask = [0xFFu8; 32 * 32 / 8];
    let xor_mask = [0u8; 32 * 32 / 8];
    for id in SYSTEM_CURSORS {
        unsafe {
            // SetSystemCursor 会接管并销毁传入的光标句柄，每个 ID 都要单独创建一份
            let blank = CreateCursor(
                null_mut(),
                0,
                0,
                32,
                32,
                and_mask.as_ptr() as *const c_void,
                xor_mask.as_ptr() as *const c_void,
            );
            if !blank.is_null() {
                SetSystemCursor(blank, id);
            }
        }
    }
}

/// 从注册表重新加载用户的光标方案，撤销 hide_system_cursor 的替换
pub fn reload_system_cursors() {
    unsafe { SystemParametersInfoW(SPI_SETCURSORS, 0, null_mut(), 0) };
}

fn key_is_down(vk: u16) -> bool {
    (unsafe { GetAsyncKeyState(vk as i32) } as u16) & 0x8000 != 0
}

pub fn escape_key_down() -> bool {
    key_is_down(VK_ESCAPE)
}

/// 20ms 轮询专用硬件采样：读取物理光标位置、物理鼠标按键状态与急停/恢复组合键状态
pub fn sample_hardware_state() -> (i32, i32, bool, HotkeySnapshot) {
    ensure_per_monitor_dpi_aware();
    let (x, y) = cursor_position();
    let mouse_down = key_is_down(VK_LBUTTON) || key_is_down(VK_RBUTTON) || key_is_down(VK_MBUTTON);
    let hotkeys = HotkeySnapshot {
        escape: key_is_down(VK_ESCAPE),
        ctrl: key_is_down(VK_CONTROL) || key_is_down(VK_LCONTROL) || key_is_down(VK_RCONTROL),
        shift: key_is_down(VK_SHIFT) || key_is_down(VK_LSHIFT) || key_is_down(VK_RSHIFT),
        alt: key_is_down(VK_MENU) || key_is_down(VK_LMENU) || key_is_down(VK_RMENU),
        backspace: key_is_down(VK_BACK),
        space: key_is_down(VK_SPACE),
    };
    (x, y, mouse_down, hotkeys)
}

/// 急停或中止时主动释放可能仍处于按下状态的修饰键与鼠标键，防止系统键盘/鼠标逻辑状态卡死
pub fn release_pressed_inputs() {
    let candidates = [
        Key { vk: VK_LCONTROL, extended: false },
        Key { vk: VK_RCONTROL, extended: false },
        Key { vk: VK_LSHIFT, extended: false },
        Key { vk: VK_RSHIFT, extended: false },
        Key { vk: VK_LMENU, extended: false },
        Key { vk: VK_RMENU, extended: false },
        Key { vk: VK_LWIN, extended: true },
        Key { vk: VK_RWIN, extended: true },
    ];
    let mut inputs: Vec<INPUT> = candidates
        .into_iter()
        .filter(|k| key_is_down(k.vk))
        .map(|k| key_input(k, true))
        .collect();

    // 对通用修饰键始终补发一次 KEYUP，清理注入队列中尚未消散的按键锁存
    for k in [
        Key { vk: VK_CONTROL, extended: false },
        Key { vk: VK_SHIFT, extended: false },
        Key { vk: VK_MENU, extended: false },
    ] {
        inputs.push(key_input(k, true));
    }

    for (vk, up_flag) in [
        (VK_LBUTTON, MOUSEEVENTF_LEFTUP),
        (VK_RBUTTON, MOUSEEVENTF_RIGHTUP),
        (VK_MBUTTON, MOUSEEVENTF_MIDDLEUP),
    ] {
        if key_is_down(vk) || take_active_mouse_button(vk) {
            inputs.push(mouse_input(up_flag));
        }
    }

    if !inputs.is_empty() {
        let _ = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    }
}

/// 对 HUD / 遮罩窗口施加 `WDA_EXCLUDEFROMCAPTURE`（截屏隐身）与无焦点/鼠标穿透样式
pub fn configure_hud_window(hwnd_raw: isize, click_through: bool) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    unsafe {
        let hwnd = hwnd_raw as HWND;
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        ex |= WS_EX_NOACTIVATE;
        if click_through {
            ex |= WS_EX_TRANSPARENT | WS_EX_LAYERED;
        } else {
            ex &= !WS_EX_TRANSPARENT;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0
    }
}

/// 精确定位 HUD / 遮罩窗口到目标显示器的物理矩形，保持置顶且绝不抢占当前输入焦点
pub fn position_hud_window(
    hwnd_raw: isize,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    topmost_above: Option<isize>,
) {
    if hwnd_raw == 0 {
        return;
    }
    ensure_per_monitor_dpi_aware();
    let hwnd = hwnd_raw as HWND;
    let insert_after = match topmost_above {
        Some(other) if other != 0 => HWND_TOPMOST,
        _ => HWND_TOPMOST,
    };
    let _ = topmost_above;
    unsafe {
        SetWindowPos(
            hwnd,
            insert_after,
            left,
            top,
            width.max(1),
            height.max(1),
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
}

pub fn perform(action: Action, cancelled: Option<&std::sync::atomic::AtomicBool>) -> Result<String, String> {
    ensure_per_monitor_dpi_aware();
    match action {
        Action::App { name, mode } => app(&name, mode, &|| {
            cancelled.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed))
        }),
        Action::Click { target, button, clicks } => click(target, button, clicks),
        Action::Move { target } => move_cursor(target),
        Action::Scroll { target, direction, amount } => scroll(target, direction, amount),
        Action::Drag { from, to, button } => drag(from, to, button),
        Action::Type { target, text, mode } => type_text(target, &text, mode),
        Action::Shortcut { label, keys } => shortcut(&label, &keys),
        Action::Wait { .. } => Ok("等待完成".to_string()),
        Action::Screenshot => screenshot(),
        Action::Look { window } => look(window),
        Action::Snapshot => Ok(snapshot()),
        Action::Inspect { query } => inspect(query.as_deref()),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct WindowInfo {
    hwnd: HWND,
    pid: u32,
    title: String,
    exe: String,
    rect: RECT,
    minimized: bool,
}

fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

fn window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

fn process_exe(pid: u32) -> String {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return String::new();
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit(['\\', '/']).next().unwrap_or_default().to_string()
    }
}

unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam as *mut Vec<HWND>);
    list.push(hwnd);
    1
}

/// 枚举全部可见顶层窗口（按 Z 序）
fn enum_visible_top_hwnds() -> Vec<HWND> {
    let mut handles: Vec<HWND> = Vec::new();
    unsafe { EnumWindows(Some(collect_window), &mut handles as *mut Vec<HWND> as LPARAM) };
    handles
        .into_iter()
        .filter(|&hwnd| unsafe { IsWindowVisible(hwnd) } != 0)
        .collect()
}

#[derive(Debug, Clone)]
pub struct WindowRuntimeMeta {
    pub title: String,
    pub exe: String,
    pub class_name: String,
    pub elevated: bool,
}

fn current_process_elevated() -> bool {
    static SELF_ELEVATED: OnceLock<bool> = OnceLock::new();
    *SELF_ELEVATED.get_or_init(|| unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut c_void,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    })
}

/// 检测目标窗口是否因高权限（UIPI）导致当前非提权进程无法注入键鼠事件
pub fn is_window_elevated_blocked(hwnd: HWND) -> bool {
    if hwnd.is_null() || current_process_elevated() {
        return false;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let target = if root.is_null() { hwnd } else { root };
    let pid = window_pid(target);
    if pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return false;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(handle, TOKEN_QUERY, &mut token) == 0 {
            let err = GetLastError();
            CloseHandle(handle);
            return err == ERROR_ACCESS_DENIED;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut c_void,
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        CloseHandle(handle);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

fn read_window_runtime_meta(hwnd: HWND) -> Option<WindowRuntimeMeta> {
    if hwnd.is_null() {
        return None;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let target = if root.is_null() { hwnd } else { root };
    let pid = window_pid(target);
    Some(WindowRuntimeMeta {
        title: window_title(target),
        exe: process_exe(pid),
        class_name: window_class(target),
        elevated: is_window_elevated_blocked(target),
    })
}

pub fn foreground_window_meta() -> Option<WindowRuntimeMeta> {
    let hwnd = unsafe { GetForegroundWindow() };
    read_window_runtime_meta(hwnd)
}

pub fn point_window_meta(x: i32, y: i32) -> Option<WindowRuntimeMeta> {
    let hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    read_window_runtime_meta(hwnd)
}

fn ensure_target_not_uipi_blocked(hwnd: HWND) -> Result<(), String> {
    if is_window_elevated_blocked(hwnd) {
        let title = window_title(hwnd);
        let name = if title.trim().is_empty() {
            "目标管理员窗口".to_string()
        } else {
            format!("「{}」", title)
        };
        return Err(format!(
            "{UIPI_BLOCKED_PREFIX}{name} 正以管理员/高完整性权限运行，受 Windows UIPI 隔离限制无法注入键鼠操作"
        ));
    }
    Ok(())
}

/// 可见且有标题的顶层窗口，按 Z 序（前台在前）；排除遮罩、控制条与桌面本身
fn list_windows() -> Vec<WindowInfo> {
    enum_visible_top_hwnds()
        .into_iter()
        .filter_map(|hwnd| {
            let title = window_title(hwnd);
            if title.trim().is_empty()
                || title == OVERLAY_WINDOW_TITLE
                || title == HUD_WINDOW_TITLE
                || title == "Program Manager"
            {
                return None;
            }
            let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            unsafe { GetWindowRect(hwnd, &mut rect) };
            let pid = window_pid(hwnd);
            Some(WindowInfo {
                hwnd,
                pid,
                title,
                exe: process_exe(pid),
                rect,
                minimized: unsafe { IsIconic(hwnd) } != 0,
            })
        })
        .collect()
}

/// 收集本进程所有可见窗口的句柄与物理矩形（`control_overlay` 全屏透明仅入句柄集不占矩形，`control_hud` 纳入矩形防误点）
fn own_visible_windows() -> (u32, Vec<isize>, Vec<ScreenRect>) {
    let own_pid = unsafe { GetCurrentProcessId() };
    let mut hwnds = Vec::new();
    let mut rects = Vec::new();
    for hwnd in enum_visible_top_hwnds() {
        if window_pid(hwnd) != own_pid {
            continue;
        }
        let title = window_title(hwnd);
        hwnds.push(hwnd as isize);
        if title == OVERLAY_WINDOW_TITLE || unsafe { IsIconic(hwnd) } != 0 {
            continue;
        }
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if unsafe { GetWindowRect(hwnd, &mut rect) } != 0 {
            let sr = ScreenRect {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            };
            if sr.is_valid() {
                rects.push(sr);
            }
        }
    }
    (own_pid, hwnds, rects)
}

/// 先按可执行文件名（忽略 .exe 与大小写）精确匹配，再按标题包含匹配；不匹配八千代自身窗口
fn find_window(query: &str) -> Option<WindowInfo> {
    let needle = query.trim().to_lowercase();
    let stem = |name: &str| name.strip_suffix(".exe").unwrap_or(name).to_string();
    let needle_stem = stem(&needle);
    let own = unsafe { GetCurrentProcessId() };
    let mut windows: Vec<WindowInfo> = list_windows().into_iter().filter(|w| w.pid != own).collect();
    let index = windows
        .iter()
        .position(|w| stem(&w.exe.to_lowercase()) == needle_stem)
        .or_else(|| windows.iter().position(|w| w.title.to_lowercase().contains(&needle)))?;
    Some(windows.swap_remove(index))
}

fn is_transparent_overlay_style(hwnd: HWND) -> bool {
    (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TRANSPARENT) != 0
}

/// 统一隔离本进程全部窗口（含主窗、Quick Entry、全屏边框遮罩与独立 HUD 控制条）
pub fn is_own_window(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let target = if root.is_null() { hwnd } else { root };
    window_pid(target) == unsafe { GetCurrentProcessId() }
}

/// 校验之前截屏绑定的目标窗口句柄是否仍存在、非最小化且非本应用自身
pub fn is_window_active_target(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = hwnd_raw as HWND;
    unsafe { IsWindow(hwnd) != 0 && IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 && !is_own_window(hwnd) }
}

/// 键盘输入发往前台窗口；前台是八千代自身时拒绝，避免模型改写自己的输入框或设置
fn ensure_foreground_not_self() -> Result<(), String> {
    if is_own_window(unsafe { GetForegroundWindow() }) {
        return Err("当前前台窗口是月见八千代自身，请先调用 app（action 为 launch 或 focus）切换到目标应用".to_string());
    }
    Ok(())
}

/// 点击/悬停/拖拽落在八千代自身窗口时拒绝（结合 WindowFromPoint 与 Z 序最顶层穿透检查）；
/// 仅当全屏遮罩确实带有 `WS_EX_TRANSPARENT` 时在 Z 序扫描中放行底层窗口，而实体 `control_hud` 控制条始终被拦截
pub fn ensure_point_not_self(x: i32, y: i32) -> Result<(), String> {
    let hit = unsafe { WindowFromPoint(POINT { x, y }) };
    if is_own_window(hit) {
        return Err(format!("坐标 ({}, {}) 位于月见八千代自身窗口或悬浮控制条上，桌面控制不能操作八千代界面", x, y));
    }
    let own_pid = unsafe { GetCurrentProcessId() };
    for hwnd in enum_visible_top_hwnds() {
        if unsafe { IsIconic(hwnd) } != 0 {
            continue;
        }
        let title = window_title(hwnd);
        if title == OVERLAY_WINDOW_TITLE && is_transparent_overlay_style(hwnd) {
            continue;
        }
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
            continue;
        }
        let sr = ScreenRect {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        };
        if sr.contains(x, y) {
            if window_pid(hwnd) == own_pid {
                return Err(format!("坐标 ({}, {}) 被月见八千代自身窗口覆盖，桌面控制不能操作八千代界面", x, y));
            }
            // 第一个覆盖该点的非透明遮罩可见顶层窗口已是外部窗口，停止检查更下层窗口
            break;
        }
    }
    Ok(())
}

unsafe extern "system" fn collect_monitor(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let list = &mut *(lparam as *mut Vec<DisplayMonitorInfo>);
    let mut info: MONITORINFO = std::mem::zeroed();
    info.cbSize = size_of::<MONITORINFO>() as u32;
    if GetMonitorInfoW(hmonitor, &mut info) != 0 {
        let mut dpi_x = vision::STANDARD_DPI;
        let mut dpi_y = vision::STANDARD_DPI;
        if GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) != 0 {
            dpi_x = vision::STANDARD_DPI;
            dpi_y = vision::STANDARD_DPI;
        }
        let r = info.rcMonitor;
        list.push(DisplayMonitorInfo {
            left: r.left,
            top: r.top,
            width: (r.right - r.left).max(1),
            height: (r.bottom - r.top).max(1),
            dpi_x: dpi_x.max(72),
            dpi_y: dpi_y.max(72),
            is_primary: (info.dwFlags & MONITORINFOF_PRIMARY) != 0,
        });
    }
    1
}

pub fn enumerate_monitors() -> Vec<DisplayMonitorInfo> {
    ensure_per_monitor_dpi_aware();
    let mut monitors = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect_monitor),
            &mut monitors as *mut Vec<DisplayMonitorInfo> as LPARAM,
        );
    }
    monitors
}

pub fn virtual_screen() -> VirtualScreenBounds {
    ensure_per_monitor_dpi_aware();
    unsafe {
        VirtualScreenBounds {
            left: GetSystemMetrics(SM_XVIRTUALSCREEN),
            top: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        }
    }
}

fn cursor_position() -> (i32, i32) {
    let mut point = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut point) };
    (point.x, point.y)
}

fn validate_and_guard_point(x: i32, y: i32) -> Result<(i32, i32), String> {
    let screen = virtual_screen();
    if !screen.contains(x, y) {
        return Err(format!(
            "坐标 ({}, {}) 超出屏幕范围 ({}, {}) - ({}, {})",
            x,
            y,
            screen.left,
            screen.top,
            screen.left + screen.width - 1,
            screen.top + screen.height - 1
        ));
    }
    ensure_point_not_self(x, y)?;
    Ok((x, y))
}

fn send(inputs: &[INPUT]) -> Result<(), String> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        return Err(format!(
            "{UIPI_BLOCKED_PREFIX}输入被系统拦截：目标窗口可能以管理员权限运行，或当前处于锁屏/安全桌面"
        ));
    }
    Ok(())
}

fn keyboard_input(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key_input(key: Key, up: bool) -> INPUT {
    let mut flags = if key.extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    keyboard_input(key.vk, 0, flags)
}

fn mouse_input(flags: MOUSE_EVENT_FLAGS) -> INPUT {
    mouse_input_data(flags, 0)
}

fn mouse_input_data(flags: MOUSE_EVENT_FLAGS, mouse_data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// 三层绝对坐标移动：物理坐标 `(x, y)` → `MOUSEEVENTF_VIRTUALDESK` (0..=65535)
fn mouse_move_absolute(x: i32, y: i32) -> Result<INPUT, String> {
    let screen = virtual_screen();
    let (dx, dy) = screen.to_virtual_desk(x, y)?;
    Ok(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    })
}

fn move_pointer_to(x: i32, y: i32) -> Result<(), String> {
    let abs_move = mouse_move_absolute(x, y)?;
    if unsafe { SetCursorPos(x, y) } == 0 {
        return Err(format!("无法把光标移动到 ({}, {})", x, y));
    }
    // 游戏/部分自绘框依赖原始输入事件，补发一次虚拟桌面绝对移动
    send(&[abs_move])
}

/// 枚举前台窗口的可点击元素；前台是八千代自身时拒绝
fn inspect(query: Option<&str>) -> Result<String, String> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return Err("当前没有前台窗口，请先用 app 启动或切换到目标应用".to_string());
    }
    if is_own_window(hwnd) {
        return Err("当前前台窗口是月见八千代自身，请先用 app（launch 或 focus）切换到目标应用再 inspect".to_string());
    }
    let (own_pid, own_hwnds, own_rects) = own_visible_windows();
    let vs_rect = virtual_screen().as_rect();
    uia::inspect(
        hwnd as isize,
        &window_title(hwnd),
        query,
        vs_rect,
        own_pid,
        own_hwnds,
        own_rects,
    )
}

fn button_flags(button: MouseButton) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS, &'static str) {
    match button {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, "左键"),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, "右键"),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, "中键"),
    }
}

fn click(target: Option<ResolvedPoint>, button: MouseButton, clicks: u32) -> Result<String, String> {
    if emergency_stop_requested() {
        return Err(format!("{EMERGENCY_ABORTED_PREFIX}控制会话已急停中止"));
    }
    let ((x, y), element_hint) = match &target {
        Some(t) => {
            let pt = validate_and_guard_point(t.x, t.y)?;
            (pt, t.element_label.clone())
        }
        None => {
            let (cx, cy) = cursor_position();
            ensure_point_not_self(cx, cy)?;
            ((cx, cy), None)
        }
    };
    let point_hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    ensure_target_not_uipi_blocked(point_hwnd)?;
    // 点击前先识别目标元素，作为"点中了什么"的实时反馈
    let feedback = element_hint.or_else(|| uia::describe_point(x, y));
    let (down, up, label) = button_flags(button);
    hold_input_guard(Duration::from_millis(400 + 120 * clicks as u64));
    if target.is_some() {
        move_pointer_to(x, y)?;
    }
    // 留出悬停时间，部分界面要先收到 mousemove 才会响应点击
    std::thread::sleep(Duration::from_millis(40));
    for index in 0..clicks {
        if emergency_stop_requested() {
            release_pressed_inputs();
            return Err(format!("{EMERGENCY_ABORTED_PREFIX}点击期间触发急停中止"));
        }
        mark_mouse_button_held(button, true);
        send(&[mouse_input(down)])?;
        std::thread::sleep(Duration::from_millis(50));
        let up_res = send(&[mouse_input(up)]);
        mark_mouse_button_held(button, false);
        up_res?;
        if index + 1 < clicks {
            std::thread::sleep(Duration::from_millis(60));
        }
    }
    set_input_guard_margin(Duration::from_millis(100));
    let times = match clicks {
        1 => "单击",
        2 => "双击",
        _ => "三击",
    };
    match feedback {
        Some(target_desc) => Ok(format!("已在 ({}, {}) {}{} → {}", x, y, label, times, target_desc)),
        None => Ok(format!("已在 ({}, {}) {}{}", x, y, label, times)),
    }
}

fn move_cursor(target: ResolvedPoint) -> Result<String, String> {
    if emergency_stop_requested() {
        return Err(format!("{EMERGENCY_ABORTED_PREFIX}控制会话已急停中止"));
    }
    let (x, y) = validate_and_guard_point(target.x, target.y)?;
    hold_input_guard(Duration::from_millis(300));
    move_pointer_to(x, y)?;
    set_input_guard_margin(Duration::from_millis(100));
    let desc = target.element_label.or_else(|| uia::describe_point(x, y));
    match desc {
        Some(d) => Ok(format!("已将光标移动到 ({}, {}) → {}", x, y, d)),
        None => Ok(format!("已将光标移动到 ({}, {})", x, y)),
    }
}

fn scroll(target: Option<ResolvedPoint>, direction: ScrollDirection, amount: u32) -> Result<String, String> {
    if emergency_stop_requested() {
        return Err(format!("{EMERGENCY_ABORTED_PREFIX}控制会话已急停中止"));
    }
    let (x, y) = match &target {
        Some(t) => validate_and_guard_point(t.x, t.y)?,
        None => {
            let (cx, cy) = cursor_position();
            ensure_point_not_self(cx, cy)?;
            (cx, cy)
        }
    };
    let point_hwnd = unsafe { WindowFromPoint(POINT { x, y }) };
    ensure_target_not_uipi_blocked(point_hwnd)?;
    hold_input_guard(Duration::from_millis(350));
    if target.is_some() {
        move_pointer_to(x, y)?;
        std::thread::sleep(Duration::from_millis(30));
    }

    let delta = WHEEL_DELTA as i32;
    let (flag, step_delta, dir_label) = match direction {
        ScrollDirection::Up => (MOUSEEVENTF_WHEEL, delta, "向上"),
        ScrollDirection::Down => (MOUSEEVENTF_WHEEL, -delta, "向下"),
        ScrollDirection::Right => (MOUSEEVENTF_HWHEEL, delta, "向右"),
        ScrollDirection::Left => (MOUSEEVENTF_HWHEEL, -delta, "向左"),
    };
    for _ in 0..amount {
        if emergency_stop_requested() {
            return Err(format!("{EMERGENCY_ABORTED_PREFIX}滚动期间触发急停中止"));
        }
        send(&[mouse_input_data(flag, step_delta as u32)])?;
        std::thread::sleep(Duration::from_millis(15));
    }
    set_input_guard_margin(Duration::from_millis(100));
    Ok(format!("已在 ({}, {}) {}滚动 {} 格", x, y, dir_label, amount))
}

fn drag(from: ResolvedPoint, to: ResolvedPoint, button: MouseButton) -> Result<String, String> {
    if emergency_stop_requested() {
        return Err(format!("{EMERGENCY_ABORTED_PREFIX}控制会话已急停中止"));
    }
    let (sx, sy) = validate_and_guard_point(from.x, from.y)?;
    let (ex, ey) = validate_and_guard_point(to.x, to.y)?;
    ensure_target_not_uipi_blocked(unsafe { WindowFromPoint(POINT { x: sx, y: sy }) })?;
    let (down, up, label) = button_flags(button);

    hold_input_guard(Duration::from_millis(800));
    move_pointer_to(sx, sy)?;
    std::thread::sleep(Duration::from_millis(40));
    mark_mouse_button_held(button, true);
    if let Err(err) = send(&[mouse_input(down)]) {
        mark_mouse_button_held(button, false);
        return Err(err);
    }
    std::thread::sleep(Duration::from_millis(40));

    for step in 1..=DRAG_INTERPOLATION_STEPS {
        if emergency_stop_requested() {
            let _ = send(&[mouse_input(up)]);
            mark_mouse_button_held(button, false);
            release_pressed_inputs();
            return Err(format!("{EMERGENCY_ABORTED_PREFIX}拖拽期间触发急停中止"));
        }
        let ix = sx + ((ex - sx) * step) / DRAG_INTERPOLATION_STEPS;
        let iy = sy + ((ey - sy) * step) / DRAG_INTERPOLATION_STEPS;
        // 若中间路径经过自身窗口则停发但仍完成安全释放，避免卡住鼠标按键
        if ensure_point_not_self(ix, iy).is_ok() {
            let _ = move_pointer_to(ix, iy);
        }
        std::thread::sleep(Duration::from_millis(18));
    }

    let _ = move_pointer_to(ex, ey);
    std::thread::sleep(Duration::from_millis(30));
    let up_res = send(&[mouse_input(up)]);
    mark_mouse_button_held(button, false);
    up_res?;
    set_input_guard_margin(Duration::from_millis(100));
    Ok(format!("已用{}从 ({}, {}) 拖拽到 ({}, {})", label, sx, sy, ex, ey))
}

// ============================================================================
// 安全文本输入（IME 免疫剪贴板快照/粘贴/无损还原 + 逐键兜底）
// ============================================================================

/// 剪贴板二进制格式快照条目：`(Win32 格式 ID, HGLOBAL 原始字节)`
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClipboardSnapshot {
    pub entries: Vec<(u32, Vec<u8>)>,
}

pub trait ClipboardBackend {
    fn sequence_number(&self) -> u32;
    fn open_with_retry(&self) -> Result<(), String>;
    fn close(&self);
    fn read_snapshot(&self) -> ClipboardSnapshot;
    fn write_unicode_text(&self, utf16_nul: &[u16]) -> Result<(), String>;
    fn restore_snapshot(&self, snapshot: &ClipboardSnapshot) -> Result<(), String>;
    fn send_paste_shortcut(&self, use_shift_insert: bool) -> Result<(), String>;
    fn sleep(&self, dur: Duration);
}

/// 将独立 `\n` 规范化为 Windows 标准 `\r\n`（保留原有 `\r\n`），提高原生 Edit 与现代控件兼容性
pub fn normalize_clipboard_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_cr = false;
    for ch in text.chars() {
        match ch {
            '\r' => {
                out.push('\r');
                prev_cr = true;
            }
            '\n' => {
                if !prev_cr {
                    out.push('\r');
                }
                out.push('\n');
                prev_cr = false;
            }
            other => {
                prev_cr = false;
                out.push(other);
            }
        }
    }
    out
}

/// 编码为以 `0u16` 结尾的 UTF-16 序列（过滤内部意外 NUL 以防提前截断）
pub fn encode_utf16_nul(text: &str) -> Vec<u16> {
    let mut units: Vec<u16> = text.encode_utf16().filter(|&u| u != 0).collect();
    units.push(0);
    units
}

fn is_safe_hglobal_format(fmt: u32, format_name: Option<&str>) -> bool {
    if fmt == u32::from(CF_UNICODETEXT)
        || fmt == u32::from(CF_TEXT)
        || fmt == u32::from(CF_OEMTEXT)
        || fmt == u32::from(CF_LOCALE)
        || fmt == u32::from(CF_DIB)
        || fmt == u32::from(CF_DIBV5)
        || fmt == u32::from(CF_HDROP)
    {
        return true;
    }
    matches!(
        format_name,
        Some("HTML Format" | "Rich Text Format" | "text/html")
    )
}

struct Win32ClipboardBackend;

impl Win32ClipboardBackend {
    fn format_name(fmt: u32) -> Option<String> {
        if fmt < 0xC000 {
            return None;
        }
        let mut buf = [0u16; 128];
        let len = unsafe { GetClipboardFormatNameW(fmt, buf.as_mut_ptr(), buf.len() as i32) };
        (len > 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }

    unsafe fn write_hglobal_bytes(fmt: u32, bytes: &[u8]) -> Result<(), String> {
        let len = bytes.len().max(1);
        let hmem = GlobalAlloc(GMEM_MOVEABLE, len);
        if hmem.is_null() {
            return Err("分配剪贴板全局内存失败".to_string());
        }
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            GlobalFree(hmem);
            return Err("锁定剪贴板内存失败".to_string());
        }
        if !bytes.is_empty() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        } else {
            *ptr = 0;
        }
        GlobalUnlock(hmem);
        // SetClipboardData 成功后所有权移交给系统剪贴板，绝不再次 GlobalFree
        if SetClipboardData(fmt, hmem as HANDLE).is_null() {
            GlobalFree(hmem);
            return Err(format!("写入剪贴板格式 {} 失败", fmt));
        }
        Ok(())
    }
}

impl ClipboardBackend for Win32ClipboardBackend {
    fn sequence_number(&self) -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    fn open_with_retry(&self) -> Result<(), String> {
        for attempt in 0..CLIPBOARD_OPEN_RETRIES {
            if unsafe { OpenClipboard(null_mut()) } != 0 {
                return Ok(());
            }
            if attempt + 1 < CLIPBOARD_OPEN_RETRIES {
                std::thread::sleep(CLIPBOARD_OPEN_RETRY_INTERVAL);
            }
        }
        Err("剪贴板正被其他程序占用，多次重试打开失败".to_string())
    }

    fn close(&self) {
        unsafe { CloseClipboard() };
    }

    fn read_snapshot(&self) -> ClipboardSnapshot {
        let mut entries = Vec::new();
        unsafe {
            let mut fmt = EnumClipboardFormats(0);
            while fmt != 0 {
                let name = Self::format_name(fmt);
                if is_safe_hglobal_format(fmt, name.as_deref()) {
                    let handle = GetClipboardData(fmt);
                    if !handle.is_null() {
                        let size = GlobalSize(handle);
                        if size > 0 && size <= 32 * 1024 * 1024 {
                            let ptr = GlobalLock(handle) as *const u8;
                            if !ptr.is_null() {
                                let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                                GlobalUnlock(handle);
                                entries.push((fmt, bytes));
                            }
                        }
                    }
                }
                fmt = EnumClipboardFormats(fmt);
            }
        }
        ClipboardSnapshot { entries }
    }

    fn write_unicode_text(&self, utf16_nul: &[u16]) -> Result<(), String> {
        unsafe {
            if EmptyClipboard() == 0 {
                return Err("清空剪贴板失败".to_string());
            }
            let bytes = std::slice::from_raw_parts(
                utf16_nul.as_ptr() as *const u8,
                std::mem::size_of_val(utf16_nul),
            );
            Self::write_hglobal_bytes(u32::from(CF_UNICODETEXT), bytes)
        }
    }

    fn restore_snapshot(&self, snapshot: &ClipboardSnapshot) -> Result<(), String> {
        unsafe {
            if EmptyClipboard() == 0 {
                return Err("还原前清空剪贴板失败".to_string());
            }
            for (fmt, bytes) in &snapshot.entries {
                let _ = Self::write_hglobal_bytes(*fmt, bytes);
            }
            Ok(())
        }
    }

    fn send_paste_shortcut(&self, use_shift_insert: bool) -> Result<(), String> {
        let keys = if use_shift_insert {
            [
                Key { vk: VK_SHIFT, extended: false },
                Key { vk: VK_INSERT, extended: true },
            ]
        } else {
            [
                Key { vk: VK_CONTROL, extended: false },
                Key { vk: b'V' as u16, extended: false },
            ]
        };
        hold_input_guard(Duration::from_millis(450));
        let inputs = [
            key_input(keys[0], false),
            key_input(keys[1], false),
            key_input(keys[1], true),
            key_input(keys[0], true),
        ];
        send(&inputs)
    }

    fn sleep(&self, dur: Duration) {
        std::thread::sleep(dur);
    }
}

/// 核心剪贴板粘贴与无损还原状态机：可脱离真实剪贴板进行完备单测
pub fn paste_text_with_backend(
    backend: &dyn ClipboardBackend,
    text: &str,
    use_shift_insert: bool,
) -> Result<(), String> {
    let normalized = normalize_clipboard_newlines(text);
    let utf16 = encode_utf16_nul(&normalized);

    backend.open_with_retry()?;
    let snapshot = backend.read_snapshot();
    let write_res = backend.write_unicode_text(&utf16);
    let seq_after_write = backend.sequence_number();
    backend.close();
    write_res?;

    let send_res = backend.send_paste_shortcut(use_shift_insert);
    if send_res.is_ok() {
        backend.sleep(CLIPBOARD_RESTORE_DELAY);
    }

    // 仅当期间没有新剪贴板写入时才执行还原，防止覆盖用户自己新复制的内容
    if backend.sequence_number() == seq_after_write && backend.open_with_retry().is_ok() {
        let _ = backend.restore_snapshot(&snapshot);
        backend.close();
    }

    send_res
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeStrategy {
    ClipboardPaste { use_shift_insert: bool },
    Keystrokes,
}

pub fn choose_type_strategy(
    mode: TypeMode,
    is_password_target: bool,
    foreground_class: &str,
) -> TypeStrategy {
    match mode {
        TypeMode::Keystrokes => TypeStrategy::Keystrokes,
        TypeMode::Paste => TypeStrategy::ClipboardPaste {
            use_shift_insert: foreground_class == "ConsoleWindowClass",
        },
        TypeMode::Auto => {
            if is_password_target {
                TypeStrategy::Keystrokes
            } else {
                TypeStrategy::ClipboardPaste {
                    use_shift_insert: foreground_class == "ConsoleWindowClass",
                }
            }
        }
    }
}

fn send_keystrokes(text: &str) -> Result<(), String> {
    let plan = plan_text(text);
    hold_input_guard(Duration::from_millis(300 + plan.len() as u64 * 2));
    for chunk in plan.chunks(32) {
        if emergency_stop_requested() {
            release_pressed_inputs();
            return Err(format!("{EMERGENCY_ABORTED_PREFIX}键入期间触发急停中止"));
        }
        let inputs: Vec<INPUT> = chunk
            .iter()
            .flat_map(|unit| match *unit {
                TypeUnit::Unit(code) => [
                    keyboard_input(0, code, KEYEVENTF_UNICODE),
                    keyboard_input(0, code, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                ],
                TypeUnit::Key(key) => [key_input(key, false), key_input(key, true)],
            })
            .collect();
        send(&inputs)?;
        std::thread::sleep(Duration::from_millis(5));
    }
    set_input_guard_margin(Duration::from_millis(100));
    Ok(())
}

fn type_text(target: Option<ResolvedPoint>, text: &str, mode: TypeMode) -> Result<String, String> {
    if emergency_stop_requested() {
        return Err(format!("{EMERGENCY_ABORTED_PREFIX}控制会话已急停中止"));
    }
    let known_password = target.as_ref().is_some_and(|t| t.is_password);
    if let Some(ref pt) = target {
        let (x, y) = validate_and_guard_point(pt.x, pt.y)?;
        ensure_target_not_uipi_blocked(unsafe { WindowFromPoint(POINT { x, y }) })?;
        hold_input_guard(Duration::from_millis(450));
        move_pointer_to(x, y)?;
        std::thread::sleep(Duration::from_millis(40));
        mark_mouse_button_held(MouseButton::Left, true);
        let down_res = send(&[mouse_input(MOUSEEVENTF_LEFTDOWN)]);
        if let Err(err) = down_res {
            mark_mouse_button_held(MouseButton::Left, false);
            return Err(err);
        }
        std::thread::sleep(Duration::from_millis(50));
        let up_res = send(&[mouse_input(MOUSEEVENTF_LEFTUP)]);
        mark_mouse_button_held(MouseButton::Left, false);
        up_res?;
        std::thread::sleep(Duration::from_millis(80));
    }

    ensure_foreground_not_self()?;
    let fg_hwnd = unsafe { GetForegroundWindow() };
    ensure_target_not_uipi_blocked(fg_hwnd)?;
    let fg_class = window_class(fg_hwnd);
    let is_password = known_password || (mode == TypeMode::Auto && uia::is_focused_password());
    let strategy = choose_type_strategy(mode, is_password, &fg_class);

    let method_note = match strategy {
        TypeStrategy::Keystrokes => {
            send_keystrokes(text)?;
            if is_password {
                "逐键安全键入（密码框保护）"
            } else {
                "逐键输入"
            }
        }
        TypeStrategy::ClipboardPaste { use_shift_insert } => {
            let backend = Win32ClipboardBackend;
            match paste_text_with_backend(&backend, text, use_shift_insert) {
                Ok(()) => {
                    set_input_guard_margin(Duration::from_millis(100));
                    "安全剪贴板粘贴（已无损还原原剪贴板）"
                }
                Err(err) if mode == TypeMode::Auto && !err.contains("管理员权限") => {
                    // 仅当非 UIPI 拦截导致的剪贴板打开/写入受限时降级回 Unicode 逐键
                    send_keystrokes(text)?;
                    "剪贴板占用降级为逐键输入"
                }
                Err(err) => return Err(err),
            }
        }
    };

    Ok(format!(
        "已向前台窗口「{}」{} {} 个字符",
        window_title(unsafe { GetForegroundWindow() }),
        method_note,
        text.chars().count()
    ))
}

fn shortcut(label: &str, keys: &[Key]) -> Result<String, String> {
    if emergency_stop_requested() {
        return Err(format!("{EMERGENCY_ABORTED_PREFIX}控制会话已急停中止"));
    }
    ensure_foreground_not_self()?;
    let fg_hwnd = unsafe { GetForegroundWindow() };
    ensure_target_not_uipi_blocked(fg_hwnd)?;
    hold_input_guard(Duration::from_millis(300));
    let inputs: Vec<INPUT> = keys
        .iter()
        .map(|k| key_input(*k, false))
        .chain(keys.iter().rev().map(|k| key_input(*k, true)))
        .collect();
    let res = send(&inputs);
    set_input_guard_margin(Duration::from_millis(100));
    res?;
    Ok(format!(
        "已向前台窗口「{}」发送快捷键 [{}]",
        window_title(unsafe { GetForegroundWindow() }),
        label
    ))
}

fn accepts_foreground(target: isize, current: isize, target_root: isize, current_root: isize) -> bool {
    target != 0 && current != 0 && (target == current || (target_root != 0 && target_root == current_root))
}

#[test]
fn reliability_owned_dialog_is_acceptable() {
    assert!(accepts_foreground(1, 1, 0, 0));
    assert!(accepts_foreground(1, 2, 1, 1));
    assert!(accepts_foreground(2, 3, 1, 1));
    assert!(!accepts_foreground(1, 2, 1, 2));
    assert!(!accepts_foreground(1, 2, 0, 0));
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum FocusStep { Direct, Alt, Attach, Wait, Stop }

fn focus_step(elapsed_ms: u128, tries: usize, cancelled: bool) -> FocusStep {
    match (elapsed_ms, tries) {
        _ if cancelled || elapsed_ms >= 1000 => FocusStep::Stop,
        (_, 0) => FocusStep::Direct,
        (300.., 1) => FocusStep::Alt,
        (650.., 2) => FocusStep::Attach,
        _ => FocusStep::Wait,
    }
}

#[test]
fn reliability_focus_escalates_only_after_waiting() {
    use FocusStep::*;
    assert_eq!(focus_step(0, 0, false), Direct);
    assert_eq!(focus_step(200, 1, false), Wait);
    assert_eq!(focus_step(330, 1, false), Alt);
    assert_eq!(focus_step(700, 2, false), Attach);
    assert_eq!(focus_step(700, 2, true), Stop);
    assert_eq!(focus_step(999, 3, false), Wait);
    assert_eq!(focus_step(1000, 3, false), Stop);
}

struct InputAttachment(u32, u32);

impl Drop for InputAttachment {
    fn drop(&mut self) {
        unsafe { AttachThreadInput(self.0, self.1, 0) };
    }
}

fn foreground_label(hwnd: HWND) -> String {
    let title = window_title(hwnd);
    if hwnd.is_null() {
        "暂无前台窗口".into()
    } else if title.is_empty() {
        format!("无标题窗口（{}，PID {}）", window_class(hwnd), window_pid(hwnd))
    } else {
        title
    }
}

/// 窗口切换应当立刻放弃的原因。急停和取消会终止整个运行，人工接管只是暂停，恢复后还要继续。
fn focus_abort(cancelled: &dyn Fn() -> bool) -> Option<String> {
    if cancelled() || emergency_stop_requested() {
        return Some(format!("{EMERGENCY_ABORTED_PREFIX}窗口切换已停止"));
    }
    super::global_control_gate()
        .snapshot()
        .paused
        .then(|| "切换窗口期间检测到人工接管或暂停，请等待恢复后重新观察屏幕".to_string())
}

fn focus_window(info: &WindowInfo, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
    let stopped = || focus_abort(cancelled).is_some();
    let start = Instant::now();
    let mut tries = 0;
    loop {
        let current = unsafe { GetForegroundWindow() };
        let root = |hwnd| unsafe { GetAncestor(hwnd, GA_ROOTOWNER) as isize };
        if accepts_foreground(info.hwnd as isize, current as isize, root(info.hwnd), root(current)) {
            return Ok(format!("已切换到「{}」（{}），当前前台：「{}」", info.title, info.exe, foreground_label(current)));
        }
        let step = focus_step(start.elapsed().as_millis(), tries, stopped());
        if step == FocusStep::Stop {
            if let Some(reason) = focus_abort(cancelled) {
                return Err(reason);
            }
            return Err(format!(
                "未能切换到「{}」，当前前台：「{}」。请用 snapshot 核对窗口标题，用 look 检查遮挡或弹窗，再按完整标题切换。",
                info.title, foreground_label(current)
            ));
        }
        if step == FocusStep::Wait {
            std::thread::sleep(Duration::from_millis(25));
            continue;
        }
        if window_pid(info.hwnd) != info.pid {
            return Err(format!("目标窗口已变化，当前前台：「{}」，请用 snapshot 重新定位", foreground_label(current)));
        }
        ensure_target_not_uipi_blocked(info.hwnd)
            .map_err(|err| format!("{err}。当前前台：「{}」，请改用未提权窗口。", foreground_label(current)))?;
        if stopped() { continue; }
        tries += 1;
        unsafe {
            // 只还原已最小化的窗口。临时共享输入队列仅覆盖最后一次激活，不跨轮询等待。
            let mut _attachment = None;
            match step {
                FocusStep::Direct if IsIconic(info.hwnd) != 0 => {
                    ShowWindowAsync(info.hwnd, SW_RESTORE);
                }
                FocusStep::Alt => {
                    let alt = Key { vk: 0x12, extended: false };
                    let _ = send(&[key_input(alt, false), key_input(alt, true)]);
                }
                FocusStep::Attach => {
                    let own = GetCurrentThreadId();
                    let foreground = GetWindowThreadProcessId(current, null_mut());
                    if foreground != 0 && own != foreground && AttachThreadInput(own, foreground, 1) != 0 {
                        _attachment = Some(InputAttachment(own, foreground));
                    }
                    if !stopped() { BringWindowToTop(info.hwnd); }
                }
                _ => {}
            }
            if !stopped() { SetForegroundWindow(info.hwnd); }
        }
    }
}

fn app(name: &str, mode: AppMode, cancelled: &dyn Fn() -> bool) -> Result<String, String> {
    // 窗口切换/启动/关闭后立即使上一轮截屏 element_id 快照失效，避免跨窗口误点
    vision::invalidate_capture();
    match mode {
        AppMode::Launch => {
            if let Some(info) = find_window(name) {
                return focus_window(&info, cancelled);
            }
            let before: HashSet<isize> = list_windows().iter().map(|w| w.hwnd as isize).collect();
            if let Some(reason) = focus_abort(cancelled) {
                return Err(reason);
            }
            let file = wide(name);
            let verb = wide("open");
            let result = unsafe {
                ShellExecuteW(null_mut(), verb.as_ptr(), file.as_ptr(), null(), null(), SW_SHOWNORMAL)
            };
            let code = result as isize;
            if code <= 32 {
                return Err(format!(
                    "无法启动「{}」（ShellExecute 错误码 {}）：请改用可执行文件名或完整路径，或先用 snapshot 确认是否已在运行",
                    name, code
                ));
            }
            match wait_for_new_window(&before) {
                Some(info) => match focus_window(&info, cancelled) {
                    Ok(status) => Ok(format!("已启动「{name}」，{status}")),
                    Err(err) if err.starts_with(EMERGENCY_ABORTED_PREFIX) => Err(err),
                    // 程序已经启动，按失败返回会让模型再启动一次
                    Err(err) => Ok(format!("已启动「{name}」，但窗口没有切换到前台。{err}")),
                },
                None => Ok(format!(
                    "已发出启动「{}」的请求，但 {} 秒内没有出现新窗口（可能启动较慢或只驻留在托盘），请用 snapshot 确认",
                    name,
                    LAUNCH_WAIT.as_secs()
                )),
            }
        }
        AppMode::Focus => {
            let info = find_window(name)
                .ok_or_else(|| format!("未找到与「{}」匹配的窗口，请先用 snapshot 查看", name))?;
            focus_window(&info, cancelled)
        }
        AppMode::Close => {
            let info = find_window(name)
                .ok_or_else(|| format!("未找到与「{}」匹配的窗口，请先用 snapshot 查看", name))?;
            if unsafe { PostMessageW(info.hwnd, WM_CLOSE, 0, 0) } == 0 {
                return Err(format!("向「{}」发送关闭请求失败", info.title));
            }
            Ok(format!("已请求关闭「{}」（{}）", info.title, info.exe))
        }
    }
}

/// 轮询直到出现启动前不存在的顶层窗口（八千代自身除外），以实际出窗代替固定等待
fn wait_for_new_window(before: &HashSet<isize>) -> Option<WindowInfo> {
    let own = unsafe { GetCurrentProcessId() };
    let deadline = Instant::now() + LAUNCH_WAIT;
    while Instant::now() < deadline {
        std::thread::sleep(LAUNCH_POLL);
        if let Some(info) = list_windows()
            .into_iter()
            .find(|w| w.pid != own && !before.contains(&(w.hwnd as isize)))
        {
            std::thread::sleep(LAUNCH_SETTLE);
            return Some(info);
        }
    }
    None
}

fn snapshot() -> String {
    let screen = virtual_screen();
    let monitors = enumerate_monitors();
    let (primary_w, primary_h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let (cx, cy) = cursor_position();
    let foreground = unsafe { GetForegroundWindow() };
    let mut out = format!(
        "坐标单位：物理像素（Per-Monitor V2 DPI 感知）\n虚拟桌面：({}, {}) 起，{}x{}；主屏 {}x{}\n显示器拓扑：\n",
        screen.left, screen.top, screen.width, screen.height, primary_w, primary_h
    );
    for (idx, m) in monitors.iter().enumerate() {
        let primary_tag = if m.is_primary { " [主屏]" } else { "" };
        out.push_str(&format!(
            "  - 显示器 #{}{}：原点 ({}, {}) 物理 {}x{} 缩放 {}% ({} DPI)\n",
            idx + 1,
            primary_tag,
            m.left,
            m.top,
            m.width,
            m.height,
            m.scale_percent(),
            m.dpi_x
        ));
    }
    out.push_str(&format!("光标：({}, {})\n可见窗口（Z 序，靠前者在上层）：\n", cx, cy));
    let windows = list_windows();
    let own_pid = unsafe { GetCurrentProcessId() };
    for info in windows.iter().take(MAX_LISTED_WINDOWS) {
        let mut tags = Vec::new();
        if info.hwnd == foreground {
            tags.push("前台");
        }
        if info.minimized {
            tags.push("最小化");
        }
        if info.pid == own_pid {
            tags.push("八千代自身");
        }
        let tags = if tags.is_empty() {
            String::new()
        } else {
            format!("[{}] ", tags.join("/"))
        };
        let r = info.rect;
        out.push_str(&format!(
            "- {}{} — {} pid={} 位置 ({}, {}) 大小 {}x{}\n",
            tags,
            info.title,
            if info.exe.is_empty() { "未知进程" } else { &info.exe },
            info.pid,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        ));
    }
    if windows.len() > MAX_LISTED_WINDOWS {
        out.push_str(&format!("（另有 {} 个窗口未列出）\n", windows.len() - MAX_LISTED_WINDOWS));
    }
    out.push_str("建议用 look（支持 SoM 编号直达）或 inspect 定位界面元素。\n");
    out
}

/// 截取屏幕区域，返回 GetDIBits 的 24 位 BGR 像素（自下而上，行宽按 4 字节对齐）
fn capture_region(left: i32, top: i32, width: u32, height: u32) -> Result<Vec<u8>, String> {
    ensure_per_monitor_dpi_aware();
    let stride = bmp::row_stride(width);
    let mut pixels = vec![0u8; stride * height as usize];
    unsafe {
        let screen_dc = GetDC(null_mut());
        if screen_dc.is_null() {
            return Err("无法获取屏幕设备上下文".to_string());
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(null_mut(), screen_dc);
            return Err("创建兼容内存 DC 失败".to_string());
        }
        let bitmap = CreateCompatibleBitmap(screen_dc, width as i32, height as i32);
        if bitmap.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(null_mut(), screen_dc);
            return Err("创建截图位图失败（分辨率可能过大）".to_string());
        }
        let previous = SelectObject(mem_dc, bitmap);
        let copied = BitBlt(
            mem_dc,
            0,
            0,
            width as i32,
            height as i32,
            screen_dc,
            left,
            top,
            SRCCOPY | CAPTUREBLT,
        );
        // GetDIBits 要求位图未被选入任何 DC
        SelectObject(mem_dc, previous);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: height as i32,
            biPlanes: 1,
            biBitCount: 24,
            biCompression: BI_RGB,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let lines = GetDIBits(
            mem_dc,
            bitmap,
            0,
            height,
            pixels.as_mut_ptr() as *mut c_void,
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteObject(bitmap);
        DeleteDC(mem_dc);
        ReleaseDC(null_mut(), screen_dc);
        if copied == 0 || lines as u32 != height {
            return Err("截取屏幕失败".to_string());
        }
    }
    Ok(pixels)
}

fn screenshot() -> Result<String, String> {
    let screen = virtual_screen();
    let (width, height) = (screen.width.max(1) as u32, screen.height.max(1) as u32);
    let pixels = capture_region(screen.left, screen.top, width, height)?;
    let data = bmp::encode_bmp(width, height, &pixels)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!("yachiyo-screenshot-{}.bmp", stamp));
    std::fs::write(&path, data).map_err(|e| format!("保存截图失败: {}", e))?;
    Ok(format!("已截取整个桌面（{}x{}），保存到 {}", width, height, path.display()))
}

/// 采集画面 + 在独立 STA 线程提取 UIA 控件（500ms 超时平滑降级）+ 绘制 SoM 编号框并绑定快照上下文
fn look(window: bool) -> Result<String, String> {
    let screen = virtual_screen();
    let monitors = enumerate_monitors();
    let mut region = screen.as_rect();
    let mut label = "整个屏幕".to_string();
    let mut target_hwnd: Option<isize> = None;
    let mut target_title: Option<String> = None;

    if window {
        let hwnd = unsafe { GetForegroundWindow() };
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if !hwnd.is_null()
            && !is_own_window(hwnd)
            && unsafe { IsIconic(hwnd) } == 0
            && unsafe { GetWindowRect(hwnd, &mut rect) } != 0
        {
            let win_rect = ScreenRect {
                left: rect.left,
                top: rect.top,
                right: rect.right,
                bottom: rect.bottom,
            };
            if let Some(clipped) = win_rect.intersect(region) {
                if clipped.width() >= 16 && clipped.height() >= 16 {
                    region = clipped;
                    let title = window_title(hwnd);
                    label = format!("前台窗口「{}」", title);
                    target_hwnd = Some(hwnd as isize);
                    target_title = Some(title);
                }
            }
        }
    }

    let (own_pid, own_hwnds, own_rects) = own_visible_windows();
    let (target_hwnds, target_rects) = if let Some(hwnd) = target_hwnd {
        (vec![hwnd], vec![region])
    } else {
        // 全屏模式下按 Z 序扫描前若干个可见、非自身、非最小化的顶层窗口（含任务栏类容器）
        let mut hwnds = Vec::new();
        let mut rects = Vec::new();
        for hwnd in enum_visible_top_hwnds() {
            if hwnds.len() >= MAX_SCREEN_UIA_WINDOWS {
                break;
            }
            if window_pid(hwnd) == own_pid || unsafe { IsIconic(hwnd) } != 0 {
                continue;
            }
            let title = window_title(hwnd);
            let cls = window_class(hwnd);
            if title == OVERLAY_WINDOW_TITLE
                || title == HUD_WINDOW_TITLE
                || title == "Program Manager"
                || cls == "Progman"
                || cls == "WorkerW"
            {
                continue;
            }
            if title.trim().is_empty() && cls != "Shell_TrayWnd" && cls != "Shell_SecondaryTrayWnd" {
                continue;
            }
            let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if unsafe { GetWindowRect(hwnd, &mut rect) } != 0 {
                let sr = ScreenRect {
                    left: rect.left,
                    top: rect.top,
                    right: rect.right,
                    bottom: rect.bottom,
                };
                if let Some(clipped) = sr.intersect(region) {
                    if clipped.width() >= 16 && clipped.height() >= 16 {
                        hwnds.push(hwnd as isize);
                        rects.push(clipped);
                    }
                }
            }
        }
        (hwnds, rects)
    };

    let width = region.width().max(1) as u32;
    let height = region.height().max(1) as u32;
    let pixels = capture_region(region.left, region.top, width, height)?;
    let (image_width, image_height) = vision::fit_size(width, height, vision::MAX_IMAGE_EDGE);
    let mut rgb = vision::downscale_bgr_bottom_up(
        &pixels,
        width,
        height,
        bmp::row_stride(width),
        (image_width, image_height),
    );
    // 在叠加 SoM 边框前采样原始画面亮度指纹，用于画面停滞熔断比对
    let fingerprint = Some(vision::ScreenFingerprint::from_rgb(
        &rgb,
        image_width,
        image_height,
    ));
    let mapping = CaptureMapping {
        left: region.left,
        top: region.top,
        width,
        height,
        image_width,
        image_height,
    };

    let som_outcome = uia::collect_som_elements(SomCollectRequest {
        target_hwnds,
        clip_rect: region,
        own_pid,
        own_hwnds,
        own_window_rects: own_rects,
        target_rects,
    });

    let (elements, som_truncated, som_degraded_reason) = match som_outcome {
        SomCollectionOutcome::Elements { elements, truncated } => {
            vision::annotate_som_boxes(&mut rgb, &mapping, &elements);
            (elements, truncated, None)
        }
        SomCollectionOutcome::Degraded { reason } => (Vec::new(), false, Some(reason)),
    };

    let png = vision::encode_png(&rgb, image_width, image_height)?;
    let captured_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let mut summary = format!(
        "已截取{}，图像 {}x{} 像素，对应屏幕物理区域 ({}, {}) - ({}, {})。",
        label,
        image_width,
        image_height,
        region.left,
        region.top,
        region.right - 1,
        region.bottom - 1
    );

    if elements.is_empty() {
        let reason = som_degraded_reason
            .as_deref()
            .unwrap_or("未检测到可交互 UIA 控件");
        summary.push_str(&format!(
            "\n当前为纯视觉模式（{}），请根据画面传入 click / move / scroll / drag 的 image_x 与 image_y。",
            reason
        ));
    } else {
        summary.push_str(&format!(
            "\n已在图中标注 {} 个可交互控件（优先直接传 element_id 调用 click/right_click/type/move/scroll/drag；自绘空白区可用 image_x/image_y 兜底）：\n",
            elements.len()
        ));
        for elem in &elements {
            let name_part = if elem.name.is_empty() {
                String::new()
            } else {
                format!(" \"{}\"", elem.name)
            };
            let pwd_tag = if elem.is_password { " [密码框]" } else { "" };
            summary.push_str(&format!("[{}] {}{}{}\n", elem.id, elem.role, name_part, pwd_tag));
        }
        if som_truncated {
            summary.push_str("（元素较多，仅标注前 80 个；未编入的元素可用 image_x/image_y 直接点击或用 inspect query 搜索）\n");
        }
    }

    vision::remember_snapshot(CaptureSnapshot {
        sequence: 0,
        mapping,
        virtual_screen: screen,
        monitors,
        target_hwnd,
        window_title: target_title,
        elements,
        som_degraded_reason,
        captured_at_ms,
        fingerprint,
    });

    Ok(vision::attach_image(&vision::png_data_url(&png), &summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct MockClipboardBackend {
        seq: RefCell<u32>,
        fail_open_times: RefCell<usize>,
        is_open: RefCell<bool>,
        snapshot: RefCell<ClipboardSnapshot>,
        written_utf16: RefCell<Option<Vec<u16>>>,
        sent_shift_insert: RefCell<Option<bool>>,
        fail_send: bool,
        bump_seq_on_sleep: bool,
        slept: RefCell<Vec<Duration>>,
    }

    impl MockClipboardBackend {
        fn new(initial: ClipboardSnapshot) -> Self {
            Self {
                seq: RefCell::new(10),
                fail_open_times: RefCell::new(0),
                is_open: RefCell::new(false),
                snapshot: RefCell::new(initial),
                written_utf16: RefCell::new(None),
                sent_shift_insert: RefCell::new(None),
                fail_send: false,
                bump_seq_on_sleep: false,
                slept: RefCell::new(Vec::new()),
            }
        }
    }

    impl ClipboardBackend for MockClipboardBackend {
        fn sequence_number(&self) -> u32 {
            *self.seq.borrow()
        }

        fn open_with_retry(&self) -> Result<(), String> {
            let mut left = self.fail_open_times.borrow_mut();
            if *left > 0 {
                *left -= 1;
                return Err("模拟剪贴板占用失败".to_string());
            }
            assert!(!*self.is_open.borrow(), "不可重入打开剪贴板");
            *self.is_open.borrow_mut() = true;
            Ok(())
        }

        fn close(&self) {
            assert!(*self.is_open.borrow(), "关闭时剪贴板应处于打开态");
            *self.is_open.borrow_mut() = false;
        }

        fn read_snapshot(&self) -> ClipboardSnapshot {
            assert!(*self.is_open.borrow());
            self.snapshot.borrow().clone()
        }

        fn write_unicode_text(&self, utf16_nul: &[u16]) -> Result<(), String> {
            assert!(*self.is_open.borrow());
            *self.written_utf16.borrow_mut() = Some(utf16_nul.to_vec());
            *self.seq.borrow_mut() += 1;
            let bytes: Vec<u8> = utf16_nul
                .iter()
                .flat_map(|u| u.to_le_bytes())
                .collect();
            *self.snapshot.borrow_mut() = ClipboardSnapshot {
                entries: vec![(u32::from(CF_UNICODETEXT), bytes)],
            };
            Ok(())
        }

        fn restore_snapshot(&self, snapshot: &ClipboardSnapshot) -> Result<(), String> {
            assert!(*self.is_open.borrow());
            *self.snapshot.borrow_mut() = snapshot.clone();
            *self.seq.borrow_mut() += 1;
            Ok(())
        }

        fn send_paste_shortcut(&self, use_shift_insert: bool) -> Result<(), String> {
            // 发送快捷键前绝不能仍然占着剪贴板锁，否则目标窗口无法读取剪贴板
            assert!(!*self.is_open.borrow(), "发送 Ctrl+V 时剪贴板必须已关闭");
            *self.sent_shift_insert.borrow_mut() = Some(use_shift_insert);
            if self.fail_send {
                return Err("输入被系统拦截".to_string());
            }
            Ok(())
        }

        fn sleep(&self, dur: Duration) {
            self.slept.borrow_mut().push(dur);
            if self.bump_seq_on_sleep {
                *self.seq.borrow_mut() += 100;
                *self.snapshot.borrow_mut() = ClipboardSnapshot {
                    entries: vec![(999, b"user-new-copy".to_vec())],
                };
            }
        }
    }

    #[test]
    fn normalizes_newlines_and_encodes_utf16_with_nul() {
        assert_eq!(normalize_clipboard_newlines("a\nb\r\nc"), "a\r\nb\r\nc");
        let units = encode_utf16_nul("你好😀\0世界");
        assert_eq!(*units.last().unwrap(), 0);
        assert_eq!(
            String::from_utf16(&units[..units.len() - 1]).unwrap(),
            "你好😀世界"
        );
    }

    #[test]
    fn paste_text_snapshots_and_losslessly_restores_clipboard() {
        let initial = ClipboardSnapshot {
            entries: vec![
                (u32::from(CF_UNICODETEXT), vec![0x65, 0x00, 0x00, 0x00]),
                (u32::from(CF_DIB), vec![1, 2, 3, 4]),
            ],
        };
        let mock = MockClipboardBackend::new(initial.clone());

        paste_text_with_backend(&mock, "你好，八千代😀\n第二行", false).unwrap();

        let written = mock.written_utf16.borrow().clone().unwrap();
        assert_eq!(
            String::from_utf16(&written[..written.len() - 1]).unwrap(),
            "你好，八千代😀\r\n第二行"
        );
        assert_eq!(*mock.sent_shift_insert.borrow(), Some(false));
        assert_eq!(*mock.slept.borrow(), vec![CLIPBOARD_RESTORE_DELAY]);
        assert_eq!(*mock.snapshot.borrow(), initial);
        assert!(!*mock.is_open.borrow());
    }

    #[test]
    fn paste_text_skips_restore_when_external_copy_happens_during_delay() {
        let initial = ClipboardSnapshot {
            entries: vec![(u32::from(CF_UNICODETEXT), vec![1, 0, 0, 0])],
        };
        let mut mock = MockClipboardBackend::new(initial);
        mock.bump_seq_on_sleep = true;

        paste_text_with_backend(&mock, "测试", true).unwrap();

        assert_eq!(*mock.sent_shift_insert.borrow(), Some(true));
        // 序列号在延时期间变化，必须保留外部新复制的内容，不能覆盖回旧快照
        assert_eq!(
            mock.snapshot.borrow().entries,
            vec![(999, b"user-new-copy".to_vec())]
        );
    }

    #[test]
    fn paste_text_restores_clipboard_even_when_send_input_fails() {
        let initial = ClipboardSnapshot {
            entries: vec![(u32::from(CF_UNICODETEXT), vec![9, 9, 0, 0])],
        };
        let mut mock = MockClipboardBackend::new(initial.clone());
        mock.fail_send = true;

        let err = paste_text_with_backend(&mock, "测试失败还原", false).unwrap_err();
        assert!(err.contains("拦截"));
        assert!(mock.slept.borrow().is_empty());
        assert_eq!(*mock.snapshot.borrow(), initial);
    }

    #[test]
    fn paste_text_fails_cleanly_if_clipboard_locked() {
        let mock = MockClipboardBackend::new(ClipboardSnapshot::default());
        *mock.fail_open_times.borrow_mut() = 1;
        assert!(paste_text_with_backend(&mock, "abc", false).is_err());
    }

    #[test]
    fn selects_safe_type_strategy_by_mode_password_and_console() {
        assert_eq!(
            choose_type_strategy(TypeMode::Auto, false, "Chrome_WidgetWin_1"),
            TypeStrategy::ClipboardPaste {
                use_shift_insert: false
            }
        );
        assert_eq!(
            choose_type_strategy(TypeMode::Auto, false, "ConsoleWindowClass"),
            TypeStrategy::ClipboardPaste {
                use_shift_insert: true
            }
        );
        assert_eq!(
            choose_type_strategy(TypeMode::Auto, true, "Chrome_WidgetWin_1"),
            TypeStrategy::Keystrokes
        );
        assert_eq!(
            choose_type_strategy(TypeMode::Paste, true, "ConsoleWindowClass"),
            TypeStrategy::ClipboardPaste {
                use_shift_insert: true
            }
        );
        assert_eq!(
            choose_type_strategy(TypeMode::Keystrokes, false, "Chrome_WidgetWin_1"),
            TypeStrategy::Keystrokes
        );
    }
}
