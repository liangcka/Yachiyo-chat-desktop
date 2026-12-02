use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::SystemTime;

pub fn is_path_inside_workspace(target: &Path, workspace_root: &Path) -> bool {
    let canonical_root = match workspace_root.canonicalize() {
        Ok(p) => p,
        Err(_) => return false,
    };

    // If target doesn't exist yet (for write_file), find the closest existing ancestor
    let canonical_target = if target.exists() {
        match target.canonicalize() {
            Ok(p) => p,
            Err(_) => return false,
        }
    } else {
        let mut curr = target;
        let mut non_existing_parts = Vec::new();
        while !curr.exists() {
            if let Some(name) = curr.file_name() {
                non_existing_parts.push(name);
            }
            if let Some(parent) = curr.parent() {
                if parent.as_os_str().is_empty() {
                    break;
                }
                curr = parent;
            } else {
                break;
            }
        }
        let canonical_ancestor = match curr.canonicalize() {
            Ok(p) => p,
            Err(_) => return false,
        };
        let mut full = canonical_ancestor;
        for part in non_existing_parts.into_iter().rev() {
            full.push(part);
        }
        full
    };

    canonical_target.starts_with(&canonical_root)
}

/// 相对路径基于工作区根解析、绝对路径原样保留；不含越界校验（由调用方决定）
pub fn resolve_in_workspace(path_str: &str, workspace_root: &Path) -> Result<PathBuf, String> {
    let target = PathBuf::from(path_str);
    Ok(if target.is_relative() {
        workspace_root.join(target)
    } else {
        target
    })
}

/// 文件工具不得读取或改写用于恢复的私有元数据，也不接受带父级跳转的路径。
pub fn resolve_tool_path(path_str: &str, workspace_root: &Path) -> Result<PathBuf, String> {
    use std::path::Component;
    let target = resolve_in_workspace(path_str, workspace_root)?;
    let lexical = Path::new(path_str);
    let relative = if lexical.is_relative() { Some(lexical) } else { target.strip_prefix(workspace_root).ok() };
    if relative.map(is_checkpoint_path).unwrap_or(false) {
        return Err("Access denied: 检查点存储仅允许通过恢复接口访问".to_string());
    }
    if target.components().any(|part| matches!(part, Component::ParentDir))
        || !is_path_inside_workspace(&target, workspace_root)
    {
        return Err(format!("Access denied: Path '{}' is outside workspace boundary", path_str));
    }
    let root = workspace_root.canonicalize().map_err(|e| e.to_string())?;
    let mut ancestor = target.as_path();
    let mut missing = Vec::new();
    while fs::symlink_metadata(ancestor).is_err() {
        missing.push(ancestor.file_name().ok_or("无效文件路径")?.to_os_string());
        ancestor = ancestor.parent().ok_or("无效文件路径")?;
    }
    let mut canonical = ancestor.canonicalize().map_err(|e| e.to_string())?;
    for part in missing.into_iter().rev() {
        canonical.push(part);
    }
    let relative = canonical.strip_prefix(&root).map_err(|_| "文件路径越界")?;
    if is_checkpoint_path(relative) || crate::gateway::agent::checkpoint::is_private_storage_path(&canonical) {
        return Err("Access denied: 检查点存储仅允许通过恢复接口访问".to_string());
    }
    Ok(canonical)
}

fn is_checkpoint_path(relative: &Path) -> bool {
    let mut components = relative.components().filter_map(|part| match part {
        std::path::Component::Normal(name) => Some(name.to_string_lossy().to_lowercase()),
        _ => None,
    });
    components.next().as_deref() == Some(".yachiyo")
        && components.next().as_deref() == Some("checkpoints")
}

/// 未绑定项目的读取仅接受显式绝对路径，且不放开检查点与密钥/审批私有存储。
pub fn resolve_unbound_read_path(path_str: &str) -> Result<PathBuf, String> {
    let path = Path::new(path_str);
    if !path.is_absolute() || path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
        return Err("当前未打开项目工作区，请使用用户提供的绝对路径读取文件或目录。".to_string());
    }
    let canonical = path.canonicalize().map_err(|error| format!("无法读取路径 '{}': {}", path_str, error))?;
    let app_storage = crate::crypto::keys::dirs_storage_path();
    let app_storage = app_storage.canonicalize().unwrap_or(app_storage);
    if contains_checkpoint(path)
        || contains_checkpoint(&canonical)
        || canonical.starts_with(&app_storage)
        || crate::gateway::agent::checkpoint::is_private_storage_path(&canonical)
    {
        return Err("Access denied: 检查点及应用敏感存储仅允许通过受控接口访问".to_string());
    }
    Ok(canonical)
}

fn contains_checkpoint(target: &Path) -> bool {
    target.ancestors().any(|ancestor| {
        ancestor.file_name().is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("checkpoints"))
            && ancestor.parent().and_then(Path::file_name)
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(".yachiyo"))
    })
}

/// 未绑定项目时写入临时项目外的文件：只接受显式绝对路径，以最近的已存在上级目录为写入边界；
/// 应用自身的数据目录（密钥、审批范围、检查点）不开放写入。
pub fn unbound_write_root(path_str: &str) -> Result<PathBuf, String> {
    let path = Path::new(path_str);
    if !path.is_absolute() || path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
        return Err("写入临时项目以外的位置时，请使用不含 .. 的绝对路径。".to_string());
    }
    let mut ancestor = path.parent().ok_or("无效文件路径")?;
    while !ancestor.is_dir() {
        ancestor = ancestor.parent().ok_or("无效文件路径")?;
    }
    let canonical = ancestor.canonicalize().map_err(|error| format!("无法访问路径 '{}': {}", path_str, error))?;
    let app_storage = crate::crypto::keys::dirs_storage_path();
    let app_storage = app_storage.canonicalize().unwrap_or(app_storage);
    if contains_checkpoint(path) || canonical.starts_with(&app_storage)
        || crate::gateway::agent::checkpoint::is_private_storage_path(&canonical)
    {
        return Err("Access denied: 应用数据目录不允许通过文件工具写入".to_string());
    }
    Ok(canonical)
}

#[derive(Debug, Clone)]
struct ObservedFile {
    mtime: SystemTime,
    size: Option<u64>,
    digest: Option<String>,
}

/// 对齐 DSH fs-observation-policy 规约：
/// 追踪会话内文件读取版本（修改时间 + 大小 + SHA-256），在写入时强制“编辑前先读”与 CAS 乐观锁防篡改。
#[derive(Debug, Default, Clone)]
pub struct FsObservationTracker {
    observed: Arc<RwLock<HashMap<PathBuf, ObservedFile>>>,
}

impl FsObservationTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_read(&self, canonical_path: &Path, mtime: SystemTime) {
        if let Ok(mut map) = self.observed.write() {
            map.insert(
                canonical_path.to_path_buf(),
                ObservedFile {
                    mtime,
                    size: None,
                    digest: None,
                },
            );
        }
    }

    pub fn record_read_snapshot(&self, canonical_path: &Path, mtime: SystemTime, size: u64, digest: String) {
        if let Ok(mut map) = self.observed.write() {
            map.insert(
                canonical_path.to_path_buf(),
                ObservedFile {
                    mtime,
                    size: Some(size),
                    digest: Some(digest),
                },
            );
        }
    }

    pub fn check_write(&self, canonical_target: &Path, exists: bool) -> Result<(), String> {
        if !exists {
            // 新建文件允许直接创建 (createIfAbsent)
            return Ok(());
        }

        let map = self.observed.read().map_err(|e| e.to_string())?;
        match map.get(canonical_target) {
            None => Err(format!(
                "FS_NOT_OBSERVED: edit/overwrite requires reading '{}' first — read the file, then retry.",
                canonical_target.display()
            )),
            Some(obs) => {
                if let Ok(metadata) = fs::metadata(canonical_target) {
                    if obs.size.is_some_and(|expected_size| metadata.len() != expected_size) {
                        return Err(format!(
                            "FS_STALE_VERSION: file '{}' size changed since it was last read — re-read the file, then retry.",
                            canonical_target.display()
                        ));
                    }
                    if let Some(expected_digest) = obs.digest.as_deref() {
                        if let Ok(current_bytes) = fs::read(canonical_target) {
                            let current_digest = crate::gateway::agent::checkpoint::digest(&current_bytes);
                            if current_digest != expected_digest {
                                return Err(format!(
                                    "FS_STALE_VERSION: file '{}' content hash changed since it was last read — re-read the file, then retry.",
                                    canonical_target.display()
                                ));
                            }
                        }
                    } else if let Ok(current_mtime) = metadata.modified() {
                        if current_mtime > obs.mtime {
                            return Err(format!(
                                "FS_STALE_VERSION: file '{}' has been modified since it was last read — re-read the file, then retry.",
                                canonical_target.display()
                            ));
                        }
                    }
                }
                Ok(())
            }
        }
    }

    pub fn record_write(&self, canonical_target: &Path, mtime: SystemTime) {
        if let Ok(mut map) = self.observed.write() {
            map.insert(
                canonical_target.to_path_buf(),
                ObservedFile {
                    mtime,
                    size: None,
                    digest: None,
                },
            );
        }
    }

    pub fn record_write_snapshot(&self, canonical_target: &Path, mtime: SystemTime, size: u64, digest: String) {
        if let Ok(mut map) = self.observed.write() {
            map.insert(
                canonical_target.to_path_buf(),
                ObservedFile {
                    mtime,
                    size: Some(size),
                    digest: Some(digest),
                },
            );
        }
    }
}

/// 识别到的文件字节编码格式，用于在写回时原样保留非 UTF-8 / BOM 文件编码
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16LeBom,
    Utf16BeBom,
    Utf16LeNoBom,
    Gb18030,
}

/// 解码文件字节流并返回 `(文本, 原始编码, 是否无损)`
pub fn detect_file_bytes(bytes: &[u8]) -> (String, FileEncoding, bool) {
    // 1. 若有 BOM（UTF-8, UTF-16LE, UTF-16BE），依据 BOM 精确解码并剥除 BOM
    if let Some((encoding, bom_len)) = encoding_rs::Encoding::for_bom(bytes) {
        let body = &bytes[bom_len..];
        if encoding == encoding_rs::UTF_8 {
            return match std::str::from_utf8(body) {
                Ok(s) => (s.to_string(), FileEncoding::Utf8Bom, true),
                Err(_) => (String::from_utf8_lossy(body).into_owned(), FileEncoding::Utf8Bom, false),
            };
        }
        let kind = if encoding == encoding_rs::UTF_16LE {
            FileEncoding::Utf16LeBom
        } else {
            FileEncoding::Utf16BeBom
        };
        let (cow, _, had_errors) = encoding.decode(body);
        return (cow.into_owned(), kind, !had_errors);
    }

    // 2. 尝试标准纯 UTF-8 校验与解码
    if let Ok(s) = std::str::from_utf8(bytes) {
        return (s.to_string(), FileEncoding::Utf8, true);
    }

    // 3. 启发式检测 Windows 下常见的无 BOM UTF-16LE（例如某些 PowerShell 5.1 或 Windows 控制台导出的文本）
    if bytes.len() >= 4 && bytes.len() % 2 == 0 {
        let sample_chunks = bytes.chunks_exact(2).take(64);
        let mut zero_high_bytes = 0;
        let mut total_samples = 0;
        for chunk in sample_chunks {
            total_samples += 1;
            if chunk[1] == 0 && chunk[0] < 128 {
                zero_high_bytes += 1;
            }
        }
        if total_samples > 0 && (zero_high_bytes as f32 / total_samples as f32) >= 0.7 {
            let (cow, _, had_errors) = encoding_rs::UTF_16LE.decode(bytes);
            if !had_errors {
                return (cow.into_owned(), FileEncoding::Utf16LeNoBom, true);
            }
        }
    }

    // 4. 尝试中文 Windows 默认 ANSI/OEM 编码（GB18030 向上兼容 GBK 与 GB2312）
    let (cow, _, had_errors) = encoding_rs::GB18030.decode(bytes);
    if !had_errors {
        return (cow.into_owned(), FileEncoding::Gb18030, true);
    }

    // 5. 兜底容错：UTF-8 lossy 解码，避免崩溃并尽可能恢复可见字符
    (String::from_utf8_lossy(bytes).into_owned(), FileEncoding::Utf8, false)
}

pub fn encode_file_bytes(text: &str, encoding: FileEncoding) -> Result<Vec<u8>, String> {
    match encoding {
        FileEncoding::Utf8 => Ok(text.as_bytes().to_vec()),
        FileEncoding::Utf8Bom => {
            let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
            let mut out = Vec::with_capacity(clean.len() + 3);
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(clean.as_bytes());
            Ok(out)
        }
        FileEncoding::Utf16LeBom => {
            let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
            let mut out = Vec::with_capacity(2 + clean.len() * 2);
            out.extend_from_slice(&[0xFF, 0xFE]);
            for unit in clean.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            Ok(out)
        }
        FileEncoding::Utf16BeBom => {
            let clean = text.strip_prefix('\u{feff}').unwrap_or(text);
            let mut out = Vec::with_capacity(2 + clean.len() * 2);
            out.extend_from_slice(&[0xFE, 0xFF]);
            for unit in clean.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            Ok(out)
        }
        FileEncoding::Utf16LeNoBom => {
            let mut out = Vec::with_capacity(text.len() * 2);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            Ok(out)
        }
        FileEncoding::Gb18030 => {
            let (cow, _, had_errors) = encoding_rs::GB18030.encode(text);
            if had_errors {
                return Err("写入内容包含无法无损编码为原 GBK/GB18030 格式的字符，已中止写入。".to_string());
            }
            Ok(cow.into_owned())
        }
    }
}

/// 安全解码文件字节流，支持 UTF-8（带/不带 BOM）、UTF-16 LE/BE、GBK/GB18030 及非标准编码容错
pub fn decode_file_bytes(bytes: &[u8]) -> String {
    detect_file_bytes(bytes).0
}

pub fn read_file(path_str: &str, workspace_root: &Path) -> Result<String, String> {
    read_file_guarded(path_str, workspace_root, None)
}

pub fn read_file_guarded(
    path_str: &str,
    workspace_root: &Path,
    tracker: Option<&FsObservationTracker>,
) -> Result<String, String> {
    let resolved = resolve_tool_path(path_str, workspace_root)?;

    if !is_path_inside_workspace(&resolved, workspace_root) {
        return Err(format!("Access denied: Path '{}' is outside workspace boundary", path_str));
    }

    let raw_bytes = fs::read(&resolved).map_err(|e| format!("Failed to read file '{}': {}", path_str, e))?;
    let content = decode_file_bytes(&raw_bytes);

    if let Some(t) = tracker {
        if let Ok(canonical) = resolved.canonicalize() {
            let mtime = fs::metadata(&canonical)
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let digest = crate::gateway::agent::checkpoint::digest(&raw_bytes);
            t.record_read_snapshot(&canonical, mtime, raw_bytes.len() as u64, digest);
        }
    }

    Ok(content)
}

pub fn write_file(path_str: &str, content: &str, workspace_root: &Path) -> Result<String, String> {
    write_file_guarded(path_str, content, workspace_root, None)
}

/// 严格匹配 `read_file` 行号前缀格式（例如 `  12 | const a = 1;`）：
/// 仅当全部非空行均携带连续递增且分隔符为 `|` 的行号前缀时返回 `(起始行号, 剥离后正文)`，
/// 避免把 YAML (`8080: localhost`) 或 Markdown 列表误判为行号。
fn strip_strict_line_number_prefixes(text: &str) -> Option<(usize, String)> {
    let mut stripped_lines = Vec::new();
    let mut first_line_num: Option<usize> = None;
    let mut prev_num: Option<usize> = None;
    let mut matched_lines = 0usize;

    for line in text.lines() {
        if line.trim().is_empty() {
            stripped_lines.push(String::new());
            continue;
        }
        let trimmed_start = line.trim_start();
        let digit_end = trimmed_start
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(trimmed_start.len());
        if digit_end == 0 {
            return None;
        }
        let num: usize = trimmed_start[..digit_end].parse().ok()?;
        let after_digits = &trimmed_start[digit_end..];
        let after_spaces = after_digits.trim_start_matches(' ');
        let rest = after_spaces.strip_prefix('|')?;
        let rest = rest.strip_prefix(' ').unwrap_or(rest);

        if let Some(prev) = prev_num {
            if num != prev + 1 {
                return None;
            }
        } else {
            first_line_num = Some(num);
        }
        prev_num = Some(num);
        matched_lines += 1;
        stripped_lines.push(rest.to_string());
    }

    if matched_lines == 0 {
        return None;
    }
    let sep = if text.contains("\r\n") { "\r\n" } else { "\n" };
    Some((first_line_num?, stripped_lines.join(sep)))
}

fn looks_like_line_numbered_snippet(text: &str) -> bool {
    strip_strict_line_number_prefixes(text).is_some()
}

fn collapse_ws(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 缩进、空白与部分行重叠模糊定位诊断：
/// 在 `old_string` 匹配失败时给出最接近的真实行号区间与文件原文片段，帮助模型一次纠偏。
fn diagnose_fuzzy_match(content: &str, old_needle: &str) -> Option<String> {
    let stripped_needle_holder = strip_strict_line_number_prefixes(old_needle).map(|(_, s)| s);
    let effective_needle = stripped_needle_holder.as_deref().unwrap_or(old_needle);
    let needle_lines: Vec<&str> = effective_needle
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect();
    if needle_lines.is_empty() {
        return None;
    }

    let file_lines: Vec<&str> = content.lines().collect();
    let file_trimmed: Vec<String> = file_lines.iter().map(|l| l.trim().to_string()).collect();

    let needle_len = needle_lines.len();
    if file_trimmed.len() >= needle_len {
        for i in 0..=(file_trimmed.len() - needle_len) {
            let window = &file_trimmed[i..i + needle_len];
            if window == needle_lines.as_slice() {
                let start_line = i + 1;
                let end_line = i + needle_len;
                let actual_snippet = file_lines[i..i + needle_len].join("\n");
                return Some(format!(
                    "找不到精确的 old_string。但在第 {} 至 {} 行检测到高度相似代码（疑似缩进或空白不一致）。\n文件中的实际内容为：\n```\n{}\n```\n请使用与文件中完全一致的代码和缩进重试 edit_file。",
                    start_line, end_line, actual_snippet
                ));
            }
        }
    }

    // 2. 折叠行内多空白后再做整窗匹配
    let needle_collapsed: Vec<String> = needle_lines.iter().map(|l| collapse_ws(l)).collect();
    let file_collapsed: Vec<String> = file_lines.iter().map(|l| collapse_ws(l)).collect();
    if file_collapsed.len() >= needle_len {
        for i in 0..=(file_collapsed.len() - needle_len) {
            if file_collapsed[i..i + needle_len] == *needle_collapsed.as_slice() {
                let start_line = i + 1;
                let end_line = i + needle_len;
                let actual_snippet = file_lines[i..i + needle_len].join("\n");
                return Some(format!(
                    "找不到精确的 old_string。但在第 {} 至 {} 行检测到高度相似代码（疑似行内空白不一致）。\n文件中的实际内容为：\n```\n{}\n```\n请使用与文件中完全一致的代码和缩进重试 edit_file。",
                    start_line, end_line, actual_snippet
                ));
            }
        }
    }

    // 3. 部分行匹配定位：多行片段至少命中半数非空行，或单行片段包含较长锚点子串
    if needle_len >= 2 && file_collapsed.len() >= needle_len {
        let mut best: Option<(usize, usize)> = None;
        for i in 0..=(file_collapsed.len() - needle_len) {
            let window = &file_collapsed[i..i + needle_len];
            let hits = needle_collapsed
                .iter()
                .filter(|nl| !nl.is_empty() && window.iter().any(|fl| fl == *nl))
                .count();
            if hits * 2 >= needle_len && hits > 0 {
                if best.is_none_or(|(_, best_hits)| hits > best_hits) {
                    best = Some((i, hits));
                }
            }
        }
        if let Some((start_idx, _)) = best {
            let end_idx = (start_idx + needle_len).min(file_lines.len());
            let capped_end = end_idx.min(start_idx + 20);
            let actual_snippet = file_lines[start_idx..capped_end].join("\n");
            return Some(format!(
                "找不到精确的 old_string。但在第 {} 至 {} 行检测到部分匹配的代码片段，文件中的实际内容为：\n```\n{}\n```\n请核对实际内容后重试 edit_file。",
                start_idx + 1,
                capped_end,
                actual_snippet
            ));
        }
    } else if needle_len == 1 {
        let anchor = needle_collapsed[0].as_str();
        if anchor.chars().count() >= 8 {
            let probe: String = anchor.chars().take(24).collect();
            if let Some((idx, _)) = file_collapsed
                .iter()
                .enumerate()
                .find(|(_, line)| line.contains(&probe))
            {
                let start = idx.saturating_sub(1);
                let end = (idx + 2).min(file_lines.len());
                let actual_snippet = file_lines[start..end].join("\n");
                return Some(format!(
                    "找不到精确的 old_string。但在第 {} 行附近检测到相似代码：\n```\n{}\n```\n请使用与文件中完全一致的代码重试 edit_file。",
                    idx + 1,
                    actual_snippet
                ));
            }
        }
    }

    None
}

const MAX_LINE_DISPLAY_CHARS: usize = 4_000;
const LINE_TRUNCATE_HEAD_CHARS: usize = 2_000;
const MAX_LINE_PAGE_OUTPUT_BYTES: usize = 48 * 1024;

/// 为文件内容生成带行号及分页的格式化文本（对齐 Claude Code 规范），并对超长单行/超宽页做字符偏移引导，防止落盘死循环
pub fn format_file_content_with_lines(
    content: &str,
    offset: Option<usize>,
    limit: Option<usize>,
    line_numbers: bool,
) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    if total_lines == 0 {
        return String::new();
    }

    let start_line = offset.unwrap_or(1).max(1);
    let start_idx = (start_line - 1).min(total_lines);
    let line_limit = limit.unwrap_or(2000);
    let planned_end_idx = (start_idx + line_limit).min(total_lines);

    // 预计算每行起始字符偏移，供超长单行提示调用方用 char_offset 精读
    let mut line_char_offsets = Vec::with_capacity(total_lines);
    let mut char_cursor = 0usize;
    for raw_line in content.split('\n') {
        if line_char_offsets.len() < total_lines {
            line_char_offsets.push(char_cursor);
        }
        char_cursor += raw_line.chars().count() + 1;
    }

    let max_num = planned_end_idx;
    let width = max_num.to_string().len().max(4);
    let mut output = String::new();
    let mut actual_end_idx = start_idx;

    for i in start_idx..planned_end_idx {
        let line = lines[i];
        let line_chars = line.chars().count();
        let display_line = if line_chars > MAX_LINE_DISPLAY_CHARS {
            let cut = line
                .char_indices()
                .nth(LINE_TRUNCATE_HEAD_CHARS)
                .map(|(idx, _)| idx)
                .unwrap_or(line.len());
            let line_char_off = line_char_offsets.get(i).copied().unwrap_or(0);
            format!(
                "{}... [该行共 {} 个字符，已截断；可用 char_offset={}, char_limit=16000 分片读取]",
                &line[..cut],
                line_chars,
                line_char_off
            )
        } else {
            line.to_string()
        };

        let formatted = if line_numbers {
            format!("{:width$} | {}\n", i + 1, display_line, width = width)
        } else {
            format!("{}\n", display_line)
        };

        if !output.is_empty() && output.len() + formatted.len() > MAX_LINE_PAGE_OUTPUT_BYTES {
            break;
        }
        output.push_str(&formatted);
        actual_end_idx = i + 1;
    }

    if start_idx > 0 || actual_end_idx < total_lines {
        let next_offset = actual_end_idx + 1;
        output.push_str(&format!(
            "\n[已展示第 {} 至 {} 行（共 {} 行）。若需查看更多，请在 read_file 中传入 offset={}, limit={}]",
            start_idx + 1,
            actual_end_idx,
            total_lines,
            next_offset,
            line_limit
        ));
    }

    output
}

/// 按字符偏移分片读取超长单行或压缩文件，避免按行分页无效导致反复触发溢出落盘
pub fn format_file_content_by_chars(
    content: &str,
    char_offset: Option<usize>,
    char_limit: Option<usize>,
) -> String {
    let total_chars = content.chars().count();
    if total_chars == 0 {
        return String::new();
    }
    let start = char_offset.unwrap_or(0).min(total_chars);
    let limit = char_limit.unwrap_or(32_000).clamp(1, 32_000);
    let end = (start + limit).min(total_chars);

    let byte_start = content
        .char_indices()
        .nth(start)
        .map(|(idx, _)| idx)
        .unwrap_or(content.len());
    let byte_end = content
        .char_indices()
        .nth(end)
        .map(|(idx, _)| idx)
        .unwrap_or(content.len());
    let slice = &content[byte_start..byte_end];

    if start == 0 && end == total_chars {
        return slice.to_string();
    }

    format!(
        "{}\n\n[已按字符分片展示第 {} 至 {} 个字符（共 {} 个字符）。若需查看后续内容，请在 read_file 中传入 char_offset={}, char_limit={}]",
        slice, start, end, total_chars, end, limit
    )
}

/// 片段编辑不建立新的读取观察；匹配与落盘均基于调用方已观察的文件版本。
pub fn edit_file_guarded(
    path_str: &str,
    old_string: &str,
    new_string: &str,
    replace_all: bool,
    workspace_root: &Path,
    tracker: &FsObservationTracker,
) -> Result<String, String> {
    if old_string.is_empty() {
        return Err("old_string 不能为空；新建文件请使用 write_file。".to_string());
    }
    let resolved = resolve_tool_path(path_str, workspace_root)?;
    tracker.check_write(&resolved, true)?;
    let bytes = fs::read(&resolved).map_err(|error| format!("无法读取文件，请重新读取后重试: {error}"))?;
    let (content, _encoding, lossless) = detect_file_bytes(&bytes);
    if !lossless {
        return Err("目标文件包含无法无损解码的字节（疑似二进制或损坏文件），不能安全执行 edit_file。".to_string());
    }
    // 只转换输入片段的换行，未匹配的文件内容保持原样。
    let crlf = content.find('\n').is_some_and(|index| index > 0 && content.as_bytes()[index - 1] == b'\r');
    let align_newlines = |text: &str| {
        let lf = text.replace("\r\n", "\n");
        if crlf { lf.replace('\n', "\r\n") } else { lf }
    };
    let old = align_newlines(old_string);
    let new = align_newlines(new_string);
    let (target_old, target_new, was_stripped) = match content.find(&old) {
        Some(_) => (old, new, false),
        None => {
            // 仅允许在严格递增 `N | ` 行号模式下做只读对齐容错，绝不剥离 `new_string` 中的合法文本
            if let Some((expected_line, stripped_old)) = strip_strict_line_number_prefixes(&old) {
                if looks_like_line_numbered_snippet(&new) {
                    let hint = diagnose_fuzzy_match(&content, &stripped_old).unwrap_or_default();
                    return Err(format!(
                        "检测到 old_string 与 new_string 均包含行号前缀（`N | `）。为防止行号误写入源码，已拒绝编辑；请去掉双方行号前缀后仅传入纯文本重试。{}",
                        if hint.is_empty() { String::new() } else { format!("\n{hint}") }
                    ));
                }
                if let Some(byte_pos) = content.find(&stripped_old) {
                    let actual_line = content[..byte_pos].bytes().filter(|&b| b == b'\n').count() + 1;
                    if actual_line == expected_line || !content[byte_pos + 1..].contains(&stripped_old) {
                        (stripped_old, new, true)
                    } else {
                        let err = diagnose_fuzzy_match(&content, &stripped_old)
                            .unwrap_or_else(|| "找不到 old_string，请重新读取文件后提供当前内容。".to_string());
                        return Err(err);
                    }
                } else {
                    let err = diagnose_fuzzy_match(&content, &stripped_old)
                        .or_else(|| diagnose_fuzzy_match(&content, &old))
                        .unwrap_or_else(|| "找不到 old_string，请重新读取文件后提供当前内容。".to_string());
                    return Err(err);
                }
            } else {
                let err = diagnose_fuzzy_match(&content, &old)
                    .unwrap_or_else(|| "找不到 old_string，请重新读取文件后提供当前内容。".to_string());
                return Err(err);
            }
        }
    };

    let first = content.find(&target_old).unwrap();
    // 从首个匹配的下一个字符继续查找，重叠匹配也构成定位歧义。
    let after_first_char = first + target_old.chars().next().map_or(0, char::len_utf8);
    if !replace_all && content[after_first_char..].contains(&target_old) {
        return Err("old_string 出现多次，请补充上下文以唯一定位，或使用 replace_all。".to_string());
    }
    let count = if replace_all { content.matches(&target_old).count() } else { 1 };
    let edited = if replace_all {
        content.replace(&target_old, &target_new)
    } else {
        content.replacen(&target_old, &target_new, 1)
    };
    write_file_guarded(path_str, &edited, workspace_root, Some(tracker))?;
    if was_stripped {
        Ok(format!("已编辑 '{path_str}'，替换了 {count} 处（已自动识别并纠正行号前缀，保留 new_string 原文）。"))
    } else {
        Ok(format!("已编辑 '{path_str}'，替换了 {count} 处。"))
    }
}

pub fn write_file_guarded(
    path_str: &str,
    content: &str,
    workspace_root: &Path,
    tracker: Option<&FsObservationTracker>,
) -> Result<String, String> {
    let resolved = resolve_tool_path(path_str, workspace_root)?;

    if !is_path_inside_workspace(&resolved, workspace_root) {
        return Err(format!("Access denied: Path '{}' is outside workspace boundary", path_str));
    }

    let exists = resolved.exists();
    let canonical = if exists {
        resolved.canonicalize().map_err(|e| e.to_string())?
    } else {
        resolved.clone()
    };

    if let Some(t) = tracker {
        t.check_write(&canonical, exists)?;
    }

    // 已有文件写回时保留原始编码（UTF-8 BOM / UTF-16 LE/BE / GBK/GB18030）与一致 CRLF 换行风格
    let (target_encoding, preserve_crlf) = if exists {
        match fs::read(&resolved) {
            Ok(orig_bytes) => {
                let (orig_text, orig_encoding, lossless) = detect_file_bytes(&orig_bytes);
                let consistent_crlf =
                    orig_text.contains("\r\n") && !orig_text.replace("\r\n", "").contains('\n');
                (if lossless { orig_encoding } else { FileEncoding::Utf8 }, consistent_crlf)
            }
            Err(_) => (FileEncoding::Utf8, false),
        }
    } else {
        (FileEncoding::Utf8, false)
    };

    let text_to_encode = if preserve_crlf && !content.is_empty() {
        std::borrow::Cow::Owned(content.replace("\r\n", "\n").replace('\n', "\r\n"))
    } else {
        std::borrow::Cow::Borrowed(content)
    };
    let encoded_bytes = encode_file_bytes(&text_to_encode, target_encoding)?;

    if let Some(parent) = resolved.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create directories: {}", e))?;
    }

    // 替换目录项，避免硬链接把写入传播到工作区外的同一文件。
    let temporary = resolved.with_file_name(format!(".yachiyo-write-{:016x}", rand::random::<u64>()));
    use std::io::Write;
    let mut output = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)
        .map_err(|e| format!("Failed to write file '{}': {}", path_str, e))?;
    let result = output.write_all(&encoded_bytes).and_then(|_| {
        if exists { fs::set_permissions(&temporary, fs::metadata(&resolved)?.permissions())?; }
        Ok(())
    });
    drop(output);
    if let Err(error) = result.and_then(|_| fs::rename(&temporary, &resolved)) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("Failed to write file '{}': {}", path_str, error));
    }

    if let Some(t) = tracker {
        let current_mtime = fs::metadata(&resolved)
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let final_canonical = resolved.canonicalize().unwrap_or(resolved.clone());
        let digest = crate::gateway::agent::checkpoint::digest(&encoded_bytes);
        t.record_write_snapshot(&final_canonical, current_mtime, encoded_bytes.len() as u64, digest);
    }

    Ok(format!("Successfully wrote {} bytes to '{}'", encoded_bytes.len(), path_str))
}


/// UI 文件树专用：结构化目录条目（替代 list_directory 的 `/` 后缀字符串协议）
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceEntry {
    pub name: String,
    pub is_dir: bool,
}

pub fn list_workspace_entries(
    path_str: &str,
    workspace_root: &Path,
) -> Result<Vec<WorkspaceEntry>, String> {
    let target = if path_str.is_empty() || path_str == "." {
        workspace_root.to_path_buf()
    } else {
        resolve_in_workspace(path_str, workspace_root)?
    };

    if !is_path_inside_workspace(&target, workspace_root) {
        return Err(format!("Access denied: Path '{}' is outside workspace boundary", path_str));
    }

    let entries = fs::read_dir(&target).map_err(|e| format!("Failed to read directory: {}", e))?;
    let mut results: Vec<WorkspaceEntry> = entries
        .flatten()
        .map(|entry| WorkspaceEntry {
            name: entry.file_name().to_string_lossy().to_string(),
            is_dir: entry.file_type().map(|t| t.is_dir()).unwrap_or(false),
        })
        .collect();

    // 目录在前、同类按名称排序，保证树结构展示稳定
    results.sort_by(|a, b| match (a.is_dir, b.is_dir) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.name.cmp(&b.name),
    });
    Ok(results)
}

pub fn list_directory(path_str: &str, workspace_root: &Path) -> Result<Vec<String>, String> {
    let target = if path_str.is_empty() || path_str == "." {
        workspace_root.to_path_buf()
    } else {
        resolve_in_workspace(path_str, workspace_root)?
    };

    if !is_path_inside_workspace(&target, workspace_root) {
        return Err(format!("Access denied: Path '{}' is outside workspace boundary", path_str));
    }

    let entries = fs::read_dir(&target).map_err(|e| format!("Failed to read directory: {}", e))?;
    let mut results = Vec::new();

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            results.push(format!("{}/", name));
        } else {
            results.push(name);
        }
    }

    results.sort();
    Ok(results)
}

/// 默认排除的大型开发与依赖目录，避免深度递归卡顿
pub(crate) const SEARCH_IGNORE_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".yachiyo",
    ".vscode",
    ".idea",
    ".gemini",
    "coverage",
    ".next",
    ".nuxt",
];

/// 模糊匹配评分：返回匹配成功时的分数，None 表示不匹配
fn score_fuzzy_match(path_lower: &str, query_lower: &str, file_name_lower: &str) -> Option<i32> {
    if query_lower.is_empty() {
        return Some(0);
    }

    // 1. 完全包含在文件名中（最高优先级）
    if let Some(pos) = file_name_lower.find(query_lower) {
        let score = 1000 - (pos as i32 * 10) - (file_name_lower.len() as i32);
        return Some(score);
    }

    // 2. 完全包含在整段相对路径中
    if let Some(pos) = path_lower.find(query_lower) {
        let score = 500 - (pos as i32 * 5) - (path_lower.len() as i32);
        return Some(score);
    }

    // 3. 子序列匹配（字符按先后顺序出现）
    let mut q_chars = query_lower.chars().peekable();
    let mut last_idx = 0;
    let mut distance_penalty = 0;
    let mut matched_count = 0;

    for (i, c) in path_lower.char_indices() {
        if let Some(&qc) = q_chars.peek() {
            if c == qc {
                q_chars.next();
                if matched_count > 0 {
                    distance_penalty += (i - last_idx).saturating_sub(1) as i32;
                }
                last_idx = i;
                matched_count += 1;
            }
        }
    }

    if q_chars.peek().is_none() {
        let score = 200 - distance_penalty * 2 - (path_lower.len() as i32);
        Some(score)
    } else {
        None
    }
}

/// 快速检索工作区中的文件（用于 @ 引用智能补全与模糊搜索）
pub fn search_workspace_files(
    query: Option<&str>,
    limit: Option<usize>,
    workspace_root: &Path,
) -> Result<Vec<String>, String> {
    let max_results = limit.unwrap_or(20).clamp(1, 100);
    let query_trimmed = query.map(|q| q.trim()).unwrap_or("");
    let query_lower = query_trimmed.to_lowercase();

    let mut stack = vec![workspace_root.to_path_buf()];
    let mut scanned_files = 0;
    const MAX_SCAN_FILES: usize = 6000;

    let mut candidates: Vec<(String, i32)> = Vec::new();

    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };

        for entry in entries.flatten() {
            let file_type = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };

            let name = entry.file_name().to_string_lossy().to_string();

            if file_type.is_dir() {
                if !SEARCH_IGNORE_DIRS.contains(&name.as_str()) && !name.starts_with('.') {
                    stack.push(entry.path());
                }
            } else if file_type.is_file() {
                scanned_files += 1;
                if scanned_files > MAX_SCAN_FILES {
                    break;
                }

                let full_path = entry.path();
                let rel_path = match full_path.strip_prefix(workspace_root) {
                    Ok(p) => p.to_string_lossy().replace('\\', "/"),
                    Err(_) => continue,
                };

                let path_lower = rel_path.to_lowercase();
                let name_lower = name.to_lowercase();

                if let Some(score) = score_fuzzy_match(&path_lower, &query_lower, &name_lower) {
                    candidates.push((rel_path, score));
                }
            }
        }

        if scanned_files > MAX_SCAN_FILES {
            break;
        }
    }

    // 分数降序排列；分数相同则按路径升序
    candidates.sort_by(|a, b| match b.1.cmp(&a.1) {
        std::cmp::Ordering::Equal => a.0.cmp(&b.0),
        other => other,
    });

    let results = candidates
        .into_iter()
        .take(max_results)
        .map(|(path, _)| path)
        .collect();

    Ok(results)
}

