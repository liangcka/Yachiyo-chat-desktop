use portable_pty::CommandBuilder;
use std::path::{Path, PathBuf};

#[derive(serde::Serialize)]
pub struct Shell {
    pub id: &'static str,
    pub name: String,
    #[serde(skip)]
    path: PathBuf,
}

pub fn available() -> Vec<Shell> {
    let mut shells = Vec::new();
    let mut add = |id, name: &str, path: PathBuf| {
        if path.is_absolute() && path.is_file() && !shells.iter().any(|s: &Shell| s.id == id || s.path == path) {
            shells.push(Shell {
                id,
                name: name.into(),
                path,
            });
        }
    };
    #[cfg(windows)]
    {
        let programs = std::env::var_os("ProgramFiles")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        let system = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
            .join("System32");
        add("pwsh", "PowerShell 7", programs.join(r"PowerShell\7\pwsh.exe"));
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()) {
                add("pwsh", "PowerShell 7", dir.join("pwsh.exe"));
            }
        }
        add(
            "powershell",
            "Windows PowerShell",
            system.join(r"WindowsPowerShell\v1.0\powershell.exe"),
        );
        add("cmd", "cmd", system.join("cmd.exe"));
        add("git-bash", "Git Bash", programs.join(r"Git\bin\bash.exe"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            add(
                "git-bash",
                "Git Bash",
                PathBuf::from(local).join(r"Programs\Git\bin\bash.exe"),
            );
        }
        if let Some(path) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()) {
                if dir.join("git.exe").is_file() {
                    if let Some(root) = dir.parent() {
                        add("git-bash", "Git Bash", root.join(r"bin\bash.exe"));
                    }
                }
            }
        }
    }
    #[cfg(unix)]
    {
        if let Some(path) = std::env::var_os("SHELL").map(PathBuf::from) {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            add("login", &name, path);
        }
        for id in ["zsh", "bash", "sh"] {
            add(id, id, PathBuf::from("/bin").join(id));
        }
    }
    shells
}

pub fn command(shell: &Shell, cwd: &Path) -> CommandBuilder {
    let mut cmd = CommandBuilder::new(&shell.path);
    cmd.cwd(dunce::simplified(cwd));
    // 网关凭据只存在于应用内存。同时隔离开发环境可能注入的应用私有变量。
    cmd.env_clear();
    for (key, value) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if !name.starts_with("YACHIYO_") && !name.starts_with("TAURI_") && !name.contains("GATEWAY_TOKEN") {
            cmd.env(key, value);
        }
    }
    match shell.id {
        "pwsh" | "powershell" => cmd.arg("-NoLogo"),
        // 登录方式才会加载 /etc/profile 与用户配置，否则 Git Bash 没有分支提示符
        "git-bash" => cmd.arg("-l"),
        // 从访达启动的应用只有最小 PATH，登录 shell 会补上 Homebrew 等目录
        "login" | "zsh" | "bash" if cfg!(target_os = "macos") => cmd.arg("-l"),
        _ => {}
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd
}
