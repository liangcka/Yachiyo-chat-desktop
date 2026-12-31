//! 界面里的 Git：仓库状态、增删行数、撰写提交说明所需的差异，以及提交本身。
//!
//! 提交在暂存区的临时副本上进行：副本里只留下用户选中的内容，成功后再把真实暂存区中的这些文件
//! 对齐到新提交。因此失败或中止不会改动暂存区，其他已暂存的文件既不会被带进提交，也不会被取消暂存。
use crate::tools::git::{git_command, GIT_MISSING};
use crate::tools::process::{supervise, CommandControl, CommandEndReason, CommandOutcome, Preparation};
use crate::tools::versioned::{text_view, FileSnapshot, TextView, MAX_FILE_BYTES};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 项目可能在网络盘上，查询的上限比交给模型的 git 工具宽
const QUERY_TIMEOUT: Duration = Duration::from_secs(60);
/// 提交钩子常常要跑检查或测试，界面另外提供中止
const COMMIT_TIMEOUT: Duration = Duration::from_secs(20 * 60);
const QUERY_OUTPUT_LIMIT: usize = 64 * 1024 * 1024;
/// 列出的文件数上限；超出通常是没有忽略依赖或构建目录
const MAX_FILES: usize = 2_000;

/* ── 执行 ───────────────────────────────────────────── */

struct Output {
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
    /// 输出超过上限，只保留了前面的部分
    overflow: bool,
}

impl Output {
    fn text(self) -> Result<String, String> {
        // 超出上限时管道提前关闭，退出码不再有意义
        if self.code == Some(0) || self.overflow { Ok(String::from_utf8_lossy(&self.stdout).into_owned()) } else { Err(self.stderr) }
    }
}

struct Git<'a> {
    root: &'a Path,
    /// 代替真实暂存区的副本
    index: Option<&'a Path>,
}

impl Git<'_> {
    /// 固定英文消息以便识别错误；提交本身不经过这里，钩子的语言环境不受影响
    async fn run(&self, args: &[&str], input: Option<&[u8]>, limit: usize) -> Result<Output, String> {
        let mut cmd = git_command(self.root);
        // 路径一律相对仓库根目录，由 Location 换算；用户打开 diff.relative 时 Git 会先换算一次
        cmd.args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false", "-c", "diff.relative=false"])
            .args(args)
            .env("LC_ALL", "C")
            // 界面会频繁读取状态，不能因为顺带刷新暂存区而与终端或 Agent 正在运行的 Git 争锁
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
        if let Some(index) = self.index {
            cmd.env("GIT_INDEX_FILE", index);
        }
        let mut child = cmd.spawn().map_err(|error| match error.kind() {
            ErrorKind::NotFound => GIT_MISSING.to_string(),
            _ => format!("无法启动 Git：{error}"),
        })?;
        let stdin = child.stdin.take();
        let mut stdout = child.stdout.take().ok_or("无法读取 Git 输出")?;
        let mut stderr = child.stderr.take().ok_or("无法读取 Git 输出")?;
        let work = async {
            let write = async {
                if let (Some(mut stdin), Some(input)) = (stdin, input) {
                    // Git 提前退出时写入会失败，以它的退出码和错误信息为准
                    let _ = stdin.write_all(input).await;
                }
            };
            let read = async {
                let mut bytes = Vec::new();
                let result = (&mut stdout).take(limit as u64 + 1).read_to_end(&mut bytes).await;
                // 超出上限后关闭管道，Git 随之退出
                drop(stdout);
                result.map(|_| bytes)
            };
            let errors = async {
                let mut bytes = Vec::new();
                let _ = (&mut stderr).take(64 * 1024).read_to_end(&mut bytes).await;
                bytes
            };
            let (_, bytes, errors) = tokio::join!(write, read, errors);
            (child.wait().await, bytes, errors)
        };
        let (status, stdout, stderr) = tokio::time::timeout(QUERY_TIMEOUT, work)
            .await
            .map_err(|_| format!("git {} 超过 {} 秒没有完成", args.iter().find(|arg| !arg.starts_with('-')).unwrap_or(&""), QUERY_TIMEOUT.as_secs()))?;
        let mut stdout = stdout.map_err(|error| error.to_string())?;
        let overflow = stdout.len() > limit;
        stdout.truncate(limit);
        Ok(Output {
            code: status.map_err(|error| error.to_string())?.code(),
            stdout,
            stderr: String::from_utf8_lossy(&stderr).trim().to_string(),
            overflow,
        })
    }

    /// 只读查询：失败时返回 Git 的错误信息，输出过长时只有前面的部分
    async fn read(&self, args: &[&str]) -> Result<String, String> {
        self.run(args, None, QUERY_OUTPUT_LIMIT).await?.text()
    }

    /// 漏掉一项就会改错暂存区的查询：输出过长时报错，不使用不完整的结果
    async fn read_all(&self, args: &[&str]) -> Result<String, String> {
        let output = self.run(args, None, QUERY_OUTPUT_LIMIT).await?;
        if output.overflow {
            return Err("仓库里的文件太多，Git 的输出超过了上限".to_string());
        }
        output.text()
    }

    /// 提交的完整编号；不存在时为空
    async fn resolve(&self, revision: &str) -> Result<Option<String>, String> {
        let output = self.run(&["rev-parse", "--verify", "--quiet", revision], None, QUERY_OUTPUT_LIMIT).await?;
        Ok((output.code == Some(0)).then(|| String::from_utf8_lossy(&output.stdout).trim().to_string()))
    }

    /// 把工作区里的这些文件写入暂存区，已删除的一并移除。`git add` 会递归目录：文件被同名目录取代时，
    /// 目录里没有选中的文件也会跟着加入，所以这样的路径只移除，不交给它
    async fn stage(&self, paths: &[String]) -> Result<(), String> {
        let (replaced, present): (Vec<String>, Vec<String>) = paths.iter().cloned().partition(|path| {
            let target = self.root.join(path);
            // 子模块也是目录，由 git add 记录它的新提交
            target.symlink_metadata().is_ok_and(|entry| entry.is_dir()) && !target.join(".git").exists()
        });
        self.remove(&replaced).await?;
        self.on_paths(&["--literal-pathspecs", "add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], &present).await
    }

    /// 从暂存区移除这些文件，不涉及同名目录里的内容
    async fn remove(&self, paths: &[String]) -> Result<(), String> {
        self.on_paths(&["update-index", "--force-remove", "-z", "--stdin"], paths).await
    }

    /// 让暂存区里的这些文件回到 HEAD 的版本
    async fn unstage(&self, paths: &[String]) -> Result<(), String> {
        self.on_paths(&["--literal-pathspecs", "reset", "-q", "--pathspec-from-file=-", "--pathspec-file-nul"], paths).await
    }

    /// 路径按字面匹配（`app/[id]/page.tsx` 不是通配符），经标准输入传入，不受命令行长度限制
    async fn on_paths(&self, args: &[&str], paths: &[String]) -> Result<(), String> {
        if paths.is_empty() {
            return Ok(());
        }
        let output = self.run(args, Some(paths.join("\0").as_bytes()), QUERY_OUTPUT_LIMIT).await?;
        if output.code == Some(0) { Ok(()) } else { Err(output.stderr) }
    }
}

/// 项目在仓库中的位置：项目可能是仓库的子目录
struct Location {
    /// 项目相对仓库根目录的路径，以 `/` 结尾；项目就是仓库根目录时为空
    prefix: String,
    git_dir: PathBuf,
}

impl Location {
    /// Git 输出的仓库相对路径换算为相对项目目录的写法
    fn relative(&self, path: &str) -> String {
        match path.strip_prefix(&self.prefix) {
            Some(rest) => rest.to_string(),
            None => format!("{}{path}", "../".repeat(self.prefix.matches('/').count())),
        }
    }
}

/// 项目不在任何仓库里时返回 None
async fn locate(root: &Path) -> Result<Option<Location>, String> {
    let output = Git { root, index: None }.run(&["rev-parse", "--show-prefix", "--absolute-git-dir"], None, QUERY_OUTPUT_LIMIT).await?;
    if output.code != Some(0) {
        return if output.stderr.contains("not a git repository") { Ok(None) } else { Err(output.stderr) };
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    let prefix = lines.next().unwrap_or_default().to_string();
    let git_dir = PathBuf::from(lines.next().unwrap_or_default());
    Ok(Some(Location { prefix, git_dir }))
}

async fn require_repository(root: &Path) -> Result<Location, String> {
    locate(root).await?.ok_or_else(|| "这个项目不是 Git 仓库".to_string())
}

/* ── 状态 ───────────────────────────────────────────── */

/// 没有安装 Git、不是仓库与“没有改动”是三种不同的情况
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RepositoryState {
    GitMissing,
    NotRepository,
    Ready(Repository),
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    /// 游离 HEAD 时为空
    pub branch: Option<String>,
    /// 当前提交；新仓库还没有提交时为空
    pub head: Option<String>,
    pub upstream: Option<String>,
    /// 上游分支已不存在时，领先与落后数都为空
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub operation: Option<Operation>,
    pub files: Vec<ChangedFile>,
    /// 超出上限而没有列出的文件数
    pub omitted: usize,
    /// 项目是仓库的子目录时，在其他目录里已暂存的文件数
    pub staged_elsewhere: usize,
}

/// 进行到一半的操作：此时提交必须包含全部内容，不能只选一部分
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl Operation {
    fn detect(git_dir: &Path) -> Option<Self> {
        // 变基逐个应用提交时也会留下 CHERRY_PICK_HEAD，所以先判断变基
        [
            ("rebase-merge", Self::Rebase),
            ("rebase-apply", Self::Rebase),
            ("MERGE_HEAD", Self::Merge),
            ("CHERRY_PICK_HEAD", Self::CherryPick),
            ("REVERT_HEAD", Self::Revert),
        ]
        .into_iter()
        .find_map(|(name, operation)| git_dir.join(name).exists().then_some(operation))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Added,
    Modified,
    Deleted,
    Renamed,
    Untracked,
}

impl Change {
    fn from_code(code: u8) -> Option<Self> {
        match code {
            b'A' | b'C' => Some(Self::Added),
            b'M' | b'T' => Some(Self::Modified),
            b'D' => Some(Self::Deleted),
            b'R' => Some(Self::Renamed),
            _ => None,
        }
    }
}

/// 一个文件的改动；暂存之后又修改过的文件两项都有
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    /// 相对项目目录，以 `/` 分隔
    pub path: String,
    /// 重命名之前的路径
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staged: Option<Change>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unstaged: Option<Change>,
    /// 合并冲突尚未解决
    pub conflict: bool,
    /// 子模块，或项目里嵌套的另一个仓库：没有可以逐行比较的内容
    pub nested: bool,
}

pub async fn state(root: &Path) -> Result<RepositoryState, String> {
    let location = match locate(root).await {
        Ok(Some(location)) => location,
        Ok(None) => return Ok(RepositoryState::NotRepository),
        Err(error) if error == GIT_MISSING => return Ok(RepositoryState::GitMissing),
        Err(error) => return Err(error),
    };
    let git = Git { root, index: None };
    // 逐个列出新目录里的文件，才能单独查看与选择
    let output = git
        .read(&["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--ignore-submodules=dirty", "--renames", "--", "."])
        .await?;
    let mut repository = parse_status(&output, &location);
    repository.operation = Operation::detect(&location.git_dir);
    if !location.prefix.is_empty() {
        repository.staged_elsewhere = staged_paths(&git, &location).await?.iter().filter(|path| path.starts_with("../")).count();
    }
    Ok(RepositoryState::Ready(repository))
}

/// 解析 `git status --porcelain=v2 --branch -z`：记录以 NUL 分隔，文件名原样输出，不加引号也不转义
fn parse_status(output: &str, location: &Location) -> Repository {
    let mut repository = Repository::default();
    let mut records = output.split('\0').filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        let (kind, rest) = record.split_once(' ').unwrap_or((record, ""));
        let file = match kind {
            "#" => {
                read_header(&mut repository, rest);
                continue;
            }
            // 1 XY 子模块 三种模式 两个对象 路径
            "1" => tracked(rest, 8),
            // 2 XY 子模块 三种模式 两个对象 相似度 新路径 NUL 旧路径
            "2" => {
                let original = records.next().map(|path| location.relative(path));
                tracked(rest, 9).map(|file| {
                    let renamed = file.staged == Some(Change::Renamed) || file.unstaged == Some(Change::Renamed);
                    ChangedFile { original_path: original.filter(|_| renamed), ..file }
                })
            }
            // u XY 子模块 四种模式 三个对象 路径
            "u" => rest.splitn(10, ' ').nth(9).map(|path| ChangedFile { path: path.to_string(), conflict: true, ..ChangedFile::default() }),
            "?" => Some(ChangedFile {
                path: rest.to_string(),
                unstaged: Some(Change::Untracked),
                // 以 `/` 结尾的是嵌套的仓库，Git 不会列出其中的文件
                nested: rest.ends_with('/'),
                ..ChangedFile::default()
            }),
            _ => None,
        };
        if let Some(file) = file {
            if repository.files.len() < MAX_FILES {
                repository.files.push(ChangedFile { path: location.relative(&file.path), ..file });
            } else {
                repository.omitted += 1;
            }
        }
    }
    repository
}

fn tracked(rest: &str, fields: usize) -> Option<ChangedFile> {
    let mut parts = rest.splitn(fields, ' ');
    let codes = parts.next()?.as_bytes();
    let submodule = parts.next()?;
    Some(ChangedFile {
        path: parts.last()?.to_string(),
        staged: Change::from_code(*codes.first()?),
        unstaged: Change::from_code(*codes.get(1)?),
        nested: submodule.starts_with('S'),
        ..ChangedFile::default()
    })
}

fn read_header(repository: &mut Repository, header: &str) {
    let Some((name, value)) = header.split_once(' ') else { return };
    match name {
        "branch.oid" if value != "(initial)" => repository.head = Some(value.to_string()),
        "branch.head" if value != "(detached)" => repository.branch = Some(value.to_string()),
        "branch.upstream" => repository.upstream = Some(value.to_string()),
        "branch.ab" => {
            // +领先 -落后
            let mut counts = value.split(' ').map(|count| count.get(1..).and_then(|count| count.parse().ok()));
            repository.ahead = counts.next().flatten();
            repository.behind = counts.next().flatten();
        }
        _ => {}
    }
}

/// 暂存区相对 HEAD 改动的全部路径，包括项目目录之外的；重命名拆成旧路径与新路径
async fn staged_paths(git: &Git<'_>, location: &Location) -> Result<Vec<String>, String> {
    let output = git.read_all(&["diff", "--cached", "--name-only", "--no-renames", "--ignore-submodules=dirty", "-z"]).await?;
    Ok(output.split('\0').filter(|path| !path.is_empty()).map(|path| location.relative(path)).collect())
}

/* ── 行数与内容 ──────────────────────────────────────── */

/// 一个文件在暂存区或工作区的增删行数；二进制或过大的文件没有行数
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileLines {
    pub path: String,
    pub staged: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<Lines>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Lines {
    pub added: u32,
    pub removed: u32,
}

struct FileStat {
    path: String,
    original: Option<String>,
    lines: Option<Lines>,
}

const NUMSTAT: [&str; 7] = ["diff", "--numstat", "-z", "-M", "--relative", "--no-ext-diff", "--ignore-submodules=dirty"];

/// 解析 `git diff --numstat -z`：普通文件是“增 Tab 删 Tab 路径 NUL”，重命名时路径为空，随后依次给出旧路径与新路径
fn parse_numstat(output: &str) -> Vec<FileStat> {
    let mut stats = Vec::new();
    let mut records = output.split('\0').filter(|record| !record.is_empty());
    while let Some(record) = records.next() {
        let mut parts = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let (original, path) = if path.is_empty() {
            (records.next().map(str::to_string), records.next().unwrap_or_default())
        } else {
            (None, path)
        };
        let lines = added.parse().ok().zip(removed.parse().ok()).map(|(added, removed)| Lines { added, removed });
        stats.push(FileStat { path: path.to_string(), original, lines });
    }
    stats
}

pub async fn line_counts(root: &Path) -> Result<Vec<FileLines>, String> {
    let git = Git { root, index: None };
    let mut cached = NUMSTAT.to_vec();
    cached.push("--cached");
    let (staged, unstaged, untracked) = tokio::try_join!(
        git.read(&cached),
        git.read(&NUMSTAT),
        git.read(&["ls-files", "--others", "--exclude-standard", "-z"]),
    )?;
    let collect = |output: &str, staged: bool| {
        parse_numstat(output).into_iter().map(move |stat| FileLines { path: stat.path, staged, lines: stat.lines }).collect::<Vec<_>>()
    };
    let mut counts = collect(&staged, true);
    counts.extend(collect(&unstaged, false));
    let root = root.to_path_buf();
    let new_files = tokio::task::spawn_blocking(move || {
        untracked
            .split('\0')
            .filter(|path| !path.is_empty() && !path.ends_with('/'))
            .take(MAX_FILES)
            .map(|path| FileLines { path: path.to_string(), staged: false, lines: count_new_file(&root.join(path)) })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|error| error.to_string())?;
    counts.extend(new_files);
    Ok(counts)
}

/// 新文件的行数；与 Git 一样，开头出现 NUL 字节即视为二进制
fn count_new_file(path: &Path) -> Option<Lines> {
    const LIMIT: u64 = 4 * 1024 * 1024;
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(8_000).any(|byte| *byte == 0) {
        return None;
    }
    let breaks = bytes.iter().filter(|byte| **byte == b'\n').count();
    let added = breaks + usize::from(!bytes.is_empty() && !bytes.ends_with(b"\n"));
    Some(Lines { added: added as u32, removed: 0 })
}

/// 文件在 HEAD（staged 为 false）或暂存区里的内容；不存在时 present 为 false
pub async fn read_version(root: &Path, path: &str, staged: bool) -> Result<TextView, String> {
    // `./` 让路径相对项目目录解析，项目是仓库子目录时才不会取错文件
    let object = format!("{}:./{}", if staged { "" } else { "HEAD" }, path.replace('\\', "/"));
    let output = Git { root, index: None }.run(&["cat-file", "blob", &object], None, MAX_FILE_BYTES as usize).await?;
    if output.overflow {
        return Err("文件超过 32 MiB，不显示差异".to_string());
    }
    Ok(text_view(&FileSnapshot { bytes: (output.code == Some(0)).then_some(output.stdout) }))
}

/* ── 提交 ───────────────────────────────────────────── */

/// 用户为这次提交选中的内容，路径相对项目目录
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    /// 取暂存区里的版本；重命名需要同时给出新旧路径
    pub staged: Vec<String>,
    /// 取工作区里的版本
    pub worktree: Vec<String>,
}

impl Selection {
    fn check(&self) -> Result<(), String> {
        let mut paths = self.staged.iter().chain(&self.worktree).peekable();
        if paths.peek().is_none() {
            return Err("没有选择要提交的文件".to_string());
        }
        match paths.find(|path| path.is_empty() || !Path::new(path).components().all(|part| matches!(part, Component::Normal(_)))) {
            Some(path) => Err(format!("路径不在项目内：{path}")),
            None => Ok(()),
        }
    }
}

/// 暂存区的临时副本，只留下选中的内容
struct SelectedIndex {
    path: PathBuf,
    /// 复制时的原样，提交之后据此判断真实暂存区是否又变过
    original: PathBuf,
    /// 与 HEAD 有差别的文件，也就是即将提交的
    included: HashSet<String>,
    _directory: tempfile::TempDir,
}

impl SelectedIndex {
    async fn build(root: &Path, location: &Location, selection: &Selection) -> Result<Self, String> {
        selection.check()?;
        let directory = tempfile::tempdir().map_err(|error| error.to_string())?;
        let original = directory.path().join("original");
        let path = directory.path().join("index");
        copy_index(&location.git_dir.join("index"), &original).await?;
        copy_index(&original, &path).await?;
        let git = Git { root, index: Some(&path) };
        let selected: HashSet<String> = selection.staged.iter().cloned().collect();
        let staged: HashSet<String> = staged_paths(&git, location).await?.into_iter().collect();
        if let Some(path) = selected.difference(&staged).next() {
            return Err(format!("{path} 已经不在暂存区，请刷新后重试"));
        }
        let others: Vec<String> = staged.difference(&selected).cloned().collect();
        git.unstage(&others).await?;
        git.stage(&selection.worktree).await?;
        let worktree: HashSet<String> = selection.worktree.iter().cloned().collect();
        let included: HashSet<String> = staged_paths(&git, location).await?.into_iter().collect();
        // 文件与同名目录互相取代时，只选一边会带上或挤掉另一边；宁可不提交，也不能与选择不符
        let unexpected = included.iter().find(|path| !selected.contains(*path) && !worktree.contains(*path));
        let missing = selected.iter().find(|path| !included.contains(*path) && !worktree.contains(*path));
        if let Some(path) = unexpected.or(missing) {
            return Err(format!("文件与同名文件夹互相取代的改动不能只提交一部分，请把 {path} 和相关的改动一起选上"));
        }
        Ok(Self { path, original, included, _directory: directory })
    }

    /// 复制之后又被重新暂存的文件，例如等待钩子时在终端里执行了 git add
    async fn restaged(&self, root: &Path, location: &Location) -> Result<HashSet<String>, String> {
        let current = location.git_dir.join("index");
        let (before, after) = tokio::join!(tokio::fs::read(&self.original), tokio::fs::read(&current));
        if before.ok() == after.ok() {
            return Ok(HashSet::new());
        }
        // 其他工具只是刷新文件时间也会改写暂存区，内容不同时再逐项比较
        let list = ["ls-files", "--stage", "-z", "--full-name", "--", ":/"];
        let (original, real) = (Git { root, index: Some(&self.original) }, Git { root, index: Some(&current) });
        let (before, after) = tokio::try_join!(original.read_all(&list), real.read_all(&list))?;
        let (before, after): (HashSet<&str>, HashSet<&str>) = (before.split('\0').collect(), after.split('\0').collect());
        Ok(before.symmetric_difference(&after).filter_map(|entry| entry.split_once('\t')).map(|(_, path)| location.relative(path)).collect())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitSummary {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    /// 提交时间（Unix 秒）
    pub time: i64,
    pub subject: String,
}

pub async fn recent_commits(root: &Path, limit: usize) -> Result<Vec<CommitSummary>, String> {
    let count = format!("-n{limit}");
    let result = Git { root, index: None }.read(&["log", &count, "-z", "--format=%H%x00%h%x00%an%x00%ct%x00%s"]).await;
    let output = match result {
        Err(error) if error.contains("does not have any commits yet") => return Ok(Vec::new()),
        other => other?,
    };
    let fields: Vec<&str> = output.split('\0').collect();
    Ok(fields
        .chunks_exact(5)
        .map(|commit| CommitSummary {
            hash: commit[0].to_string(),
            short_hash: commit[1].to_string(),
            author: commit[2].to_string(),
            time: commit[3].parse().unwrap_or_default(),
            subject: commit[4].to_string(),
        })
        .collect())
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CommitOutcome {
    Committed {
        commit: CommitSummary,
        /// 提交已经生成，但之后的整理没有完成
        #[serde(skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    /// 没有生成提交，暂存区与提交之前一致；output 是 Git 与钩子的完整输出
    Rejected { reason: Rejection, output: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Rejection {
    /// 没有设置用户名或邮箱
    Identity,
    /// 选中的文件与 HEAD 相同
    Empty,
    /// 提交钩子没有通过
    Hook,
    Cancelled,
    TimedOut,
    /// 其他错误，如签名失败
    Git,
}

/// 可以提交时备好的内容
struct Prepared {
    location: Location,
    index: SelectedIndex,
    /// 提交之前的 HEAD；新仓库还没有提交时为空
    head: Option<String>,
}

/// 检查仓库并备好临时暂存区；内层的 Err 是不能提交的原因
async fn prepare(root: &Path, selection: &Selection) -> Result<Result<Prepared, CommitOutcome>, String> {
    let location = require_repository(root).await?;
    if Operation::detect(&location.git_dir).is_some() {
        return Err("仓库里有进行到一半的合并、变基或拣选，请先在终端里完成或中止".to_string());
    }
    let git = Git { root, index: None };
    let (identity, head) = tokio::try_join!(git.run(&["var", "GIT_COMMITTER_IDENT"], None, QUERY_OUTPUT_LIMIT), git.resolve("HEAD"))?;
    if identity.code != Some(0) {
        return Ok(Err(CommitOutcome::Rejected { reason: Rejection::Identity, output: identity.stderr }));
    }
    let index = SelectedIndex::build(root, &location, selection).await?;
    if index.included.is_empty() {
        return Ok(Err(CommitOutcome::Rejected { reason: Rejection::Empty, output: String::new() }));
    }
    Ok(Ok(Prepared { location, index, head }))
}

/// 提交选中的内容，遵守用户的钩子与签名配置。大仓库或网络盘上光是准备就要几秒，界面从一开始就提供中止，
/// 所以 call 由调用方在做其他事情之前登记（见 ProcessTable::prepare）
pub async fn commit(root: &Path, selection: &Selection, message: &str, call: &Preparation<'_>) -> Result<CommitOutcome, String> {
    if message.trim().is_empty() {
        return Err("请先填写提交说明".to_string());
    }
    let prepared = tokio::select! {
        prepared = prepare(root, selection) => prepared?,
        () = call.stopped() => return Ok(CommitOutcome::Rejected { reason: Rejection::Cancelled, output: String::new() }),
    };
    let Prepared { location, index, head } = match prepared {
        Ok(prepared) => prepared,
        Err(outcome) => return Ok(outcome),
    };

    let mut cmd = git_command(root);
    // 自动整理以暂存区判断哪些对象仍在使用，不能让它只看到这份副本
    cmd.args(["-c", "gc.auto=0", "-c", "maintenance.auto=false", "commit", "-F", "-"]).env("GIT_INDEX_FILE", &index.path);
    #[cfg(unix)]
    cmd.process_group(0);
    let control = CommandControl { cancelled: Some(call.flag()), input: Some(message.as_bytes()), keep_background: true, ..Default::default() };
    let outcome = supervise(cmd, "git commit", root, COMMIT_TIMEOUT, control).await;
    let git = Git { root, index: None };
    let mut warnings = Vec::new();
    if !outcome.succeeded() {
        if !already_committed(&git, &location, &index, head).await? {
            return Ok(CommitOutcome::Rejected { reason: rejection(&outcome), output: without_ansi(&outcome.output) });
        }
        warnings.push(match outcome.end_reason {
            CommandEndReason::Cancelled => "中止之前提交已经生成，后面的钩子没有运行完".to_string(),
            CommandEndReason::TimedOut => "提交已经生成，后面的钩子运行太久，已中止".to_string(),
            _ => "提交已经生成，但 Git 随后报告了错误".to_string(),
        });
    }

    if let Err(error) = align_index(&git, &location, &index).await {
        warnings.push(format!("提交已完成，但没能更新暂存区：{error}"));
    }
    let commit = recent_commits(root, 1).await?.into_iter().next().ok_or("读取不到刚生成的提交")?;
    collect_garbage(root);
    Ok(CommitOutcome::Committed { commit, warning: (!warnings.is_empty()).then(|| warnings.join("；")) })
}

fn rejection(outcome: &CommandOutcome) -> Rejection {
    match (outcome.end_reason, outcome.exit_code) {
        (CommandEndReason::Cancelled, _) => Rejection::Cancelled,
        (CommandEndReason::TimedOut, _) => Rejection::TimedOut,
        // 钩子不通过时退出码是 1，Git 自身的错误是 128
        (CommandEndReason::Exited, Some(1)) => Rejection::Hook,
        _ => Rejection::Git,
    }
}

/// 命令没有成功结束，但提交是否已经生成：post-commit 钩子在提交之后运行，那时中止撤不回提交。
/// 同时在终端里提交别的内容也会移动 HEAD，因此还要核对选中的文件是否都已经提交，即这份暂存区里的它们与 HEAD 不再有差别。
/// 标题不能作准：别的提交可能同名，commit-msg 钩子也可能改写它。其他文件不管，post-commit 钩子可能又往里面加过
async fn already_committed(git: &Git<'_>, location: &Location, index: &SelectedIndex, before: Option<String>) -> Result<bool, String> {
    if git.resolve("HEAD").await? == before {
        return Ok(false);
    }
    let left = staged_paths(&Git { root: git.root, index: Some(&index.path) }, location).await?;
    Ok(!left.iter().any(|path| index.included.contains(path)))
}

/// 去掉颜色等终端控制序列：钩子里的检查工具可能强制着色，界面按纯文本显示
fn without_ansi(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            plain.push(c);
        } else if chars.as_str().starts_with('[') {
            // 参数之后由 @ 到 ~ 之间的一个字符结束
            let _ = chars.by_ref().skip(1).find(|c| ('@'..='~').contains(c));
        }
    }
    plain
}

/// 路径的各级上级目录
fn parents(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(|(at, _)| &path[..at])
}

/// 把真实暂存区里刚提交的文件对齐到 HEAD。以提交的实际内容为准：钩子可能格式化或追加了文件。
/// 提交期间又重新暂存过的文件不动，那是用户为下一次提交准备的；它们取代了同名的文件或目录时，
/// 被取代的一边也不能动，重置一边会把另一边挤掉
async fn align_index(git: &Git<'_>, location: &Location, index: &SelectedIndex) -> Result<(), String> {
    let output = git.read_all(&["diff-tree", "--root", "--no-commit-id", "--name-status", "--no-renames", "-r", "-z", "HEAD"]).await?;
    let lock = IndexLock::acquire(location).await?;
    let restaged = index.restaged(git.root, location).await?;
    let folders: HashSet<&str> = restaged.iter().flat_map(|path| parents(path)).collect();
    let (mut deleted, mut written) = (Vec::new(), Vec::new());
    let mut fields = output.split('\0');
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        let path = location.relative(path);
        let replaced = folders.contains(path.as_str()) || parents(&path).any(|parent| restaged.contains(parent));
        if !replaced && !restaged.contains(&path) {
            // reset 与 add 一样会递归：删除的文件被同名目录取代时，不能连带重置目录里的其他文件
            if status == "D" { deleted.push(path) } else { written.push(path) }
        }
    }
    let next = index.path.with_file_name("aligned");
    copy_index(&lock.index, &next).await?;
    let aligned = Git { root: git.root, index: Some(&next) };
    aligned.remove(&deleted).await?;
    aligned.unstage(&written).await?;
    lock.replace(&next).await
}

/// 与 Git 用同一个 index.lock 独占暂存区。从核对到换上新内容都占着它，用户这时的 git add 不会插到中间，
/// 它暂存的版本也就不会被重置。没有换上新内容就离开时自动放开
struct IndexLock {
    index: PathBuf,
    path: PathBuf,
    held: bool,
}

impl IndexLock {
    async fn acquire(location: &Location) -> Result<Self, String> {
        let path = location.git_dir.join("index.lock");
        let mut attempts = 0;
        // 建锁和换上都用同步调用：中间没有等待点，锁的实际状态与 held 始终一致
        while let Err(error) = std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            // 其他工具通常只占用一小会儿
            if attempts == 25 {
                return Err(format!("另一个 Git 操作一直占用着暂存区（{}）：{error}", path.display()));
            }
            attempts += 1;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        Ok(Self { index: location.git_dir.join("index"), path, held: true })
    }

    async fn replace(mut self, next: &Path) -> Result<(), String> {
        // 没有可换上的内容时就此放开，空的锁文件不能当成暂存区，Git 会读不了
        if !copy_index(next, &self.path).await? {
            return Ok(());
        }
        let mut attempts = 0;
        while let Err(error) = std::fs::rename(&self.path, &self.index) {
            // Windows 上有程序正在读取暂存区时，替换会暂时失败
            if attempts == 20 {
                return Err(error.to_string());
            }
            attempts += 1;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.held = false;
        Ok(())
    }
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        if self.held {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// 复制暂存区并保留修改时间：Git 靠它识别暂存之后同一秒内又改过的文件，时间变晚就会漏掉。
/// 新仓库还没有暂存过任何内容时没有这个文件，那就什么也不做，返回 false
async fn copy_index(from: &Path, to: &Path) -> Result<bool, String> {
    let modified = match tokio::fs::metadata(from).await {
        Ok(metadata) => metadata.modified(),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => Err(error),
    };
    let copy = async {
        let modified = modified?;
        tokio::fs::copy(from, to).await?;
        std::fs::File::options().write(true).open(to)?.set_modified(modified)
    };
    copy.await.map(|()| true).map_err(|error: std::io::Error| error.to_string())
}

/// 提交时关闭了自动整理，这里补上；是否需要由 Git 自己判断，不等待结果
fn collect_garbage(root: &Path) {
    let mut cmd = git_command(root);
    cmd.args(["gc", "--auto", "--quiet"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(false);
    if let Err(error) = cmd.spawn() {
        tracing::warn!("无法启动 git gc：{error}");
    }
}

/* ── 提交说明 ────────────────────────────────────────── */

/// 差异的字符预算，以及单个文件参与的行数上限
const DRAFT_BUDGET: usize = 24_000;
const DRAFT_FILE_LINES: u32 = 3_000;
/// 文件路径经命令行传给 git diff，总长须低于 Windows 的上限
const DRAFT_PATH_CHARS: usize = 20_000;
/// 依赖锁文件只列出文件名：内容由工具生成，对说明没有帮助
const LOCK_FILES: [&str; 11] = [
    "package-lock.json", "npm-shrinkwrap.json", "pnpm-lock.yaml", "yarn.lock", "bun.lock", "Cargo.lock", "composer.lock", "poetry.lock", "uv.lock",
    "Gemfile.lock", "go.sum",
];

/// 撰写提交说明所需的材料，与即将提交的内容一致
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitMaterial {
    /// 各文件的改动概况
    pub summary: String,
    pub diff: String,
    /// 有文件的差异没有放进来或只放了开头
    pub truncated: bool,
    /// 最近的提交标题，供沿用仓库的语言与格式
    pub recent: Vec<String>,
}

/// hidden 中的文件只出现文件名，不带内容
pub async fn commit_material(root: &Path, selection: &Selection, hidden: &[String]) -> Result<CommitMaterial, String> {
    let location = require_repository(root).await?;
    let index = SelectedIndex::build(root, &location, selection).await?;
    let git = Git { root, index: Some(&index.path) };
    let mut numstat = NUMSTAT.to_vec();
    numstat.push("--cached");
    let (numstat, summary, recent) = tokio::join!(
        git.read(&numstat),
        git.read(&["diff", "--cached", "-M", "--relative", "--no-ext-diff", "--no-color", "--ignore-submodules=dirty", "--stat=140,110,100"]),
        recent_commits(root, 12),
    );
    let mut truncated = false;
    let mut paths: Vec<&str> = Vec::new();
    let mut path_room = DRAFT_PATH_CHARS;
    let stats = parse_numstat(&numstat?);
    let folders: HashSet<&str> = stats
        .iter()
        .flat_map(|stat| [Some(&stat.path), stat.original.as_ref()])
        .flatten()
        .flat_map(|path| parents(path))
        .collect();
    for stat in &stats {
        let name = stat.path.rsplit('/').next().unwrap_or_default();
        let Some(lines) = stat.lines else { continue };
        // 按路径取差异也会取出同名目录里的全部文件，其中可能有不该带内容的。文件与目录互相取代时只留文件名
        if folders.contains(stat.path.as_str()) || stat.original.as_deref().is_some_and(|original| folders.contains(original)) {
            truncated = true;
            continue;
        }
        // 重命名的差异里也有旧文件的内容
        let secret = hidden.contains(&stat.path) || stat.original.as_ref().is_some_and(|original| hidden.contains(original));
        if secret || LOCK_FILES.contains(&name) {
            continue;
        }
        let length = stat.path.len() + stat.original.as_ref().map_or(0, String::len) + 6;
        if lines.added + lines.removed > DRAFT_FILE_LINES || length > path_room {
            truncated = true;
            continue;
        }
        path_room -= length;
        paths.extend(stat.original.as_deref());
        paths.push(&stat.path);
    }
    let mut diff = String::new();
    if !paths.is_empty() {
        let mut args = vec!["--literal-pathspecs", "diff", "--cached", "-M", "--relative", "--no-ext-diff", "--no-textconv", "--no-color", "--"];
        args.extend(paths);
        let (text, cut) = share_budget(&git.read(&args).await?, DRAFT_BUDGET);
        diff = text;
        truncated |= cut;
    }
    Ok(CommitMaterial { summary: summary?, diff, truncated, recent: recent?.into_iter().map(|commit| commit.subject).collect() })
}

/// 把差异压到预算内：小文件完整保留，余下的预算由大文件平分，各自只留开头
fn share_budget(diff: &str, budget: usize) -> (String, bool) {
    let mut files: Vec<&str> = Vec::new();
    let mut start = 0;
    // 内容行总以空格、加号、减号或反斜杠开头，不会与文件头混淆
    for (at, _) in diff.match_indices("\ndiff --git ") {
        files.push(&diff[start..=at]);
        start = at + 1;
    }
    files.push(&diff[start..]);

    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by_key(|file| files[*file].chars().count());
    let mut limits = vec![0; files.len()];
    let mut left = budget;
    for (done, file) in order.iter().enumerate() {
        limits[*file] = files[*file].chars().count().min(left / (files.len() - done));
        left -= limits[*file];
    }

    let mut text = String::new();
    let mut cut = false;
    for (file, limit) in files.iter().zip(limits) {
        match file.char_indices().nth(limit) {
            None => text.push_str(file),
            Some((end, _)) => {
                cut = true;
                let end = file[..end].rfind('\n').map_or(0, |line| line + 1);
                text.push_str(&file[..end]);
                text.push_str("（其余内容省略）\n");
            }
        }
    }
    (text, cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_files_stay_whole_when_a_large_one_is_cut() {
        let small = "diff --git a/a.ts b/a.ts\n@@ -1 +1 @@\n-旧\n+新\n";
        let large = format!("diff --git a/b.ts b/b.ts\n{}", "+很长的一行内容\n".repeat(200));
        let (text, cut) = share_budget(&format!("{small}{large}"), 400);
        assert!(cut);
        assert!(text.starts_with(small));
        assert!(text.contains("diff --git a/b.ts b/b.ts\n+很长的一行内容\n"));
        assert!(text.ends_with("+很长的一行内容\n（其余内容省略）\n"));
        assert!(text.chars().count() <= 420, "{}", text.chars().count());

        let (whole, cut) = share_budget(small, 400);
        assert_eq!(whole, small);
        assert!(!cut);
    }

    #[test]
    fn paths_outside_the_project_are_written_relative_to_it() {
        let location = Location { prefix: "packages/app/".into(), git_dir: PathBuf::new() };
        assert_eq!(location.relative("packages/app/src/a.ts"), "src/a.ts");
        assert_eq!(location.relative("packages/lib/b.ts"), "../../packages/lib/b.ts");
        let root = Location { prefix: String::new(), git_dir: PathBuf::new() };
        assert_eq!(root.relative("src/a.ts"), "src/a.ts");
    }
}
