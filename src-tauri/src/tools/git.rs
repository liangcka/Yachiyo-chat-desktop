use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

/// Git 子进程默认超时时长（秒），防止凭证弹窗、网络或索引锁死导致永久挂起
pub const GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);

/// 找不到 git 可执行文件
pub const GIT_MISSING: &str = "没有找到 Git，请先安装并确认命令行里可以运行 git";

/// 在指定目录运行 git：不弹出控制台窗口，提前放弃等待时结束进程
pub(crate) fn git_command(cwd: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub async fn run_git_with_timeout(
    args: &[&str],
    cwd: &Path,
    timeout: Duration,
    action: &str,
) -> Result<std::process::Output, String> {
    let mut cmd = git_command(cwd);
    cmd.args(args).env("GIT_OPTIONAL_LOCKS", "0").stdin(Stdio::null());

    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(e)) => Err(format!("Failed to run {}: {}", action, e)),
        Err(_) => Err(format!("{} 超时（超过 {} 秒）", action, timeout.as_secs())),
    }
}

pub async fn git_status(cwd: &Path) -> Result<String, String> {
    let output = run_git_with_timeout(
        &["-c", "core.fsmonitor=false", "status", "--short"],
        cwd,
        GIT_COMMAND_TIMEOUT,
        "git status",
    )
    .await?;
    let stdout = crate::tools::fs::decode_file_bytes(&output.stdout);
    let stderr = crate::tools::fs::decode_file_bytes(&output.stderr);

    if !output.status.success() {
        return Err(format!("git status error: {}", stderr));
    }

    if stdout.trim().is_empty() {
        Ok("Working tree clean (no changes)".to_string())
    } else {
        Ok(stdout)
    }
}

pub async fn git_diff(cwd: &Path) -> Result<String, String> {
    let output = run_git_with_timeout(
        &["-c", "core.fsmonitor=false", "diff", "--no-ext-diff", "--no-textconv"],
        cwd,
        GIT_COMMAND_TIMEOUT,
        "git diff",
    )
    .await?;
    let stdout = crate::tools::fs::decode_file_bytes(&output.stdout);
    let stderr = crate::tools::fs::decode_file_bytes(&output.stderr);

    if !output.status.success() {
        return Err(format!("git diff error: {}", stderr));
    }

    if stdout.trim().is_empty() {
        Ok("No uncommitted diffs".to_string())
    } else {
        Ok(stdout)
    }
}
