//! Agent 循环检测：轮次不设上限，改由“没有进展的重复”决定何时停下。
//!
//! - 工具循环：按轮记录工具调用签名，末尾出现周期为 1～3 轮的完整重复即判定为循环。
//!   调用与结果都相同说明模型看到的信息没有变化，重复 3 个周期即触发；结果在变（例如轮询）
//!   时只看调用本身，放宽到 20 个周期。
//! - 复读：流式思考或正文在近期窗口内反复出现同一段文本，属于解码退化，立即中断该轮。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use crate::types::ToolInvocation;

/// done 事件的结束原因：检测到循环后提前结束（与前端 chat-client 的契约）
pub const DONE_REASON_LOOP_DETECTED: &str = "loop_detected";

/// 执行器在流式输出中检测到复读时返回的错误标记，循环据此结束运行而非按上游故障处理
pub const REPETITION_LOOP_DETECTED: &str = "agent-repetition-loop-detected";

/// 首次检测到工具循环时追加到该轮最后一条工具结果之后的提醒
pub const TOOL_LOOP_NUDGE: &str = "\n\n[循环提醒] 你已连续多次执行相同的工具调用，结果没有新的变化。不要再重复这个操作：换一种方法推进，或者直接向用户说明目前的进展与卡住的原因。";

const MAX_PERIOD: usize = 3;
const REPEATS_WITH_SAME_RESULT: usize = 3;
const REPEATS_CALL_ONLY: usize = 20;
const POLL_NUDGE: &str = "\n\n[等待提醒] 进度仍在变化，请拉长轮询间隔。电脑控制可用 wait 并增大 duration_ms，命令行可设置更长的超时，等待任务完成后再查询。";

/// 判定结果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolLoopVerdict {
    Progressing,
    /// 首次检测到循环：提醒模型换方法，检测窗口清空重新计数
    Nudge,
    /// 提醒之后仍在循环：停止运行
    Stop,
}

#[derive(Debug, Default)]
pub struct ToolLoopDetector {
    with_results: Vec<u64>,
    calls_only: Vec<u64>,
    consecutive_parse_failures: usize,
    nudged: bool,
    polling: bool,
    recent: Vec<(u64, u64)>,
}

fn fingerprint(calls: &[ToolInvocation]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for call in calls {
        call.name.hash(&mut hasher);
        call.arguments.to_string().hash(&mut hasher);
    }
    hasher.finish()
}

/// 序列末尾是否由同一个长度为 1～MAX_PERIOD 的片段连续重复 repeats 次构成
fn ends_with_cycle(history: &[u64], repeats: usize) -> bool {
    (1..=MAX_PERIOD).any(|period| {
        let span = period * repeats;
        history.len() >= span && {
            let tail = &history[history.len() - span..];
            (period..span).all(|i| tail[i] == tail[i - period])
        }
    })
}

impl ToolLoopDetector {
    /// 记录一轮的工具调用及其回填给模型的结果
    pub fn record(&mut self, calls: &[ToolInvocation], outputs: &[String]) -> ToolLoopVerdict {
        self.record_turn(calls, outputs, 0)
    }

    /// 记录一轮工具调用并计入本轮参数 JSON 解析失败次数；连续多轮格式损坏时纳入循环熔断
    pub fn record_turn(
        &mut self,
        calls: &[ToolInvocation],
        outputs: &[String],
        parse_failures: usize,
    ) -> ToolLoopVerdict {
        self.record_observation(calls, outputs, parse_failures, parse_failures == 0, &[])
    }

    pub(super) fn nudge(&self) -> &'static str {
        if self.polling { POLL_NUDGE } else { TOOL_LOOP_NUDGE }
    }

    pub(super) fn record_observation(
        &mut self,
        calls: &[ToolInvocation],
        outputs: &[String],
        parse_failures: usize,
        succeeded: bool,
        screens: &[Vec<u8>],
    ) -> ToolLoopVerdict {
        if parse_failures > 0 {
            self.consecutive_parse_failures += 1;
        } else {
            self.consecutive_parse_failures = 0;
        }
        let call = fingerprint(calls);
        let mut hasher = DefaultHasher::new();
        outputs.hash(&mut hasher);
        screens.hash(&mut hasher);
        let result = hasher.finish();
        // 进展要求成功执行近期周期之外的调用，并取得近期未见的结果。
        // 提醒后仍保留这段基线，避免 A/B 交替或同一查询仅时间戳变化解开熔断。
        if succeeded && parse_failures == 0 && self.recent.iter().all(|&(c, r)| c != call && r != result) {
            self.nudged = false;
        }
        self.recent.push((call, result));
        if self.recent.len() > MAX_PERIOD {
            self.recent.remove(0);
        }
        let mut pair = DefaultHasher::new();
        (call, result).hash(&mut pair);
        self.with_results.push(pair.finish());
        self.calls_only.push(call);
        for history in [&mut self.with_results, &mut self.calls_only] {
            if history.len() > MAX_PERIOD * REPEATS_CALL_ONLY {
                history.remove(0);
            }
        }
        let stalled = ends_with_cycle(&self.with_results, REPEATS_WITH_SAME_RESULT)
            || self.consecutive_parse_failures >= REPEATS_WITH_SAME_RESULT;
        if !stalled && !ends_with_cycle(&self.calls_only, REPEATS_CALL_ONLY) {
            return ToolLoopVerdict::Progressing;
        }
        // 排队后进度开始变化时，静止阶段的提醒不能取代首次延长等待的建议。
        if self.nudged && (stalled || self.polling) {
            return ToolLoopVerdict::Stop;
        }
        self.nudged = true;
        self.polling = !stalled;
        self.with_results.clear();
        self.calls_only.clear();
        self.consecutive_parse_failures = 0;
        ToolLoopVerdict::Nudge
    }
}

/// 复读检测窗口：只保留最近这么多字节
const WINDOW_BYTES: usize = 16 * 1024;
/// 每新增这么多字节检查一次
const CHECK_EVERY_BYTES: usize = 256;
/// 取窗口末尾这么多字节作为样本片段
const SAMPLE_BYTES: usize = 80;
/// 样本片段至少包含的不同字符数，排除分隔线、空白等天然重复的排版
const MIN_DISTINCT_CHARS: usize = 10;
/// 样本片段在窗口内不重叠出现的次数达到该值即判定为复读
const REPEAT_THRESHOLD: usize = 8;
/// 窗口末尾这么长的文本以不超过 MAX_PERIOD_BYTES 的周期严格重复，即判定为短周期复读（如“好的好的好的…”）；
/// 这类输出的不同字符很少，会被样本规则跳过，而正常文本不会出现数千字节的严格周期
const PERIODIC_RUN_BYTES: usize = 4096;
const MAX_PERIOD_BYTES: usize = 64;

#[derive(Debug, Default)]
pub struct RepetitionDetector {
    window: String,
    unchecked: usize,
}

impl RepetitionDetector {
    /// 追加一段流式文本，返回是否已陷入复读
    pub fn push(&mut self, text: &str) -> bool {
        self.window.push_str(text);
        self.unchecked += text.len();
        if self.window.len() > WINDOW_BYTES {
            let mut cut = self.window.len() - WINDOW_BYTES;
            while !self.window.is_char_boundary(cut) {
                cut += 1;
            }
            self.window.drain(..cut);
        }
        if self.unchecked < CHECK_EVERY_BYTES {
            return false;
        }
        self.unchecked = 0;
        self.is_repeating()
    }

    fn is_repeating(&self) -> bool {
        self.has_repeated_sample() || self.has_periodic_tail()
    }

    fn has_periodic_tail(&self) -> bool {
        let bytes = self.window.as_bytes();
        if bytes.len() < PERIODIC_RUN_BYTES {
            return false;
        }
        let tail = &bytes[bytes.len() - PERIODIC_RUN_BYTES..];
        (1..=MAX_PERIOD_BYTES).any(|period| tail[period..] == tail[..tail.len() - period])
    }

    fn has_repeated_sample(&self) -> bool {
        if self.window.len() < SAMPLE_BYTES * REPEAT_THRESHOLD {
            return false;
        }
        let mut start = self.window.len() - SAMPLE_BYTES;
        while !self.window.is_char_boundary(start) {
            start -= 1;
        }
        let sample = &self.window[start..];
        let mut distinct: Vec<char> = sample.chars().collect();
        distinct.sort_unstable();
        distinct.dedup();
        distinct.len() >= MIN_DISTINCT_CHARS && self.window.matches(sample).count() >= REPEAT_THRESHOLD
    }
}

#[test]
fn look_tracks_pixels_and_gives_wait_guidance() {
    let mut detector = ToolLoopDetector::default();
    let calls = [ToolInvocation {
        id: "look".into(), name: "mcp__windows_mcp__look".into(), arguments: serde_json::json!({}),
    }];
    for i in 1..=20 {
        let verdict = detector.record_observation(&calls, &["桌面".into()], 0, true, &[vec![i; 1024]]);
        assert_eq!(verdict, if i == 20 { ToolLoopVerdict::Nudge } else { ToolLoopVerdict::Progressing });
    }
    assert!(detector.nudge().contains("duration_ms"));
    assert!(detector.nudge().contains("超时"));
    for i in 1..=3 {
        let verdict = detector.record_observation(&calls, &["桌面".into()], 0, true, &[vec![20; 1024]]);
        assert_eq!(verdict, if i == 3 { ToolLoopVerdict::Stop } else { ToolLoopVerdict::Progressing });
    }
}
