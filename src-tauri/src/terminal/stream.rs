use super::*;
use std::collections::VecDeque;
use std::sync::{mpsc::sync_channel, Condvar};

pub(super) const HISTORY_BYTES: usize = 256 * 1024;

// 仅跟踪被逐出字节的 VT 解析状态。正在输出的半个字符或序列留给 xterm 跨块解析。
#[derive(Default, Clone, Copy)]
enum Boundary {
    #[default]
    Ground,
    Escape,
    Intermediate,
    Csi,
    String {
        osc: bool,
        escaped: bool,
    },
}

impl Boundary {
    fn advance(&mut self, byte: u8) {
        use Boundary::*;
        *self = match (*self, byte) {
            (_, 0x18 | 0x1a) => Ground,
            (String { osc: true, .. }, 7) | (String { escaped: true, .. }, b'\\') => Ground,
            (String { osc, .. }, _) => String {
                osc,
                escaped: byte == 27,
            },
            (_, 27) => Escape,
            (Escape, b'[') => Csi,
            (Escape, b']' | b'P' | b'X' | b'^' | b'_') => String {
                osc: byte == b']',
                escaped: false,
            },
            (Escape | Intermediate, 0x20..=0x2f) => Intermediate,
            (Escape | Intermediate, 0x30..=0x7e) | (Csi, 0x40..=0x7e) => Ground,
            (state, _) => state,
        };
    }
}

#[derive(Default)]
pub(super) struct History {
    bytes: VecDeque<u8>,
    head: Boundary,
}

impl History {
    pub(super) fn push(&mut self, data: &[u8]) {
        for &byte in data {
            if self.bytes.len() == HISTORY_BYTES {
                self.head.advance(self.bytes.pop_front().unwrap());
            }
            self.bytes.push_back(byte);
        }
    }

    pub(super) fn replay(&self) -> Vec<u8> {
        let mut state = self.head;
        self.bytes
            .iter()
            .copied()
            .skip_while(|&byte| {
                if matches!(state, Boundary::Ground) && byte & 0xc0 != 0x80 {
                    return false;
                }
                state.advance(byte);
                true
            })
            .collect()
    }
}

#[derive(Default)]
struct Output {
    history: History,
    subscriber: Option<Channel>,
    generation: u32,
    pending: usize,
    exit: Option<u32>,
}

impl Output {
    fn send(&mut self, bytes: Vec<u8>) {
        if bytes.is_empty() {
            return;
        }
        if let Some(channel) = &self.subscriber {
            let count = bytes.len();
            if channel.send(InvokeResponseBody::Raw(bytes)).is_ok() {
                self.pending += count;
            } else {
                self.subscriber = None;
                self.pending = 0;
            }
        }
    }

    fn finish(&mut self, code: u32) {
        self.exit = Some(code);
        if let Some(channel) = self.subscriber.take() {
            let _ = channel.send(InvokeResponseBody::Json(code.to_string()));
        }
    }
}

#[derive(Default)]
pub(super) struct Stream {
    output: Mutex<Output>,
    ready: Condvar,
}

impl Stream {
    pub(super) fn attach(&self, generation: u32, out: Channel) {
        let mut state = self.output.lock().unwrap();
        // 仅静默重放已经解析过的部分。首次接入还需应答 ConPTY 的光标位置查询。
        let mut bytes = state.history.replay();
        let confirmed = if state.subscriber.is_some() || state.exit.is_some() {
            bytes.len().saturating_sub(state.pending)
        } else {
            0
        };
        let live = bytes.split_off(confirmed);
        state.generation = generation;
        state.pending = 0;
        if !bytes.is_empty() {
            let _ = out.send(InvokeResponseBody::Json(r#""replay""#.into()));
        }
        state.subscriber = Some(out);
        state.send(bytes);
        state.send(live);
        if let Some(code) = state.exit {
            state.finish(code);
        }
        self.ready.notify_all();
    }

    pub(super) fn ack(&self, generation: u32, count: usize) {
        let mut state = self.output.lock().unwrap();
        if generation == state.generation && count <= state.pending {
            state.pending -= count;
            self.ready.notify_all();
        }
    }

    pub(super) fn disconnect(&self) {
        let mut state = self.output.lock().unwrap();
        state.subscriber = None;
        state.pending = 0;
        self.ready.notify_all();
    }

    pub(super) fn publish(&self, bytes: Vec<u8>) {
        let mut state = self.output.lock().unwrap();
        while state.pending + bytes.len() > HISTORY_BYTES {
            state = self.ready.wait(state).unwrap();
        }
        state.history.push(&bytes);
        state.send(bytes);
    }

    // 有界队列让阻塞读与 5 ms 合并窗口独立，确认停滞时最多额外预读两个块。
    pub(super) fn start(self: &Arc<Self>, mut reader: Box<dyn Read + Send>, exit: std::sync::mpsc::Receiver<u32>) {
        let (tx, rx) = sync_channel(1);
        thread::spawn(move || {
            let mut buf = [0; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        });
        let stream = self.clone();
        thread::spawn(move || {
            while let Ok(mut bytes) = rx.recv() {
                let until = Instant::now() + Duration::from_millis(5);
                while bytes.len() < 32 * 1024 && Instant::now() < until {
                    let Ok(chunk) = rx.recv_timeout(until.saturating_duration_since(Instant::now())) else {
                        break;
                    };
                    bytes.extend(chunk);
                }
                stream.publish(bytes);
            }
            let code = exit.recv().unwrap_or(1);
            stream.output.lock().unwrap().finish(code);
        });
    }
}
