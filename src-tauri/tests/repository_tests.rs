//! 界面 Git 操作的测试：每个用例都在临时目录里建真实仓库
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Once;
use std::time::Duration;
use yachiyo_desktop_lib::tools::process::ProcessTable;
use yachiyo_desktop_lib::tools::repository::{
    commit, commit_material, line_counts, read_version, recent_commits, state, Change, ChangedFile, CommitOutcome, Lines, Operation, Rejection, Repository,
    RepositoryState, Selection,
};

/// 不读取开发机上的 Git 配置：全局钩子目录、签名与换行符设置都会影响结果
fn isolate() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        std::env::set_var("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" });
    });
}

struct Repo {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Repo {
    fn new() -> Self {
        isolate();
        let dir = tempfile::tempdir().unwrap();
        // 与应用一致：使用去掉前缀的规范路径
        let root = dunce::canonicalize(dir.path()).unwrap();
        let repo = Self { _dir: dir, root };
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.name", "八千代"]);
        repo.git(&["config", "user.email", "yachiyo@example.invalid"]);
        repo
    }

    /// 含一次提交的仓库
    fn with_files(files: &[(&str, &str)]) -> Self {
        let repo = Self::new();
        for (path, content) in files {
            repo.write(path, content);
        }
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "初始提交"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let (code, text) = self.try_git(args);
        assert_eq!(code, 0, "git {args:?}: {text}");
        text
    }

    fn try_git(&self, args: &[&str]) -> (i32, String) {
        let output = Command::new("git").args(["-c", "core.quotePath=false"]).args(args).current_dir(&self.root).output().expect("需要安装 git");
        let text = [output.stdout, output.stderr].concat();
        (output.status.code().unwrap_or(-1), String::from_utf8_lossy(&text).trim_end().to_string())
    }

    fn write(&self, path: &str, content: &str) {
        let target = self.root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, content).unwrap();
    }

    fn hook(&self, name: &str, script: &str) {
        let path = self.root.join(".git/hooks").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    async fn ready(&self) -> Repository {
        ready(&self.root).await
    }

    async fn commit(&self, selection: &Selection, message: &str) -> CommitOutcome {
        try_commit(&self.root, selection, message).await.expect("提交请求有效")
    }

    /// 最近一次提交改动的文件
    fn committed(&self) -> Vec<String> {
        self.git(&["show", "--format=", "--name-status", "--no-renames", "HEAD"]).lines().map(|line| line.replace('\t', " ")).collect()
    }

    /// 状态的紧凑写法，按路径排序
    fn status(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.git(&["status", "--short", "--untracked-files=all"]).lines().map(str::to_string).collect();
        lines.sort_by(|a, b| a[3..].cmp(&b[3..]));
        lines
    }
}

async fn ready(root: &Path) -> Repository {
    match state(root).await.expect("读取状态") {
        RepositoryState::Ready(repository) => repository,
        other => panic!("应当是仓库：{other:?}"),
    }
}

/// 没有人中止的提交
async fn try_commit(root: &Path, selection: &Selection, message: &str) -> Result<CommitOutcome, String> {
    let table = ProcessTable::new();
    let call = table.prepare("test", "git commit", root);
    commit(root, selection, message, &call).await
}

fn worktree(paths: &[&str]) -> Selection {
    Selection { staged: Vec::new(), worktree: paths.iter().map(ToString::to_string).collect() }
}

/// 界面频繁读取状态时，终端或 Agent 可能正在使用 Git；顺带刷新暂存区会与它们争锁
#[tokio::test]
async fn reading_the_state_leaves_the_index_untouched() {
    let repo = Repo::with_files(&[("a.txt", "一\n")]);
    // 内容相同而修改时间不同：普通的 git status 会借机改写暂存区
    let stale = fs::OpenOptions::new().write(true).open(repo.root.join("a.txt")).unwrap();
    stale.set_modified(std::time::SystemTime::now() - Duration::from_secs(3600)).unwrap();
    let index = repo.root.join(".git/index");
    let before = fs::read(&index).unwrap();

    assert!(repo.ready().await.files.is_empty());
    assert_eq!(fs::read(&index).unwrap(), before);

    repo.git(&["status"]);
    assert_ne!(fs::read(&index).unwrap(), before, "对照：没有限制的查询会改写暂存区");
}

fn staged(paths: &[&str]) -> Selection {
    Selection { staged: paths.iter().map(ToString::to_string).collect(), worktree: Vec::new() }
}

fn assert_committed(outcome: &CommitOutcome, subject: &str) {
    match outcome {
        CommitOutcome::Committed { commit, warning } => {
            assert_eq!(commit.subject, subject);
            assert!(commit.hash.starts_with(&commit.short_hash));
            assert_eq!(warning.as_deref(), None);
        }
        other => panic!("应当提交成功：{other:?}"),
    }
}

fn rejection(outcome: CommitOutcome) -> (Rejection, String) {
    match outcome {
        CommitOutcome::Rejected { reason, output } => (reason, output),
        other => panic!("不应当产生提交：{other:?}"),
    }
}

#[tokio::test]
async fn a_folder_outside_any_repository_is_not_reported_as_clean() {
    isolate();
    let dir = tempfile::tempdir().unwrap();
    // 临时目录可能碰巧位于某个仓库里
    std::env::set_var("GIT_CEILING_DIRECTORIES", dir.path().parent().unwrap());
    assert!(matches!(state(dir.path()).await.unwrap(), RepositoryState::NotRepository));
    let error = try_commit(dir.path(), &worktree(&["a.txt"]), "说明").await.unwrap_err();
    assert!(error.contains("不是 Git 仓库"), "{error}");
}

#[tokio::test]
async fn first_commit_in_a_new_repository_takes_only_the_selected_files() {
    let repo = Repo::new();
    let empty = repo.ready().await;
    assert_eq!((empty.branch.as_deref(), empty.head.as_deref()), (Some("main"), None));
    assert!(empty.files.is_empty());
    assert_eq!(recent_commits(&repo.root, 10).await.unwrap(), Vec::new());

    repo.write("中文 文件.md", "一\n二\n");
    // 方括号按通配符理解时会把 app/i/page.tsx 一起带上
    repo.write("app/[id]/page.tsx", "a\n");
    repo.write("app/i/page.tsx", "b\n");
    repo.write("暂存.txt", "s\n");
    repo.git(&["add", "暂存.txt"]);

    let files = repo.ready().await.files;
    let untracked = |path: &str| ChangedFile { path: path.into(), unstaged: Some(Change::Untracked), ..Default::default() };
    assert_eq!(files[0], ChangedFile { path: "暂存.txt".into(), staged: Some(Change::Added), ..Default::default() });
    assert_eq!(files[1..], [untracked("app/[id]/page.tsx"), untracked("app/i/page.tsx"), untracked("中文 文件.md")]);

    let outcome = repo.commit(&worktree(&["app/[id]/page.tsx", "中文 文件.md"]), "首次提交\n\n# 井号开头的行也是正文\n").await;
    assert_committed(&outcome, "首次提交");
    assert_eq!(repo.committed(), ["A app/[id]/page.tsx", "A 中文 文件.md"]);
    assert_eq!(repo.git(&["log", "-1", "--format=%B"]).trim(), "首次提交\n\n# 井号开头的行也是正文");
    assert_eq!(repo.status(), ["?? app/i/page.tsx", "A  暂存.txt"], "没有选中的文件保持原来的状态");
}

#[tokio::test]
async fn staged_and_unstaged_parts_of_one_file_are_committed_separately() {
    let repo = Repo::with_files(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
    repo.write("a.txt", "1\n2\n");
    repo.git(&["add", "a.txt"]);
    repo.write("a.txt", "1\n2\n3\n");
    repo.write("b.txt", "1\n2\n");

    let files = repo.ready().await.files;
    assert_eq!(files[0], ChangedFile { path: "a.txt".into(), staged: Some(Change::Modified), unstaged: Some(Change::Modified), ..Default::default() });
    assert_eq!(read_version(&repo.root, "a.txt", false).await.unwrap().content, "1\n");
    assert_eq!(read_version(&repo.root, "a.txt", true).await.unwrap().content, "1\n2\n");
    let counts = line_counts(&repo.root).await.unwrap();
    let lines = |path: &str, staged: bool| counts.iter().find(|count| count.path == path && count.staged == staged).and_then(|count| count.lines);
    assert_eq!(lines("a.txt", true), Some(Lines { added: 1, removed: 0 }));
    assert_eq!(lines("a.txt", false), Some(Lines { added: 1, removed: 0 }));

    assert_committed(&repo.commit(&staged(&["a.txt"]), "只提交已暂存的部分").await, "只提交已暂存的部分");
    assert_eq!(repo.git(&["show", "HEAD:a.txt"]), "1\n2");
    assert_eq!(repo.status(), [" M a.txt", " M b.txt"]);

    assert_committed(&repo.commit(&worktree(&["a.txt"]), "其余部分").await, "其余部分");
    assert_eq!(repo.git(&["show", "HEAD:a.txt"]), "1\n2\n3");
    assert_eq!(repo.status(), [" M b.txt"]);
}

#[tokio::test]
async fn renames_and_deletions_are_committed_without_touching_other_staged_files() {
    let repo = Repo::with_files(&[("旧 名字.txt", "一\n二\n三\n四\n"), ("删除.txt", "x\n"), ("其他.txt", "1\n"), ("移走.txt", "甲\n乙\n丙\n")]);
    repo.git(&["mv", "旧 名字.txt", "新 名字.txt"]);
    repo.git(&["mv", "移走.txt", "移到.txt"]);
    fs::remove_file(repo.root.join("删除.txt")).unwrap();
    repo.write("其他.txt", "1\n2\n");
    repo.git(&["add", "其他.txt"]);

    let files = repo.ready().await.files;
    let renamed = files.iter().find(|file| file.path == "新 名字.txt").unwrap();
    assert_eq!((renamed.staged, renamed.original_path.as_deref()), (Some(Change::Renamed), Some("旧 名字.txt")));
    assert_eq!(files.iter().find(|file| file.path == "删除.txt").unwrap().unstaged, Some(Change::Deleted));

    let selection = Selection { staged: vec!["新 名字.txt".into(), "旧 名字.txt".into()], worktree: vec!["删除.txt".into()] };
    assert_committed(&repo.commit(&selection, "重命名并删除").await, "重命名并删除");
    let mut committed = repo.committed();
    committed.sort();
    assert_eq!(committed, ["A 新 名字.txt", "D 删除.txt", "D 旧 名字.txt"]);
    assert_eq!(repo.status(), ["M  其他.txt", "R  移走.txt -> 移到.txt"], "没有选中的重命名仍然完整地留在暂存区");
}

/// 文件被同名文件夹取代后，按路径操作的 Git 命令会连带处理文件夹里的其他内容
#[tokio::test]
async fn a_file_replaced_by_a_folder_takes_only_the_selected_files() {
    let repo = Repo::with_files(&[("config", "旧配置\n")]);
    fs::remove_file(repo.root.join("config")).unwrap();
    repo.write("config/app.toml", "name = 1\n");
    repo.write("config/.env", "TOKEN=不能提交\n");

    assert_committed(&repo.commit(&worktree(&["config", "config/app.toml"]), "拆分配置").await, "拆分配置");
    let mut committed = repo.committed();
    committed.sort();
    assert_eq!(committed, ["A config/app.toml", "D config"]);
    assert_eq!(repo.status(), ["?? config/.env"]);
}

#[tokio::test]
async fn files_staged_inside_a_replacing_folder_stay_staged() {
    let repo = Repo::with_files(&[("config", "旧配置\n")]);
    fs::remove_file(repo.root.join("config")).unwrap();
    repo.write("config/app.toml", "name = 1\n");
    repo.write("config/later.toml", "以后再提交\n");
    repo.git(&["add", "-A"]);

    assert_committed(&repo.commit(&staged(&["config", "config/app.toml"]), "拆分配置").await, "拆分配置");
    assert_eq!(repo.status(), ["A  config/later.toml"]);
}

#[tokio::test]
async fn a_folder_replaced_by_a_file_is_committed_as_a_whole() {
    let repo = Repo::with_files(&[("config/a.toml", "1\n"), ("config/b.toml", "2\n")]);
    fs::remove_dir_all(repo.root.join("config")).unwrap();
    repo.write("config", "合并后的配置\n");

    // 只选新文件时，两个旧文件也会消失，这与用户看到的选择不符
    let error = try_commit(&repo.root, &worktree(&["config"]), "合并").await.unwrap_err();
    assert!(error.contains("一起选上"), "{error}");
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]), "1");

    assert_committed(&repo.commit(&worktree(&["config", "config/a.toml", "config/b.toml"]), "合并").await, "合并");
    let mut committed = repo.committed();
    committed.sort();
    assert_eq!(committed, ["A config", "D config/a.toml", "D config/b.toml"]);
    assert_eq!(repo.status(), Vec::<String>::new());
}

#[tokio::test]
async fn a_failing_hook_leaves_everything_as_it_was() {
    let repo = Repo::with_files(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
    repo.write("a.txt", "2\n");
    repo.write("new.txt", "n\n");
    repo.write("b.txt", "2\n");
    repo.git(&["add", "b.txt"]);
    repo.hook("pre-commit", "printf '\\033[31m检查没有通过\\033[0m：a.txt 第 1 行\\n' >&2\necho \"$(git diff --cached --name-only)\"\nexit 1");
    let before = (repo.git(&["rev-parse", "HEAD"]), repo.status(), repo.git(&["ls-files", "-s"]));

    let (reason, output) = rejection(repo.commit(&worktree(&["a.txt", "new.txt"]), "说明").await);
    assert_eq!(reason, Rejection::Hook);
    assert!(output.contains("检查没有通过：a.txt 第 1 行"), "{output}");
    assert!(output.contains("a.txt\nnew.txt") && !output.contains("b.txt"), "钩子只看到选中的文件：{output}");
    assert_eq!((repo.git(&["rev-parse", "HEAD"]), repo.status(), repo.git(&["ls-files", "-s"])), before);
}

#[tokio::test]
async fn files_reformatted_by_a_hook_do_not_show_up_as_reverted() {
    let repo = Repo::with_files(&[("a.txt", "1\n")]);
    repo.write("a.txt", "未格式化\n");
    repo.hook("pre-commit", "printf '已格式化\\n' > a.txt\nprintf '1\\n' > version.txt\ngit add a.txt version.txt");
    assert_committed(&repo.commit(&worktree(&["a.txt"]), "格式化").await, "格式化");
    assert_eq!(repo.git(&["show", "HEAD:a.txt"]), "已格式化");
    assert_eq!(repo.committed(), ["M a.txt", "A version.txt"]);
    assert_eq!(repo.status(), Vec::<String>::new());
}

#[tokio::test]
async fn a_long_hook_can_be_cancelled() {
    let repo = Repo::with_files(&[("a.txt", "1\n")]);
    repo.write("a.txt", "2\n");
    repo.hook("pre-commit", "echo started > .git/started\nsleep 60");
    let table = ProcessTable::new();
    let selection = worktree(&["a.txt"]);
    let call = table.prepare("commit-1", "git commit", &repo.root);
    let running = commit(&repo.root, &selection, "说明", &call);
    let cancel = async {
        while !repo.root.join(".git/started").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(table.stop_call("commit-1"));
    };
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(running, cancel) }).await.expect("应当很快停下");
    assert_eq!(rejection(outcome.unwrap()).0, Rejection::Cancelled);
    assert_eq!(repo.status(), [" M a.txt"]);
    fs::remove_file(repo.root.join(".git/hooks/pre-commit")).unwrap();
    assert_committed(&repo.commit(&selection, "再次提交").await, "再次提交");
}

/// 大仓库里准备暂存区就要几秒，那时 git commit 还没有启动
#[tokio::test]
async fn a_commit_can_be_cancelled_while_it_is_still_being_prepared() {
    let repo = Repo::with_files(&[("a.txt", "1\n")]);
    repo.write("a.txt", "2\n");
    let table = ProcessTable::new();
    let selection = worktree(&["a.txt"]);
    let call = table.prepare("commit-1", "git commit", &repo.root);
    let running = commit(&repo.root, &selection, "说明", &call);
    let cancel = async { assert!(table.stop_call("commit-1"), "刚开始的提交也能中止") };
    let (outcome, ()) = tokio::join!(running, cancel);
    assert_eq!(rejection(outcome.unwrap()).0, Rejection::Cancelled);

    // 登记之后、提交开始之前就中止：核对网络盘上的路径也可能要几秒
    let call = table.prepare("commit-2", "git commit", &repo.root);
    assert!(table.stop_call("commit-2"));
    assert_eq!(rejection(commit(&repo.root, &selection, "说明", &call).await.unwrap()).0, Rejection::Cancelled);
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(repo.status(), [" M a.txt"]);
}

/// post-commit 钩子在提交生成之后运行，这时中止不能说成没有提交
#[tokio::test]
async fn stopping_a_post_commit_hook_still_reports_the_commit() {
    let repo = Repo::with_files(&[("a.txt", "1\n")]);
    repo.write("a.txt", "2\n");
    repo.hook("post-commit", "echo started > .git/started\nsleep 60");
    let table = ProcessTable::new();
    let selection = worktree(&["a.txt"]);
    let call = table.prepare("commit-1", "git commit", &repo.root);
    let running = commit(&repo.root, &selection, "说明", &call);
    let cancel = async {
        while !repo.root.join(".git/started").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(table.stop_call("commit-1"));
    };
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(running, cancel) }).await.expect("应当很快停下");
    match outcome.unwrap() {
        CommitOutcome::Committed { commit, warning } => {
            assert_eq!(commit.subject, "说明");
            assert!(warning.unwrap().contains("提交已经生成"));
        }
        other => panic!("提交已经生成：{other:?}"),
    }
    assert_eq!(repo.status(), Vec::<String>::new(), "暂存区照常对齐到新提交");
}

/// 钩子改写了标题，提交之后又往同一份暂存区里加了文件，仍然要认出这次提交
#[tokio::test]
async fn hooks_that_change_the_title_and_stage_files_do_not_hide_the_commit() {
    let repo = Repo::with_files(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
    repo.write("a.txt", "2\n");
    repo.hook("commit-msg", "echo 改写过的标题 > \"$1\"");
    repo.hook("post-commit", "echo 3 > b.txt\ngit add b.txt\necho started > .git/started\nsleep 60");
    let table = ProcessTable::new();
    let selection = worktree(&["a.txt"]);
    let call = table.prepare("commit-1", "git commit", &repo.root);
    let running = commit(&repo.root, &selection, "说明\n\n正文", &call);
    let cancel = async {
        while !repo.root.join(".git/started").exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(table.stop_call("commit-1"));
    };
    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(running, cancel) }).await.expect("应当很快停下");
    assert!(matches!(outcome.unwrap(), CommitOutcome::Committed { warning: Some(_), .. }));
    assert_eq!(repo.git(&["show", "HEAD:a.txt"]), "2");
    assert_eq!(repo.status(), [" M b.txt"]);
}

/// 等待钩子时用户在终端里提交了别的内容：HEAD 动了，但这次提交没有成功，标题碰巧相同也一样
#[tokio::test]
async fn a_commit_made_elsewhere_is_not_mistaken_for_this_one() {
    for message in ["说明", "别处的提交"] {
        let repo = Repo::with_files(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
        repo.write("a.txt", "2\n");
        repo.write("b.txt", "2\n");
        repo.hook("pre-commit", "[ -n \"$ELSEWHERE\" ] && exit 0\nunset GIT_INDEX_FILE\nELSEWHERE=1 git commit -q -m 别处的提交 -- b.txt\nexit 1");
        assert_eq!(rejection(repo.commit(&worktree(&["a.txt"]), message).await).0, Rejection::Hook);
        assert_eq!(repo.git(&["log", "-1", "--format=%s"]), "别处的提交");
        assert_eq!(repo.status(), [" M a.txt"]);
    }
}

/// 等待钩子时用户又暂存了同一个文件的新版本，那是为下一次提交准备的
#[tokio::test]
async fn a_file_staged_again_during_the_commit_keeps_its_new_version() {
    let repo = Repo::with_files(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
    repo.write("a.txt", "2\n");
    repo.write("b.txt", "2\n");
    repo.git(&["add", "a.txt", "b.txt"]);
    repo.hook("pre-commit", "unset GIT_INDEX_FILE\necho 3 > a.txt\ngit add a.txt");
    assert_committed(&repo.commit(&staged(&["a.txt", "b.txt"]), "第二版").await, "第二版");
    assert_eq!(repo.git(&["show", "HEAD:a.txt"]), "2");
    assert_eq!(repo.git(&["show", ":a.txt"]), "3");
    assert_eq!(repo.status(), ["M  a.txt"], "没有再改过的 b.txt 照常对齐");
}

/// 等待钩子时用户把提交的文件换成同名文件夹（或反过来）并重新暂存：对齐其中一边会牵连另一边
#[tokio::test]
async fn a_replacement_staged_during_the_commit_stays_staged() {
    for (committed, replacement, script) in [
        ("config", "config/new.txt", "rm config\nmkdir config\necho 2 > config/new.txt\ngit add config/new.txt\necho 3 > config/new.txt"),
        ("config/new.txt", "config", "rm -r config\necho 2 > config\ngit add config\necho 3 > config"),
    ] {
        let repo = Repo::with_files(&[("b.txt", "1\n")]);
        repo.write(committed, "1\n");
        repo.hook("post-commit", &format!("unset GIT_INDEX_FILE\n{script}"));
        assert_committed(&repo.commit(&worktree(&[committed]), "说明").await, "说明");
        assert_eq!(repo.git(&["show", &format!(":{replacement}")]), "2");
    }
}

/// 提交刚结束时，用户的 git add 可能正占用着暂存区；等它写完再对齐，不能把它写入的新版本重置掉
#[tokio::test]
async fn a_file_being_staged_while_the_index_is_aligned_keeps_its_new_version() {
    let repo = Repo::with_files(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
    repo.write("a.txt", "2\n");
    repo.write("b.txt", "2\n");
    repo.git(&["add", "a.txt", "b.txt"]);
    // 与 git add 的做法相同：先占住 index.lock，算完内容再一次换上
    repo.hook("post-commit", "unset GIT_INDEX_FILE\necho 3 > a.txt\ncp .git/index .git/next\nGIT_INDEX_FILE=.git/next git add a.txt\n: > .git/index.lock\n(sleep 1; mv .git/next .git/index; rm .git/index.lock) > /dev/null 2>&1 &");
    assert_committed(&repo.commit(&staged(&["a.txt", "b.txt"]), "第二版").await, "第二版");
    assert_eq!(repo.git(&["show", ":a.txt"]), "3");
    assert_eq!(repo.status(), ["M  a.txt"], "没有再改过的 b.txt 照常对齐");
}

#[tokio::test]
async fn commit_reports_a_missing_identity_and_an_empty_selection() {
    let repo = Repo::with_files(&[("a.txt", "1\n")]);
    repo.write("a.txt", "2\n");
    repo.git(&["add", "a.txt"]);
    repo.write("a.txt", "1\n");
    assert_eq!(rejection(repo.commit(&worktree(&["a.txt"]), "说明").await).0, Rejection::Empty);

    repo.git(&["config", "--unset", "user.name"]);
    repo.git(&["config", "--unset", "user.email"]);
    repo.git(&["config", "user.useConfigOnly", "true"]);
    assert_eq!(rejection(repo.commit(&staged(&["a.txt"]), "说明").await).0, Rejection::Identity);
}

#[tokio::test]
async fn detached_head_and_upstream_distance_are_reported() {
    let repo = Repo::with_files(&[("a.txt", "1\n")]);
    repo.git(&["branch", "base"]);
    repo.git(&["branch", "-q", "--set-upstream-to=base"]);
    repo.write("a.txt", "2\n");
    assert_committed(&repo.commit(&worktree(&["a.txt"]), "领先一次").await, "领先一次");
    let ahead = repo.ready().await;
    assert_eq!((ahead.upstream.as_deref(), ahead.ahead, ahead.behind), (Some("base"), Some(1), Some(0)));

    repo.git(&["checkout", "-q", "--detach"]);
    let detached = repo.ready().await;
    assert_eq!(detached.branch, None);
    assert_eq!(detached.head.as_deref(), Some(repo.git(&["rev-parse", "HEAD"]).as_str()));
    repo.write("a.txt", "3\n");
    assert_committed(&repo.commit(&worktree(&["a.txt"]), "游离提交").await, "游离提交");
    let commits = recent_commits(&repo.root, 2).await.unwrap();
    assert_eq!(commits.iter().map(|commit| commit.subject.as_str()).collect::<Vec<_>>(), ["游离提交", "领先一次"]);
    assert_eq!(commits[0].author, "八千代");
}

#[tokio::test]
async fn a_partial_commit_is_refused_while_a_merge_is_in_progress() {
    let repo = Repo::with_files(&[("a.txt", "1\n"), ("b.txt", "1\n")]);
    repo.git(&["checkout", "-q", "-b", "other"]);
    repo.write("a.txt", "他们\n");
    repo.write("b.txt", "2\n");
    repo.git(&["commit", "-q", "-am", "他们的改动"]);
    repo.git(&["checkout", "-q", "main"]);
    repo.write("a.txt", "我们\n");
    repo.git(&["commit", "-q", "-am", "我们的改动"]);
    assert_ne!(repo.try_git(&["merge", "other"]).0, 0);

    let merging = repo.ready().await;
    assert_eq!(merging.operation, Some(Operation::Merge));
    let conflict = merging.files.iter().find(|file| file.path == "a.txt").unwrap();
    assert!(conflict.conflict && conflict.staged.is_none() && conflict.unstaged.is_none());
    let error = try_commit(&repo.root, &staged(&["b.txt"]), "说明").await.unwrap_err();
    assert!(error.contains("合并"), "{error}");
}

#[tokio::test]
async fn a_project_inside_a_larger_repository_sees_only_its_own_files() {
    // 打开 diff.relative 时，Git 自己就会把路径换算成相对当前目录的写法
    for relative in ["false", "true"] {
        let repo = Repo::with_files(&[("a.txt", "根目录\n"), ("packages/app/a.txt", "项目\n"), ("packages/lib/b.txt", "1\n")]);
        repo.git(&["config", "diff.relative", relative]);
        repo.write("a.txt", "根目录改动\n");
        repo.write("packages/app/a.txt", "项目改动\n");
        repo.write("packages/lib/b.txt", "2\n");
        repo.git(&["add", "packages/lib/b.txt"]);
        let project = repo.root.join("packages/app");

        let view = ready(&project).await;
        assert_eq!(view.files, [ChangedFile { path: "a.txt".into(), unstaged: Some(Change::Modified), ..Default::default() }]);
        assert_eq!(view.staged_elsewhere, 1);
        assert_eq!(read_version(&project, "a.txt", false).await.unwrap().content, "项目\n");
        assert_eq!(line_counts(&project).await.unwrap().iter().map(|count| count.path.as_str()).collect::<Vec<_>>(), ["a.txt"]);

        let outcome = try_commit(&project, &worktree(&["a.txt"]), "只提交项目").await.unwrap();
        assert_committed(&outcome, "只提交项目");
        assert_eq!(repo.committed(), ["M packages/app/a.txt"]);
        assert_eq!(repo.status(), [" M a.txt", "M  packages/lib/b.txt"]);
    }
}

#[tokio::test]
async fn paths_outside_the_project_are_refused() {
    let repo = Repo::with_files(&[("a.txt", "1\n"), ("sub/b.txt", "1\n")]);
    repo.write("a.txt", "2\n");
    let project = repo.root.join("sub");
    let absolute = repo.root.join("a.txt").display().to_string();
    for path in ["../a.txt", absolute.as_str(), "", "./../a.txt"] {
        let error = try_commit(&project, &worktree(&[path]), "说明").await.unwrap_err();
        assert!(error.contains("不在项目内"), "{path}: {error}");
    }
    let stale = try_commit(&repo.root, &staged(&["a.txt"]), "说明").await.unwrap_err();
    assert!(stale.contains("已经不在暂存区"), "{stale}");
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]), "1");
}

#[tokio::test]
async fn windows_line_endings_do_not_count_as_changes() {
    let repo = Repo::with_files(&[("a.txt", "1\n2\n3\n")]);
    repo.git(&["config", "core.autocrlf", "true"]);
    repo.write("a.txt", "1\r\n2\r\n3\r\n4\r\n");
    let counts = line_counts(&repo.root).await.unwrap();
    assert_eq!(counts[0].lines, Some(Lines { added: 1, removed: 0 }));
    assert_committed(&repo.commit(&worktree(&["a.txt"]), "换行").await, "换行");
    assert_eq!(read_version(&repo.root, "a.txt", false).await.unwrap().content, "1\n2\n3\n4\n");
}

#[tokio::test]
async fn new_binary_and_nested_repositories_are_told_apart() {
    let repo = Repo::with_files(&[("a.txt", "1\n")]);
    repo.write("无换行.txt", "一\n二");
    fs::write(repo.root.join("图.png"), [0x89, b'P', 0, 1]).unwrap();
    let nested = repo.root.join("vendor/lib");
    fs::create_dir_all(&nested).unwrap();
    Command::new("git").args(["init", "-q"]).current_dir(&nested).output().unwrap();
    fs::write(nested.join("x.txt"), "x").unwrap();

    let files = repo.ready().await.files;
    assert!(files.iter().any(|file| file.path == "vendor/lib/" && file.nested));
    let counts = line_counts(&repo.root).await.unwrap();
    let lines = |path: &str| counts.iter().find(|count| count.path == path).unwrap().lines;
    assert_eq!(lines("无换行.txt"), Some(Lines { added: 2, removed: 0 }));
    assert_eq!(lines("图.png"), None);
    let text = read_version(&repo.root, "a.txt", false).await.unwrap();
    assert!(text.present && text.lossless);
    assert!(!read_version(&repo.root, "没有.txt", false).await.unwrap().present);
}

#[tokio::test]
async fn commit_material_matches_the_selection() {
    let repo = Repo::with_files(&[("src/a.ts", "const a = 1;\n"), ("旧.ts", "一\n二\n三\n四\n五\n"), ("other.ts", "1\n")]);
    repo.write("src/a.ts", "const a = 2;\n");
    repo.git(&["mv", "旧.ts", "新.ts"]);
    repo.write("other.ts", "没有选中\n");
    repo.write(".env", "TOKEN=不能外发\n");
    repo.write("package-lock.json", "{\"锁\": 1}\n");
    let selection = Selection {
        staged: vec!["新.ts".into(), "旧.ts".into()],
        worktree: vec!["src/a.ts".into(), ".env".into(), "package-lock.json".into()],
    };
    let material = commit_material(&repo.root, &selection, &[".env".to_string()]).await.unwrap();
    assert_eq!(material.recent, ["初始提交"]);
    for name in ["src/a.ts", "旧.ts => 新.ts", ".env", "package-lock.json"] {
        assert!(material.summary.contains(name), "{}", material.summary);
    }
    assert!(material.diff.contains("-const a = 1;\n+const a = 2;"));
    assert!(material.diff.contains("rename from 旧.ts"), "{}", material.diff);
    assert!(!material.diff.contains("不能外发") && !material.diff.contains("锁") && !material.diff.contains("没有选中"));
    assert!(!material.truncated);
    assert_eq!(repo.status(), ["?? .env", " M other.ts", "?? package-lock.json", " M src/a.ts", "R  旧.ts -> 新.ts"], "读取材料不改动暂存区");
}

/// 按路径取差异也会取出同名目录里的文件，文件与目录互相取代时两个方向都不能带出不该外发的内容
#[tokio::test]
async fn commit_material_never_includes_the_contents_of_a_folder_with_the_same_name() {
    for (before, after) in [("config", "config/.env"), ("config/.env", "config")] {
        let repo = Repo::with_files(&[(before, "旧内容 不能外发\n"), ("a.txt", "1\n")]);
        fs::remove_file(repo.root.join(before)).unwrap();
        let _ = fs::remove_dir(repo.root.join("config"));
        repo.write(after, "TOKEN 不能外发\n");
        repo.write("a.txt", "2\n");
        let selection = worktree(&["config", "config/.env", "a.txt"]);
        let material = commit_material(&repo.root, &selection, &["config/.env".to_string()]).await.unwrap();
        assert!(material.summary.contains("config/.env"), "{}", material.summary);
        assert!(material.diff.contains("-1\n+2") && !material.diff.contains("不能外发"), "{}", material.diff);
        assert!(material.truncated);
    }
}

/// 重命名的差异里既有新文件也有旧文件的内容
#[tokio::test]
async fn commit_material_leaves_out_renamed_secret_files() {
    let repo = Repo::with_files(&[(".env", "HOST=localhost\nPORT=8080\nMODE=dev\nTOKEN=不能外发\n")]);
    fs::rename(repo.root.join(".env"), repo.root.join("env.sample")).unwrap();
    repo.write("env.sample", "HOST=localhost\nPORT=8080\nMODE=dev\nTOKEN=\n");
    let selection = worktree(&[".env", "env.sample"]);
    let material = commit_material(&repo.root, &selection, &[".env".to_string()]).await.unwrap();
    assert!(material.summary.contains(".env => env.sample"), "{}", material.summary);
    assert!(!material.diff.contains("不能外发"), "{}", material.diff);
}
