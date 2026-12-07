use crate::crypto::keys::dirs_storage_path;
use crate::DesktopState;
use regex::Regex;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tauri::{Manager, WebviewWindow};
use tauri_plugin_log::{RotationStrategy, Target, TargetKind};
use tracing_subscriber::{layer::Context, prelude::*, Layer};
use zip::write::SimpleFileOptions;

const LOG_TARGET: &str = "yachiyo_diagnostics";
const LOG_NAME: &str = "yachiyo-diagnostics";
const MAX_LOG_BYTES: u64 = 256 * 1024;
const MAX_CRASH_BYTES: u64 = 64 * 1024;
const PREVIEW_LINES: usize = 160;

pub fn logger() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri_plugin_log::Builder::new()
        .targets([
            Target::new(TargetKind::Stdout),
            Target::new(TargetKind::LogDir {
                file_name: Some(LOG_NAME.into()),
            })
            .filter(|metadata| metadata.target() == LOG_TARGET),
        ])
        .max_file_size(u128::from(MAX_LOG_BYTES))
        .rotation_strategy(RotationStrategy::KeepSome(3))
        .build()
}

struct DiagnosticEvents;

impl<S: tracing::Subscriber> Layer<S> for DiagnosticEvents {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        let metadata = event.metadata();
        if !metadata.target().starts_with("yachiyo_desktop_lib::") {
            return;
        }
        let level = match *metadata.level() {
            tracing::Level::ERROR => log::Level::Error,
            tracing::Level::WARN => log::Level::Warn,
            tracing::Level::INFO => log::Level::Info,
            _ => return,
        };
        // 上游错误和工具事件可能带请求内容。只持久化编译期事件位置。
        log::log!(
            target: LOG_TARGET,
            level, "{}:{}",
            metadata.target(),
            metadata.line().unwrap_or_default()
        );
    }
}

fn crash_path() -> PathBuf {
    dirs_storage_path().join("diagnostics-crashes.log")
}

pub fn install() {
    let _ = tracing::subscriber::set_global_default(
        tracing_subscriber::registry().with(DiagnosticEvents),
    );
    let previous = std::panic::take_hook();
    let path = crash_path();
    std::panic::set_hook(Box::new(move |panic| {
        if let Some(location) = panic.location() {
            let _ = write_crash(&path, location.file(), location.line());
        }
        previous(panic);
    }));
}

fn write_crash(path: &Path, source: &str, line: u32) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let over_limit = fs::symlink_metadata(path).is_ok_and(|meta| meta.len() >= MAX_CRASH_BYTES);
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(!over_limit)
        .truncate(over_limit)
        .open(path)?;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let basename = source.rsplit(['/', '\\']).next().unwrap_or("unknown");
    writeln!(file, "{timestamp} rust.panic {basename}:{line}")
}

fn redact(log: &str, secrets: &[String]) -> String {
    static CREDENTIAL_FIELD: OnceLock<Regex> = OnceLock::new();
    let credential_field = CREDENTIAL_FIELD.get_or_init(|| {
        Regex::new(r#"(?i)(?:api[-_ ]?key|(?:x[-_]yachiyo[-_])?gateway[-_ ]?token|authorization|(?:access|refresh)[-_]?token|client[-_]?secret|password)["']?\s*(?:=|:|%3[ad])|\bbearer\s+|\b(?:sk|xai)-[\w-]{8,}|\bAIza[0-9A-Za-z_-]{20,}|https?://[^\s/@]+@"#)
            .expect("有效的凭据模式")
    });
    log.lines()
        .map(|line| {
            if credential_field.is_match(line)
                || secrets
                    .iter()
                    .any(|key| !key.is_empty() && line.contains(key))
            {
                "[已隐藏含凭据的日志行]"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn log_tail(path: &Path, limit: u64, secrets: &[String]) -> io::Result<String> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return Ok(String::new()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(err) => return Err(err),
    };
    let mut file = File::open(path)?;
    let offset = metadata.len().saturating_sub(limit);
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let complete_lines = if offset == 0 {
        &text
    } else {
        text.split_once('\n').map_or("", |(_, rest)| rest)
    };
    Ok(redact(complete_lines, secrets))
}

fn collect(log_dir: &Path, crash: &Path, secrets: &[String]) -> io::Result<Vec<(String, String)>> {
    let mut rotated = Vec::new();
    match fs::read_dir(log_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let dated = name
                    .strip_prefix("yachiyo-diagnostics_")
                    .and_then(|name| name.strip_suffix(".log"));
                if dated.is_some_and(|name| {
                    (19..=30).contains(&name.len())
                        && name
                            .bytes()
                            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'-' | b'_'))
                }) {
                    rotated.push(name);
                }
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    rotated.sort_unstable();
    let mut logs = Vec::new();
    for name in rotated
        .into_iter()
        .rev()
        .take(3)
        .rev()
        .chain([format!("{LOG_NAME}.log")])
    {
        let contents = log_tail(&log_dir.join(&name), MAX_LOG_BYTES, secrets)?;
        if !contents.is_empty() {
            logs.push((name, contents));
        }
    }
    let crashes = log_tail(crash, MAX_CRASH_BYTES, secrets)?;
    if !crashes.is_empty() {
        logs.push(("crashes.log".into(), crashes));
    }
    Ok(logs)
}

fn write_zip(
    path: &Path,
    version: &str,
    logs: &[(String, String)],
) -> Result<(), Box<dyn std::error::Error>> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut archive = zip::ZipWriter::new(temp.as_file_mut());
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    archive.start_file("system.json", options)?;
    serde_json::to_writer_pretty(
        &mut archive,
        &serde_json::json!({
            "version": version,
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "diagnosticsSchema": 1
        }),
    )?;
    for (name, text) in logs {
        archive.start_file(name, options)?;
        archive.write_all(text.as_bytes())?;
    }
    archive.finish()?.sync_all()?;
    temp.persist(path)?;
    Ok(())
}

fn diagnostics_inputs(window: &WebviewWindow) -> Result<(PathBuf, Vec<String>), String> {
    if window.label() != "main" {
        return Err("诊断工具仅供主窗口使用。".into());
    }
    let dir = window
        .path()
        .app_log_dir()
        .map_err(|_| "无法定位本地日志目录。")?;
    let desktop = window.state::<DesktopState>();
    let mut secrets = desktop.key_store.diagnostics_secrets();
    secrets.push(desktop.gateway_token.clone());
    Ok((dir, secrets))
}

#[tauri::command]
pub async fn preview_desktop_diagnostics(window: WebviewWindow) -> Result<String, String> {
    let (dir, secrets) = diagnostics_inputs(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let files = collect(&dir, &crash_path(), &secrets).map_err(|_| "读取本地诊断失败。")?;
        let preview = files
            .iter()
            .rev()
            .flat_map(|(_, text)| text.lines().rev())
            .take(PREVIEW_LINES)
            .collect::<Vec<_>>();
        Ok(preview.into_iter().rev().collect::<Vec<_>>().join("\n"))
    })
    .await
    .map_err(|_| "读取本地诊断失败。")?
}

#[tauri::command]
pub async fn export_desktop_diagnostics(window: WebviewWindow) -> Result<bool, String> {
    let (dir, secrets) = diagnostics_inputs(&window)?;
    let Some(destination) = rfd::AsyncFileDialog::new()
        .set_file_name("yachiyo-diagnostics.zip")
        .add_filter("ZIP", &["zip"])
        .save_file()
        .await
    else {
        return Ok(false);
    };
    let path = destination.path().to_path_buf();
    let version = window.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let logs = collect(&dir, &crash_path(), &secrets).map_err(|_| "读取本地诊断失败。")?;
        write_zip(&path, &version, &logs).map_err(|_| "保存诊断包失败。")?;
        Ok(true)
    })
    .await
    .map_err(|_| "保存诊断包失败。")?
}

#[tauri::command]
pub fn record_desktop_render_failure(window: WebviewWindow) {
    if window.label() == "main" {
        log::error!(target: LOG_TARGET, "webview.react_render_failure");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_allowlisted_logs_with_credentials_removed() {
        let dir = tempfile::tempdir().unwrap();
        let crash = dir.path().join("diagnostics-crashes.log");
        let archive_path = dir.path().join("bundle.zip");
        fs::write(dir.path().join("keys.enc"), "private config").unwrap();
        #[cfg(windows)]
        let source = "C:\\Users\\alice\\src\\lib.rs";
        #[cfg(not(windows))]
        let source = "/home/alice/src/lib.rs";
        write_crash(&crash, source, 12).unwrap();
        fs::write(dir.path().join(format!("{LOG_NAME}.log")),
            "startup\nAuthorization: Bearer old-secret\ngateway_token=old-token\ncustom secret newer-secret\n") .unwrap();
        let logs = collect(dir.path(), &crash, &["newer-secret".into()]).unwrap();
        write_zip(&archive_path, "0.1.0", &logs).unwrap();
        let mut archive = zip::ZipArchive::new(File::open(archive_path).unwrap()).unwrap();
        assert_eq!(archive.len(), 3);
        assert!(archive.by_name("keys.enc").is_err());
        let mut log = String::new();
        archive
            .by_name("yachiyo-diagnostics.log")
            .unwrap()
            .read_to_string(&mut log)
            .unwrap();
        assert!(log.contains("startup"));
        assert!(
            !log.contains("old-secret")
                && !log.contains("old-token")
                && !log.contains("newer-secret")
        );
        let mut panic = String::new();
        archive
            .by_name("crashes.log")
            .unwrap()
            .read_to_string(&mut panic)
            .unwrap();
        assert!(panic.contains("lib.rs:12") && !panic.contains("alice"));
    }
}
