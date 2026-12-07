//! 视觉捕获与 Set-of-Mark (SoM) 引擎：
//! 1. 统一三层坐标换算：模型层（归一化/缩放图坐标）↔ 物理与显示器逻辑坐标 ↔ `MOUSEEVENTF_VIRTUALDESK` (0..=65535)；
//! 2. 内置轻量 5x7 位图字体在截图上绘制高对比度防重叠 SoM 编号框；
//! 3. 绑定截屏快照上下文与 `element_id` 过期/失真校验，避免窗口切换或界面过期后盲点。

use base64::Engine;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// 送给模型的截图长边上限：1280 像素在各家视觉模型上约一千多 token，界面文字与图标仍清晰可辨
pub const MAX_IMAGE_EDGE: u32 = 1280;

/// 截屏快照默认有效期（毫秒）：超期后拒绝沿用旧 `element_id`，提示重新截屏
pub const CAPTURE_SNAPSHOT_TTL_MS: u64 = 120_000;

/// 工具输出中携带图片的标记：执行层把图片放在输出开头，Agent 循环取出后作为图片消息交给模型
const IMAGE_MARKER_START: &str = "<<yachiyo-image:";
const IMAGE_MARKER_END: &str = ">>\n";

/// 标准 96 DPI 基准，Windows 缩放比 = dpi / 96.0
pub const STANDARD_DPI: u32 = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualScreenBounds {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl VirtualScreenBounds {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.width > 0
            && self.height > 0
            && x >= self.left
            && y >= self.top
            && x < self.left + self.width
            && y < self.top + self.height
    }

    pub fn as_rect(&self) -> ScreenRect {
        ScreenRect {
            left: self.left,
            top: self.top,
            right: self.left + self.width,
            bottom: self.top + self.height,
        }
    }

    /// 第三层坐标换算：虚拟桌面物理像素 → Win32 `SendInput` `MOUSEEVENTF_VIRTUALDESK` 绝对坐标 `[0..=65535]`。
    /// 采用像素中心对齐 `(delta + 0.5) * 65536 / span`，消除多屏/4K 下的 1px 截断左偏，支持副屏负坐标。
    pub fn to_virtual_desk(&self, phys_x: i32, phys_y: i32) -> Result<(i32, i32), String> {
        if !self.contains(phys_x, phys_y) {
            return Err(format!(
                "坐标 ({}, {}) 超出虚拟桌面范围 ({}, {}) - ({}, {})",
                phys_x,
                phys_y,
                self.left,
                self.top,
                self.left + self.width - 1,
                self.top + self.height - 1
            ));
        }
        let map_axis = |value: i32, origin: i32, span: i32| -> i32 {
            let s = span.max(1) as f64;
            let normalized = (((value - origin) as f64) + 0.5) * 65536.0 / s;
            normalized.floor().clamp(0.0, 65535.0) as i32
        };
        Ok((
            map_axis(phys_x, self.left, self.width),
            map_axis(phys_y, self.top, self.height),
        ))
    }

    /// 供单测与诊断校核：把 `[0..=65535]` 映射回物理像素（模拟 Windows 内核还原公式）
    pub fn virtual_desk_to_phys(&self, dx: i32, dy: i32) -> (i32, i32) {
        let unmap_axis = |d: i32, origin: i32, span: i32| -> i32 {
            let s = span.max(1) as i64;
            let clamped = (d as i64).clamp(0, 65535);
            origin + ((clamped * s) / 65536) as i32
        };
        (
            unmap_axis(dx, self.left, self.width),
            unmap_axis(dy, self.top, self.height),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn is_valid(&self) -> bool {
        self.width() > 0 && self.height() > 0
    }

    pub fn center(&self) -> Option<(i32, i32)> {
        if !self.is_valid() {
            return None;
        }
        Some((
            self.left + self.width() / 2,
            self.top + self.height() / 2,
        ))
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.is_valid() && x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn intersect(&self, other: ScreenRect) -> Option<ScreenRect> {
        let rect = ScreenRect {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        };
        rect.is_valid().then_some(rect)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayMonitorInfo {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub dpi_x: u32,
    pub dpi_y: u32,
    pub is_primary: bool,
}

impl DisplayMonitorInfo {
    pub fn bounds(&self) -> ScreenRect {
        ScreenRect {
            left: self.left,
            top: self.top,
            right: self.left + self.width,
            bottom: self.top + self.height,
        }
    }

    pub fn scale_x(&self) -> f64 {
        self.dpi_x.max(1) as f64 / STANDARD_DPI as f64
    }

    pub fn scale_y(&self) -> f64 {
        self.dpi_y.max(1) as f64 / STANDARD_DPI as f64
    }

    pub fn scale_percent(&self) -> u32 {
        ((self.dpi_x.max(1) as f64 / STANDARD_DPI as f64) * 100.0).round() as u32
    }

    /// 物理虚拟桌面坐标 → 当前显示器内的逻辑像素坐标（相对该显示器左上角）
    pub fn phys_to_local_logical(&self, phys_x: i32, phys_y: i32) -> (f64, f64) {
        (
            (phys_x - self.left) as f64 / self.scale_x(),
            (phys_y - self.top) as f64 / self.scale_y(),
        )
    }

    /// 显示器内逻辑坐标 → 物理虚拟桌面像素坐标
    pub fn local_logical_to_phys(&self, logical_x: f64, logical_y: f64) -> (i32, i32) {
        (
            self.left + (logical_x * self.scale_x()).round() as i32,
            self.top + (logical_y * self.scale_y()).round() as i32,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalScreenPoint {
    pub monitor_index: usize,
    pub local_x: f64,
    pub local_y: f64,
    pub scale_x: f64,
    pub scale_y: f64,
    pub dpi_x: u32,
    pub dpi_y: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenLayout {
    pub virtual_screen: VirtualScreenBounds,
    pub monitors: Vec<DisplayMonitorInfo>,
}

impl ScreenLayout {
    /// 定位某物理像素点所属显示器；若正好落在各显示器外接包围盒缝隙中，回退到距离最近的显示器
    pub fn monitor_at(&self, phys_x: i32, phys_y: i32) -> Option<(usize, &DisplayMonitorInfo)> {
        if let Some((idx, m)) = self
            .monitors
            .iter()
            .enumerate()
            .find(|(_, m)| m.bounds().contains(phys_x, phys_y))
        {
            return Some((idx, m));
        }
        self.monitors.iter().enumerate().min_by_key(|(_, m)| {
            let b = m.bounds();
            let cx = phys_x.clamp(b.left, (b.right - 1).max(b.left));
            let cy = phys_y.clamp(b.top, (b.bottom - 1).max(b.top));
            let dx = (phys_x - cx) as i64;
            let dy = (phys_y - cy) as i64;
            dx * dx + dy * dy
        })
    }

    pub fn phys_to_logical(&self, phys_x: i32, phys_y: i32) -> Result<LogicalScreenPoint, String> {
        if !self.virtual_screen.contains(phys_x, phys_y) {
            return Err(format!(
                "物理坐标 ({}, {}) 超出虚拟桌面范围",
                phys_x, phys_y
            ));
        }
        let Some((monitor_index, monitor)) = self.monitor_at(phys_x, phys_y) else {
            return Ok(LogicalScreenPoint {
                monitor_index: 0,
                local_x: (phys_x - self.virtual_screen.left) as f64,
                local_y: (phys_y - self.virtual_screen.top) as f64,
                scale_x: 1.0,
                scale_y: 1.0,
                dpi_x: STANDARD_DPI,
                dpi_y: STANDARD_DPI,
            });
        };
        let (local_x, local_y) = monitor.phys_to_local_logical(phys_x, phys_y);
        Ok(LogicalScreenPoint {
            monitor_index,
            local_x,
            local_y,
            scale_x: monitor.scale_x(),
            scale_y: monitor.scale_y(),
            dpi_x: monitor.dpi_x,
            dpi_y: monitor.dpi_y,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageRect {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl ImageRect {
    pub fn width(&self) -> u32 {
        self.right.saturating_sub(self.left)
    }

    pub fn height(&self) -> u32 {
        self.bottom.saturating_sub(self.top)
    }

    pub fn intersects(&self, other: &ImageRect) -> bool {
        self.left < other.right
            && self.right > other.left
            && self.top < other.bottom
            && self.bottom > other.top
    }

    pub fn intersection_area(&self, other: &ImageRect) -> u64 {
        if !self.intersects(other) {
            return 0;
        }
        let w = (self.right.min(other.right) - self.left.max(other.left)) as u64;
        let h = (self.bottom.min(other.bottom) - self.top.max(other.top)) as u64;
        w * h
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureMapping {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub image_width: u32,
    pub image_height: u32,
}

impl CaptureMapping {
    pub fn scale_x(&self) -> f64 {
        self.image_width as f64 / self.width.max(1) as f64
    }

    pub fn scale_y(&self) -> f64 {
        self.image_height as f64 / self.height.max(1) as f64
    }

    pub fn region_rect(&self) -> ScreenRect {
        ScreenRect {
            left: self.left,
            top: self.top,
            right: self.left + self.width as i32,
            bottom: self.top + self.height as i32,
        }
    }

    /// 第一层（缩放图坐标）→ 第二层（屏幕物理像素坐标）；越出图片范围时返回 None
    pub fn to_screen(&self, image_x: f64, image_y: f64) -> Option<(i32, i32)> {
        if self.width == 0
            || self.height == 0
            || !(0.0..self.image_width as f64).contains(&image_x)
            || !(0.0..self.image_height as f64).contains(&image_y)
        {
            return None;
        }
        let raw_x = self.left as f64 + (image_x + 0.5) * self.width as f64 / self.image_width as f64;
        let raw_y = self.top as f64 + (image_y + 0.5) * self.height as f64 / self.image_height as f64;
        let max_x = self.left + self.width as i32 - 1;
        let max_y = self.top + self.height as i32 - 1;
        Some((
            (raw_x.floor() as i32).clamp(self.left, max_x),
            (raw_y.floor() as i32).clamp(self.top, max_y),
        ))
    }

    /// 第一层（模型归一化坐标 `[0.0, 1.0]`）→ 图上像素坐标
    pub fn normalized_to_image(&self, norm_x: f64, norm_y: f64) -> Option<(f64, f64)> {
        if self.image_width == 0
            || self.image_height == 0
            || !norm_x.is_finite()
            || !norm_y.is_finite()
            || !(0.0..=1.0).contains(&norm_x)
            || !(0.0..=1.0).contains(&norm_y)
        {
            return None;
        }
        let max_ix = (self.image_width as f64 - 1e-6).max(0.0);
        let max_iy = (self.image_height as f64 - 1e-6).max(0.0);
        Some((
            (norm_x * self.image_width as f64).min(max_ix),
            (norm_y * self.image_height as f64).min(max_iy),
        ))
    }

    /// 第一层（模型归一化坐标 `[0.0, 1.0]`）→ 第二层（屏幕物理像素坐标）
    pub fn normalized_to_screen(&self, norm_x: f64, norm_y: f64) -> Option<(i32, i32)> {
        let (ix, iy) = self.normalized_to_image(norm_x, norm_y)?;
        self.to_screen(ix, iy)
    }

    /// 三层全链路转换：缩放图坐标 → 物理像素 → `MOUSEEVENTF_VIRTUALDESK` (0..=65535)
    pub fn image_to_virtual_desk(
        &self,
        image_x: f64,
        image_y: f64,
        virtual_screen: VirtualScreenBounds,
    ) -> Result<(i32, i32), String> {
        let (px, py) = self.to_screen(image_x, image_y).ok_or_else(|| {
            format!(
                "图上坐标 ({}, {}) 超出截图范围 {}x{}",
                image_x, image_y, self.image_width, self.image_height
            )
        })?;
        virtual_screen.to_virtual_desk(px, py)
    }

    /// 三层全链路转换：归一化坐标 `[0.0, 1.0]` → 物理像素 → `MOUSEEVENTF_VIRTUALDESK` (0..=65535)
    pub fn normalized_to_virtual_desk(
        &self,
        norm_x: f64,
        norm_y: f64,
        virtual_screen: VirtualScreenBounds,
    ) -> Result<(i32, i32), String> {
        let (px, py) = self.normalized_to_screen(norm_x, norm_y).ok_or_else(|| {
            format!("归一化坐标 ({}, {}) 必须在 [0.0, 1.0] 范围内", norm_x, norm_y)
        })?;
        virtual_screen.to_virtual_desk(px, py)
    }

    /// 第二层（物理坐标）→ 第一层（缩放图浮点坐标）
    pub fn screen_to_image(&self, phys_x: i32, phys_y: i32) -> Option<(f64, f64)> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        if !self.region_rect().contains(phys_x, phys_y) {
            return None;
        }
        let ix = ((phys_x - self.left) as f64 + 0.5) * self.image_width as f64 / self.width as f64;
        let iy = ((phys_y - self.top) as f64 + 0.5) * self.image_height as f64 / self.height as f64;
        Some((
            ix.clamp(0.0, (self.image_width.saturating_sub(1)) as f64),
            iy.clamp(0.0, (self.image_height.saturating_sub(1)) as f64),
        ))
    }

    /// 物理边界框裁剪到捕获区域并映射到缩放图像素矩形
    pub fn screen_rect_to_image(&self, rect: ScreenRect) -> Option<ImageRect> {
        if self.width == 0 || self.height == 0 || self.image_width == 0 || self.image_height == 0 {
            return None;
        }
        let clipped = rect.intersect(self.region_rect())?;
        let map_x = |px: i32| -> u32 {
            let v = ((px - self.left) as f64 * self.image_width as f64 / self.width as f64).round();
            (v as i64).clamp(0, self.image_width as i64) as u32
        };
        let map_y = |py: i32| -> u32 {
            let v = ((py - self.top) as f64 * self.image_height as f64 / self.height as f64).round();
            (v as i64).clamp(0, self.image_height as i64) as u32
        };
        let mut left = map_x(clipped.left);
        let mut top = map_y(clipped.top);
        let mut right = map_x(clipped.right);
        let mut bottom = map_y(clipped.bottom);
        if right <= left {
            if left >= self.image_width {
                left = self.image_width.saturating_sub(1);
            }
            right = (left + 1).min(self.image_width);
        }
        if bottom <= top {
            if top >= self.image_height {
                top = self.image_height.saturating_sub(1);
            }
            bottom = (top + 1).min(self.image_height);
        }
        Some(ImageRect { left, top, right, bottom })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SomElement {
    pub id: u32,
    pub role: &'static str,
    pub name: String,
    pub automation_id: String,
    pub rect: ScreenRect,
    pub center: (i32, i32),
    pub is_password: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenFingerprint {
    pub grid: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenDiffStats {
    pub mean_abs_diff: f64,
    pub changed_cells: usize,
    pub total_cells: usize,
}

impl ScreenDiffStats {
    /// 当超过 99.8% 的 32x32 网格几乎无变化（容忍光标闪烁/秒表跳动）且全局平均亮度差极低时判定为停滞
    pub fn is_nearly_identical(&self) -> bool {
        self.mean_abs_diff < 1.5 && self.changed_cells <= 2
    }
}

impl ScreenFingerprint {
    pub const GRID_SIDE: usize = 32;

    /// 从紧密排列的 RGB 缓冲区采样 32x32 亮度均值指纹（在叠加 SoM 边框前计算，保证对比稳定）
    pub fn from_rgb(rgb: &[u8], width: u32, height: u32) -> Self {
        let side = Self::GRID_SIDE;
        let total = side * side;
        if width == 0 || height == 0 || rgb.len() < width as usize * height as usize * 3 {
            return Self {
                grid: vec![0; total],
            };
        }
        let mut grid = Vec::with_capacity(total);
        for gy in 0..side {
            let y0 = (gy as u64 * height as u64 / side as u64) as u32;
            let y1 = (((gy as u64 + 1) * height as u64).div_ceil(side as u64) as u32)
                .clamp(y0 + 1, height);
            for gx in 0..side {
                let x0 = (gx as u64 * width as u64 / side as u64) as u32;
                let x1 = (((gx as u64 + 1) * width as u64).div_ceil(side as u64) as u32)
                    .clamp(x0 + 1, width);
                let mut sum = 0u64;
                let mut count = 0u64;
                for y in y0..y1 {
                    let row = y as usize * width as usize * 3;
                    for x in x0..x1 {
                        let idx = row + x as usize * 3;
                        // Rec.601 亮度近似，避免浮点运算开销
                        let luma = (u64::from(rgb[idx]) * 77
                            + u64::from(rgb[idx + 1]) * 150
                            + u64::from(rgb[idx + 2]) * 29)
                            >> 8;
                        sum += luma;
                        count += 1;
                    }
                }
                grid.push((sum / count.max(1)) as u8);
            }
        }
        Self { grid }
    }

    pub fn from_uniform(value: u8) -> Self {
        Self {
            grid: vec![value; Self::GRID_SIDE * Self::GRID_SIDE],
        }
    }

    pub fn diff(&self, other: &Self) -> ScreenDiffStats {
        let total_cells = self.grid.len().min(other.grid.len()).max(1);
        let mut sum_abs: u64 = 0;
        let mut changed_cells = 0usize;
        for (a, b) in self.grid.iter().zip(other.grid.iter()) {
            let d = a.abs_diff(*b);
            sum_abs += u64::from(d);
            if d >= 4 {
                changed_cells += 1;
            }
        }
        ScreenDiffStats {
            mean_abs_diff: sum_abs as f64 / total_cells as f64,
            changed_cells,
            total_cells,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CaptureSnapshot {
    pub sequence: u64,
    pub mapping: CaptureMapping,
    pub virtual_screen: VirtualScreenBounds,
    pub monitors: Vec<DisplayMonitorInfo>,
    pub target_hwnd: Option<isize>,
    pub window_title: Option<String>,
    pub elements: Vec<SomElement>,
    pub som_degraded_reason: Option<String>,
    pub captured_at_ms: u64,
    pub fingerprint: Option<ScreenFingerprint>,
}

static SNAPSHOT_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static LAST_SNAPSHOT: Mutex<Option<CaptureSnapshot>> = Mutex::new(None);

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn remember_snapshot(mut snapshot: CaptureSnapshot) -> u64 {
    let seq = SNAPSHOT_SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1;
    snapshot.sequence = seq;
    if snapshot.captured_at_ms == 0 {
        snapshot.captured_at_ms = current_epoch_ms();
    }
    *LAST_SNAPSHOT.lock().unwrap() = Some(snapshot);
    seq
}

/// 兼容仅传入基础几何映射的记录入口
pub fn remember_capture(mapping: CaptureMapping) {
    let snapshot = CaptureSnapshot {
        sequence: 0,
        mapping,
        virtual_screen: VirtualScreenBounds {
            left: mapping.left,
            top: mapping.top,
            width: mapping.width as i32,
            height: mapping.height as i32,
        },
        monitors: Vec::new(),
        target_hwnd: None,
        window_title: None,
        elements: Vec::new(),
        som_degraded_reason: None,
        captured_at_ms: current_epoch_ms(),
        fingerprint: None,
    };
    remember_snapshot(snapshot);
}

pub fn last_capture() -> Option<CaptureMapping> {
    LAST_SNAPSHOT.lock().unwrap().as_ref().map(|s| s.mapping)
}

pub fn last_snapshot() -> Option<CaptureSnapshot> {
    LAST_SNAPSHOT.lock().unwrap().clone()
}

/// 窗口切换或关闭后主动令旧截屏快照失效，避免沿用失效 `element_id` 盲点
pub fn invalidate_capture() {
    *LAST_SNAPSHOT.lock().unwrap() = None;
}

/// 从最近一次截屏快照解析 `element_id`（可注入状态探针以便完整单测）
pub fn resolve_som_element_with<F>(
    element_id: u32,
    now_ms: u64,
    current_virtual_screen: Option<VirtualScreenBounds>,
    window_still_valid: F,
) -> Result<SomElement, String>
where
    F: FnOnce(isize) -> bool,
{
    let snapshot = LAST_SNAPSHOT
        .lock()
        .unwrap()
        .clone()
        .ok_or_else(|| "当前没有可用的截屏快照（可能尚未截图或窗口已切换），请先调用 look 重新截屏后再使用 element_id，或改用 x/y 物理坐标".to_string())?;

    if now_ms.saturating_sub(snapshot.captured_at_ms) > CAPTURE_SNAPSHOT_TTL_MS {
        return Err("最近一次 look 截屏快照已过期（超过 120 秒），界面可能已变化，请重新调用 look 截屏".to_string());
    }

    if let Some(cur_vs) = current_virtual_screen {
        if cur_vs != snapshot.virtual_screen {
            return Err("显示器分辨率或虚拟桌面布局已变化，旧截屏中的 element_id 已失效，请重新调用 look 截屏".to_string());
        }
    }

    if let Some(hwnd) = snapshot.target_hwnd {
        if !window_still_valid(hwnd) {
            return Err("原目标窗口已关闭、最小化或失效，旧截屏中的 element_id 已过期，请重新调用 look 截屏".to_string());
        }
    }

    if snapshot.elements.is_empty() {
        let reason = snapshot
            .som_degraded_reason
            .as_deref()
            .unwrap_or("未检测到可交互 UIA 控件");
        return Err(format!(
            "最近一次 look 截图处于纯视觉模式（{}），不存在可按编号操作的元素；请改用 image_x/image_y 图像坐标操作或重新调用 look 截屏",
            reason
        ));
    }

    if let Some(found) = snapshot.elements.into_iter().find(|e| e.id == element_id) {
        return Ok(found);
    }

    let snapshot_ref = LAST_SNAPSHOT.lock().unwrap();
    let available = snapshot_ref
        .as_ref()
        .map(|s| {
            let ids: Vec<String> = s.elements.iter().take(12).map(|e| e.id.to_string()).collect();
            if s.elements.len() > 12 {
                format!("{} …（共 {} 个）", ids.join(", "), s.elements.len())
            } else {
                ids.join(", ")
            }
        })
        .unwrap_or_default();
    Err(format!(
        "element_id={} 在当前截屏快照中不存在（当前可用编号：{}），请重新调用 look 截屏获取最新编号",
        element_id, available
    ))
}

/// 保持宽高比把长边缩到 `max_edge` 以内（不放大）
pub fn fit_size(width: u32, height: u32, max_edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= max_edge || longest == 0 {
        return (width.max(1), height.max(1));
    }
    let scale = max_edge as f64 / longest as f64;
    (
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
    )
}

/// 区域平均缩放：输入为 GetDIBits 的 24 位 BGR、自下而上、行宽按 4 字节对齐；
/// 输出为自上而下、紧密排列的 RGB，可直接交给 PNG 编码
pub fn downscale_bgr_bottom_up(pixels: &[u8], width: u32, height: u32, stride: usize, target: (u32, u32)) -> Vec<u8> {
    let (target_w, target_h) = target;
    let mut out = Vec::with_capacity(target_w as usize * target_h as usize * 3);
    for ty in 0..target_h {
        let y0 = (ty as u64 * height as u64 / target_h as u64) as u32;
        let y1 = (((ty as u64 + 1) * height as u64).div_ceil(target_h as u64) as u32).clamp(y0 + 1, height);
        for tx in 0..target_w {
            let x0 = (tx as u64 * width as u64 / target_w as u64) as u32;
            let x1 = (((tx as u64 + 1) * width as u64).div_ceil(target_w as u64) as u32).clamp(x0 + 1, width);
            let mut sum = [0u64; 3];
            for sy in y0..y1 {
                // DIB 自下而上存放，第 sy 行（自上而下）在缓冲区中的位置
                let row = (height - 1 - sy) as usize * stride;
                for sx in x0..x1 {
                    let index = row + sx as usize * 3;
                    sum[0] += pixels[index + 2] as u64;
                    sum[1] += pixels[index + 1] as u64;
                    sum[2] += pixels[index] as u64;
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64;
            out.extend(sum.iter().map(|channel| (channel / count) as u8));
        }
    }
    out
}

/// 高对比度 SoM 调色板：(边框/徽章背景 RGB, 徽章文字 RGB)
const SOM_PALETTE: [([u8; 3], [u8; 3]); 6] = [
    ([220, 38, 38], [255, 255, 255]),   // 深红 + 纯白字
    ([37, 99, 235], [255, 255, 255]),   // 宝蓝 + 纯白字
    ([5, 150, 105], [255, 255, 255]),   // 翠绿 + 纯白字
    ([217, 119, 6], [255, 255, 255]),   // 琥珀橙 + 纯白字
    ([190, 24, 93], [255, 255, 255]),   // 品红 + 纯白字
    ([8, 145, 178], [255, 255, 255]),   // 深青 + 纯白字
];

/// 内置 5x7 位图数字点阵（每字节低 5 位对应一行，MSB 在左）
const DIGITS_5X7: [[u8; 7]; 10] = [
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E], // 0
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E], // 1
    [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F], // 2
    [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E], // 3
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02], // 4
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E], // 5
    [0x0E, 0x10, 0x10, 0x1E, 0x11, 0x11, 0x0E], // 6
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08], // 7
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E], // 8
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E], // 9
];

#[inline]
fn set_pixel_rgb(rgb: &mut [u8], width: u32, height: u32, x: u32, y: u32, color: [u8; 3]) {
    if x >= width || y >= height {
        return;
    }
    let idx = (y as usize * width as usize + x as usize) * 3;
    if idx + 2 < rgb.len() {
        rgb[idx] = color[0];
        rgb[idx + 1] = color[1];
        rgb[idx + 2] = color[2];
    }
}

#[inline]
fn blend_pixel_rgb(rgb: &mut [u8], width: u32, height: u32, x: u32, y: u32, color: [u8; 3], alpha_num: u16, alpha_den: u16) {
    if x >= width || y >= height {
        return;
    }
    let idx = (y as usize * width as usize + x as usize) * 3;
    if idx + 2 < rgb.len() {
        let inv = alpha_den - alpha_num;
        for c in 0..3 {
            rgb[idx + c] = ((rgb[idx + c] as u16 * inv + color[c] as u16 * alpha_num) / alpha_den) as u8;
        }
    }
}

fn fill_rect_rgb(rgb: &mut [u8], width: u32, height: u32, rect: ImageRect, color: [u8; 3]) {
    let x0 = rect.left.min(width);
    let y0 = rect.top.min(height);
    let x1 = rect.right.min(width);
    let y1 = rect.bottom.min(height);
    for y in y0..y1 {
        for x in x0..x1 {
            set_pixel_rgb(rgb, width, height, x, y, color);
        }
    }
}

fn draw_rect_outline(rgb: &mut [u8], width: u32, height: u32, rect: ImageRect, thickness: u32, color: [u8; 3]) {
    if rect.width() == 0 || rect.height() == 0 || thickness == 0 {
        return;
    }
    let x0 = rect.left.min(width);
    let y0 = rect.top.min(height);
    let x1 = rect.right.min(width);
    let y1 = rect.bottom.min(height);
    let t = thickness.min(rect.width()).min(rect.height());

    // 四条边采用 85% 不透明度叠加，保证明显标识同时保留底图边缘细节
    for y in y0..y0.saturating_add(t).min(y1) {
        for x in x0..x1 {
            blend_pixel_rgb(rgb, width, height, x, y, color, 215, 255);
        }
    }
    for y in y1.saturating_sub(t).max(y0)..y1 {
        for x in x0..x1 {
            blend_pixel_rgb(rgb, width, height, x, y, color, 215, 255);
        }
    }
    for y in y0.saturating_add(t)..y1.saturating_sub(t) {
        for x in x0..x0.saturating_add(t).min(x1) {
            blend_pixel_rgb(rgb, width, height, x, y, color, 215, 255);
        }
        for x in x1.saturating_sub(t).max(x0)..x1 {
            blend_pixel_rgb(rgb, width, height, x, y, color, 215, 255);
        }
    }
}

fn draw_digits(rgb: &mut [u8], width: u32, height: u32, x0: u32, y0: u32, text: &str, scale: u32, fg: [u8; 3]) {
    let char_advance = 6 * scale;
    for (idx, ch) in text.bytes().enumerate() {
        if !ch.is_ascii_digit() {
            continue;
        }
        let glyph = &DIGITS_5X7[(ch - b'0') as usize];
        let gx = x0 + idx as u32 * char_advance;
        for (row_idx, &bits) in glyph.iter().enumerate() {
            for col_idx in 0..5u32 {
                if (bits & (1 << (4 - col_idx))) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            set_pixel_rgb(
                                rgb,
                                width,
                                height,
                                gx + col_idx * scale + sx,
                                y0 + row_idx as u32 * scale + sy,
                                fg,
                            );
                        }
                    }
                }
            }
        }
    }
}

/// 挑选与已绘制徽章尽量不重叠的放置位置
fn choose_badge_rect(
    elem_rect: ImageRect,
    badge_w: u32,
    badge_h: u32,
    img_w: u32,
    img_h: u32,
    placed: &[ImageRect],
) -> ImageRect {
    let clamp_pos = |rx: i64, ry: i64| -> ImageRect {
        let max_x = img_w.saturating_sub(badge_w) as i64;
        let max_y = img_h.saturating_sub(badge_h) as i64;
        let left = rx.clamp(0, max_x) as u32;
        let top = ry.clamp(0, max_y) as u32;
        ImageRect {
            left,
            top,
            right: (left + badge_w).min(img_w),
            bottom: (top + badge_h).min(img_h),
        }
    };

    let l = elem_rect.left as i64;
    let t = elem_rect.top as i64;
    let r = elem_rect.right as i64;
    let b = elem_rect.bottom as i64;
    let bw = badge_w as i64;
    let bh = badge_h as i64;

    let candidates = [
        // 1. 框外左上方（最不遮挡按钮本身）
        clamp_pos(l, t - bh),
        // 2. 框内左上角
        clamp_pos(l, t),
        // 3. 框外左下方
        clamp_pos(l, b),
        // 4. 框外右上方
        clamp_pos(r - bw, t - bh),
        // 5. 框内右上角
        clamp_pos(r - bw, t),
        // 6. 框外右侧
        clamp_pos(r, t),
        // 7. 框外左下方右偏
        clamp_pos(r - bw, b),
    ];

    let mut best = candidates[0];
    let mut best_overlap = u64::MAX;
    for candidate in candidates {
        let overlap: u64 = placed.iter().map(|p| candidate.intersection_area(p)).sum();
        if overlap == 0 {
            return candidate;
        }
        if overlap < best_overlap {
            best_overlap = overlap;
            best = candidate;
        }
    }
    best
}

/// 在图像上绘制 SoM 高对比度边框与 `[id]` 数字徽章
pub fn annotate_som_boxes(
    rgb: &mut [u8],
    mapping: &CaptureMapping,
    elements: &[SomElement],
) {
    let img_w = mapping.image_width;
    let img_h = mapping.image_height;
    if img_w == 0 || img_h == 0 || rgb.len() != img_w as usize * img_h as usize * 3 {
        return;
    }

    let glyph_scale = if img_w.max(img_h) >= 720 { 2 } else { 1 };
    let border_thickness = if img_w.max(img_h) >= 720 { 2 } else { 1 };
    let pad_x = 2 * glyph_scale;
    let pad_y = 2 * glyph_scale;

    let mut placed_badges: Vec<ImageRect> = Vec::with_capacity(elements.len());
    let mut items: Vec<(ImageRect, ImageRect, String, [u8; 3], [u8; 3])> = Vec::with_capacity(elements.len());

    for element in elements {
        let Some(img_rect) = mapping.screen_rect_to_image(element.rect) else {
            continue;
        };
        let label = element.id.to_string();
        let digits = label.len() as u32;
        let text_w = digits * 5 * glyph_scale + digits.saturating_sub(1) * glyph_scale;
        let text_h = 7 * glyph_scale;
        let badge_w = (text_w + pad_x * 2).min(img_w);
        let badge_h = (text_h + pad_y * 2).min(img_h);
        let badge_rect = choose_badge_rect(img_rect, badge_w, badge_h, img_w, img_h, &placed_badges);
        placed_badges.push(badge_rect);
        let (bg, fg) = SOM_PALETTE[(element.id as usize) % SOM_PALETTE.len()];
        items.push((img_rect, badge_rect, label, bg, fg));
    }

    // 先画全部边框，再画全部数字徽章，保证数字不被后续边框覆盖
    for (img_rect, _, _, bg, _) in &items {
        draw_rect_outline(rgb, img_w, img_h, *img_rect, border_thickness, *bg);
    }
    for (_, badge_rect, label, bg, fg) in &items {
        // 1px 黑色外描边增加与任意底图的隔离度
        let outer = ImageRect {
            left: badge_rect.left.saturating_sub(1),
            top: badge_rect.top.saturating_sub(1),
            right: (badge_rect.right + 1).min(img_w),
            bottom: (badge_rect.bottom + 1).min(img_h),
        };
        fill_rect_rgb(rgb, img_w, img_h, outer, [15, 23, 42]);
        fill_rect_rgb(rgb, img_w, img_h, *badge_rect, *bg);
        draw_digits(
            rgb,
            img_w,
            img_h,
            badge_rect.left + pad_x,
            badge_rect.top + pad_y,
            label,
            glyph_scale,
            *fg,
        );
    }
}

pub fn encode_png(rgb: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| format!("PNG 编码失败: {}", e))?;
        writer.write_image_data(rgb).map_err(|e| format!("PNG 编码失败: {}", e))?;
    }
    Ok(out)
}

pub fn png_data_url(png: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

pub fn attach_image(data_url: &str, text: &str) -> String {
    format!("{IMAGE_MARKER_START}{data_url}{IMAGE_MARKER_END}{text}")
}

/// 拆出工具输出开头携带的图片；没有标记时原样返回文本
pub fn split_image_output(output: String) -> (String, Option<String>) {
    let Some(rest) = output.strip_prefix(IMAGE_MARKER_START) else {
        return (output, None);
    };
    match rest.split_once(IMAGE_MARKER_END) {
        Some((image, text)) => (text.to_string(), Some(image.to_string())),
        None => (output, None),
    }
}

#[cfg(test)]
static TEST_SNAPSHOT_LOCK: Mutex<()> = Mutex::new(());

/// 测试辅助锁：避免多个操作全局快照的单元测试并行相互覆盖
#[cfg(test)]
pub(crate) fn test_snapshot_lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_SNAPSHOT_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_long_edge_without_upscaling() {
        assert_eq!(fit_size(2560, 1440, 1280), (1280, 720));
        assert_eq!(fit_size(1440, 2560, 1280), (720, 1280));
        assert_eq!(fit_size(800, 600, 1280), (800, 600));
    }

    #[test]
    fn maps_image_points_back_to_screen() {
        let mapping = CaptureMapping {
            left: 100,
            top: 50,
            width: 2000,
            height: 1000,
            image_width: 1000,
            image_height: 500,
        };
        assert_eq!(mapping.to_screen(0.0, 0.0), Some((101, 51)));
        assert_eq!(mapping.to_screen(500.0, 250.0), Some((1101, 551)));
        assert_eq!(mapping.to_screen(1000.0, 10.0), None);
        assert_eq!(mapping.to_screen(-1.0, 10.0), None);
        assert_eq!(mapping.to_screen(999.9, 499.9), Some((2099, 1049)));
    }

    #[test]
    fn converts_three_coordinate_layers_with_mixed_dpi_and_negative_monitors() {
        // 拓扑：
        // - 副屏 0 在主屏左侧上方：[-1920, -240, 1920x1080] @ 100% (96 DPI)
        // - 主屏 1 在原点：[0, 0, 3840x2160] @ 150% (144 DPI)
        // - 副屏 2 在主屏右侧：[3840, 0, 2560x1440] @ 200% (192 DPI)
        // - 兼顾 125% (120 DPI) 测试用例
        let layout = ScreenLayout {
            virtual_screen: VirtualScreenBounds {
                left: -1920,
                top: -240,
                width: 8320,
                height: 2400,
            },
            monitors: vec![
                DisplayMonitorInfo {
                    left: -1920,
                    top: -240,
                    width: 1920,
                    height: 1080,
                    dpi_x: 96,
                    dpi_y: 96,
                    is_primary: false,
                },
                DisplayMonitorInfo {
                    left: 0,
                    top: 0,
                    width: 3840,
                    height: 2160,
                    dpi_x: 144,
                    dpi_y: 144,
                    is_primary: true,
                },
                DisplayMonitorInfo {
                    left: 3840,
                    top: 0,
                    width: 2560,
                    height: 1440,
                    dpi_x: 192,
                    dpi_y: 192,
                    is_primary: false,
                },
            ],
        };

        // 模拟整套虚拟桌面缩小到长边 1280
        let mapping = CaptureMapping {
            left: -1920,
            top: -240,
            width: 8320,
            height: 2400,
            image_width: 1280,
            image_height: 369,
        };

        // Layer 1 (归一化 [0.0, 1.0]) -> Layer 2 (物理)
        let (p0x, p0y) = mapping.normalized_to_screen(0.0, 0.0).unwrap();
        assert_eq!((p0x, p0y), (-1917, -237));
        assert!(layout.virtual_screen.contains(p0x, p0y));

        // 负坐标副屏中心点：(-960, 300)
        let logical_left = layout.phys_to_logical(-960, 300).unwrap();
        assert_eq!(logical_left.monitor_index, 0);
        assert!((logical_left.local_x - 960.0).abs() < 1e-6);
        assert!((logical_left.local_y - 540.0).abs() < 1e-6);
        assert!((logical_left.scale_x - 1.0).abs() < 1e-6);

        // 主屏 150% DPI：(1500, 900) -> 逻辑 (1000, 600)
        let logical_primary = layout.phys_to_logical(1500, 900).unwrap();
        assert_eq!(logical_primary.monitor_index, 1);
        assert!((logical_primary.local_x - 1000.0).abs() < 1e-6);
        assert!((logical_primary.local_y - 600.0).abs() < 1e-6);
        assert!((logical_primary.scale_x - 1.5).abs() < 1e-6);
        assert_eq!(layout.monitors[1].local_logical_to_phys(1000.0, 600.0), (1500, 900));

        // 右侧副屏 200% DPI：(4840, 400) -> 相对右屏 (1000, 400) 物理 -> 逻辑 (500, 200)
        let logical_right = layout.phys_to_logical(4840, 400).unwrap();
        assert_eq!(logical_right.monitor_index, 2);
        assert!((logical_right.local_x - 500.0).abs() < 1e-6);
        assert!((logical_right.local_y - 200.0).abs() < 1e-6);
        assert!((logical_right.scale_x - 2.0).abs() < 1e-6);

        // 125% DPI 验证
        let mon_125 = DisplayMonitorInfo {
            left: 0,
            top: 0,
            width: 2560,
            height: 1440,
            dpi_x: 120,
            dpi_y: 120,
            is_primary: true,
        };
        assert_eq!(mon_125.scale_percent(), 125);
        assert_eq!(mon_125.local_logical_to_phys(800.0, 400.0), (1000, 500));
        assert_eq!(mon_125.phys_to_local_logical(1000, 500), (800.0, 400.0));

        // Layer 2 (物理含负坐标) -> Layer 3 (VIRTUALDESK 0..=65535) 精确往返验证
        for &(px, py) in &[
            (-1920, -240),
            (-960, 300),
            (-1, -1),
            (0, 0),
            (1500, 900),
            (4840, 400),
            (6399, 2159),
        ] {
            let (vx, vy) = layout.virtual_screen.to_virtual_desk(px, py).unwrap();
            assert!((0..=65535).contains(&vx));
            assert!((0..=65535).contains(&vy));
            let (rx, ry) = layout.virtual_screen.virtual_desk_to_phys(vx, vy);
            assert_eq!((rx, ry), (px, py), "坐标 ({}, {}) 经 VIRTUALDESK 还原偏差", px, py);
        }

        // 越界拦截
        assert!(layout.virtual_screen.to_virtual_desk(-1921, 0).is_err());
        assert!(layout.virtual_screen.to_virtual_desk(6400, 0).is_err());
    }

    #[test]
    fn validates_som_mapping_and_staleness_reasons() {
        let _guard = test_snapshot_lock();
        invalidate_capture();
        assert!(resolve_som_element_with(1, 1000, None, |_| true).is_err());

        let vs = VirtualScreenBounds {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        };
        let mapping = CaptureMapping {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
            image_width: 1280,
            image_height: 720,
        };

        // 1. 纯视觉降级快照不允许通过 element_id 盲点
        remember_snapshot(CaptureSnapshot {
            sequence: 0,
            mapping,
            virtual_screen: vs,
            monitors: Vec::new(),
            target_hwnd: Some(1234),
            window_title: Some("游戏窗口".to_string()),
            elements: Vec::new(),
            som_degraded_reason: Some("UIA 获取超过 500ms 硬超时".to_string()),
            captured_at_ms: 10_000,
            fingerprint: None,
        });
        let err = resolve_som_element_with(1, 11_000, Some(vs), |_| true).unwrap_err();
        assert!(err.contains("纯视觉模式"));
        assert!(err.contains("500ms"));

        // 2. 有效 SoM 快照正常命中与各种过期校验
        remember_snapshot(CaptureSnapshot {
            sequence: 0,
            mapping,
            virtual_screen: vs,
            monitors: Vec::new(),
            target_hwnd: Some(5678),
            window_title: Some("记事本".to_string()),
            elements: vec![SomElement {
                id: 1,
                role: "按钮",
                name: "保存".to_string(),
                automation_id: "btnSave".to_string(),
                rect: ScreenRect {
                    left: 100,
                    top: 200,
                    right: 180,
                    bottom: 240,
                },
                center: (140, 220),
                is_password: false,
            }],
            som_degraded_reason: None,
            captured_at_ms: 10_000,
            fingerprint: None,
        });

        let ok = resolve_som_element_with(1, 15_000, Some(vs), |_| true).unwrap();
        assert_eq!(ok.center, (140, 220));
        assert_eq!(ok.name, "保存");

        // 不存在的编号
        let missing = resolve_som_element_with(99, 15_000, Some(vs), |_| true).unwrap_err();
        assert!(missing.contains("99"));
        assert!(missing.contains("重新调用 look"));

        // TTL 超时
        let expired = resolve_som_element_with(1, 10_000 + CAPTURE_SNAPSHOT_TTL_MS + 1, Some(vs), |_| true).unwrap_err();
        assert!(expired.contains("过期"));

        // 虚拟桌面分辨率改变
        let changed_vs = VirtualScreenBounds { width: 2560, ..vs };
        let res_changed = resolve_som_element_with(1, 15_000, Some(changed_vs), |_| true).unwrap_err();
        assert!(res_changed.contains("分辨率"));

        // 窗口句柄已销毁或最小化
        let closed = resolve_som_element_with(1, 15_000, Some(vs), |_| false).unwrap_err();
        assert!(closed.contains("关闭") || closed.contains("过期"));

        // 显式主动失效（app 切换）
        invalidate_capture();
        assert!(resolve_som_element_with(1, 15_000, Some(vs), |_| true).is_err());
    }

    #[test]
    fn draws_non_overlapping_som_badges_and_boxes() {
        let mapping = CaptureMapping {
            left: 0,
            top: 0,
            width: 800,
            height: 600,
            image_width: 800,
            image_height: 600,
        };
        let mut rgb = vec![240u8; 800 * 600 * 3];
        let elements = vec![
            SomElement {
                id: 1,
                role: "按钮",
                name: "A".to_string(),
                automation_id: String::new(),
                rect: ScreenRect {
                    left: 50,
                    top: 50,
                    right: 110,
                    bottom: 85,
                },
                center: (80, 67),
                is_password: false,
            },
            SomElement {
                id: 2,
                role: "按钮",
                name: "B".to_string(),
                automation_id: String::new(),
                rect: ScreenRect {
                    left: 52,
                    top: 52,
                    right: 112,
                    bottom: 87,
                },
                center: (82, 69),
                is_password: false,
            },
        ];

        annotate_som_boxes(&mut rgb, &mapping, &elements);
        // 确认图像缓冲区确实被写入高对比像素且依然可安全编码为 PNG
        let changed_pixels = rgb.chunks_exact(3).filter(|p| *p != [240, 240, 240]).count();
        assert!(changed_pixels > 200);
        let png = encode_png(&rgb, 800, 600).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn downscales_bottom_up_bgr_into_top_down_rgb() {
        // 2x2 图：上排红、下排蓝（DIB 自下而上存放，先写下排）
        let stride = 8;
        let mut pixels = vec![0u8; stride * 2];
        pixels[0..6].copy_from_slice(&[255, 0, 0, 255, 0, 0]);
        pixels[8..14].copy_from_slice(&[0, 0, 255, 0, 0, 255]);
        assert_eq!(
            downscale_bgr_bottom_up(&pixels, 2, 2, stride, (2, 2)),
            vec![255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255]
        );
        assert_eq!(
            downscale_bgr_bottom_up(&pixels, 2, 2, stride, (1, 1)),
            vec![127, 0, 127]
        );
    }

    #[test]
    fn round_trips_image_marker() {
        let output = attach_image("data:image/png;base64,AAAA", "已截取前台窗口");
        assert_eq!(
            split_image_output(output),
            (
                "已截取前台窗口".to_string(),
                Some("data:image/png;base64,AAAA".to_string())
            )
        );
        assert_eq!(
            split_image_output("普通输出".to_string()),
            ("普通输出".to_string(), None)
        );
    }

    #[test]
    fn encodes_png_signature() {
        let png = encode_png(&[0, 0, 0, 255, 255, 255], 2, 1).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn computes_screen_fingerprint_and_detects_real_vs_stalled_changes() {
        let w = 128u32;
        let h = 128u32;
        let base_rgb = vec![40u8; (w * h * 3) as usize];
        let mut tiny_caret = base_rgb.clone();
        // 仅变更 1 个 4x4 格子里的少量像素（模拟文本光标闪烁）
        for y in 0..4u32 {
            for x in 0..4u32 {
                let idx = ((y * w + x) * 3) as usize;
                tiny_caret[idx..idx + 3].copy_from_slice(&[250, 250, 250]);
            }
        }
        let mut real_dialog = base_rgb.clone();
        // 模拟弹出对话框/输入大量内容
        for y in 20..90u32 {
            for x in 20..100u32 {
                let idx = ((y * w + x) * 3) as usize;
                real_dialog[idx..idx + 3].copy_from_slice(&[230, 230, 230]);
            }
        }

        let fp_base = ScreenFingerprint::from_rgb(&base_rgb, w, h);
        let fp_caret = ScreenFingerprint::from_rgb(&tiny_caret, w, h);
        let fp_dialog = ScreenFingerprint::from_rgb(&real_dialog, w, h);

        assert!(fp_base.diff(&fp_base).is_nearly_identical());
        assert!(fp_base.diff(&fp_caret).is_nearly_identical());
        assert!(!fp_base.diff(&fp_dialog).is_nearly_identical());
    }
}
