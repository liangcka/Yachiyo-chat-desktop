//! UI Automation 引擎：
//! 1. 在独立 STA 线程中初始化 COM 并通过 `UICacheRequest` 高效遍历控件树；
//! 2. 强制实施 500ms 硬超时保护，超时或遇到无有效控件的自绘界面时静默平滑降级为纯视觉模式；
//! 3. 过滤不可见、禁用、零面积、越界及本应用自身窗口节点，提取物理边界框、中心点与控件元数据。

use super::vision::{ScreenRect, SomElement};
use std::collections::HashSet;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use uiautomation::core::UICacheRequest;
use uiautomation::types::{ControlType, Handle, Point, TreeScope, UIProperty};
use uiautomation::{UIAutomation, UIElement, UITreeWalker};
use windows_sys::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

pub const MAX_SOM_ELEMENTS: usize = 80;
pub const MAX_INSPECT_ELEMENTS: usize = 60;
pub const MAX_VISITS: usize = 1500;
pub const MAX_DEPTH: usize = 32;
pub const MAX_NAME_CHARS: usize = 36;
pub const UIA_HARD_TIMEOUT: Duration = Duration::from_millis(500);
const UIA_POINT_TIMEOUT: Duration = Duration::from_millis(200);
const RPC_E_CHANGED_MODE: i32 = -2147417850i32;

/// 独立线程上的 COM STA 守卫，保证线程退出时准确配对 `CoUninitialize`
struct ComStaGuard {
    should_uninit: bool,
}

impl ComStaGuard {
    fn enter() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
        if hr == 0 || hr == 1 {
            Ok(Self { should_uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self { should_uninit: false })
        } else {
            Err(format!("COM STA 初始化失败 (HRESULT=0x{:08X})", hr as u32))
        }
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimedOutcome<T> {
    Completed(T),
    TimedOut,
}

/// 在独立 STA 线程中运行 UIA 作业并强制实施硬超时；超时后调用线程立刻解除阻塞，绝不拖死主循环
pub fn run_in_sta_with_timeout<T, F>(timeout: Duration, job: F) -> Result<TimedOutcome<T>, String>
where
    T: Send + 'static,
    F: FnOnce(Instant) -> Result<T, String> + Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel(1);
    let soft_margin = Duration::from_millis(20).min(timeout / 4);
    let deadline = Instant::now() + timeout.saturating_sub(soft_margin);

    std::thread::Builder::new()
        .name("yachiyo-uia-sta".to_string())
        .spawn(move || {
            let outcome = match ComStaGuard::enter() {
                Ok(_guard) => job(deadline),
                Err(err) => Err(err),
            };
            let _ = tx.send(outcome);
        })
        .map_err(|e| format!("创建 UIA STA 线程失败: {}", e))?;

    match rx.recv_timeout(timeout) {
        Ok(Ok(value)) => Ok(TimedOutcome::Completed(value)),
        Ok(Err(err)) => Err(err),
        Err(RecvTimeoutError::Timeout) => Ok(TimedOutcome::TimedOut),
        Err(RecvTimeoutError::Disconnected) => Err("UIA STA 工作线程意外中止".to_string()),
    }
}

#[derive(Debug, Clone)]
pub struct SomCollectRequest {
    pub target_hwnds: Vec<isize>,
    pub clip_rect: ScreenRect,
    pub own_pid: u32,
    pub own_hwnds: Vec<isize>,
    /// 本进程可见非遮罩窗口矩形，避免将被本应用遮挡的控件或自身控件编入 SoM
    pub own_window_rects: Vec<ScreenRect>,
    /// 各目标窗口的客户端/窗体矩形（与 `target_hwnds` 对齐），用于全屏多窗时的 Z 序遮挡剔除
    pub target_rects: Vec<ScreenRect>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SomCollectionOutcome {
    Elements {
        elements: Vec<SomElement>,
        truncated: bool,
    },
    /// 500ms 超时或遇到无有效控件的自绘界面时静默平滑降级为纯视觉模式
    Degraded {
        reason: String,
    },
}

#[derive(Debug, Clone)]
struct RawCandidate {
    role: &'static str,
    name: String,
    automation_id: String,
    rect: ScreenRect,
    center: (i32, i32),
    is_password: bool,
    pid: Option<u32>,
    native_hwnd: isize,
}

/// 按字符边界截断，避免把中文截成半个字
fn truncate(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let kept: String = trimmed.chars().take(max_chars).collect();
    format!("{}…", kept)
}

/// 可交互的控件类型 → 中文标签；返回 None 表示该类型不作为可交互元素收集
pub fn actionable_label(control_type: ControlType) -> Option<&'static str> {
    Some(match control_type {
        ControlType::Button | ControlType::SplitButton => "按钮",
        ControlType::Edit | ControlType::Document => "编辑框",
        ControlType::Hyperlink => "链接",
        ControlType::CheckBox => "复选框",
        ControlType::RadioButton => "单选项",
        ControlType::ComboBox => "下拉框",
        ControlType::ListItem => "列表项",
        ControlType::MenuItem => "菜单项",
        ControlType::TabItem => "标签页",
        ControlType::TreeItem => "树节点",
        ControlType::Slider => "滑块",
        ControlType::Spinner => "微调框",
        _ => return None,
    })
}

/// 名称筛选：忽略大小写的包含匹配；未给关键词时全部收录
fn matches_query(name: &str, query: Option<&str>) -> bool {
    query.map_or(true, |q| name.to_lowercase().contains(&q.to_lowercase()))
}

fn build_cache_request(automation: &UIAutomation) -> Result<UICacheRequest, String> {
    let cache = automation
        .create_cache_request()
        .map_err(|e| format!("创建 UIA CacheRequest 失败: {}", e))?;
    cache
        .set_tree_scope(TreeScope::Element)
        .map_err(|e| format!("设置 UIA CacheRequest 范围失败: {}", e))?;
    for prop in [
        UIProperty::ControlType,
        UIProperty::Name,
        UIProperty::AutomationId,
        UIProperty::BoundingRectangle,
        UIProperty::IsEnabled,
        UIProperty::IsOffscreen,
        UIProperty::IsKeyboardFocusable,
        UIProperty::IsPassword,
        UIProperty::ProcessId,
        UIProperty::NativeWindowHandle,
    ] {
        let _ = cache.add_property(prop);
    }
    Ok(cache)
}

fn extract_candidate(element: &UIElement, clip_rect: ScreenRect) -> Option<RawCandidate> {
    let control_type = element.get_cached_control_type().ok()?;
    let label = actionable_label(control_type).or_else(|| {
        matches!(control_type, ControlType::Text)
            .then(|| element.is_cached_keyboard_focusable().unwrap_or(false))
            .unwrap_or(false)
            .then_some("文本")
    })?;

    if element.is_cached_offscreen().unwrap_or(false) || !element.is_cached_enabled().unwrap_or(true) {
        return None;
    }

    let name = element
        .get_cached_name()
        .map(|n| truncate(&n, MAX_NAME_CHARS))
        .unwrap_or_default();
    if name.is_empty() && label != "编辑框" {
        return None;
    }

    let raw_rect = element.get_cached_bounding_rectangle().ok()?;
    let full_rect = ScreenRect {
        left: raw_rect.get_left(),
        top: raw_rect.get_top(),
        right: raw_rect.get_right(),
        bottom: raw_rect.get_bottom(),
    };
    if !full_rect.is_valid() || full_rect.width() < 2 || full_rect.height() < 2 {
        return None;
    }
    let clipped = full_rect.intersect(clip_rect)?;
    if clipped.width() < 2 || clipped.height() < 2 {
        return None;
    }
    let center = clipped.center()?;

    let pid = element
        .get_cached_process_id()
        .ok()
        .and_then(|p| u32::try_from(p).ok());
    let native_hwnd: isize = element
        .get_cached_native_window_handle()
        .ok()
        .map(Into::into)
        .unwrap_or(0);
    let automation_id = element
        .get_cached_automation_id()
        .map(|s| truncate(&s, MAX_NAME_CHARS))
        .unwrap_or_default();
    let is_password = element.is_cached_password().unwrap_or(false);

    Some(RawCandidate {
        role: label,
        name,
        automation_id,
        rect: clipped,
        center,
        is_password,
        pid,
        native_hwnd,
    })
}

fn is_own_candidate(
    candidate_pid: Option<u32>,
    candidate_hwnd: isize,
    center: (i32, i32),
    own_pid: u32,
    own_hwnds: &HashSet<isize>,
    occluding_rects: &[ScreenRect],
) -> bool {
    if candidate_pid == Some(own_pid) {
        return true;
    }
    if candidate_hwnd != 0 && own_hwnds.contains(&candidate_hwnd) {
        return true;
    }
    occluding_rects.iter().any(|r| r.contains(center.0, center.1))
}

struct WalkContext<'a> {
    walker: &'a UITreeWalker,
    cache: &'a UICacheRequest,
    clip_rect: ScreenRect,
    query: Option<&'a str>,
    own_pid: u32,
    own_hwnds: &'a HashSet<isize>,
    occluding_rects: &'a [ScreenRect],
    max_elements: usize,
    deadline: Instant,
    visits: usize,
    timed_out: bool,
    out: Vec<RawCandidate>,
}

fn walk_tree(ctx: &mut WalkContext<'_>, element: &UIElement, depth: usize) {
    if depth > MAX_DEPTH || ctx.visits >= MAX_VISITS || ctx.out.len() >= ctx.max_elements {
        return;
    }
    if Instant::now() >= ctx.deadline {
        ctx.timed_out = true;
        return;
    }
    ctx.visits += 1;

    // 节点本身已属本进程或本应用窗口时直接剪枝整棵子树
    let node_pid = element
        .get_cached_process_id()
        .ok()
        .and_then(|p| u32::try_from(p).ok());
    let node_hwnd: isize = element
        .get_cached_native_window_handle()
        .ok()
        .map(Into::into)
        .unwrap_or(0);
    if node_pid == Some(ctx.own_pid) || (node_hwnd != 0 && ctx.own_hwnds.contains(&node_hwnd)) {
        return;
    }

    if let Some(candidate) = extract_candidate(element, ctx.clip_rect) {
        if matches_query(&candidate.name, ctx.query)
            && !is_own_candidate(
                candidate.pid,
                candidate.native_hwnd,
                candidate.center,
                ctx.own_pid,
                ctx.own_hwnds,
                ctx.occluding_rects,
            )
        {
            let dup = ctx.out.iter().any(|e| {
                e.role == candidate.role
                    && e.name == candidate.name
                    && (e.center.0 - candidate.center.0).abs() <= 4
                    && (e.center.1 - candidate.center.1).abs() <= 4
            });
            if !dup {
                ctx.out.push(candidate);
            }
        }
    }

    let mut child = ctx.walker.get_first_child_build_cache(element, ctx.cache).ok();
    while let Some(node) = child {
        walk_tree(ctx, &node, depth + 1);
        if ctx.timed_out || ctx.out.len() >= ctx.max_elements || ctx.visits >= MAX_VISITS {
            break;
        }
        child = ctx.walker.get_next_sibling_build_cache(&node, ctx.cache).ok();
    }
}

/// 为 `look` 采集目标窗口/全屏可交互控件并编排 SoM 编号；超时或无有效控件时静默降级为纯视觉模式
pub fn collect_som_elements(req: SomCollectRequest) -> SomCollectionOutcome {
    if req.target_hwnds.is_empty() || !req.clip_rect.is_valid() {
        return SomCollectionOutcome::Degraded {
            reason: "当前没有可采集的非自身目标窗口".to_string(),
        };
    }

    let timed = run_in_sta_with_timeout(UIA_HARD_TIMEOUT, move |deadline| {
        let automation = UIAutomation::new_direct()
            .map_err(|e| format!("UI Automation 初始化失败: {}", e))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|e| format!("获取 UIA 树遍历器失败: {}", e))?;
        let cache = build_cache_request(&automation)?;
        let own_hwnds: HashSet<isize> = req.own_hwnds.into_iter().collect();

        let mut collected = Vec::new();
        let mut total_visits = 0usize;
        let mut hit_soft_timeout = false;
        // 按 Z 序记录“上方窗体”矩形，既包含本应用窗口也包含已采集的前序窗口
        let mut occluding_rects = req.own_window_rects;

        for (idx, hwnd) in req.target_hwnds.iter().copied().enumerate() {
            if Instant::now() >= deadline
                || collected.len() >= MAX_SOM_ELEMENTS
                || total_visits >= MAX_VISITS
            {
                break;
            }
            if own_hwnds.contains(&hwnd) {
                continue;
            }
            if let Ok(root) = automation.element_from_handle_build_cache(Handle::from(hwnd), &cache) {
                let mut ctx = WalkContext {
                    walker: &walker,
                    cache: &cache,
                    clip_rect: req.clip_rect,
                    query: None,
                    own_pid: req.own_pid,
                    own_hwnds: &own_hwnds,
                    occluding_rects: &occluding_rects,
                    max_elements: MAX_SOM_ELEMENTS,
                    deadline,
                    visits: total_visits,
                    timed_out: false,
                    out: collected,
                };
                walk_tree(&mut ctx, &root, 0);
                total_visits = ctx.visits;
                collected = ctx.out;
                if ctx.timed_out {
                    hit_soft_timeout = true;
                    break;
                }
            }
            if let Some(win_rect) = req.target_rects.get(idx).copied() {
                if win_rect.is_valid() {
                    occluding_rects.push(win_rect);
                }
            }
        }

        let truncated = collected.len() >= MAX_SOM_ELEMENTS || total_visits >= MAX_VISITS;
        let elements: Vec<SomElement> = collected
            .into_iter()
            .enumerate()
            .map(|(i, c)| SomElement {
                id: (i + 1) as u32,
                role: c.role,
                name: c.name,
                automation_id: c.automation_id,
                rect: c.rect,
                center: c.center,
                is_password: c.is_password,
            })
            .collect();

        Ok((elements, truncated, hit_soft_timeout))
    });

    match timed {
        Ok(TimedOutcome::Completed((elements, truncated, soft_timeout))) => {
            if elements.is_empty() {
                let reason = if soft_timeout {
                    "UIA 遍历接近 500ms 预算且尚未发现有效控件，已平滑降级为纯视觉模式"
                } else {
                    "界面未暴露有效 UIA 控件（可能为全自绘或画布界面），已平滑降级为纯视觉模式"
                };
                SomCollectionOutcome::Degraded {
                    reason: reason.to_string(),
                }
            } else {
                SomCollectionOutcome::Elements { elements, truncated }
            }
        }
        Ok(TimedOutcome::TimedOut) => SomCollectionOutcome::Degraded {
            reason: "UIA 控件树采集达到 500ms 硬超时，已静默降级为纯视觉模式".to_string(),
        },
        Err(_) => SomCollectionOutcome::Degraded {
            reason: "UIA 初始化或访问受限，已静默降级为纯视觉模式".to_string(),
        },
    }
}

/// 枚举指定前台窗口的可点击元素（运行于独立 STA 线程并实施 500ms 硬超时）
pub fn inspect(
    hwnd: isize,
    window_title: &str,
    query: Option<&str>,
    clip_rect: ScreenRect,
    own_pid: u32,
    own_hwnds: Vec<isize>,
    own_window_rects: Vec<ScreenRect>,
) -> Result<String, String> {
    let query_owned = query.map(str::to_string);
    let title_owned = window_title.to_string();
    let timed = run_in_sta_with_timeout(UIA_HARD_TIMEOUT, move |deadline| {
        let automation = UIAutomation::new_direct()
            .map_err(|e| format!("UI Automation 初始化失败: {}", e))?;
        let cache = build_cache_request(&automation)?;
        let root = automation
            .element_from_handle_build_cache(Handle::from(hwnd), &cache)
            .map_err(|e| format!("无法读取前台窗口的元素树: {}", e))?;
        let walker = automation
            .get_control_view_walker()
            .map_err(|e| format!("无法遍历元素树: {}", e))?;
        let own_set: HashSet<isize> = own_hwnds.into_iter().collect();

        let mut ctx = WalkContext {
            walker: &walker,
            cache: &cache,
            clip_rect,
            query: query_owned.as_deref(),
            own_pid,
            own_hwnds: &own_set,
            occluding_rects: &own_window_rects,
            max_elements: MAX_INSPECT_ELEMENTS,
            deadline,
            visits: 0,
            timed_out: false,
            out: Vec::new(),
        };
        walk_tree(&mut ctx, &root, 0);
        let truncated = ctx.out.len() >= MAX_INSPECT_ELEMENTS || ctx.visits >= MAX_VISITS;
        Ok((ctx.out, truncated, ctx.timed_out))
    })?;

    match timed {
        TimedOutcome::TimedOut => Ok(format!(
            "前台窗口「{}」控件树遍历超过 {}ms 已自动降级跳过（可能界面元素过多或响应缓慢）。请改用 look 截取画面后按视觉坐标操作。",
            title_owned,
            UIA_HARD_TIMEOUT.as_millis()
        )),
        TimedOutcome::Completed((out, truncated, soft_timeout)) => {
            if out.is_empty() {
                if let Some(q) = query {
                    return Ok(format!(
                        "前台窗口「{}」中没有名称包含「{}」的可点击元素。可以换个关键词，或不带 query 查看全部元素。",
                        title_owned, q
                    ));
                }
                let hint = if soft_timeout {
                    "控件树遍历耗时接近上限"
                } else {
                    "可能是全自绘界面或未暴露无障碍信息"
                };
                return Ok(format!(
                    "前台窗口「{}」没有读取到可点击元素（{}）。请改用 look 查看界面并用 image_x/image_y 操作。",
                    title_owned, hint
                ));
            }
            let scope = query.map(|q| format!("名称包含「{}」的", q)).unwrap_or_default();
            let mut text = format!(
                "前台窗口「{}」{}可点击元素（坐标为中心点物理像素，可用于 click 的 x/y；带图定位推荐用 look + element_id）：\n",
                title_owned, scope
            );
            for (index, element) in out.iter().enumerate() {
                let name = if element.name.is_empty() {
                    String::new()
                } else {
                    format!(" \"{}\"", element.name)
                };
                text.push_str(&format!(
                    "[{}] {}{} ({}, {}) 范围[{}x{}]\n",
                    index + 1,
                    element.role,
                    name,
                    element.center.0,
                    element.center.1,
                    element.rect.width(),
                    element.rect.height()
                ));
            }
            if truncated || soft_timeout {
                text.push_str("（元素较多或接近超时，只列出了一部分；找不到目标时传 query 按名称筛选，或使用 look）\n");
            }
            Ok(text)
        }
    }
}

/// 描述某坐标处的元素，用作点击后的实时反馈；在独立 STA 线程 + 短超时内安全运行，失败返回 None
pub fn describe_point(x: i32, y: i32) -> Option<String> {
    let timed = run_in_sta_with_timeout(UIA_POINT_TIMEOUT, move |_| {
        let automation = UIAutomation::new_direct().map_err(|e| e.to_string())?;
        let element = automation
            .element_from_point(Point::new(x, y))
            .map_err(|e| e.to_string())?;
        let label = element
            .get_control_type()
            .ok()
            .and_then(actionable_label)
            .unwrap_or("元素");
        let name = element
            .get_name()
            .ok()
            .map(|n| truncate(&n, MAX_NAME_CHARS))
            .filter(|n| !n.is_empty());
        Ok(match name {
            Some(n) => format!("{}「{}」", label, n),
            None => label.to_string(),
        })
    })
    .ok()?;
    match timed {
        TimedOutcome::Completed(text) => Some(text),
        TimedOutcome::TimedOut => None,
    }
}

/// 快速检查当前键盘焦点所在 UIA 元素是否为密码框（在独立 STA 线程 + 短超时运行，失败默认 false）
pub fn is_focused_password() -> bool {
    let timed = run_in_sta_with_timeout(Duration::from_millis(120), |_| {
        let automation = UIAutomation::new_direct().map_err(|e| e.to_string())?;
        let focused = automation.get_focused_element().map_err(|e| e.to_string())?;
        Ok(focused.is_password().unwrap_or(false))
    });
    matches!(timed, Ok(TimedOutcome::Completed(true)))
}

/// 快速检查屏幕物理坐标处的 UIA 元素是否为密码框（在独立 STA 线程 + 短超时运行，失败默认 false）
pub fn is_point_password(x: i32, y: i32) -> bool {
    let timed = run_in_sta_with_timeout(Duration::from_millis(120), move |_| {
        let automation = UIAutomation::new_direct().map_err(|e| e.to_string())?;
        let element = automation
            .element_from_point(Point::new(x, y))
            .map_err(|e| e.to_string())?;
        Ok(element.is_password().unwrap_or(false))
    });
    matches!(timed, Ok(TimedOutcome::Completed(true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_keeps_char_boundaries() {
        assert_eq!(truncate("  表情  ", 32), "表情");
        assert_eq!(truncate("搜索框", 2), "搜索…");
        assert_eq!(truncate("abc", 10), "abc");
    }

    #[test]
    fn query_matches_names_case_insensitively() {
        assert!(matches_query("发送(S)", Some("发送")));
        assert!(matches_query("Send", Some("send")));
        assert!(!matches_query("表情", Some("发送")));
        assert!(matches_query("", None));
    }

    #[test]
    fn actionable_label_covers_common_controls() {
        assert_eq!(actionable_label(ControlType::Button), Some("按钮"));
        assert_eq!(actionable_label(ControlType::Edit), Some("编辑框"));
        assert_eq!(actionable_label(ControlType::Image), None);
        assert_eq!(actionable_label(ControlType::Pane), None);
    }

    #[test]
    fn hard_timeout_aborts_blocking_uia_thread_without_stalling() {
        let start = Instant::now();
        let outcome = run_in_sta_with_timeout(Duration::from_millis(120), |_| {
            std::thread::sleep(Duration::from_millis(600));
            Ok(42usize)
        })
        .expect("spawns STA thread");
        let elapsed = start.elapsed();
        assert_eq!(outcome, TimedOutcome::TimedOut);
        assert!(
            elapsed < Duration::from_millis(400),
            "硬超时应在规定窗口附近准时返回，实际耗时 {:?}",
            elapsed
        );
    }

    #[test]
    fn filters_own_process_hwnd_and_occluded_rects() {
        let own_pid = 4242;
        let own_hwnds: HashSet<isize> = [1001].into_iter().collect();
        let own_rects = vec![ScreenRect {
            left: 100,
            top: 100,
            right: 400,
            bottom: 400,
        }];

        // 本进程 PID 被过滤
        assert!(is_own_candidate(
            Some(own_pid),
            9999,
            (50, 50),
            own_pid,
            &own_hwnds,
            &own_rects
        ));
        // 本进程窗口句柄被过滤
        assert!(is_own_candidate(
            Some(8888),
            1001,
            (50, 50),
            own_pid,
            &own_hwnds,
            &own_rects
        ));
        // 落在 Yachiyo 可见窗口矩形内的中心点被过滤
        assert!(is_own_candidate(
            Some(8888),
            2002,
            (250, 250),
            own_pid,
            &own_hwnds,
            &own_rects
        ));
        // 外部进程且不重叠的节点放行
        assert!(!is_own_candidate(
            Some(8888),
            2002,
            (500, 500),
            own_pid,
            &own_hwnds,
            &own_rects
        ));
    }

    #[test]
    fn som_collection_degrades_gracefully_when_no_targets() {
        let outcome = collect_som_elements(SomCollectRequest {
            target_hwnds: Vec::new(),
            clip_rect: ScreenRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            own_pid: 1,
            own_hwnds: Vec::new(),
            own_window_rects: Vec::new(),
            target_rects: Vec::new(),
        });
        assert!(matches!(outcome, SomCollectionOutcome::Degraded { .. }));
    }
}
