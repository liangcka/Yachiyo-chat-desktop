use super::*;
use std::sync::mpsc::{channel, Receiver};

fn listen() -> (Channel, Receiver<InvokeResponseBody>) {
    let (tx, rx) = channel();
    (
        Channel::new(move |packet| {
            let _ = tx.send(packet);
            Ok(())
        }),
        rx,
    )
}

fn receive(rx: &Receiver<InvokeResponseBody>, needle: &[u8]) -> Vec<u8> {
    let mut bytes = vec![];
    let deadline = Instant::now() + Duration::from_secs(15);
    while !bytes.windows(needle.len()).any(|part| part == needle) {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(InvokeResponseBody::Raw(chunk)) => bytes.extend(chunk),
            _ => panic!("未收到预期的终端输出：{bytes:?}"),
        }
    }
    bytes
}

// ConPTY 启动时请求光标位置，真实界面由 xterm 自动应答。
fn connect(session: &Session) -> Receiver<InvokeResponseBody> {
    let (out, rx) = listen();
    session.stream.attach(1, out);
    #[cfg(windows)]
    {
        receive(&rx, b"\x1b[6n");
        session.write("\x1b[1;1R").unwrap();
    }
    rx
}

#[cfg(windows)]
const SHELL: &str = "cmd";
#[cfg(unix)]
const SHELL: &str = "sh";

#[test]
fn shell_resize_echo_reattach_and_exit() {
    let store = Terminals::default();
    let info = store.open(None, Some(SHELL)).unwrap();
    let session = store.get(info.id).unwrap();
    session.resize(101, 31).unwrap();
    let rx = connect(&session);
    session.write("echo yachiyo-pty\r").unwrap();
    receive(&rx, b"yachiyo-pty");
    let (out, rx) = listen();
    session.stream.attach(2, out);
    receive(&rx, b"yachiyo-pty");
    session.write("exit 37\r").unwrap();
    loop {
        if let InvokeResponseBody::Json(code) = rx.recv_timeout(Duration::from_secs(10)).unwrap() {
            assert_eq!(code, "37");
            break;
        }
    }
    store.close(info.id).unwrap();
    assert!(store.get(info.id).is_err());
}

#[test]
fn rejects_path_and_limits_sessions() {
    let store = Terminals::default();
    assert!(store.open(None, Some("../cmd.exe")).is_err());
    for _ in 0..LIMIT {
        store.open(None, Some(SHELL)).unwrap();
    }
    assert!(store.open(None, Some(SHELL)).unwrap_err().contains("12"));
    store.shutdown();
}

#[test]
fn replay_starts_outside_utf8_and_control_sequences() {
    for prefix in ["中", "\x1b[32m", "\x1b]0;title\x07", "\x1bPdata\x1b\\"] {
        let mut history = History::default();
        history.push(prefix.as_bytes());
        history.push(&vec![b'x'; HISTORY_BYTES - prefix.len() + 1]);
        let tail = history.replay();
        assert!(!tail.is_empty() && tail.len() <= HISTORY_BYTES);
        assert!(tail.iter().all(|b| *b == b'x'));
    }
}

#[test]
fn backpressure_requires_current_subscriber_ack() {
    let stream = Arc::new(Stream::default());
    let (out, rx) = listen();
    stream.attach(2, out);
    stream.publish(vec![1; HISTORY_BYTES]);
    let _ = rx.recv().unwrap();
    let sender = stream.clone();
    let task = thread::spawn(move || sender.publish(vec![2]));
    stream.ack(1, HISTORY_BYTES);
    assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    stream.ack(2, HISTORY_BYTES);
    receive(&rx, &[2]);
    task.join().unwrap();
}

#[cfg(windows)]
#[test]
fn close_stops_background_process() {
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    let temp = tempfile::tempdir().unwrap();
    let store = Terminals::default();
    let info = store.open(Some(temp.path().to_str().unwrap()), Some("cmd")).unwrap();
    let session = store.get(info.id).unwrap();
    let _rx = connect(&session);
    session
        .write("powershell.exe -NoProfile -Command \"$PID | Set-Content pid.txt; Start-Sleep 120\"\r")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let pid = loop {
        if let Some(id) = std::fs::read_to_string(temp.path().join("pid.txt"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            break id;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(40));
    };
    // 仅等待已知子进程，避免通过名称误匹配其他会话。
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        assert!(!handle.is_null());
        assert_ne!(WaitForSingleObject(handle, 0), 0);
        store.close(info.id).unwrap();
        assert_eq!(WaitForSingleObject(handle, 5000), 0);
        windows_sys::Win32::Foundation::CloseHandle(handle);
    }
}

#[test]
fn mark_only_confirmed_replay() {
    let stream = Stream::default();
    let (out, _rx) = listen();
    stream.attach(1, out);
    stream.publish(b"old".to_vec());
    stream.ack(1, 3);
    stream.publish(b"new".to_vec());
    let (out, rx) = listen();
    stream.attach(2, out);
    assert!(matches!(rx.recv().unwrap(),InvokeResponseBody::Json(tag) if tag==r#""replay""#));
    assert_eq!(receive(&rx, b"old"), b"old");
    assert_eq!(receive(&rx, b"new"), b"new");
}

#[test]
fn rejects_a_file_as_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("pwsh.exe");
    std::fs::write(&file, b"").unwrap();
    let store = Terminals::default();
    assert!(store.open(file.to_str(), Some(SHELL)).is_err());
}

#[test]
fn shell_environment_is_isolated() {
    let shell = shell::available().remove(0);
    let cmd = shell::command(&shell, &dirs::home_dir().unwrap());
    assert_eq!(cmd.get_env("TERM").unwrap(), "xterm-256color");
    assert_eq!(cmd.get_env("COLORTERM").unwrap(), "truecolor");
    assert!(cmd.get_env("YACHIYO_GATEWAY_TOKEN").is_none());
}
