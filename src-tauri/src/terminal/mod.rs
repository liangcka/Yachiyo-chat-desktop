mod shell;
mod stream;
#[cfg(test)]
mod tests;

use portable_pty::{native_pty_system, MasterPty, PtySize};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use stream::Stream;
#[cfg(test)]
use stream::{History, HISTORY_BYTES};
use tauri::{
    ipc::{Channel, InvokeResponseBody},
    State,
};

const LIMIT: usize = 12;

#[derive(Debug, Clone, serde::Serialize)]
pub struct Info {
    id: u32,
    shell: String,
    name: String,
    workspace: Option<String>,
}

#[cfg(windows)]
use crate::tools::process::windows_job::Job as Tree;

#[cfg(unix)]
struct Tree(i32);

#[cfg(unix)]
impl Tree {
    fn terminate(&self) {
        // 交互式 shell 的作业可以各自拥有进程组，但仍属于 PTY 创建的同一会话。
        if let Ok(output) = std::process::Command::new("/bin/ps")
            .args(["-axo", "pid=,sess="])
            .output()
        {
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                let mut fields = line.split_ascii_whitespace().filter_map(|s| s.parse::<i32>().ok());
                if let (Some(pid), Some(sid)) = (fields.next(), fields.next()) {
                    if sid == self.0 && pid > 1 && pid != self.0 {
                        unsafe {
                            libc::kill(pid, libc::SIGKILL);
                        }
                    }
                }
            }
        }
        unsafe {
            libc::kill(-self.0, libc::SIGKILL);
        }
    }
}

struct Session {
    info: Info,
    master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    writer: Mutex<Box<dyn Write + Send>>,
    tree: Arc<Mutex<Option<Tree>>>,
    stream: Arc<Stream>,
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        cols: cols.clamp(2, 1000),
        rows: rows.clamp(1, 500),
        ..Default::default()
    }
}

impl Session {
    fn start(id: u32, workspace: Option<&str>, shell_id: Option<&str>) -> Result<Self, String> {
        let shell = shell::available()
            .into_iter()
            .find(|s| shell_id.map_or(true, |key| key == s.id))
            .ok_or("所选 Shell 不可用")?;
        let root = crate::ipc_workspace(workspace)?;
        let cwd = root.clone().or_else(dirs::home_dir).ok_or("找不到用户主目录")?;
        let pair = native_pty_system().openpty(size(100, 28)).map_err(|e| e.to_string())?;
        let reader = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
        let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
        let mut child = pair
            .slave
            .spawn_command(shell::command(&shell, &cwd))
            .map_err(|e| e.to_string())?;
        drop(pair.slave);
        #[cfg(windows)]
        let tree = child.as_raw_handle().and_then(Tree::assign_handle);
        #[cfg(unix)]
        let tree = child.process_id().filter(|pid| *pid > 1).map(|pid| Tree(pid as i32));
        let Some(tree) = tree else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("无法托管终端进程树".into());
        };
        let tree = Arc::new(Mutex::new(Some(tree)));
        let master = Arc::new(Mutex::new(Some(pair.master)));
        let stream = Arc::new(Stream::default());
        let (tx, rx) = std::sync::mpsc::channel();
        stream.start(reader, rx);
        let session = Self {
            info: Info {
                id,
                shell: shell.id.to_owned(),
                name: shell.name,
                workspace: root.as_deref().map(crate::tools::display_path),
            },
            tree: tree.clone(),
            master: master.clone(),
            writer: Mutex::new(writer),
            stream,
        };
        thread::spawn(move || {
            let code = child.wait().map(|s| s.exit_code()).unwrap_or(1);
            if let Some(tree) = tree.lock().unwrap().take() {
                tree.terminate();
            }
            // 释放 ConPTY 后输出管道才会到达 EOF，退出通知排在所有尾部输出之后。
            master.lock().unwrap().take();
            let _ = tx.send(code);
        });
        Ok(session)
    }

    fn write(&self, data: &str) -> Result<(), String> {
        let mut writer = self.writer.lock().unwrap();
        writer
            .write_all(data.as_bytes())
            .and_then(|_| writer.flush())
            .map_err(|e| e.to_string())
    }

    fn resize(&self, cols: u16, rows: u16) -> Result<(), String> {
        if let Some(master) = self.master.lock().unwrap().as_ref() {
            master.resize(size(cols, rows)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn stop(&self) {
        self.stream.disconnect();
        if let Some(tree) = self.tree.lock().unwrap().take() {
            tree.terminate();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Default)]
struct Registry {
    sessions: BTreeMap<u32, Arc<Session>>,
    next: u32,
    exiting: bool,
}

#[derive(Clone, Default)]
pub struct Terminals(Arc<Mutex<Registry>>);

impl Terminals {
    fn open(&self, workspace: Option<&str>, shell: Option<&str>) -> Result<Info, String> {
        let mut registry = self.0.lock().unwrap();
        if registry.exiting {
            return Err("应用正在退出".into());
        }
        if registry.sessions.len() >= LIMIT {
            return Err(format!("最多可打开 {LIMIT} 个终端，请先关闭一个标签"));
        }
        registry.next += 1;
        let session = Session::start(registry.next, workspace, shell)?;
        let info = session.info.clone();
        registry.sessions.insert(info.id, Arc::new(session));
        Ok(info)
    }

    fn get(&self, id: u32) -> Result<Arc<Session>, String> {
        self.0
            .lock()
            .unwrap()
            .sessions
            .get(&id)
            .cloned()
            .ok_or_else(|| "终端会话不存在".to_string())
    }

    fn close(&self, id: u32) -> Result<(), String> {
        let session = self.0.lock().unwrap().sessions.remove(&id).ok_or("终端会话不存在")?;
        session.stop();
        Ok(())
    }

    pub fn shutdown(&self) {
        let sessions = {
            let mut registry = self.0.lock().unwrap();
            registry.exiting = true;
            std::mem::take(&mut registry.sessions)
        };
        for session in sessions.into_values() {
            session.stop();
        }
    }
}

async fn blocking<T: Send + 'static>(task: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn terminal_shells() -> Result<Vec<shell::Shell>, String> {
    blocking(|| Ok(shell::available())).await
}

#[tauri::command]
pub async fn terminal_list(state: State<'_, Terminals>) -> Result<Vec<Info>, String> {
    let store = state.inner().clone();
    blocking(move || {
        Ok(store
            .0
            .lock()
            .unwrap()
            .sessions
            .values()
            .map(|s| s.info.clone())
            .collect())
    })
    .await
}

#[tauri::command]
pub async fn terminal_open(
    state: State<'_, Terminals>,
    workspace: Option<String>,
    shell: Option<String>,
) -> Result<Info, String> {
    let store = state.inner().clone();
    blocking(move || store.open(workspace.as_deref(), shell.as_deref())).await
}

#[tauri::command]
pub async fn terminal_close(state: State<'_, Terminals>, id: u32) -> Result<(), String> {
    let store = state.inner().clone();
    blocking(move || store.close(id)).await
}

#[tauri::command]
pub async fn terminal_write(state: State<'_, Terminals>, id: u32, data: String) -> Result<(), String> {
    let store = state.inner().clone();
    blocking(move || store.get(id)?.write(&data)).await
}

#[tauri::command]
pub async fn terminal_resize(state: State<'_, Terminals>, id: u32, cols: u16, rows: u16) -> Result<(), String> {
    let store = state.inner().clone();
    blocking(move || store.get(id)?.resize(cols, rows)).await
}

#[tauri::command]
pub async fn terminal_attach(
    state: State<'_, Terminals>,
    id: u32,
    generation: u32,
    out: Channel,
) -> Result<(), String> {
    let store = state.inner().clone();
    blocking(move || {
        store.get(id)?.stream.attach(generation, out);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn terminal_ack(state: State<'_, Terminals>, id: u32, generation: u32, count: usize) -> Result<(), String> {
    let store = state.inner().clone();
    blocking(move || {
        store.get(id)?.stream.ack(generation, count);
        Ok(())
    })
    .await
}
