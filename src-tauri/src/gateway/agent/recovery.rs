//! 续写只携带已经展示的正文，工具参数、思考签名和原生块只属于各自的响应流。
use super::{AgentMessage, ClientStreamEvent, EventSink, LoopEmit, RepetitionDetector, WireProtocol, REPETITION_LOOP_DETECTED};
use serde_json::{json, Value};
use std::borrow::Cow;

pub(super) fn history<'a>(messages: &'a [AgentMessage], text: &str, answer: bool) -> Cow<'a, [AgentMessage]> {
    let mut history = Cow::Borrowed(messages);
    let prompt = if !text.trim().is_empty() {
        history.to_mut().push(AgentMessage::Assistant {
            text: text.to_owned(), reasoning: String::new(), tool_calls: Vec::new(), native: Vec::new(),
        });
        "上次回复因连接中断未完成。请从末尾直接续写，保持原语言和格式，不要重复已输出的文字。未完成的工具调用尚未执行，如有需要请重新完整调用。"
    } else if answer {
        "尚未收到正文，请用用户的语言给出最终答复。"
    } else {
        return history;
    };
    history.to_mut().push(AgentMessage::User { text: prompt.into(), image_data_url: None });
    history
}

pub(super) fn disable_tools(body: &mut Value, protocol: WireProtocol) {
    match protocol {
        WireProtocol::Anthropic => body["tool_choice"] = json!({"type":"none"}),
        WireProtocol::Gemini => body["toolConfig"] = json!({"functionCallingConfig":{"mode":"NONE"}}),
        WireProtocol::ChatCompletions | WireProtocol::Responses => body["tool_choice"] = json!("none"),
    }
}

/// 续写请求真正产出内容后才发送的说明。提前发送的话，恢复失败时界面会同时显示“已恢复”和“失败”。
pub(super) fn resumed_note(attempt: u32) -> ClientStreamEvent {
    ClientStreamEvent::RunNote { kind: "upstream_resumed".into(), detail: json!({"attempt": attempt}) }
}

/// 上游正常结束却没有给出正文，追问后才得到答复。连接没有断过，不能说成断线恢复。
pub(super) fn answer_requested_note() -> ClientStreamEvent {
    ClientStreamEvent::RunNote { kind: "answer_requested".into(), detail: json!({}) }
}

pub(super) fn emit(text: String, full: &mut String, detector: &mut RepetitionDetector, sink: &EventSink) -> Result<(), String> {
    full.push_str(&text);
    let repeating = detector.push(&text);
    sink(LoopEmit::Event(ClientStreamEvent::Delta { text }));
    if repeating {
        return Err(REPETITION_LOOP_DETECTED.to_owned());
    }
    Ok(())
}

/// 响应结束时仍暂存着的文字
pub(super) struct Held {
    pub(super) text: String,
    /// 上游从已有正文的某一处重新写起，还没有写到上次断开的地方
    pub(super) resent: bool,
}

/// 上游可能从开头或上句中间重发。仅在开头仍可能重合时暂存跨 SSE 分片的文字。
pub(super) struct Continuation {
    prefix: String,
    pending: String,
}

impl Continuation {
    pub(super) fn new(prefix: &str) -> Self {
        Self { prefix: prefix.into(), pending: String::new() }
    }

    pub(super) fn push(&mut self, text: String) -> Option<String> {
        if self.prefix.is_empty() {
            return Some(text);
        }
        self.pending.push_str(&text);
        if self.prefix.contains(&self.pending) && self.pending.len() < self.prefix.len() {
            return None;
        }
        self.take_new()
    }

    pub(super) fn finish(mut self) -> Option<Held> {
        let again = self.prefix.match_indices(&self.pending).any(|(at, _)| starts_afresh(&self.prefix[..at]));
        self.take_new().map(|text| Held { resent: again && is_substantial(&text), text })
    }

    fn take_new(&mut self) -> Option<String> {
        let overlap = self.prefix.char_indices()
            .map(|(start, _)| start)
            .find(|&start| self.pending.starts_with(&self.prefix[start..]) && is_repeat(&self.prefix, start))
            .map_or(0, |start| self.prefix.len() - start);
        self.prefix.clear();
        self.pending.drain(..overlap);
        (!self.pending.is_empty()).then(|| std::mem::take(&mut self.pending))
    }
}

/// 很短的重合多半是巧合：断在“10”、从“00 元”续写时去掉重合的 0，会把数字改错。
/// 只有重合足够长，或者是从一个词的开头重新写起，才当作上游重发。
fn is_repeat(prefix: &str, start: usize) -> bool {
    let tail = &prefix[start..];
    if is_substantial(tail) {
        return true;
    }
    let at_word_start = prefix[..start].chars().next_back().is_none_or(|before| !before.is_alphanumeric());
    tail.chars().count() >= 2 && at_word_start && tail.starts_with(char::is_alphanumeric)
}

/// 重发是从开头、某一行或某一句重新写起。出现在句子中间的相同文字更可能是新内容，例如同一个数值再写一遍
fn starts_afresh(before: &str) -> bool {
    let written = before.trim_end_matches([' ', '\t']);
    written.is_empty()
        || written.ends_with(['\n', '。', '！', '？'])
        || (written.len() < before.len() && written.ends_with(['.', '!', '?']))
}

/// 长到不会是巧合
fn is_substantial(text: &str) -> bool {
    text.chars().count() >= 4 && text.chars().collect::<std::collections::HashSet<_>>().len() >= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resume(prefix: &str, chunks: &[&str]) -> String {
        let mut full = prefix.to_string();
        let mut join = Continuation::new(prefix);
        for chunk in chunks {
            if let Some(text) = join.push((*chunk).to_string()) {
                full.push_str(&text);
            }
        }
        if let Some(held) = join.finish() {
            full.push_str(&held.text);
        }
        full
    }

    #[test]
    fn short_coincidental_overlap_is_kept() {
        assert_eq!(resume("合计 10", &["00 元"]), "合计 1000 元");
        assert_eq!(resume("合计 10000", &["0", "000 元"]), "合计 100000000 元");
        assert_eq!(resume("hel", &["lo"]), "hello");
        assert_eq!(resume("修好了，好", &["好休息"]), "修好了，好好休息");
        assert_eq!(resume("---", &["-\n正文"]), "----\n正文");
    }

    #[test]
    fn resent_text_is_dropped() {
        assert_eq!(resume("先读取配置，再", &["先读取配置", "，再启动服务"]), "先读取配置，再启动服务");
        assert_eq!(resume("第一步完成。第二步正在处理", &["第二步正在", "处理日志"]), "第一步完成。第二步正在处理日志");
        assert_eq!(resume("say hel", &["hello"]), "say hello");
        assert_eq!(resume("共 10", &["10 个"]), "共 10 个");
    }

    #[test]
    fn an_unfinished_resend_is_told_apart_from_a_repeated_value() {
        let resent = |prefix: &str, text: &str| {
            let mut join = Continuation::new(prefix);
            assert!(join.push(text.to_string()).is_none());
            join.finish().unwrap().resent
        };
        for (prefix, text) in [
            ("先读取配置，再启动", "先读取配置"),
            ("第一步完成。第二步正在处理", "第二步正在"),
            ("- 甲已完成\n- 乙已完成，还差", "- 乙已完成"),
            ("It works. Next step is", "Next step"),
        ] {
            assert!(resent(prefix, text), "{text}");
        }
        for (prefix, text) in [("A=12345，B=", "12345"), ("π=3.14159，小数部分是 ", "14159")] {
            assert!(!resent(prefix, text), "{text}");
        }
    }
}

/// 聚合器在正常结束时允许无参调用。意外 EOF 时须区分显式的 {} 与只有名称的帧。
#[derive(Default)]
pub(super) struct PendingArguments(std::collections::HashSet<usize>);

impl PendingArguments {
    pub(super) fn observe(&mut self, delta: &crate::types::ToolCallStreamDelta) {
        use crate::types::ToolCallStreamDelta::*;
        match delta {
            Openai { index, name, arguments_fragment, .. } => {
                if arguments_fragment.as_ref().is_some_and(|args| !args.trim().is_empty()) {
                    self.0.remove(index);
                } else if name.as_ref().is_some_and(|name| !name.is_empty()) {
                    self.0.insert(*index);
                }
            }
            AnthropicStart { index, .. } => { self.0.insert(*index); }
            AnthropicStop { index } => { self.0.remove(index); }
            AnthropicArgs { .. } | Gemini { .. } => {}
        }
    }

    pub(super) fn incomplete(&self) -> bool {
        !self.0.is_empty()
    }
}
