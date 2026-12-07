//! 桌面操控三级风控分类、动作意图提取与视觉停滞熔断状态机。
//!
//! 风险分层契约：
//! - `Low`（只读观察/等待：`look`、`screenshot`、`snapshot`、`inspect`、`wait`）：已授权控制会话内自动放行；
//! - `Medium`（常规交互：`click`/`right_click`/`move`/`scroll`/`drag`/常规 `type`/常规 `shortcut`/`app` 启动或聚焦）：
//!   默认「每步确认（安全档）」，支持切换为「本次控制会话自动放行（仅内存态）」；
//! - `High`（高风险操作：首次开启屏幕接管、高危快捷键、`is_password` 密码框、UIPI 提权/系统边界、`app(close)`）：
//!   强制人工逐次确认，不受 `FullAuto` 或会话自动放行豁免。

use super::input;
use super::vision::{CaptureSnapshot, ScreenDiffStats, ScreenFingerprint, ScreenRect};
use serde::{Deserialize, Serialize};

/// 桌面操控会话基础授权键（仅内存态：表示用户已同意开启本会话屏幕控制，低风险只读可自动放行）
pub const DESKTOP_SESSION_AUTH_KEY: &str = "windows_mcp:session_authorized";
/// 中风险常规交互的会话级自动放行键（仅内存态：支持在「每步确认」与「会话自动放行」间切换）
pub const DESKTOP_MEDIUM_AUTO_KEY: &str = "windows_mcp:medium_auto_approve";

/// 连续「交互动作 → look」后画面几乎无变化达到该周期数时触发视觉停滞熔断
pub const STALL_THRESHOLD_CYCLES: u32 = 3;
/// 连续未调用 `look` 的盲操作上限，达到后触发保护性停滞熔断
pub const MAX_BLIND_MUTATING_ACTIONS: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputerRiskTier {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputerRiskReason {
    FirstTakeover,
    HighRiskShortcut,
    PasswordField,
    ElevatedWindow,
    SystemBoundary,
    AppClose,
    UipiBlocked,
    VisualStall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetCoords {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerPermissionMeta {
    pub kind: &'static str,
    pub risk_tier: String,
    pub risk_reasons: Vec<ComputerRiskReason>,
    pub action_summary: String,
    pub intent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coordinates: Option<TargetCoords>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_title: Option<String>,
    pub is_password: bool,
    pub allow_session_toggle: bool,
    pub session_auto_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// 风险评估输入上下文（由 Win32 与快照状态构造，测试可完全脱离桌面构造）
#[derive(Debug, Clone, Default)]
pub struct RiskContext {
    pub session_authorized: bool,
    pub session_auto_enabled: bool,
    pub snapshot: Option<CaptureSnapshot>,
    pub foreground_window_title: Option<String>,
    pub foreground_process_exe: Option<String>,
    pub foreground_class_name: Option<String>,
    pub foreground_elevated: bool,
    pub target_point_window_title: Option<String>,
    pub target_point_process_exe: Option<String>,
    pub target_point_elevated: bool,
    pub focused_is_password: bool,
    pub point_is_password: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RiskAssessment {
    pub tier: ComputerRiskTier,
    pub reasons: Vec<ComputerRiskReason>,
    pub action_summary: String,
    pub intent: String,
    pub target_label: Option<String>,
    pub coordinates: Option<TargetCoords>,
    pub window_title: Option<String>,
    pub is_password: bool,
    pub is_mutating_action: bool,
}

impl RiskAssessment {
    pub fn into_permission_meta(&self, session_auto_enabled: bool, detail: Option<String>) -> ComputerPermissionMeta {
        let risk_tier = match self.tier {
            ComputerRiskTier::Low => "low",
            ComputerRiskTier::Medium => "medium",
            ComputerRiskTier::High => "high",
        };
        ComputerPermissionMeta {
            kind: "computer_control",
            risk_tier: risk_tier.to_string(),
            risk_reasons: self.reasons.clone(),
            action_summary: self.action_summary.clone(),
            intent: self.intent.clone(),
            target_label: self.target_label.clone(),
            coordinates: self.coordinates,
            window_title: self.window_title.clone(),
            is_password: self.is_password,
            // 仅中风险常规交互允许切换「本次控制会话自动放行」，高风险强制逐次确认
            allow_session_toggle: self.tier == ComputerRiskTier::Medium,
            session_auto_enabled,
            detail,
        }
    }
}

/// 构造人工协助（UIPI 拦截 / 画面停滞熔断）弹窗所需的风控元数据
pub fn assist_permission_meta(
    reason: ComputerRiskReason,
    action_summary: impl Into<String>,
    window_title: Option<String>,
    detail: impl Into<String>,
    session_auto_enabled: bool,
) -> ComputerPermissionMeta {
    let summary = action_summary.into();
    let intent = match reason {
        ComputerRiskReason::UipiBlocked | ComputerRiskReason::ElevatedWindow => {
            "高权限窗口拦截 (UIPI)，需要人工介入处理".to_string()
        }
        ComputerRiskReason::VisualStall => "画面连续无变化，已自动暂停防死循环".to_string(),
        _ => "需要人工协助后继续".to_string(),
    };
    ComputerPermissionMeta {
        kind: "computer_control",
        risk_tier: "assist".to_string(),
        risk_reasons: vec![reason],
        action_summary: summary,
        intent,
        target_label: None,
        coordinates: None,
        window_title,
        is_password: false,
        allow_session_toggle: false,
        session_auto_enabled,
        detail: Some(detail.into()),
    }
}

pub fn strip_windows_mcp_prefix(full_name: &str) -> Option<&str> {
    full_name.strip_prefix(super::TOOL_PREFIX)
}

pub fn is_read_only_computer_action(action: &str) -> bool {
    matches!(action, "look" | "screenshot" | "snapshot" | "inspect" | "wait")
}

/// 判定快捷键是否属于不可逆或系统边界高危组合键
pub fn is_high_risk_shortcut(raw_shortcut: &str) -> bool {
    let Ok(keys) = input::parse_shortcut(raw_shortcut) else {
        return false;
    };
    const VK_CTRL: u16 = 0x11;
    const VK_SHIFT: u16 = 0x10;
    const VK_ALT: u16 = 0x12;
    const VK_WIN: u16 = 0x5B;
    const VK_DELETE: u16 = 0x2E;
    const VK_ESCAPE: u16 = 0x1B;
    const VK_SPACE: u16 = 0x20;
    const VK_F4: u16 = 0x73;

    let has = |vk: u16| keys.iter().any(|k| k.vk == vk);
    let has_ctrl = has(VK_CTRL);
    let has_shift = has(VK_SHIFT);
    let has_alt = has(VK_ALT);
    let has_win = has(VK_WIN);

    // 任意带 Delete 键的操作（含单个 Delete、Shift+Delete、Ctrl+Alt+Delete）
    if has(VK_DELETE) {
        return true;
    }
    // Alt+F4 / Ctrl+F4 关闭窗口或标签页
    if (has_alt || has_ctrl) && has(VK_F4) {
        return true;
    }
    // Ctrl+W / Ctrl+Shift+W / Ctrl+Q 关闭标签或退出应用
    if has_ctrl && (has(b'W' as u16) || has(b'Q' as u16)) {
        return true;
    }
    // Win+R（运行命令）、Win+L（锁屏）、Win+X（系统快捷菜单）
    if has_win && (has(b'R' as u16) || has(b'L' as u16) || has(b'X' as u16)) {
        return true;
    }
    // Ctrl+Shift+Esc（任务管理器）
    if has_ctrl && has_shift && has(VK_ESCAPE) {
        return true;
    }
    // Alt+Space（系统窗口菜单 / Quick Entry 默认快捷键）
    if has_alt && has(VK_SPACE) {
        return true;
    }
    false
}

fn is_system_boundary_exe(exe: Option<&str>) -> bool {
    let Some(raw) = exe else { return false };
    let stem = raw
        .trim()
        .to_ascii_lowercase()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .strip_suffix(".exe")
        .unwrap_or("")
        .to_string();
    matches!(
        stem.as_str(),
        "consent"
            | "taskmgr"
            | "regedit"
            | "mmc"
            | "secpol"
            | "gpedit"
            | "cmd"
            | "powershell"
            | "pwsh"
            | "wt"
            | "systemsettings"
            | "control"
            | "diskpart"
            | "msiexec"
            | "uac"
    )
}

fn is_sensitive_window_title_or_class(title: Option<&str>, class_name: Option<&str>) -> bool {
    let title_lower = title.unwrap_or("").to_ascii_lowercase();
    let class_lower = class_name.unwrap_or("").to_ascii_lowercase();
    if class_lower.contains("credential dialog") || class_lower.contains("taskmanagerwindow") {
        return true;
    }
    [
        "用户账户控制",
        "user account control",
        "windows 安全中心",
        "windows security",
        "确认删除",
        "删除文件",
        "删除文件夹",
        "delete file",
        "delete folder",
        "任务管理器",
        "task manager",
        "注册表编辑器",
        "registry editor",
        "管理员:",
        "administrator:",
    ]
    .iter()
    .any(|pattern| title_lower.contains(pattern))
}

fn push_unique(reasons: &mut Vec<ComputerRiskReason>, reason: ComputerRiskReason) {
    if !reasons.contains(&reason) {
        reasons.push(reason);
    }
}

/// 尝试从 `args` + `CaptureSnapshot` 解析目标坐标与可读标签（纯只读解析，不修改全局快照）
fn resolve_target_preview(
    args: &serde_json::Value,
    prefix: &str,
    snapshot: Option<&CaptureSnapshot>,
) -> (Option<String>, Option<TargetCoords>, bool) {
    let eid_key = format!("{prefix}element_id");
    let x_key = format!("{prefix}x");
    let y_key = format!("{prefix}y");
    let ix_key = format!("{prefix}image_x");
    let iy_key = format!("{prefix}image_y");

    if let Some(eid) = args.get(&eid_key).and_then(|v| v.as_u64()).and_then(|n| u32::try_from(n).ok()) {
        if let Some(snap) = snapshot {
            if let Some(elem) = snap.elements.iter().find(|e| e.id == eid) {
                let label = if elem.name.is_empty() {
                    format!("[{}] {}", elem.id, elem.role)
                } else {
                    format!("[{}] {}「{}」", elem.id, elem.role, elem.name)
                };
                return (
                    Some(label),
                    Some(TargetCoords {
                        x: elem.center.0,
                        y: elem.center.1,
                    }),
                    elem.is_password,
                );
            }
        }
        return (Some(format!("控件 #{eid}")), None, false);
    }

    if let (Some(x), Some(y)) = (
        args.get(&x_key).and_then(|v| v.as_f64()).filter(|v| v.is_finite()),
        args.get(&y_key).and_then(|v| v.as_f64()).filter(|v| v.is_finite()),
    ) {
        return (
            None,
            Some(TargetCoords {
                x: x.round() as i32,
                y: y.round() as i32,
            }),
            false,
        );
    }

    if let (Some(ix), Some(iy)) = (
        args.get(&ix_key).and_then(|v| v.as_f64()).filter(|v| v.is_finite()),
        args.get(&iy_key).and_then(|v| v.as_f64()).filter(|v| v.is_finite()),
    ) {
        if let Some(snap) = snapshot {
            if let Some((sx, sy)) = snap.mapping.to_screen(ix, iy) {
                return (
                    Some(format!("图坐标 ({}, {})", ix.round() as i32, iy.round() as i32)),
                    Some(TargetCoords { x: sx, y: sy }),
                    false,
                );
            }
        }
        return (
            Some(format!("图坐标 ({}, {})", ix.round() as i32, iy.round() as i32)),
            None,
            false,
        );
    }

    (None, None, false)
}

/// 从工具调用参数推导目标屏幕物理点（供运行时探测该坐标下的目标窗口提权与密码框属性）
pub fn preview_target_coordinates(
    tool_name: &str,
    args: &serde_json::Value,
    snapshot: Option<&CaptureSnapshot>,
) -> Option<(i32, i32)> {
    let action = strip_windows_mcp_prefix(tool_name).unwrap_or(tool_name);
    let prefix = if action == "drag" { "to_" } else { "" };
    resolve_target_preview(args, prefix, snapshot)
        .1
        .map(|c| (c.x, c.y))
}

/// 对桌面操控工具调用执行三级风控判定，并产出人类可读的意图与目标摘要
pub fn assess_computer_action(
    tool_name: &str,
    args: &serde_json::Value,
    ctx: &RiskContext,
) -> RiskAssessment {
    let action = strip_windows_mcp_prefix(tool_name).unwrap_or(tool_name);
    let mut reasons = Vec::new();
    if !ctx.session_authorized {
        push_unique(&mut reasons, ComputerRiskReason::FirstTakeover);
    }

    let snapshot_ref = ctx.snapshot.as_ref();
    let (target_label, coordinates, som_password) = if action == "drag" {
        let (from_lbl, _, from_pwd) = resolve_target_preview(args, "from_", snapshot_ref);
        let (to_lbl, to_coords, to_pwd) = resolve_target_preview(args, "to_", snapshot_ref);
        let combined = match (from_lbl, to_lbl) {
            (Some(a), Some(b)) => Some(format!("{a} → {b}")),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        (combined, to_coords, from_pwd || to_pwd)
    } else {
        resolve_target_preview(args, "", snapshot_ref)
    };

    let window_title = ctx
        .target_point_window_title
        .clone()
        .or_else(|| ctx.foreground_window_title.clone())
        .filter(|s| !s.trim().is_empty());

    let mut is_password = som_password || ctx.point_is_password;
    if action == "type" && target_label.is_none() && coordinates.is_none() && ctx.focused_is_password {
        is_password = true;
    }

    let is_mutating_action = !is_read_only_computer_action(action);

    let (intent, action_summary) = match action {
        "look" => {
            let scope = args.get("scope").and_then(|v| v.as_str()).unwrap_or("window");
            let scope_text = if scope == "screen" { "全屏画面" } else { "前台窗口" };
            (
                format!("查看{scope_text}"),
                format!("正在截取{scope_text}"),
            )
        }
        "screenshot" => ("保存桌面截图".to_string(), "正在保存整个桌面截图".to_string()),
        "snapshot" => ("枚举屏幕与窗口拓扑".to_string(), "正在获取显示器与窗口列表".to_string()),
        "inspect" => {
            let q = args.get("query").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
            let intent = if q.is_empty() {
                "扫描前台窗口控件".to_string()
            } else {
                format!("搜索控件「{q}」")
            };
            (intent.clone(), format!("正在{intent}"))
        }
        "wait" => {
            let ms = args.get("duration_ms").and_then(|v| v.as_u64()).unwrap_or(500);
            (format!("等待 {ms}ms"), format!("正在等待界面响应 ({ms}ms)"))
        }
        "click" | "right_click" => {
            let button = if action == "right_click" {
                "右键"
            } else {
                match args.get("button").and_then(|v| v.as_str()) {
                    Some("right") => "右键",
                    Some("middle") => "中键",
                    _ => "左键",
                }
            };
            let clicks = args.get("clicks").and_then(|v| v.as_u64()).unwrap_or(1);
            let click_kind = match clicks {
                2 => "双击",
                3 => "三击",
                _ => "单击",
            };
            let verb = format!("{button}{click_kind}");
            let summary = format_target_summary(&verb, target_label.as_deref(), coordinates);
            (verb, summary)
        }
        "move" => (
            "移动鼠标指针".to_string(),
            format_target_summary("移动光标至", target_label.as_deref(), coordinates),
        ),
        "scroll" => {
            let dir = match args.get("direction").and_then(|v| v.as_str()) {
                Some("up") => "向上",
                Some("left") => "向左",
                Some("right") => "向右",
                _ => "向下",
            };
            let amount = args.get("amount").and_then(|v| v.as_u64()).unwrap_or(3);
            let verb = format!("{dir}滚动 {amount} 格");
            let summary = format_target_summary(&verb, target_label.as_deref(), coordinates);
            (verb, summary)
        }
        "drag" => (
            "拖拽鼠标".to_string(),
            format_target_summary("拖拽", target_label.as_deref(), coordinates),
        ),
        "type" => {
            let char_count = args
                .get("text")
                .and_then(|v| v.as_str())
                .map(|s| s.chars().count())
                .unwrap_or(0);
            let verb = if is_password {
                format!("向密码框键入文本 ({char_count} 字符)")
            } else {
                format!("输入文本 ({char_count} 字符)")
            };
            let summary = format_target_summary(&verb, target_label.as_deref(), coordinates);
            (verb, summary)
        }
        "shortcut" => {
            let label = args.get("shortcut").and_then(|v| v.as_str()).unwrap_or("").trim();
            if is_high_risk_shortcut(label) {
                push_unique(&mut reasons, ComputerRiskReason::HighRiskShortcut);
            }
            let verb = format!("发送快捷键 [{label}]");
            (verb.clone(), format!("正在{verb}"))
        }
        "app" => {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
            let op = args.get("action").and_then(|v| v.as_str()).unwrap_or("launch").trim();
            let op_label = match op {
                "close" => {
                    push_unique(&mut reasons, ComputerRiskReason::AppClose);
                    "关闭应用"
                }
                "focus" => "切换应用",
                _ => "启动应用",
            };
            if is_system_boundary_exe(Some(name)) {
                push_unique(&mut reasons, ComputerRiskReason::SystemBoundary);
            }
            let verb = format!("{op_label}「{name}」");
            (verb.clone(), format!("正在{verb}"))
        }
        other => (format!("执行桌面操作 {other}"), format!("正在执行 {other}")),
    };

    // 高风险环境边界检查：密码框 / UIPI 提权窗口 / 系统敏感窗口
    if is_password && matches!(action, "type" | "click" | "right_click" | "drag") {
        push_unique(&mut reasons, ComputerRiskReason::PasswordField);
    }
    if is_mutating_action {
        if ctx.target_point_elevated || ctx.foreground_elevated {
            push_unique(&mut reasons, ComputerRiskReason::ElevatedWindow);
        }
        if is_system_boundary_exe(ctx.target_point_process_exe.as_deref())
            || is_system_boundary_exe(ctx.foreground_process_exe.as_deref())
            || is_sensitive_window_title_or_class(
                window_title.as_deref(),
                ctx.foreground_class_name.as_deref(),
            )
        {
            push_unique(&mut reasons, ComputerRiskReason::SystemBoundary);
        }
    }

    let tier = if !reasons.is_empty() {
        ComputerRiskTier::High
    } else if is_read_only_computer_action(action) {
        ComputerRiskTier::Low
    } else {
        ComputerRiskTier::Medium
    };

    RiskAssessment {
        tier,
        reasons,
        action_summary,
        intent,
        target_label,
        coordinates,
        window_title,
        is_password,
        is_mutating_action,
    }
}

fn format_target_summary(
    verb: &str,
    target_label: Option<&str>,
    coordinates: Option<TargetCoords>,
) -> String {
    match (target_label, coordinates) {
        (Some(label), Some(c)) => format!("正在{verb} {label} ({}, {})", c.x, c.y),
        (Some(label), None) => format!("正在{verb} {label}"),
        (None, Some(c)) => format!("正在{verb} ({}, {})", c.x, c.y),
        (None, None) => format!("正在{verb}"),
    }
}

/// 画面停滞熔断跟踪器（每次 Agent 运行独立实例）
#[derive(Debug, Clone)]
pub struct VisualStallTracker {
    prev_capture: Option<(ScreenFingerprint, Option<isize>, ScreenRect)>,
    pending_mutating_actions: u32,
    stalled_cycles: u32,
    blind_actions: u32,
    last_diff: Option<ScreenDiffStats>,
}

impl Default for VisualStallTracker {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum StallVerdict {
    Ok,
    Stalled {
        cycles: u32,
        detail: String,
    },
}

impl VisualStallTracker {
    pub fn new() -> Self {
        Self {
            prev_capture: None,
            pending_mutating_actions: 0,
            stalled_cycles: 0,
            blind_actions: 0,
            last_diff: None,
        }
    }

    /// 记录一次会改变界面的控制动作执行完成；若连续未调用 `look` 超过阈值同样熔断
    pub fn record_mutating_action(&mut self, tool_name: &str) -> StallVerdict {
        let action = strip_windows_mcp_prefix(tool_name).unwrap_or(tool_name);
        if matches!(
            action,
            "click" | "right_click" | "drag" | "type" | "shortcut" | "scroll" | "app"
        ) {
            self.pending_mutating_actions += 1;
            self.blind_actions += 1;
            if action == "app" {
                // 切换/关闭应用后重建对比基线
                self.prev_capture = None;
                self.stalled_cycles = 0;
            }
            if self.blind_actions >= MAX_BLIND_MUTATING_ACTIONS {
                return StallVerdict::Stalled {
                    cycles: self.blind_actions,
                    detail: format!(
                        "已连续执行 {} 步操作但未重新观察屏幕，为防盲操作死循环已自动暂停",
                        self.blind_actions
                    ),
                };
            }
        }
        StallVerdict::Ok
    }

    /// 记录一次 `look` 截屏指纹：仅当上次 `look` 之后确实执行过交互动作且同一窗口/区域画面几乎无变化时累加停滞周期
    pub fn record_look(
        &mut self,
        fingerprint: ScreenFingerprint,
        target_hwnd: Option<isize>,
        region: ScreenRect,
    ) -> StallVerdict {
        self.blind_actions = 0;
        let had_actions = self.pending_mutating_actions > 0;
        self.pending_mutating_actions = 0;

        if had_actions {
            if let Some((ref prev_fp, prev_hwnd, prev_region)) = self.prev_capture {
                if prev_hwnd == target_hwnd && prev_region == region {
                    let diff = prev_fp.diff(&fingerprint);
                    self.last_diff = Some(diff);
                    if diff.is_nearly_identical() {
                        self.stalled_cycles += 1;
                    } else {
                        self.stalled_cycles = 0;
                    }
                } else {
                    self.stalled_cycles = 0;
                    self.last_diff = None;
                }
            }
        }

        self.prev_capture = Some((fingerprint, target_hwnd, region));

        if self.stalled_cycles >= STALL_THRESHOLD_CYCLES {
            let diff = self.last_diff.unwrap_or(ScreenDiffStats {
                mean_abs_diff: 0.0,
                changed_cells: 0,
                total_cells: 1024,
            });
            return StallVerdict::Stalled {
                cycles: self.stalled_cycles,
                detail: format!(
                    "连续 {} 步执行动作后画面几乎无变化（变化区块 {}/{}，平均像素差 {:.2}），疑似点击失效或界面卡死",
                    self.stalled_cycles, diff.changed_cells, diff.total_cells, diff.mean_abs_diff
                ),
            };
        }

        StallVerdict::Ok
    }

    /// 人工处理并恢复后重置计数，从最新画面重新起步
    pub fn reset_after_assist(&mut self) {
        self.pending_mutating_actions = 0;
        self.stalled_cycles = 0;
        self.blind_actions = 0;
        self.prev_capture = None;
        self.last_diff = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computer::vision::{CaptureMapping, SomElement, VirtualScreenBounds};
    use serde_json::json;

    fn sample_snapshot(is_password: bool) -> CaptureSnapshot {
        let vs = VirtualScreenBounds {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        };
        CaptureSnapshot {
            sequence: 1,
            mapping: CaptureMapping {
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                image_width: 1280,
                image_height: 720,
            },
            virtual_screen: vs,
            monitors: Vec::new(),
            target_hwnd: Some(1001),
            window_title: Some("无标题 - 记事本".to_string()),
            elements: vec![SomElement {
                id: 5,
                role: if is_password { "编辑框" } else { "按钮" },
                name: if is_password { "密码".to_string() } else { "保存".to_string() },
                automation_id: "target_5".to_string(),
                rect: ScreenRect {
                    left: 300,
                    top: 200,
                    right: 380,
                    bottom: 240,
                },
                center: (340, 220),
                is_password,
            }],
            som_degraded_reason: None,
            captured_at_ms: 1000,
            fingerprint: None,
        }
    }

    #[test]
    fn enforces_high_risk_on_first_takeover_and_allows_low_risk_after_auth() {
        let unauth_ctx = RiskContext {
            session_authorized: false,
            ..Default::default()
        };
        let first_look = assess_computer_action("mcp__windows_mcp__look", &json!({}), &unauth_ctx);
        assert_eq!(first_look.tier, ComputerRiskTier::High);
        assert!(first_look.reasons.contains(&ComputerRiskReason::FirstTakeover));

        let auth_ctx = RiskContext {
            session_authorized: true,
            ..Default::default()
        };
        for tool in ["look", "screenshot", "snapshot", "inspect", "wait"] {
            let full = format!("mcp__windows_mcp__{tool}");
            let res = assess_computer_action(&full, &json!({}), &auth_ctx);
            assert_eq!(res.tier, ComputerRiskTier::Low, "tool {tool} should be Low");
            assert!(res.reasons.is_empty());
        }
    }

    #[test]
    fn classifies_medium_and_high_risk_interactions_accurately() {
        let mut ctx = RiskContext {
            session_authorized: true,
            snapshot: Some(sample_snapshot(false)),
            foreground_window_title: Some("无标题 - 记事本".to_string()),
            foreground_process_exe: Some("notepad.exe".to_string()),
            ..Default::default()
        };

        // 普通点击 / 输入 / 滚动 / 常规快捷键 -> Medium
        let click = assess_computer_action("mcp__windows_mcp__click", &json!({ "element_id": 5 }), &ctx);
        assert_eq!(click.tier, ComputerRiskTier::Medium);
        assert_eq!(click.target_label.as_deref(), Some("[5] 按钮「保存」"));
        assert_eq!(click.coordinates, Some(TargetCoords { x: 340, y: 220 }));
        assert!(click.into_permission_meta(false, None).allow_session_toggle);

        let normal_shortcut = assess_computer_action(
            "mcp__windows_mcp__shortcut",
            &json!({ "shortcut": "ctrl+s" }),
            &ctx,
        );
        assert_eq!(normal_shortcut.tier, ComputerRiskTier::Medium);

        // 高危快捷键 -> High
        for combo in ["Alt+F4", "win+r", "Ctrl+W", "Delete", "shift+delete", "ctrl+shift+esc"] {
            let res = assess_computer_action(
                "mcp__windows_mcp__shortcut",
                &json!({ "shortcut": combo }),
                &ctx,
            );
            assert_eq!(res.tier, ComputerRiskTier::High, "combo {combo} must be High");
            assert!(res.reasons.contains(&ComputerRiskReason::HighRiskShortcut));
            assert!(!res.into_permission_meta(true, None).allow_session_toggle);
        }

        // 密码框输入 -> High
        ctx.snapshot = Some(sample_snapshot(true));
        let pwd_type = assess_computer_action(
            "mcp__windows_mcp__type",
            &json!({ "element_id": 5, "text": "hunter2" }),
            &ctx,
        );
        assert_eq!(pwd_type.tier, ComputerRiskTier::High);
        assert!(pwd_type.is_password);
        assert!(pwd_type.reasons.contains(&ComputerRiskReason::PasswordField));

        // 提权窗口 UIPI 边界 -> High
        ctx.snapshot = Some(sample_snapshot(false));
        ctx.foreground_elevated = true;
        let elevated = assess_computer_action("mcp__windows_mcp__click", &json!({ "element_id": 5 }), &ctx);
        assert_eq!(elevated.tier, ComputerRiskTier::High);
        assert!(elevated.reasons.contains(&ComputerRiskReason::ElevatedWindow));

        // 关闭应用 -> High
        ctx.foreground_elevated = false;
        let close_app = assess_computer_action(
            "mcp__windows_mcp__app",
            &json!({ "name": "notepad", "action": "close" }),
            &ctx,
        );
        assert_eq!(close_app.tier, ComputerRiskTier::High);
        assert!(close_app.reasons.contains(&ComputerRiskReason::AppClose));
    }

    #[test]
    fn stall_tracker_triggers_only_after_repeated_unchanged_action_cycles() {
        let mut tracker = VisualStallTracker::new();
        let region = ScreenRect {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        };
        let static_fp = ScreenFingerprint::from_uniform(120);
        let changed_fp = ScreenFingerprint::from_uniform(200);

        // 第 1 次 look：建立基线
        assert_eq!(tracker.record_look(static_fp.clone(), Some(1), region), StallVerdict::Ok);

        // 连续 2 次无效动作 -> look 尚未到 3 周期不熔断
        for _ in 0..2 {
            assert_eq!(tracker.record_mutating_action("mcp__windows_mcp__click"), StallVerdict::Ok);
            assert_eq!(tracker.record_look(static_fp.clone(), Some(1), region), StallVerdict::Ok);
        }

        // 若画面产生明显变化，周期立即归零
        assert_eq!(tracker.record_mutating_action("mcp__windows_mcp__click"), StallVerdict::Ok);
        assert_eq!(tracker.record_look(changed_fp.clone(), Some(1), region), StallVerdict::Ok);

        // 再连续 3 步无效动作 -> look(与新基线 changed_fp 相同)：第 3 次触发熔断
        for step in 0..3 {
            assert_eq!(tracker.record_mutating_action("mcp__windows_mcp__click"), StallVerdict::Ok);
            let verdict = tracker.record_look(changed_fp.clone(), Some(1), region);
            if step < 2 {
                assert_eq!(verdict, StallVerdict::Ok);
            } else {
                assert!(matches!(verdict, StallVerdict::Stalled { cycles: 3, .. }));
            }
        }

        // 仅重复调用 look/wait 不计入停滞动作
        tracker.reset_after_assist();
        assert_eq!(tracker.record_look(static_fp.clone(), Some(1), region), StallVerdict::Ok);
        for _ in 0..5 {
            assert_eq!(tracker.record_mutating_action("mcp__windows_mcp__wait"), StallVerdict::Ok);
            assert_eq!(tracker.record_look(static_fp.clone(), Some(1), region), StallVerdict::Ok);
        }

        // 盲操作连续 6 次不调 look 也触发熔断
        for idx in 0..6 {
            let verdict = tracker.record_mutating_action("mcp__windows_mcp__click");
            if idx < 5 {
                assert_eq!(verdict, StallVerdict::Ok);
            } else {
                assert!(matches!(verdict, StallVerdict::Stalled { .. }));
            }
        }
    }
}
