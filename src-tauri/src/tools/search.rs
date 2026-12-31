use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::fs::{resolve_tool_path, SEARCH_IGNORE_DIRS};

const MAX_SCAN_FILES: usize = 100_000;
const GLOB_RESULT_LIMIT: usize = 200;
const GREP_DEFAULT_HEAD_LIMIT: usize = 250;
const GREP_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const PARALLEL_BATCH_SIZE: usize = 256;
const MAX_SEARCH_WORKERS: usize = 8;
/// 界面“按名字打开文件”一次取回的文件数上限，之后的筛选在界面侧完成
const FILE_LIST_LIMIT: usize = 20_000;
/// 界面内容搜索的结果上限：总数，以及单个文件内（避免一份生成文件占满结果）
const CONTENT_MATCH_LIMIT: usize = 500;
const CONTENT_FILE_MATCH_LIMIT: usize = 100;
/// 超长行（压缩过的脚本等）只取匹配处附近的一段，单位为字符
const CONTENT_EXCERPT_CHARS: usize = 240;
const CONTENT_EXCERPT_LEAD: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrepOutputMode {
    Content,
    FilesWithMatches,
    Count,
}

impl GrepOutputMode {
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value.unwrap_or("files_with_matches") {
            "content" => Ok(Self::Content),
            "files_with_matches" => Ok(Self::FilesWithMatches),
            "count" => Ok(Self::Count),
            other => Err(format!("output_mode 无效：'{other}'，可选 content / files_with_matches / count")),
        }
    }
}

pub struct GrepOptions<'a> {
    pub pattern: &'a str,
    pub path: Option<&'a str>,
    pub glob: Option<&'a str>,
    pub output_mode: GrepOutputMode,
    pub case_insensitive: bool,
    pub context: usize,
    pub head_limit: Option<usize>,
}

/// 把 glob 模式翻译为锚定正则；支持 `**`、`*`、`?`、`[...]` 与 `{a,b}`。
/// 不含 `/` 的模式匹配任意层级的文件名，与常见编辑器/CLI 的直觉一致。
pub fn glob_to_regex(pattern: &str) -> Result<Regex, String> {
    let normalized = pattern.trim().replace('\\', "/");
    let normalized = normalized.trim_start_matches("./");
    if normalized.is_empty() {
        return Err("glob 模式不能为空".to_string());
    }
    let body = if normalized.contains('/') { normalized.to_string() } else { format!("**/{normalized}") };
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::from("^");
    let mut brace_depth = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '*' if chars.get(i + 1) == Some(&'*') => {
                let at_segment_start = i == 0 || chars[i - 1] == '/';
                if at_segment_start && chars.get(i + 2) == Some(&'/') {
                    out.push_str("(?:[^/]*/)*");
                    i += 3;
                    continue;
                }
                out.push_str(".*");
                i += 2;
                continue;
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '[' => {
                let close = chars[i + 1..].iter().position(|&ch| ch == ']').map(|p| p + i + 1);
                match close {
                    Some(end) if end > i + 1 => {
                        let inner: String = chars[i + 1..end].iter().collect();
                        let inner = inner.strip_prefix('!').map(|rest| format!("^{rest}")).unwrap_or(inner);
                        out.push('[');
                        out.push_str(&inner.replace('\\', "\\\\"));
                        out.push(']');
                        i = end + 1;
                        continue;
                    }
                    _ => out.push_str("\\["),
                }
            }
            '{' => {
                brace_depth += 1;
                out.push_str("(?:");
            }
            '}' if brace_depth > 0 => {
                brace_depth -= 1;
                out.push(')');
            }
            ',' if brace_depth > 0 => out.push('|'),
            other => out.push_str(&regex::escape(&other.to_string())),
        }
        i += 1;
    }
    if brace_depth > 0 {
        return Err(format!("glob 模式括号不匹配：'{pattern}'"));
    }
    out.push('$');
    Regex::new(&out).map_err(|e| format!("glob 模式无效：{e}"))
}

fn resolve_search_root(path: Option<&str>, workspace_root: &Path) -> Result<PathBuf, String> {
    match path.map(str::trim).filter(|p| !p.is_empty() && *p != ".") {
        Some(p) => resolve_tool_path(p, workspace_root),
        None => workspace_root.canonicalize().map_err(|e| e.to_string()),
    }
}

#[derive(Clone)]
struct IgnoreRule {
    /// 规则所在的目录相对 workspace_root 的前缀（使用 `/` 分隔；根目录为 `""`）
    base_rel: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
    regex: Regex,
    /// 仅当 negated=true 且 anchored=true 时记录非通配前缀，用于判断被忽略目录下是否仍可能存在反选文件
    negated_prefix: Option<String>,
}

impl IgnoreRule {
    fn match_rel<'a>(&self, ws_rel: &'a str) -> Option<&'a str> {
        if self.base_rel.is_empty() {
            Some(ws_rel)
        } else {
            ws_rel
                .strip_prefix(&self.base_rel)
                .and_then(|rest| rest.strip_prefix('/'))
        }
    }

    fn matches(&self, ws_rel: &str, name: &str, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        let Some(rel_under_base) = self.match_rel(ws_rel) else {
            return false;
        };
        if self.anchored {
            self.regex.is_match(rel_under_base)
        } else {
            self.regex.is_match(name)
        }
    }
}

fn trim_unescaped_trailing_spaces(line: &str) -> String {
    let chars: Vec<char> = line.trim_end_matches('\r').chars().collect();
    let mut end = chars.len();
    while end > 0 && chars[end - 1] == ' ' {
        if end >= 2 && chars[end - 2] == '\\' {
            break;
        }
        end -= 1;
    }
    chars[..end].iter().collect()
}

fn compile_gitignore_glob(pattern: &str, anchored: bool) -> Option<Regex> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::from("^");
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            out.push_str(&regex::escape(&chars[i + 1].to_string()));
            i += 2;
            continue;
        }
        match c {
            '*' if chars.get(i + 1) == Some(&'*') => {
                let at_segment_start = i == 0 || chars[i - 1] == '/';
                if at_segment_start && chars.get(i + 2) == Some(&'/') {
                    out.push_str("(?:[^/]*/)*");
                    i += 3;
                    continue;
                }
                if i + 2 == chars.len() && i > 0 && chars[i - 1] == '/' {
                    out.push_str(".*");
                    i += 2;
                    continue;
                }
                out.push_str(".*");
                i += 2;
                continue;
            }
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '[' => {
                let close = chars[i + 1..].iter().position(|&ch| ch == ']').map(|p| p + i + 1);
                match close {
                    Some(end) if end > i + 1 => {
                        let inner: String = chars[i + 1..end].iter().collect();
                        let inner = inner
                            .strip_prefix('!')
                            .or_else(|| inner.strip_prefix('^'))
                            .map(|rest| format!("^{rest}"))
                            .unwrap_or(inner);
                        out.push('[');
                        out.push_str(&inner);
                        out.push(']');
                        i = end + 1;
                        continue;
                    }
                    _ => out.push_str("\\["),
                }
            }
            other => out.push_str(&regex::escape(&other.to_string())),
        }
        i += 1;
    }
    let _ = anchored;
    out.push('$');
    Regex::new(&out).ok()
}

fn parse_gitignore_line(raw_line: &str, base_rel: &str) -> Option<IgnoreRule> {
    let trimmed = trim_unescaped_trailing_spaces(raw_line);
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let (negated, rest) = if let Some(after_bang) = trimmed.strip_prefix('!') {
        (true, after_bang)
    } else if let Some(escaped_bang) = trimmed.strip_prefix("\\!") {
        (false, escaped_bang)
    } else if let Some(escaped_hash) = trimmed.strip_prefix("\\#") {
        (false, escaped_hash)
    } else {
        (false, trimmed.as_str())
    };

    let (dir_only, rest) = if let Some(stripped) = rest.strip_suffix('/') {
        (true, stripped)
    } else {
        (false, rest)
    };
    if rest.is_empty() {
        return None;
    }
    let anchored = rest.contains('/');
    let clean = rest.strip_prefix('/').unwrap_or(rest);
    if clean.is_empty() {
        return None;
    }
    let regex = compile_gitignore_glob(clean, anchored)?;
    let negated_prefix = if negated && anchored {
        let prefix = clean
            .split(['*', '?', '['])
            .next()
            .unwrap_or("")
            .trim_end_matches('/');
        Some(if base_rel.is_empty() {
            prefix.to_string()
        } else if prefix.is_empty() {
            base_rel.to_string()
        } else {
            format!("{base_rel}/{prefix}")
        })
    } else {
        None
    };

    Some(IgnoreRule {
        base_rel: base_rel.to_string(),
        negated,
        dir_only,
        anchored,
        regex,
        negated_prefix,
    })
}

fn load_ignore_file(path: &Path, base_rel: &str, out: &mut Vec<IgnoreRule>) {
    let Ok(bytes) = fs::read(path) else {
        return;
    };
    let text = super::fs::decode_file_bytes(&bytes);
    for line in text.lines() {
        if let Some(rule) = parse_gitignore_line(line, base_rel) {
            out.push(rule);
        }
    }
}

fn load_dir_ignore_rules(dir: &Path, workspace_root: &Path, existing: &[IgnoreRule]) -> Vec<IgnoreRule> {
    let base_rel = relative_to(dir, workspace_root);
    let base_rel = if base_rel == "." { String::new() } else { base_rel };
    let mut next = existing.to_vec();
    if base_rel.is_empty() {
        load_ignore_file(&dir.join(".git/info/exclude"), "", &mut next);
    }
    load_ignore_file(&dir.join(".gitignore"), &base_rel, &mut next);
    load_ignore_file(&dir.join(".ignore"), &base_rel, &mut next);
    next
}

fn is_ignored_by_rules(rules: &[IgnoreRule], ws_rel: &str, name: &str, is_dir: bool, inherited_ignored: bool) -> bool {
    let mut ignored = inherited_ignored;
    for rule in rules {
        if rule.matches(ws_rel, name, is_dir) {
            ignored = !rule.negated;
        }
    }
    ignored
}

/// 若目录本身被规则忽略，检查后续是否存在可能命中该目录内部的反选（`!`）规则
fn dir_has_possible_negation(rules: &[IgnoreRule], ws_dir_rel: &str) -> bool {
    rules.iter().any(|rule| {
        if !rule.negated {
            return false;
        }
        if !rule.base_rel.is_empty()
            && !ws_dir_rel.starts_with(&rule.base_rel)
            && !rule.base_rel.starts_with(ws_dir_rel)
        {
            return false;
        }
        match rule.negated_prefix.as_deref() {
            None => true,
            Some("") => true,
            Some(prefix) => {
                prefix.starts_with(ws_dir_rel)
                    || ws_dir_rel.starts_with(prefix)
            }
        }
    })
}

/// 收集从 `workspace_root` 到 `base` 沿途祖先目录的 `.gitignore` / `.ignore` 规则
fn load_ancestor_rules(base: &Path, workspace_root: &Path) -> Vec<IgnoreRule> {
    let ws_canon = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let base_canon = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
    let mut rules = Vec::new();
    if base_canon != ws_canon {
        rules = load_dir_ignore_rules(&ws_canon, &ws_canon, &rules);
    }
    if let Ok(rel) = base_canon.strip_prefix(&ws_canon) {
        let mut cursor = ws_canon.clone();
        for comp in rel.components() {
            if let std::path::Component::Normal(part) = comp {
                cursor.push(part);
                if cursor != base_canon && cursor.is_dir() {
                    rules = load_dir_ignore_rules(&cursor, &ws_canon, &rules);
                }
            }
        }
    }
    rules
}

/// 深度优先遍历工作区文件（遵循 `.gitignore`、`.ignore` 与默认排除目录），按确定顺序返回候选路径及是否触发扫描上限
fn collect_walk_files(base: &Path, workspace_root: &Path) -> (Vec<PathBuf>, bool) {
    if base.is_file() {
        return (vec![base.to_path_buf()], false);
    }
    let ws_canon = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let initial_rules = load_ancestor_rules(base, &ws_canon);
    let mut stack: Vec<(PathBuf, Vec<IgnoreRule>, bool)> = vec![(base.to_path_buf(), initial_rules, false)];
    let mut files = Vec::new();

    while let Some((dir, parent_rules, dir_ignored)) = stack.pop() {
        let rules = load_dir_ignore_rules(&dir, &ws_canon, &parent_rules);
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        let mut children: Vec<_> = entries.flatten().collect();
        children.sort_by_key(|entry| entry.file_name());
        for entry in children.into_iter().rev() {
            let Ok(file_type) = entry.file_type() else { continue };
            if file_type.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let ws_rel = relative_to(&path, &ws_canon);
            if file_type.is_dir() {
                if SEARCH_IGNORE_DIRS.contains(&name.as_str()) {
                    continue;
                }
                let child_ignored = is_ignored_by_rules(&rules, &ws_rel, &name, true, dir_ignored);
                if child_ignored && !dir_has_possible_negation(&rules, &ws_rel) {
                    continue;
                }
                stack.push((path, rules.clone(), child_ignored));
            } else if file_type.is_file() {
                if is_ignored_by_rules(&rules, &ws_rel, &name, false, dir_ignored) {
                    continue;
                }
                if files.len() >= MAX_SCAN_FILES {
                    return (files, true);
                }
                files.push(path);
            }
        }
    }
    (files, false)
}

fn worker_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, MAX_SEARCH_WORKERS))
        .unwrap_or(2)
}

fn relative_display(path: &Path, workspace_root: &Path) -> String {
    let root = workspace_root.canonicalize().unwrap_or_else(|_| workspace_root.to_path_buf());
    path.strip_prefix(&root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn relative_to(path: &Path, base: &Path) -> String {
    path.strip_prefix(base).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// 按 glob 模式查找文件，结果按修改时间倒序，便于优先看到最近改动的文件。
pub fn glob_files(pattern: &str, path: Option<&str>, workspace_root: &Path) -> Result<String, String> {
    let matcher = glob_to_regex(pattern)?;
    let base = resolve_search_root(path, workspace_root)?;
    let (candidates, truncated_scan) = collect_walk_files(&base, workspace_root);
    let matched: Vec<PathBuf> = candidates
        .into_iter()
        .filter(|file| matcher.is_match(&relative_to(file, &base)))
        .collect();
    if matched.is_empty() {
        return Ok(format!("没有匹配 '{pattern}' 的文件。"));
    }

    let workers = worker_count();
    let mut hits: Vec<(SystemTime, String)> = if matched.len() > 64 && workers > 1 {
        let chunk_size = matched.len().div_ceil(workers);
        std::thread::scope(|scope| {
            let handles: Vec<_> = matched
                .chunks(chunk_size)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|file| {
                                let mtime = fs::metadata(file)
                                    .and_then(|m| m.modified())
                                    .unwrap_or(SystemTime::UNIX_EPOCH);
                                (mtime, relative_display(file, workspace_root))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        })
    } else {
        matched
            .into_iter()
            .map(|file| {
                let mtime = fs::metadata(&file)
                    .and_then(|m| m.modified())
                    .unwrap_or(SystemTime::UNIX_EPOCH);
                (mtime, relative_display(&file, workspace_root))
            })
            .collect()
    };

    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let total = hits.len();
    let mut lines: Vec<String> = hits.into_iter().take(GLOB_RESULT_LIMIT).map(|(_, p)| p).collect();
    if total > GLOB_RESULT_LIMIT {
        lines.push(format!("[共 {total} 个匹配，仅显示前 {GLOB_RESULT_LIMIT} 个，请收窄模式或指定 path]"));
    }
    if truncated_scan {
        lines.push(format!("[扫描超过 {MAX_SCAN_FILES} 个文件后停止，结果可能不完整]"));
    }
    Ok(lines.join("\n"))
}

fn read_text_file(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() > GREP_MAX_FILE_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    fs::File::open(path).ok()?.read_to_end(&mut bytes).ok()?;
    if bytes.iter().take(8 * 1024).any(|&b| b == 0) {
        return None;
    }
    Some(super::fs::decode_file_bytes(&bytes))
}

fn grep_single_file(
    file: &Path,
    workspace_root: &Path,
    regex: &Regex,
    mode: GrepOutputMode,
    context: usize,
) -> (Vec<String>, usize) {
    let Some(text) = read_text_file(file) else {
        return (Vec::new(), 0);
    };
    let display = relative_display(file, workspace_root);
    let mut out = Vec::new();
    let mut matches = 0usize;
    match mode {
        GrepOutputMode::FilesWithMatches => {
            if regex.is_match(&text) {
                out.push(display);
            }
        }
        GrepOutputMode::Count => {
            let count = text.lines().filter(|line| regex.is_match(line)).count();
            if count > 0 {
                matches = count;
                out.push(format!("{display}:{count}"));
            }
        }
        GrepOutputMode::Content => {
            let file_lines: Vec<&str> = text.lines().collect();
            let mut last_emitted: Option<usize> = None;
            for (idx, line) in file_lines.iter().enumerate() {
                if !regex.is_match(line) {
                    continue;
                }
                matches += 1;
                let start = idx.saturating_sub(context);
                let end = (idx + context).min(file_lines.len().saturating_sub(1));
                let from = match last_emitted {
                    Some(prev) if prev + 1 >= start => prev + 1,
                    Some(_) => {
                        out.push("--".to_string());
                        start
                    }
                    None => start,
                };
                for n in from..=end {
                    let sep = if n == idx || regex.is_match(file_lines[n]) { ':' } else { '-' };
                    out.push(format!("{display}{sep}{}{sep}{}", n + 1, file_lines[n]));
                }
                last_emitted = Some(end);
            }
        }
    }
    (out, matches)
}

/// 在工作区内按正则检索文件内容，并发分批扫描以提升大项目性能，输出形态对齐 ripgrep 的三种模式。
pub fn grep_files(options: &GrepOptions<'_>, workspace_root: &Path) -> Result<String, String> {
    if options.pattern.is_empty() {
        return Err("pattern 不能为空".to_string());
    }
    let regex = RegexBuilder::new(options.pattern)
        .case_insensitive(options.case_insensitive)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("正则表达式无效：{e}"))?;
    let file_filter = options.glob.map(glob_to_regex).transpose()?;
    let base = resolve_search_root(options.path, workspace_root)?;
    let head_limit = options.head_limit.filter(|n| *n > 0).unwrap_or(GREP_DEFAULT_HEAD_LIMIT);
    let context = options.context.min(10);

    let (all_files, truncated_scan) = collect_walk_files(&base, workspace_root);
    let candidates: Vec<PathBuf> = match &file_filter {
        Some(filter) => all_files
            .into_iter()
            .filter(|file| filter.is_match(&relative_to(file, &base)))
            .collect(),
        None => all_files,
    };

    let mut lines: Vec<String> = Vec::new();
    let mut total_matches = 0usize;
    let mut limited = false;
    let workers = worker_count();

    for batch in candidates.chunks(PARALLEL_BATCH_SIZE) {
        let batch_results: Vec<(Vec<String>, usize)> = if batch.len() >= 16 && workers > 1 {
            let chunk_size = batch.len().div_ceil(workers);
            std::thread::scope(|scope| {
                let handles: Vec<_> = batch
                    .chunks(chunk_size)
                    .map(|sub| {
                        let regex = &regex;
                        let mode = options.output_mode;
                        scope.spawn(move || {
                            sub.iter()
                                .map(|file| grep_single_file(file, workspace_root, regex, mode, context))
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .flat_map(|h| h.join().unwrap_or_default())
                    .collect()
            })
        } else {
            batch
                .iter()
                .map(|file| grep_single_file(file, workspace_root, &regex, options.output_mode, context))
                .collect()
        };

        for (file_lines, file_matches) in batch_results {
            total_matches += file_matches;
            lines.extend(file_lines);
            if lines.len() >= head_limit {
                limited = true;
                break;
            }
        }
        if limited {
            break;
        }
    }

    if lines.is_empty() {
        return Ok(format!("没有匹配 '{}' 的内容。", options.pattern));
    }
    lines.truncate(head_limit);
    if options.output_mode == GrepOutputMode::Count {
        lines.push(format!("[合计 {total_matches} 处匹配]"));
    }
    if limited {
        lines.push(format!("[结果已达 head_limit={head_limit}，可能还有更多匹配，请收窄 pattern、glob 或 path]"));
    }
    if truncated_scan {
        lines.push(format!("[扫描超过 {MAX_SCAN_FILES} 个文件后停止，结果可能不完整]"));
    }
    Ok(lines.join("\n"))
}

/// 工作区文件清单（遵循忽略规则），供界面按名字查找
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFileList {
    pub files: Vec<String>,
    /// 文件过多，清单不完整
    pub truncated: bool,
}

pub fn list_files(workspace_root: &Path) -> Result<WorkspaceFileList, String> {
    let root = resolve_search_root(None, workspace_root)?;
    let (mut paths, truncated) = collect_walk_files(&root, &root);
    paths.sort();
    Ok(WorkspaceFileList {
        truncated: truncated || paths.len() > FILE_LIST_LIMIT,
        files: paths.iter().take(FILE_LIST_LIMIT).map(|path| relative_to(path, &root)).collect(),
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ContentQuery {
    pub text: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

/// 一处匹配。列从 1 起算，按 UTF-16 计数，与编辑器一致；start / end 是匹配在 text 中的位置
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentMatch {
    pub line: usize,
    pub column: usize,
    pub end_column: usize,
    pub text: String,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentFile {
    pub path: String,
    pub matches: Vec<ContentMatch>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentSummary {
    pub matches: usize,
    pub files: usize,
    /// 达到结果或扫描上限，实际匹配可能更多
    pub limited: bool,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// 匹配所在行的摘录，返回文字与其在行内的起始字节
fn excerpt(line: &str, match_start: usize) -> (&str, usize) {
    if line.chars().count() <= CONTENT_EXCERPT_CHARS {
        let trimmed = line.trim_start();
        let from = (line.len() - trimmed.len()).min(match_start);
        return (line[from..].trim_end(), from);
    }
    let from = line[..match_start].char_indices().rev().take(CONTENT_EXCERPT_LEAD).last().map_or(match_start, |(index, _)| index);
    let to = line[from..].char_indices().nth(CONTENT_EXCERPT_CHARS).map_or(line.len(), |(index, _)| from + index);
    (&line[from..to], from)
}

fn content_matches(text: &str, regex: &Regex) -> Vec<ContentMatch> {
    let mut matches = Vec::new();
    for (index, line) in text.lines().enumerate() {
        for found in regex.find_iter(line) {
            // 能匹配空串的正则（如 a*）没有可定位的内容
            if found.is_empty() {
                continue;
            }
            let (shown, from) = excerpt(line, found.start());
            let shown_end = from + shown.len();
            matches.push(ContentMatch {
                line: index + 1,
                column: utf16_len(&line[..found.start()]) + 1,
                end_column: utf16_len(&line[..found.end()]) + 1,
                start: utf16_len(&line[from..found.start()]),
                end: utf16_len(&line[from..found.end().min(shown_end).max(found.start())]),
                text: shown.to_string(),
            });
            if matches.len() == CONTENT_FILE_MATCH_LIMIT {
                return matches;
            }
        }
    }
    matches
}

/// 界面的内容搜索：逐批交出按文件分组的结果，`cancelled` 为真时尽快停下
pub fn search_content(
    query: &ContentQuery,
    workspace_root: &Path,
    cancelled: &(dyn Fn() -> bool + Sync),
    on_files: &mut dyn FnMut(Vec<ContentFile>),
) -> Result<ContentSummary, String> {
    let pattern = if query.regex { query.text.clone() } else { regex::escape(&query.text) };
    let pattern = if query.whole_word { format!(r"\b(?:{pattern})\b") } else { pattern };
    let mut summary = ContentSummary { matches: 0, files: 0, limited: false };
    if query.text.is_empty() {
        return Ok(summary);
    }
    let regex = RegexBuilder::new(&pattern)
        .case_insensitive(!query.case_sensitive)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| format!("正则表达式无效：{e}"))?;
    let root = resolve_search_root(None, workspace_root)?;
    let (mut files, truncated_scan) = collect_walk_files(&root, &root);
    // 结果边搜边显示，扫描顺序就是显示顺序
    files.sort();
    summary.limited = truncated_scan;
    let workers = worker_count();

    for batch in files.chunks(PARALLEL_BATCH_SIZE) {
        if cancelled() {
            break;
        }
        let mut found: Vec<ContentFile> = std::thread::scope(|scope| {
            let handles: Vec<_> = batch
                .chunks(batch.len().div_ceil(workers))
                .map(|part| {
                    let (regex, root) = (&regex, &root);
                    scope.spawn(move || {
                        let mut out = Vec::new();
                        for file in part {
                            if cancelled() {
                                break;
                            }
                            let matches = read_text_file(file).map(|text| content_matches(&text, regex)).unwrap_or_default();
                            if !matches.is_empty() {
                                out.push(ContentFile { path: relative_to(file, root), matches });
                            }
                        }
                        out
                    })
                })
                .collect();
            handles.into_iter().flat_map(|handle| handle.join().unwrap_or_default()).collect()
        });
        let mut kept = 0;
        for file in &mut found {
            let room = CONTENT_MATCH_LIMIT - summary.matches;
            if room == 0 {
                summary.limited = true;
                break;
            }
            if file.matches.len() > room || file.matches.len() == CONTENT_FILE_MATCH_LIMIT {
                summary.limited = true;
            }
            file.matches.truncate(room);
            summary.matches += file.matches.len();
            kept += 1;
        }
        found.truncate(kept);
        summary.files += kept;
        if !found.is_empty() && !cancelled() {
            on_files(found);
        }
        if summary.matches == CONTENT_MATCH_LIMIT {
            summary.limited = true;
            break;
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("src/components")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join(".yachiyo/checkpoints")).unwrap();
        fs::write(root.join("src/main.ts"), "import { app } from './app';\napp.start();\n").unwrap();
        fs::write(root.join("src/components/Button.tsx"), "export function Button() {\n  return null;\n}\n").unwrap();
        fs::write(root.join("README.md"), "# Demo\nTODO: write docs\n").unwrap();
        fs::write(root.join("node_modules/pkg/index.ts"), "export function Button() {}\n").unwrap();
        fs::write(root.join(".yachiyo/checkpoints/secret.ts"), "export function Button() {}\n").unwrap();
        fs::write(root.join("src/blob.bin"), [0u8, 1, 2, b'B', b'u']).unwrap();
        dir
    }

    #[test]
    fn glob_translation_covers_common_forms() {
        assert!(glob_to_regex("*.ts").unwrap().is_match("src/main.ts"));
        assert!(glob_to_regex("src/**/*.tsx").unwrap().is_match("src/components/Button.tsx"));
        assert!(glob_to_regex("src/**/*.tsx").unwrap().is_match("src/Button.tsx"));
        assert!(!glob_to_regex("src/*.tsx").unwrap().is_match("src/components/Button.tsx"));
        assert!(glob_to_regex("*.{ts,tsx}").unwrap().is_match("a/b.tsx"));
        assert!(glob_to_regex("file?.[jt]s").unwrap().is_match("file1.ts"));
        assert!(!glob_to_regex("file[!0-9].ts").unwrap().is_match("file1.ts"));
        assert!(glob_to_regex("{a,b").is_err());
    }

    #[test]
    fn glob_skips_dependency_and_private_dirs() {
        let dir = fixture();
        let out = glob_files("**/*.ts", None, dir.path()).unwrap();
        assert_eq!(out, "src/main.ts");
        let tsx = glob_files("*.tsx", Some("src"), dir.path()).unwrap();
        assert_eq!(tsx, "src/components/Button.tsx");
    }

    #[test]
    fn glob_rejects_paths_outside_workspace() {
        let dir = fixture();
        assert!(glob_files("*", Some("../"), dir.path()).is_err());
        assert!(glob_files("*", Some(".yachiyo/checkpoints"), dir.path()).is_err());
    }

    #[test]
    fn grep_modes_match_ripgrep_shapes() {
        let dir = fixture();
        let base = |mode| GrepOptions {
            pattern: "button",
            path: None,
            glob: None,
            output_mode: mode,
            case_insensitive: true,
            context: 0,
            head_limit: None,
        };
        assert_eq!(grep_files(&base(GrepOutputMode::FilesWithMatches), dir.path()).unwrap(), "src/components/Button.tsx");
        assert_eq!(
            grep_files(&base(GrepOutputMode::Content), dir.path()).unwrap(),
            "src/components/Button.tsx:1:export function Button() {"
        );
        assert_eq!(
            grep_files(&base(GrepOutputMode::Count), dir.path()).unwrap(),
            "src/components/Button.tsx:1\n[合计 1 处匹配]"
        );
    }

    #[test]
    fn grep_supports_context_glob_and_head_limit() {
        let dir = fixture();
        let options = GrepOptions {
            pattern: "app",
            path: Some("src"),
            glob: Some("*.ts"),
            output_mode: GrepOutputMode::Content,
            case_insensitive: false,
            context: 1,
            head_limit: Some(1),
        };
        let out = grep_files(&options, dir.path()).unwrap();
        assert!(out.starts_with("src/main.ts:1:import { app }"));
        assert!(out.contains("head_limit=1"));
        assert!(grep_files(&GrepOptions { pattern: "(", ..options }, dir.path()).is_err());
    }

    fn search(root: &Path, query: ContentQuery) -> (Vec<ContentFile>, ContentSummary) {
        let mut files = Vec::new();
        let summary = search_content(&query, root, &|| false, &mut |batch| files.extend(batch)).unwrap();
        (files, summary)
    }

    #[test]
    fn file_list_follows_ignore_rules() {
        let dir = fixture();
        fs::write(dir.path().join(".gitignore"), "*.bin\n").unwrap();
        let list = list_files(dir.path()).unwrap();
        assert_eq!(list.files, [".gitignore", "README.md", "src/components/Button.tsx", "src/main.ts"]);
        assert!(!list.truncated);
    }

    #[test]
    fn content_search_reports_editor_columns() {
        let dir = fixture();
        // 🌙 在 UTF-16 中占两个单元，列号要与编辑器一致
        fs::write(dir.path().join("src/moon.ts"), "const a = 1;\n    log('🌙月相', moonPhase); // MoonPhase\n").unwrap();
        let (files, summary) = search(dir.path(), ContentQuery { text: "moonphase".into(), ..Default::default() });
        assert_eq!(summary, ContentSummary { matches: 2, files: 1, limited: false });
        assert_eq!(files[0].path, "src/moon.ts");
        let first = &files[0].matches[0];
        assert_eq!((first.line, first.column, first.end_column), (2, 17, 26));
        assert_eq!(first.text, "log('🌙月相', moonPhase); // MoonPhase");
        let shown: Vec<u16> = first.text.encode_utf16().collect();
        assert_eq!(String::from_utf16(&shown[first.start..first.end]).unwrap(), "moonPhase");

        let exact = ContentQuery { text: "MoonPhase".into(), case_sensitive: true, ..Default::default() };
        assert_eq!(search(dir.path(), exact).1.matches, 1);
        let word = ContentQuery { text: "moon".into(), whole_word: true, ..Default::default() };
        assert_eq!(search(dir.path(), word).1.matches, 0);
    }

    #[test]
    fn content_search_treats_plain_text_literally_and_reports_bad_regex() {
        let dir = fixture();
        assert_eq!(search(dir.path(), ContentQuery { text: "start()".into(), ..Default::default() }).1.matches, 1);
        assert_eq!(search(dir.path(), ContentQuery { text: "app\\.\\w+".into(), regex: true, ..Default::default() }).1.matches, 1);
        assert_eq!(search(dir.path(), ContentQuery { text: "z*".into(), regex: true, ..Default::default() }).1.matches, 0, "只匹配空串时没有结果");
        let bad = ContentQuery { text: "(".into(), regex: true, ..Default::default() };
        assert!(search_content(&bad, dir.path(), &|| false, &mut |_| {}).unwrap_err().contains("正则表达式无效"));
    }

    #[test]
    fn content_search_limits_results_and_long_lines() {
        let dir = fixture();
        for index in 0..8 {
            fs::write(dir.path().join(format!("many-{index}.txt")), "needle\n".repeat(150)).unwrap();
        }
        let (files, summary) = search(dir.path(), ContentQuery { text: "needle".into(), ..Default::default() });
        assert_eq!(summary, ContentSummary { matches: CONTENT_MATCH_LIMIT, files: 5, limited: true });
        assert!(files.iter().all(|file| file.matches.len() == CONTENT_FILE_MATCH_LIMIT));

        let long = tempfile::tempdir().unwrap();
        fs::write(long.path().join("min.js"), format!("{}目标{}", "甲".repeat(5000), "乙".repeat(5000))).unwrap();
        let (files, _) = search(long.path(), ContentQuery { text: "目标".into(), ..Default::default() });
        let found = &files[0].matches[0];
        assert_eq!((found.column, found.start, found.end), (5001, CONTENT_EXCERPT_LEAD, CONTENT_EXCERPT_LEAD + 2));
        assert_eq!(found.text.chars().count(), CONTENT_EXCERPT_CHARS);
    }

    #[test]
    fn cancelled_content_search_stops_without_results() {
        let dir = fixture();
        let mut batches = 0;
        let query = ContentQuery { text: "app".into(), ..Default::default() };
        let summary = search_content(&query, dir.path(), &|| true, &mut |_| batches += 1).unwrap();
        assert_eq!((summary.matches, batches), (0, 0));
    }

    #[test]
    fn gitignore_and_nested_ignore_rules_filter_glob_and_grep() {
        let dir = fixture();
        let root = dir.path();
        fs::create_dir_all(root.join("logs/nested")).unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join(".gitignore"), "*.log\n/root_ignored.txt\nlogs/\n!logs/keep.log\n").unwrap();
        fs::write(root.join("sub/.gitignore"), "local_secret.ts\n").unwrap();

        fs::write(root.join("debug.log"), "secret_token\n").unwrap();
        fs::write(root.join("root_ignored.txt"), "secret_token\n").unwrap();
        fs::write(root.join("sub/root_ignored.txt"), "kept_sub\n").unwrap();
        fs::write(root.join("logs/drop.log"), "secret_token\n").unwrap();
        fs::write(root.join("logs/keep.log"), "kept_log_token\n").unwrap();
        fs::write(root.join("sub/local_secret.ts"), "secret_token\n").unwrap();
        fs::write(root.join("sub/public.ts"), "kept_public_token\n").unwrap();

        let files = glob_files("**/*", None, root).unwrap();
        let lines: Vec<&str> = files.lines().collect();
        assert!(!lines.contains(&"debug.log"));
        assert!(!lines.contains(&"root_ignored.txt"));
        assert!(lines.contains(&"sub/root_ignored.txt"), "根锚定 /root_ignored.txt 不应误杀 sub/: {files}");
        assert!(!lines.contains(&"logs/drop.log"));
        assert!(lines.contains(&"logs/keep.log"), "反选 !logs/keep.log 应保留: {files}");
        assert!(!lines.contains(&"sub/local_secret.ts"));
        assert!(lines.contains(&"sub/public.ts"));

        let grep_secret = grep_files(
            &GrepOptions {
                pattern: "secret_token",
                path: None,
                glob: None,
                output_mode: GrepOutputMode::FilesWithMatches,
                case_insensitive: false,
                context: 0,
                head_limit: None,
            },
            root,
        )
        .unwrap();
        assert!(grep_secret.contains("没有匹配"), "被 .gitignore 排除的文件不应被 grep 命中: {grep_secret}");
    }
}
