//! 一段时间的记录（ADR 069 第 3 期）：伙伴自己的工具 `memory.match_log{game, since, until?}`（只给她），和给程序数条数的
//! `companion.activity{since, until}`（游戏库自带的对局复盘先看这局有没有记录，没有就不叫她）。
//!
//! 以前在外壳的 `recap.rs` 里（Kotone 在一局结束时自己收集、拼成 3 万字交给一次不带工具的模型调用）；对局复盘成了游戏库自带的
//! 自动化以后，“收集这段时间的会话消息和自动化执行记录、最多 3 万字”搬到这里，她被叫起来以后自己读。收集的规矩照旧：
//!
//! - 会话：所有对话（前台的、后台的事）里落在这段时间的消息——玩家说的（语音 / 打字 / 听到别人说）、她说的、她调的工具和结果；
//!   每条截短（玩家 300 字、她 400 字、工具 150 字），整理过的摘要不算；
//! - 执行记录：这段时间开始的自动化、提醒（按程序的样子分“提醒 / 操作游戏的自动化 / 自动化”）；
//! - 按时间排好，每行 `[时:分] …`；太长时留最近的，最多 [`MAX_CHARS`] 字，前面写一句“更早的记录太长，省略了”。
//!
//! 宿主（外壳）给对话存储和执行记录，这里只管怎么拼（纯函数，测试直接调）。

use kotone_ai::agent::store::ConversationStore;
use kotone_ai::agent::Message;
use kotone_script::runs::Run;
use serde_json::{json, Value};

/// 伙伴的工具名。
pub const TOOL_MATCH_LOG: &str = "memory.match_log";
/// 交给她的记录最多多少字（太长时留最近的）。
pub const MAX_CHARS: usize = 30_000;
/// 一次最多看多长一段（毫秒）：24 小时（以前手动复盘 `game.recap` 的 `sinceMinutes` 上限）。
pub const MAX_SPAN_MS: u64 = 24 * 60 * 60 * 1000;

/// 一段时间：`since..=until`（Unix 毫秒）。`until` 早于 `since` 时两头对调；超过 [`MAX_SPAN_MS`] 的从 `until` 往前算。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub since: u64,
    pub until: u64,
}

impl Span {
    pub fn new(since: u64, until: u64) -> Self {
        let (since, until) = if until < since {
            (until, since)
        } else {
            (since, until)
        };
        Self {
            since: since.max(until.saturating_sub(MAX_SPAN_MS)),
            until,
        }
    }

    fn contains(&self, at: u64) -> bool {
        (self.since..=self.until).contains(&at)
    }

    /// 从工具参数读：`since`（必填）、`until`（缺省 `now`）。
    pub fn from_args(arguments: &Value, now: u64) -> Result<Self, String> {
        let since = arguments
            .get("since")
            .and_then(Value::as_u64)
            .ok_or("since 要写开始的时间（Unix 时间，毫秒）")?;
        let until = match arguments.get("until") {
            None | Some(Value::Null) => now,
            Some(v) => v
                .as_u64()
                .ok_or("until 要写结束的时间（Unix 时间，毫秒）")?,
        };
        Ok(Self::new(since, until.min(now.max(since))))
    }
}

/// 一行记录：（时刻，哪一类，文字）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub at_ms: u64,
    pub kind: Kind,
    pub text: String,
}

/// 记录的来处。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 对话里的一条（消息、工具调用、工具结果）。
    Conversation,
    /// 自动化、提醒的一次执行。
    Run,
}

fn short(text: &str, max: usize) -> String {
    let text = text.trim().replace('\n', " ");
    if text.chars().count() <= max {
        text
    } else {
        format!("{}…", text.chars().take(max).collect::<String>())
    }
}

/// 一条执行记录的类别（ADR 045：动作只剩程序，按程序的样子分）：提醒形状的程序（“晚一会儿开始、只说一句”）叫“提醒”；绑了游戏
/// 窗口的（按键、看屏幕）叫“操作游戏的自动化”；别的叫“自动化”。
pub fn run_kind(run: &Run) -> &'static str {
    if run.as_reminder().is_some() {
        "提醒"
    } else if run.bound_to_window() {
        "操作游戏的自动化"
    } else {
        "自动化"
    }
}

/// 对话里落在这段时间的（`name` 是她的名字，前台对话里她说的话记在这个名字下；后台的事记成“后台「…」”）。
pub fn conversation_lines(store: &ConversationStore, name: &str, span: Span) -> Vec<Line> {
    let mut lines = Vec::new();
    for summary in store.list() {
        if summary.updated_at_ms < span.since {
            continue;
        }
        let Ok(Some(conversation)) = store.load(&summary.id) else {
            continue;
        };
        let who = match &conversation.label {
            Some(label) => format!("后台「{label}」"),
            None => name.to_string(),
        };
        let mut push = |at_ms: u64, text: String| {
            lines.push(Line {
                at_ms,
                kind: Kind::Conversation,
                text,
            })
        };
        for m in &conversation.messages {
            match m {
                Message::User {
                    text,
                    source,
                    at_ms,
                    ..
                } if span.contains(*at_ms) => {
                    let speaker = match source.as_str() {
                        "heard" => "听到别人说".to_string(),
                        "chat" | "assistant-text" => "玩家（打字）".to_string(),
                        "compaction" => continue,
                        s if s.starts_with("automation") || s == "tool" => "系统".to_string(),
                        _ => "玩家（语音）".to_string(),
                    };
                    push(*at_ms, format!("{speaker}：{}", short(text, 300)));
                }
                Message::Assistant {
                    text,
                    tool_calls,
                    at_ms,
                    ..
                } if span.contains(*at_ms) => {
                    if !text.trim().is_empty() {
                        push(*at_ms, format!("{who}：{}", short(text, 400)));
                    }
                    for call in tool_calls {
                        push(
                            *at_ms,
                            format!("{who}调用 {} {}", call.name, short(&call.arguments, 150)),
                        );
                    }
                }
                Message::Tool {
                    name: tool,
                    content,
                    is_error,
                    at_ms,
                    ..
                } if span.contains(*at_ms) => push(
                    *at_ms,
                    format!(
                        "  {tool} {}：{}",
                        if *is_error { "失败" } else { "结果" },
                        short(content, 150)
                    ),
                ),
                _ => {}
            }
        }
    }
    lines
}

/// 这段时间开始的自动化、提醒。
pub fn run_lines(runs: &[Run], span: Span) -> Vec<Line> {
    runs.iter()
        .filter(|run| span.contains(run.created_at_ms))
        .map(|run| Line {
            at_ms: run.created_at_ms,
            kind: Kind::Run,
            text: format!(
                "{}「{}」：{:?}{}",
                run_kind(run),
                short(run.title(), 80),
                run.status,
                run.message
                    .as_deref()
                    .map(|m| format!("（{}）", short(m, 80)))
                    .unwrap_or_default()
            ),
        })
        .collect()
}

/// 数一个程序这一局有没有记录时不算的执行记录（`companion.activity` 由自动化调时，ADR 069 第 3 期审查）：调用方这条自动化
/// 自己的（复盘自己正在跑的那一次、以前的几次），和触发它的同一件事触发的别的自动化（它们是“关了”以后才开始的，不是这一局的
/// 事）。`automation` 是调用方的自动化 id（临时程序没有，是它这次执行记录的 id）。
pub fn without_own_runs(runs: &[Run], automation: &str) -> Vec<Run> {
    let own = |run: &Run| {
        run.id == automation || run.program().automation_id.as_deref() == Some(automation)
    };
    let own_events: Vec<&kotone_core::bus::Event> = runs
        .iter()
        .filter(|run| own(run))
        .filter_map(|run| run.program().event.as_ref())
        .collect();
    let same = |a: &kotone_core::bus::Event, b: &kotone_core::bus::Event| {
        if !a.id.is_empty() && !b.id.is_empty() {
            a.id == b.id
        } else {
            a.kind == b.kind && a.game_id() == b.game_id() && a.time_ms == b.time_ms
        }
    };
    runs.iter()
        .filter(|run| !own(run))
        .filter(|run| {
            !run.program()
                .event
                .as_ref()
                .is_some_and(|e| own_events.iter().any(|o| same(o, e)))
        })
        .cloned()
        .collect()
}

/// 这段时间的全部记录，按时间排好。
pub fn lines(store: Option<&ConversationStore>, runs: &[Run], name: &str, span: Span) -> Vec<Line> {
    let mut all = store
        .map(|store| conversation_lines(store, name, span))
        .unwrap_or_default();
    all.extend(run_lines(runs, span));
    all.sort_by_key(|l| l.at_ms);
    all
}

/// 拼成交给她的文字：每行 `[时:分] …`，太长时留最近的（最多 `max_chars` 字），前面写一句省略了。
pub fn render(lines: &[Line], max_chars: usize, clock: impl Fn(u64) -> String) -> String {
    let mut record = String::new();
    let mut used = 0usize;
    for line in lines.iter().rev() {
        let line = format!("[{}] {}\n", clock(line.at_ms), line.text);
        let len = line.chars().count();
        if used + len > max_chars {
            record.insert_str(0, "（更早的记录太长，省略了）\n");
            break;
        }
        used += len;
        record.insert_str(0, &line);
    }
    record
}

/// `companion.activity` 的结果：对话里几条、执行几次、一共几条。
pub fn activity(lines: &[Line]) -> Value {
    let conversation = lines
        .iter()
        .filter(|l| l.kind == Kind::Conversation)
        .count();
    let runs = lines.len() - conversation;
    json!({"conversation": conversation, "runs": runs, "total": lines.len()})
}

/// `memory.match_log` 的结果：哪个游戏、哪段时间、几条、记录（`log`），加上这个游戏现在的记忆（`gameMemory`，整理完用 `memory`
/// 工具改它）。没有记录时 `log` 是空的、`entries` 是 0。
pub fn match_log(
    game: &str,
    span: Span,
    lines: &[Line],
    game_memory: Option<&str>,
    clock: impl Fn(u64) -> String,
) -> Value {
    let mut out = json!({
        "game": game,
        "since": span.since,
        "until": span.until,
        "from": clock(span.since),
        "to": clock(span.until),
        "minutes": (span.until.saturating_sub(span.since) / 60_000).max(1),
        "entries": lines.len(),
        "log": render(lines, MAX_CHARS, &clock),
        "gameMemory": game_memory.map(str::trim).unwrap_or(""),
    });
    if lines.is_empty() {
        out["note"] = json!("这段时间没有记录（没说过话、没有提醒、没跑过自动化）");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_ai::agent::{Message, ToolCall};

    fn clock(ms: u64) -> String {
        format!("{}", ms / 1000)
    }

    fn run(at: u64, source: &str, target: Value) -> Run {
        serde_json::from_value(json!({
            "id": format!("run-{at}"), "sessionId": "tool", "createdAtMs": at, "dueAtMs": at, "status": "finished",
            "action": {"kind": "program", "name": "买眼", "source": source,
                       "args": {"text": "买眼"}, "target": target},
        }))
        .unwrap()
    }

    /// ADR 045：动作只剩程序，记录按程序的样子分类：提醒、操作游戏的、别的。（从外壳 `recap.rs` 搬来）
    #[test]
    fn runs_are_labelled_by_what_the_program_does() {
        let window = json!({"handle": 1, "pid": 2, "label": "LoL"});
        assert_eq!(run_kind(&run(0, "say(args.text)", Value::Null)), "提醒");
        assert_eq!(
            run_kind(&run(0, "say(args.text, { danmaku = true })", Value::Null)),
            "提醒"
        );
        assert_eq!(run_kind(&run(0, "key(\"q\")", window)), "操作游戏的自动化");
        assert_eq!(
            run_kind(&run(0, "line(\"该买眼了\")", Value::Null)),
            "自动化"
        );
    }

    /// 收集照以前 `recap.rs` 的规矩：只要这段时间里的；玩家、她、工具、执行记录按时间排好；摘要不算；后台的事另记名字。
    #[test]
    fn only_this_span_is_collected_in_time_order() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConversationStore::open(dir.path()).unwrap();
        let mut main = store.create();
        let mut voice = Message::user("帮我记一下买真眼");
        if let Message::User { source, at_ms, .. } = &mut voice {
            *source = "voice".into();
            *at_ms = 10_000;
        }
        let mut before = Message::user("这句在一局开始以前");
        if let Message::User { at_ms, .. } = &mut before {
            *at_ms = 1_000;
        }
        let mut compaction = Message::user("摘要");
        if let Message::User { source, at_ms, .. } = &mut compaction {
            *source = "compaction".into();
            *at_ms = 11_000;
        }
        let reply = Message::Assistant {
            text: "好，记住了".into(),
            reasoning: String::new(),
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                name: "reminder.create".into(),
                arguments: "{\"delaySeconds\":60}".into(),
            }],
            at_ms: 12_000,
            usage: None,
        };
        main.messages = vec![before, voice, compaction, reply];
        store.save(&mut main).unwrap();
        let runs = [
            run(13_000, "say(args.text)", Value::Null),
            run(99_000, "say(args.text)", Value::Null),
        ];
        let span = Span::new(5_000, 20_000);
        let lines = lines(Some(&store), &runs, "琴音", span);
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "玩家（语音）：帮我记一下买真眼",
                "琴音：好，记住了",
                "琴音调用 reminder.create {\"delaySeconds\":60}",
                "提醒「买眼」：Finished",
            ]
        );
        assert_eq!(
            activity(&lines),
            json!({"conversation": 3, "runs": 1, "total": 4})
        );
        let out = match_log(
            "lol",
            span,
            &lines,
            Some("# 游戏记忆\n- 玩家主玩打野\n"),
            clock,
        );
        assert_eq!(out["entries"], 4);
        assert_eq!(out["since"], 5_000);
        assert_eq!(out["until"], 20_000);
        assert!(out["log"]
            .as_str()
            .unwrap()
            .starts_with("[10] 玩家（语音）"));
        assert!(out["gameMemory"].as_str().unwrap().contains("主玩打野"));
        assert!(out.get("note").is_none());
        // 没有记录：数是 0，说一句
        let empty = lines_in(&store, Span::new(30_000, 40_000));
        assert!(empty.is_empty());
        assert_eq!(activity(&empty)["total"], 0);
        assert!(
            match_log("lol", Span::new(30_000, 40_000), &empty, None, clock)["note"]
                .as_str()
                .unwrap()
                .contains("没有记录")
        );
    }

    fn lines_in(store: &ConversationStore, span: Span) -> Vec<Line> {
        lines(Some(store), &[], "琴音", span)
    }

    /// 审查：复盘自己的执行记录（正在跑的那一次）和同一件“游戏关了”触发的别的自动化不算这一局的记录；别的事触发的、
    /// 别的自动化的照算。
    #[test]
    fn a_programs_own_runs_and_its_siblings_do_not_count() {
        let stopped = |id: &str, at: u64| -> Value {
            json!({"id": id, "type": "some-plugin.ended", "game": "lol", "timeMs": at,
                   "source": {"kind": "plugin", "id": "game-library"}, "data": {}})
        };
        let program = |id: &str, at: u64, automation: &str, event: Option<Value>| -> Run {
            let mut action = json!({"kind": "program", "name": automation, "source": "return",
                                    "automationId": automation, "args": {}});
            if let Some(event) = event {
                action["event"] = event;
            }
            serde_json::from_value(json!({
                "id": id, "sessionId": "tool", "createdAtMs": at, "dueAtMs": at, "status": "running",
                "action": action,
            }))
            .unwrap()
        };
        let runs = [
            // 复盘自己：这一次（事件后 50 毫秒）
            program(
                "r1",
                240_050,
                "game-library.match-recap",
                Some(stopped("e9", 240_000)),
            ),
            // 同一件事触发的另一条自动化
            program(
                "r2",
                240_060,
                "lol.game-end-cheer",
                Some(stopped("e9", 240_000)),
            ),
            // 这一局里别的事触发的自动化：算
            program("r3", 120_000, "lol.scout", Some(stopped("e1", 119_000))),
        ];
        let kept = without_own_runs(&runs, "game-library.match-recap");
        let ids: Vec<&str> = kept.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["r3"]);
        let span = Span::new(0, 240_100);
        assert_eq!(activity(&lines(None, &kept, "琴音", span))["total"], 1);
        assert_eq!(activity(&lines(None, &kept[..0], "琴音", span))["total"], 0);
    }

    /// 最多 3 万字（照旧），太长时留最近的、前面说一句省略了。
    #[test]
    fn long_logs_keep_the_latest() {
        let lines: Vec<Line> = (0..1000)
            .map(|i| Line {
                at_ms: i * 1000,
                kind: Kind::Conversation,
                text: format!("第{i}条{}", "字".repeat(100)),
            })
            .collect();
        let text = render(&lines, MAX_CHARS, clock);
        assert!(text.chars().count() <= MAX_CHARS + 20);
        assert!(text.starts_with("（更早的记录太长，省略了）"));
        assert!(text.contains("第999条"));
        assert!(!text.contains("第0条"));
    }

    /// 时间段：until 缺省是现在；倒过来的对调；超过 24 小时从 until 往前算；until 不晚于现在。
    #[test]
    fn spans_come_from_the_arguments() {
        let now = 100 * 60 * 60 * 1000;
        assert_eq!(
            Span::from_args(&json!({"since": 5}), now).unwrap(),
            Span {
                since: 5.max(now - MAX_SPAN_MS),
                until: now
            }
        );
        let s = Span::from_args(&json!({"since": now - 1000, "until": now - 500}), now).unwrap();
        assert_eq!((s.since, s.until), (now - 1000, now - 500));
        assert_eq!(
            Span::new(20, 10),
            Span {
                since: 10,
                until: 20
            }
        );
        let later =
            Span::from_args(&json!({"since": now - 1000, "until": now + 5000}), now).unwrap();
        assert_eq!(later.until, now);
        assert!(Span::from_args(&json!({}), now).is_err());
        assert!(Span::from_args(&json!({"since": "昨天"}), now).is_err());
    }
}
