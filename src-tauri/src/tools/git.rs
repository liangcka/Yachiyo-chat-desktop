use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

/// Git 子进程默认超时时长（秒），防止凭证弹窗、网络或索引锁死导致永久挂起
pub const GIT_COMMAND_TIMEOUT: Duration = Duration::from_secs(15);

/// diff 审阅的 HEAD 基线内容：present=false 表示无 HEAD 或文件不在 HEAD（新文件/空仓库）
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadFile {
    pub present: bool,
    pub content: String,
}

pub async fn run_git_with_timeout(
    args: &[&str],
    cwd: &Path,
    timeout: Duration,
    action: &str,
) -> Result<std::process::Output, String> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(e)) => Err(format!("Failed to run {}: {}", action, e)),
        Err(_) => Err(format!("{} 超时（超过 {} 秒）", action, timeout.as_secs())),
    }
}

pub async fn read_head_file(path_str: &str, cwd: &Path) -> Result<HeadFile, String> {
    // git 内部路径分隔符固定为 `/`，Windows 下需转换
    let git_path = path_str.replace('\\', "/");
    let spec = format!("HEAD:{}", git_path);
    let output = run_git_with_timeout(&["show", &spec], cwd, GIT_COMMAND_TIMEOUT, "git show").await?;

    if !output.status.success() {
        // 空仓库 / 文件不在 HEAD 属正常业务态，统一降级为 absent
        return Ok(HeadFile { present: false, content: String::new() });
    }

    Ok(HeadFile {
        present: true,
        content: crate::tools::fs::decode_file_bytes(&output.stdout),
    })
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
