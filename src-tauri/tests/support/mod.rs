//! 让执行真实命令的测试在 Unix 与 Windows 上都能运行。
//! `run_command` 在 Unix 交给 sh，在 Windows 交给 PowerShell，同一件事因此需要两种写法。
#![allow(dead_code)] // 每个测试文件只用到其中一部分

use std::path::Path;
use std::time::Duration;

pub fn shell(unix: &str, windows: &str) -> String {
    (if cfg!(windows) { windows } else { unix }).to_string()
}

/// 启动一个 30 秒的后台子进程并写出它的 pid，`then` 是随后在前台执行的语句。
/// Windows 上不用隐藏窗口的方式：未签名的测试程序经 PowerShell 拉起隐藏窗口，会被一些安全软件拦下等待确认
pub fn spawn_child(pid_file: &Path, then: &str) -> String {
    let path = pid_file.display();
    shell(
        &format!("sleep 30 & echo $! > '{path}'; {then}"),
        &format!("$child = Start-Process ping -ArgumentList '-n','31','127.0.0.1' -NoNewWindow -PassThru -RedirectStandardOutput '{path}.out'; Set-Content -LiteralPath '{path}' -Value $child.Id; {then}"),
    )
}

/// 等待上面的后台子进程结束
pub fn wait_child() -> String {
    shell("wait", "Wait-Process -Id $child.Id")
}

/// 等待命令写出子进程的 pid；PowerShell 启动较慢，上限放宽到 15 秒
pub async fn read_pid(path: &Path) -> u32 {
    for _ in 0..750 {
        if let Some(pid) = std::fs::read_to_string(path).ok().and_then(|text| text.trim().parse().ok()) {
            return pid;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("后台进程未写出 pid");
}

#[cfg(unix)]
pub fn process_alive(pid: u32) -> bool {
    // 僵尸进程已退出，只是尚未被回收，不算存活
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat.rsplit(')').next().map(|rest| !rest.trim_start().starts_with('Z')).unwrap_or(false),
        Err(_) => false,
    }
}

#[cfg(windows)]
pub fn process_alive(pid: u32) -> bool {
    let output = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output().expect("tasklist 可用");
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
}
