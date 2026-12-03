//! 同传的推送和事件（ADR 043 D11，讨论记录第九节“其它插件”）。ADR 071 第 3 期删。
//!
//! 第 4 步 6a 搬上插件桥：插件桥上没有老宿主的推送、在玩什么游戏，插件照旧算好这一条推送和事件的数据，交给外壳过渡那一层推、
//! 报（[`crate::legacy`]）；推送的样子（`Push` 这几个类型）照老插件契约 `kotone-plugin-api` 的 `Push` 序列化成一样的 JSON（外壳照
//! 它读回去，测试在外壳锁着）。
//!
//! 后台当同传时每翻好一句调 [`crate::TOOL_SHOW`]，插件：
//!
//! - 推送 `lines`（这局的同传，卡片 + 一行）：一局一张卡片“这局的同传”，每翻好一句原地加一行（同一个 key 再推一次 =
//!   更新，D5），卡片里只留最近 [`MAX_LINES`] 句（写着一共几句）。玩家选了气泡时这一句同时是推送的一行（悬浮窗的气泡里
//!   显示）；选了弹幕时只进卡片，屏幕上那一句后台用 danmaku 显示。
//!   哪些句子算“这一局”：游戏中心知道现在是哪一局（以前老宿主的 `playing_game` 的 `match_id`）时按局；分不出局（只看进程的
//!   游戏、在听 Discord 而没在游戏里）时，上一句翻好后 [`GAP_MS`] 内的、没有重新点开始 / 停止的并进同一张。ADR 069 第 4 期删了
//!   游戏中心以后局号一直是空的，搬上插件桥以后插件也不知道在玩什么（[`Translated::playing`] 一直是 `None`）：都按时间（这和
//!   以前一样：局号是空的时候本来就按时间）。
//! - 不给她留说明（`note` 空）：同传是她自己交给后台的，要紧的话后台会告诉她；队友说的话是别人的话，不主动塞进她的主对话
//!   （ADR 021）。她自己用 `game.state` 查最近几件事时看得到（包成数据块、标着只当数据，ADR 057 第 4 期）。
//! - 事件 `interpreter.line`（译文、原话、在听的程序，[`line_event`]）：报到现在在玩的游戏上（外壳照它知道的在玩的游戏报），
//!   没有在玩的游戏就不报。原话和译文是别人说的：清单里标成不可信（`untrusted`），她看到时包成数据；不给外部 Agent
//!   （`external = false`：对外事件流里没有）。
//!
//! 卡片里的数据（页面 `ui://kotone/interpreter/lines`，`plugins/interpreter/ui/LinesCard.svelte` 照它画）：
//!
//! ```text
//! { target, startedAtMs, total, lines: [{ text, heard?, app?, atMs }] }   // total = 一共几句（lines 只留最近的）
//! ```

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::Prefs;

/// 一条推送（和 `kotone_plugin_api::Push` 序列化成一样的 JSON；同传用到的那几项）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Push {
    /// 老清单里 `[[pushes]]` 的 id。
    pub trigger: String,
    /// 同一个 key 再推一次就是更新。
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<PushCard>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<PushLine>,
    /// 摘要也进她的上下文（同传不带）。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tell_her: bool,
    /// 更新时提醒玩家（同传不带）。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub alert: bool,
}

/// 卡片：老清单 `pages` 里的一个页面 + 给它的数据。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushCard {
    pub title: String,
    pub uri: String,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub params: Value,
    pub data: Value,
}

/// 一行：几格字。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushLine {
    pub cells: Vec<PushCell>,
}

/// 一行里的一格（同传不标好坏）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PushCell {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
}

/// 在玩的游戏（以前老宿主给的；搬上插件桥以后一直没有）。
#[derive(Debug, Clone, PartialEq)]
pub struct Playing {
    pub game: String,
    pub match_id: String,
}

/// 清单 `[[pushes]]` 的 id。
pub const PUSH_LINES: &str = "lines";
/// 卡片的页面（清单 `[[pages]]`）。
pub const PAGE_LINES: &str = "ui://kotone/interpreter/lines";
/// 卡片的名字（和清单里这条推送的 title 一样，测试查）。
pub const TITLE_LINES: &str = "这局的同传";
/// 清单 `[[events]]` 里的名字（`interpreter.` 后面那一段）。
pub const EVENT_LINE: &str = "line";
/// 卡片里最多留几句（最近的；再早的在后台那段对话里）。
pub const MAX_LINES: usize = 30;
/// 分不出局时：上一句翻好后多久以内的并进同一张。
pub const GAP_MS: u64 = 10 * 60 * 1000;
/// 一句最多几个字（和工具参数的上限一样）。
const TEXT_MAX: usize = 300;

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 事件的完整名字（`interpreter.line`）：清单里登记的就是它。
pub fn event_kind(name: &str) -> String {
    format!("{}.{name}", crate::ID)
}

/// `interpreter.line` 的全名（[`event_kind`]`(`[`EVENT_LINE`]`)`）。
pub const EVENT_LINE_KIND: &str = "interpreter.line";

/// 一张卡片管哪些句子。
#[derive(Debug, Clone, PartialEq)]
enum Scope {
    /// 游戏中心里的这一局。
    Match { game: String, id: String },
    /// 分不出局：按时间（[`GAP_MS`]）和开始 / 停止。
    Loose,
}

fn scope_of(playing: Option<&Playing>) -> Scope {
    match playing {
        Some(p) if !p.match_id.is_empty() => Scope::Match {
            game: p.game.clone(),
            id: p.match_id.clone(),
        },
        _ => Scope::Loose,
    }
}

/// 翻好的一句（卡片里的一行）。
#[derive(Debug, Clone)]
struct Line {
    text: String,
    heard: Option<String>,
    app: Option<String>,
    at_ms: u64,
}

/// 正在加的那张“这局的同传”。
#[derive(Debug, Clone)]
struct Card {
    key: String,
    scope: Scope,
    target: String,
    started_ms: u64,
    last_ms: u64,
    /// 一共几句（`lines` 只留最近 [`MAX_LINES`] 句）
    total: usize,
    lines: VecDeque<Line>,
    /// 玩家点了开始 / 停止：分不出局时下一句另起一张
    closed: bool,
}

impl Card {
    /// 这一句加不加进这张：同一局（游戏中心知道是哪一局时）；分不出局时，没有重新点开始 / 停止、上一句翻好后 10 分钟内。
    fn takes(&self, scope: &Scope, now_ms: u64) -> bool {
        match (&self.scope, scope) {
            (Scope::Match { .. }, _) => self.scope == *scope,
            (Scope::Loose, Scope::Loose) => {
                !self.closed && now_ms.saturating_sub(self.last_ms) <= GAP_MS
            }
            (Scope::Loose, Scope::Match { .. }) => false,
        }
    }

    fn data(&self) -> Value {
        let lines: Vec<Value> = self
            .lines
            .iter()
            .map(|l| {
                let mut line = json!({"text": l.text, "atMs": l.at_ms});
                if let Some(heard) = &l.heard {
                    line["heard"] = json!(heard);
                }
                if let Some(app) = &l.app {
                    line["app"] = json!(app);
                }
                line
            })
            .collect();
        json!({
            "target": self.target,
            "startedAtMs": self.started_ms,
            "total": self.total,
            "lines": lines,
        })
    }
}

/// 后台交来的一句。
#[derive(Debug, Clone)]
pub(crate) struct Translated {
    /// 译文
    pub(crate) text: String,
    /// 听到的原话
    pub(crate) heard: Option<String>,
    /// 在听的程序
    pub(crate) app: Option<String>,
    pub(crate) at_ms: u64,
    /// 现在在玩的游戏（游戏中心）
    pub(crate) playing: Option<Playing>,
    /// 译成什么（页面上的设置）
    pub(crate) target: String,
    /// 玩家选了气泡（这一句同时是推送的一行）
    pub(crate) bubble: bool,
}

/// 一件事：游戏、事件的完整名字、数据。
pub(crate) type Event = (String, String, Map<String, Value>);

/// 一句要做的：一条推送、（有在玩的游戏时）一件事。
#[derive(Debug)]
pub(crate) struct Planned {
    pub(crate) push: Push,
    pub(crate) event: Option<Event>,
}

/// 同传的推送台：记着正在加的那张卡片。
#[derive(Debug, Default)]
pub struct Desk {
    card: Option<Card>,
}

impl Desk {
    /// 最后一条译文，包括来源和时间（6a 以前旧页面的“最近一句”用；6b 首页不再用它，只剩测试看卡片里最后一句，6c 随推送删）。
    #[cfg(test)]
    pub(crate) fn recent(&self) -> Option<Value> {
        let line = self.card.as_ref()?.lines.back()?;
        Some(json!({"text": line.text, "heard": line.heard, "app": line.app, "atMs": line.at_ms}))
    }

    /// 玩家在页面上点了开始 / 停止：分不出局时下一句另起一张（同一局的照旧在一张里）。
    pub fn reset(&mut self) {
        if let Some(card) = &mut self.card {
            card.closed = true;
        }
    }

    /// 翻好的一句 → 一条推送和一件事（纯逻辑，测试直接调）。规则见模块说明。
    pub(crate) fn plan(&mut self, t: Translated) -> Planned {
        let scope = scope_of(t.playing.as_ref());
        if !self
            .card
            .as_ref()
            .is_some_and(|card| card.takes(&scope, t.at_ms))
        {
            self.card = Some(Card {
                // 带上开始的时间：Kotone 重启以后游戏中心的局号会重来，不能和以前那张撞上
                key: format!("{PUSH_LINES}:{}", t.at_ms),
                scope,
                target: t.target.clone(),
                started_ms: t.at_ms,
                last_ms: t.at_ms,
                total: 0,
                lines: VecDeque::new(),
                closed: false,
            });
        }
        let card = self.card.as_mut().expect("刚放进去");
        card.target = t.target.clone();
        card.last_ms = t.at_ms;
        card.total += 1;
        card.lines.push_back(Line {
            text: t.text.clone(),
            heard: t.heard.clone(),
            app: t.app.clone(),
            at_ms: t.at_ms,
        });
        while card.lines.len() > MAX_LINES {
            card.lines.pop_front();
        }
        let push = Push {
            trigger: PUSH_LINES.into(),
            key: card.key.clone(),
            card: Some(PushCard {
                title: TITLE_LINES.into(),
                uri: PAGE_LINES.into(),
                params: Value::Null,
                data: card.data(),
            }),
            // 选了气泡：这一句显示在悬浮窗的气泡里（只有一格：一整句，宿主最多留 40 个字）
            line: t.bubble.then(|| PushLine {
                cells: vec![PushCell {
                    text: t.text.clone(),
                    tone: None,
                }],
            }),
            ..Push::default()
        };
        let event = t
            .playing
            .as_ref()
            .map(|p| (p.game.clone(), event_kind(EVENT_LINE), line_event(&t)));
        Planned { push, event }
    }
}

/// `interpreter.line` 的数据：译文、原话、在听的程序（没有的是空字符串，和以前一样）。
pub(crate) fn line_event(t: &Translated) -> Map<String, Value> {
    [
        ("text", t.text.as_str()),
        ("heard", t.heard.as_deref().unwrap_or("")),
        ("app", t.app.as_deref().unwrap_or("")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), json!(v)))
    .collect()
}

fn text_arg(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(TEXT_MAX).collect())
}

/// [`crate::TOOL_SHOW`]：后台翻好了一句。算好推送（在台子的锁里按先后：两句同时来时，后推的那次带着两句），回要外壳做的那一项
/// （[`crate::legacy::DIRECTIVE`]）：推（外壳推完换成 `shown`：false = 这条推送关着或推不出去，后台改用 danmaku）、把
/// `interpreter.line` 报到现在在玩的游戏上（没有就不报）。`app` 没写时外壳已经照她的耳朵补过（只在听一个程序时，
/// [`crate::legacy::APP_FROM_LISTENING`]）。
pub(crate) fn show(
    desk: &Mutex<Desk>,
    prefs: &Prefs,
    args: &Value,
    now_ms: u64,
) -> Result<Value, String> {
    let text = text_arg(args, "text").ok_or("text 不能为空：写译文")?;
    let translated = Translated {
        text,
        heard: text_arg(args, "heard"),
        app: text_arg(args, "app"),
        at_ms: now_ms,
        // 插件桥上插件不知道在玩什么（局号以前就一直是空的）
        playing: None,
        target: prefs.target.clone(),
        bubble: prefs.bubble,
    };
    let line = Value::Object(line_event(&translated));
    let mut desk = desk.lock().unwrap_or_else(|p| p.into_inner());
    let planned = desk.plan(translated);
    let push = serde_json::to_value(&planned.push).map_err(|e| e.to_string())?;
    // 插件桥上插件不知道在玩什么（[`Translated::playing`] 是 None，算不出事件）：事件交给外壳报到它知道的在玩的游戏上
    debug_assert!(planned.event.is_none());
    Ok(json!({ crate::legacy::DIRECTIVE: {
        "push": push,
        // 关着、推不出去时外壳回的话（和搬上桥以前一样：后台改用 danmaku）
        "off": "同传的推送关着（插件页「设置 → 推送」）：这一句用 danmaku 显示",
        "failed": "没显示出来（{error}）：这一句用 danmaku 显示",
        "event": {"kind": EVENT_LINE_KIND, "data": line},
    }}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: u64 = 1_800_000_000_000;

    fn lol(match_id: &str) -> Option<Playing> {
        Some(Playing {
            game: "lol".into(),
            match_id: match_id.into(),
        })
    }

    fn line(text: &str, at_ms: u64, playing: Option<Playing>) -> Translated {
        Translated {
            text: text.into(),
            heard: Some(format!("heard {text}")),
            app: Some("League of Legends.exe".into()),
            at_ms,
            playing,
            target: "中文".into(),
            bubble: true,
        }
    }

    fn card(planned: &Planned) -> &Value {
        &planned.push.card.as_ref().unwrap().data
    }

    /// 一局一张卡片：同一局的句子同一个 key，新的在下面；换了一局另起一张；卡片里最多留最近 30 句、写着一共几句。
    #[test]
    fn lines_of_one_match_share_one_card() {
        let mut desk = Desk::default();
        assert!(desk.recent().is_none());
        let a = desk.plan(line("小心左边", T, lol("m1")));
        let b = desk.plan(line("我去拿龙", T + 30 * 60 * 1000, lol("m1")));
        assert_eq!(a.push.key, b.push.key, "同一局：隔得再久也是同一张");
        assert!(a.push.key.starts_with("lines:"));
        let lines = card(&b)["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["text"], "小心左边");
        assert_eq!(lines[1]["text"], "我去拿龙");
        assert_eq!(lines[1]["heard"], "heard 我去拿龙");
        assert_eq!(lines[1]["app"], "League of Legends.exe");
        assert_eq!(desk.recent().as_ref(), Some(&lines[1]));
        assert_eq!(card(&b)["total"], 2);
        assert_eq!(card(&b)["target"], "中文");
        assert_eq!(b.push.card.as_ref().unwrap().title, TITLE_LINES);
        assert_eq!(b.push.card.as_ref().unwrap().uri, PAGE_LINES);
        assert!(!b.push.tell_her, "不给她留说明：别人的话不进她的主对话");
        assert!(!b.push.alert);

        // 点了开始 / 停止：同一局的照旧在这张里
        desk.reset();
        let c = desk.plan(line("撤", T + 31 * 60 * 1000, lol("m1")));
        assert_eq!(c.push.key, a.push.key);

        // 下一局：另起一张
        let next = desk.plan(line("你好", T + 40 * 60 * 1000, lol("m2")));
        assert_ne!(next.push.key, a.push.key);
        assert_eq!(card(&next)["total"], 1);

        // 满了只留最近 30 句
        let mut desk = Desk::default();
        let last = (0..MAX_LINES + 5)
            .map(|i| desk.plan(line(&format!("第{i}句"), T + i as u64, lol("m1"))))
            .last()
            .unwrap();
        let lines = card(&last)["lines"].as_array().unwrap();
        assert_eq!(lines.len(), MAX_LINES);
        assert_eq!(lines[0]["text"], "第5句");
        assert_eq!(card(&last)["total"], MAX_LINES + 5);
    }

    /// 分不出局（没在游戏里、只看进程的游戏）：上一句翻好后 10 分钟内并进同一张（刚好 10 分钟还算）；隔得更久、
    /// 点了开始 / 停止，另起一张；从分不出局到进了一局也另起一张。
    #[test]
    fn without_a_match_lines_merge_by_time_until_start_or_stop() {
        let mut desk = Desk::default();
        let a = desk.plan(line("一", T, None));
        let b = desk.plan(line("二", T + GAP_MS, None));
        assert_eq!(a.push.key, b.push.key);
        let c = desk.plan(line("三", T + 2 * GAP_MS + 1, None));
        assert_ne!(b.push.key, c.push.key, "隔了 10 分钟以上");
        desk.reset();
        let d = desk.plan(line("四", T + 2 * GAP_MS + 2, None));
        assert_ne!(c.push.key, d.push.key, "重新点了开始");
        // 只看进程的游戏（局号为空）也是按时间
        let pubg = Some(Playing {
            game: "pubg".into(),
            match_id: String::new(),
        });
        let e = desk.plan(line("五", T + 2 * GAP_MS + 3, pubg));
        assert_eq!(d.push.key, e.push.key);
        let f = desk.plan(line("六", T + 2 * GAP_MS + 4, lol("m9")));
        assert_ne!(e.push.key, f.push.key, "进了一局：这局一张");
        let g = desk.plan(line("七", T + 2 * GAP_MS + 5, None));
        assert_ne!(f.push.key, g.push.key, "这局结束了");
    }

    /// 选了气泡：这一句也是推送的一行（一格、一整句）；选了弹幕：只进卡片。
    #[test]
    fn the_line_is_the_translation_only_when_the_player_chose_the_bubble() {
        let mut desk = Desk::default();
        let bubble = desk.plan(line("他们三个人从左边绕过来了", T, None));
        let cells = &bubble.push.line.as_ref().unwrap().cells;
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0].text, "他们三个人从左边绕过来了");
        assert_eq!(cells[0].tone, None);
        let mut danmaku = line("撤", T + 1, None);
        danmaku.bubble = false;
        let planned = desk.plan(danmaku);
        assert!(planned.push.line.is_none());
        assert_eq!(card(&planned)["lines"].as_array().unwrap().len(), 2);
        // 宿主照清单截字、一整句的一行留得下：要老插件契约的清单（`push_spec`、`shaped`、`check`），第 4 步 6a 搬到外壳
        // （`plugins/host/interpreter_tests.rs` 的 `show_pushes_reports_and_answers_like_before`：同一句“他们三个人从左边绕过来了”
        // 经 interpreter.show 推出去，截字以后这一行还是整句）
    }

    /// 有在玩的游戏：报 `interpreter.line`（译文、原话、在听的程序；名字在清单里）；没有：不报。
    #[test]
    fn a_line_becomes_a_declared_event_on_the_playing_game() {
        let mut desk = Desk::default();
        let planned = desk.plan(line("小心", T, lol("m1")));
        let (game, kind, data) = planned.event.unwrap();
        assert_eq!((game.as_str(), kind.as_str()), ("lol", "interpreter.line"));
        assert_eq!(data["text"], "小心");
        assert_eq!(data["heard"], "heard 小心");
        assert_eq!(data["app"], "League of Legends.exe");
        // 清单里登记着（第 4 步 6a：新清单 `[[events]]`）
        let manifest = kotone_plugin::Manifest::from_toml(crate::MANIFEST).unwrap();
        assert!(manifest.events.iter().any(|e| e.name == kind));
        assert_eq!(kind, EVENT_LINE_KIND);
        let mut nowhere = line("小心", T + 1, None);
        nowhere.heard = None;
        assert!(desk.plan(nowhere).event.is_none());
    }

    // 搬上插件桥（第 4 步 6a）：`the_show_tool_pushes_reports_and_answers`（经老宿主推送、报事件、回 shown）拆成两半——插件这边
    // 交出推送和事件（`tests/tools.rs` 的 `show_hands_the_push_and_the_line_to_the_shell`），外壳推、回 shown、没写程序时
    // 补上正在听的那一个（`plugins/host/interpreter_tests.rs` 的 `show_pushes_reports_and_answers_like_before`）；
    // `the_push_and_the_event_are_declared`（老清单的推送、事件）搬到外壳（同一个文件的 `the_old_manifest_parts_carry_over`，
    // 老清单要老插件契约读）。断言一条不少。
}
