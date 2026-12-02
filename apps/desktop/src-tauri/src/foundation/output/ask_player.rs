//! 问玩家（ADR 061 的输出 `ask_player`）：问一句、等玩家回答——卡片上的按钮（缺省“可以 / 不要”，`choices` 可以换），
//! 或者通话里说出来；返回选中的那一项，超时返回空。
//!
//! - **卡片**：界面事件 [`ASK_EVENT`]（`{askId, text, choices, source}`），主窗口右下角那一排和外部 Agent 的确认卡片同一套界面
//!   （`ExternalAgentAsks.svelte`，哪一页都看得到；主窗口晚打开也看得到：挂载时用 [`ask_player_pending`] 拉一次还在等的）；
//!   玩家点了经 [`ask_player_answer`] 回来，问完（答了、超时、停下）发 [`RESOLVED_EVENT`] 收起。
//! - **悬浮窗**：气泡里显示一行“问你：…”（来源照调用方），一直显示到问完；点它打开 Kotone，在卡片上回答。
//! - **通话里说出来**：调用方说在通话里（`speak`）时，问题排地基唯一的说话队列念出来（来源照调用方）；**真念出来了**才认
//!   说出来的回答（过时改成弹幕、没念出来的不认，免得截走玩家对她说的话）。之后玩家说的一句，在所有念出来问过、还在等的
//!   问题里找能对上的（缺省“可以 / 不要”照伙伴认的说法，换过的选项照选项）：只对上一个才算回答，对上好几个都不算
//!   （[`answer_by_voice`]，判断“可以 / 不要”的说法由伙伴给，这里不碰伙伴）。
//! - 等的时候停下（程序被停）就不等了，算没回答。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use kotone_core::output::args::{AskPlayer, Say};
use serde::Serialize;
use serde_json::json;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

/// 问玩家的卡片（界面事件）。
pub const ASK_EVENT: &str = "kotone://ask-player";
/// 问完了（答了、超时、停下）：界面收起那张卡片。
pub const RESOLVED_EVENT: &str = "kotone://ask-player-resolved";
/// 悬浮窗那一行的“插件”（不是插件：界面照来源显示）。
pub const FLOATING_SOURCE: &str = "ask-player";
/// 多久看一次调用方停没停。
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// 一个还在等的问题（界面拉的就是这个样子，和 [`ASK_EVENT`] 一样）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub ask_id: String,
    pub text: String,
    pub choices: Vec<String>,
    pub source: String,
}

struct Pending {
    question: Question,
    yes_no: bool,
    /// 真念出来问过（通话里）：说出来的回答才认。
    spoken: bool,
    tx: oneshot::Sender<String>,
}

/// 还在等的问题（纯逻辑，测试用自己的一份）。
#[derive(Default)]
struct Asks {
    next: u64,
    pending: HashMap<String, Pending>,
}

impl Asks {
    fn add(&mut self, ask: &AskPlayer, source: &str, tx: oneshot::Sender<String>) -> Question {
        self.next += 1;
        let question = Question {
            ask_id: format!("ask-player-{}", self.next),
            text: ask.text.clone(),
            choices: ask.choices.clone(),
            source: source.to_string(),
        };
        self.pending.insert(
            question.ask_id.clone(),
            Pending {
                question: question.clone(),
                yes_no: ask.yes_no(),
                spoken: false,
                tx,
            },
        );
        question
    }

    /// 问题真念出来了：之后说出来的回答才认。
    fn mark_spoken(&mut self, id: &str) {
        if let Some(p) = self.pending.get_mut(id) {
            p.spoken = true;
        }
    }

    fn answer(&mut self, id: &str, choice: &str) -> bool {
        let valid = self
            .pending
            .get(id)
            .is_some_and(|p| p.question.choices.iter().any(|c| c == choice));
        if !valid {
            return false;
        }
        let pending = self.pending.remove(id).expect("刚查过");
        pending.tx.send(choice.to_string()).is_ok()
    }

    fn has_spoken(&self) -> bool {
        self.pending.values().any(|p| p.spoken)
    }

    /// 说出来的一句：在念出来问过的问题里找能对上的，只对上一个才算回答。返回 (问题, 选项)。
    fn answer_by_voice(
        &mut self,
        text: &str,
        confirm: &impl Fn(&str) -> Option<bool>,
    ) -> Option<(String, String)> {
        let mut matched = self
            .pending
            .iter()
            .filter(|(_, p)| p.spoken)
            .filter_map(|(id, p)| {
                spoken_choice(&p.question.choices, p.yes_no, text, confirm).map(|c| (id.clone(), c))
            });
        let first = matched.next()?;
        if matched.next().is_some() {
            return None;
        }
        let (id, choice) = first;
        self.answer(&id, &choice).then_some((id, choice))
    }

    fn pending(&self) -> Vec<Question> {
        let mut list: Vec<Question> = self.pending.values().map(|p| p.question.clone()).collect();
        list.sort_by_key(|q| {
            q.ask_id
                .rsplit('-')
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0)
        });
        list
    }
}

fn asks() -> &'static Mutex<Asks> {
    static ASKS: OnceLock<Mutex<Asks>> = OnceLock::new();
    ASKS.get_or_init(Mutex::default)
}

/// 问完时（不管怎么结束）收起卡片和悬浮窗那一行、清掉登记。
struct Guard {
    app: AppHandle,
    id: String,
    answer: Option<String>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        asks().lock().unwrap().pending.remove(&self.id);
        crate::foundation::overlay::floating::done(&self.app, FLOATING_SOURCE, &self.id);
        let _ = self.app.emit(
            RESOLVED_EVENT,
            json!({"askId": self.id, "answer": self.answer}),
        );
    }
}

/// 悬浮窗那一行：“问你：…”（一格一整句，最多 40 字）。
fn floating_line(text: &str) -> kotone_plugin_api::PushLine {
    let mut line: String = format!("问你：{text}");
    if line.chars().count() > kotone_plugin_api::PushCell::ONE_CELL_MAX_CHARS {
        line = line
            .chars()
            .take(kotone_plugin_api::PushCell::ONE_CELL_MAX_CHARS - 1)
            .collect::<String>()
            + "…";
    }
    kotone_plugin_api::PushLine {
        cells: vec![kotone_plugin_api::PushCell {
            text: line,
            tone: None,
        }],
    }
}

/// 问一句、等玩家回答（最多 `ask.timeout`）：返回选中的那一项，超时、停下（`stopped()` 变真）返回 None。`source` 是卡片上写
/// 的来源（“自动化 · 名字”），`caller` 是问的那一方（念出来的合成费用记给它，ADR 067）；`speak`：玩家在通话里，问题也
/// 念出来，念出来以后说出来的回答也算。
pub async fn ask(
    app: &AppHandle,
    ask: &AskPlayer,
    caller: &kotone_core::catalog::Caller,
    source: &str,
    speak: bool,
    stopped: impl Fn() -> bool,
) -> Option<String> {
    let (tx, rx) = oneshot::channel();
    let question = asks().lock().unwrap().add(ask, source, tx);
    let id = question.ask_id.clone();
    let mut guard = Guard {
        app: app.clone(),
        id: id.clone(),
        answer: None,
    };
    kotone_core::log::log(&format!("output: {source} 问玩家（{id}）"));
    let _ = app.emit(ASK_EVENT, &question);
    let line = floating_line(&ask.text);
    crate::foundation::overlay::floating::pushed(
        app,
        crate::foundation::overlay::floating::Pushed {
            plugin: FLOATING_SOURCE,
            plugin_name: source,
            conversation_id: "",
            key: &id,
            line: Some(&line),
            until_done: true,
            card: false,
            posted: true,
            alert: false,
        },
    );
    if speak {
        let (app, text, by, id) = (
            app.clone(),
            ask.text.clone(),
            super::deliver::By::say(caller.clone(), source.to_string(), &Say::new("")),
            id.clone(),
        );
        tauri::async_runtime::spawn(async move {
            match super::deliver::deliver(
                &app,
                text,
                vec![kotone_core::output::DeliveryKind::Voice],
                by,
            )
            .await
            {
                // 真念出来了才认说出来的回答
                Ok(_) => asks().lock().unwrap().mark_spoken(&id),
                Err(e) => kotone_core::log::log(&format!("output: 问玩家的那句没念出来：{e}")),
            }
        });
    }
    let answer = wait_for_answer(rx, ask.timeout, stopped).await;
    guard.answer = answer.clone();
    answer
}

/// 等玩家回答，最多 `timeout`（超时 None）；`stopped()` 变真（问的那段程序被停下了，ADR 062）就不等了，也是 None。
async fn wait_for_answer(
    rx: oneshot::Receiver<String>,
    timeout: Duration,
    stopped: impl Fn() -> bool,
) -> Option<String> {
    let stop = async {
        while !stopped() {
            tokio::time::sleep(CANCEL_POLL).await;
        }
    };
    tokio::select! {
        biased;
        _ = stop => None,
        answer = tokio::time::timeout(timeout, rx) => answer.ok().and_then(Result::ok),
    }
}

/// 测试（别的块里的，ADR 062 的“停下”验收）：一个在等的 `ask_player`，`stopped()` 变真就结束（返回 None）。
#[cfg(test)]
pub(crate) async fn waiting_for_test(stopped: impl Fn() -> bool) -> Option<String> {
    let (_tx, rx) = oneshot::channel();
    wait_for_answer(rx, Duration::from_secs(30), stopped).await
}

/// 玩家在卡片上点了一个选项。不是这张卡片的选项、卡片已经收起（超时了）返回 false。
#[tauri::command]
pub fn ask_player_answer(ask_id: String, choice: String) -> bool {
    asks().lock().unwrap().answer(&ask_id, &choice)
}

/// 还在等的问题（主窗口挂载时拉一次：窗口晚打开也看得到）。
#[tauri::command]
pub fn ask_player_pending() -> Vec<Question> {
    asks().lock().unwrap().pending()
}

/// 有念出来问过、还在等回答的吗（通话等它时不计空闲）。
pub fn has_spoken() -> bool {
    asks().lock().unwrap().has_spoken()
}

/// 玩家在通话里说的一句：在念出来问过、还在等的问题里找能对上的（缺省两项照 `confirm` 认“可以 / 不要”的说法，换过选项的
/// 照选项认），只对上一个就交给它。返回交出去没有（交出去了这句就不再交给伙伴）。
pub fn answer_by_voice(text: &str, confirm: impl Fn(&str) -> Option<bool>) -> bool {
    match asks().lock().unwrap().answer_by_voice(text, &confirm) {
        Some((id, choice)) => {
            kotone_core::log::log(&format!("output: 玩家用嘴回答了 {id}（{choice}）"));
            true
        }
        None => false,
    }
}

/// 说的这句是哪个选项：缺省“可以 / 不要”照 `confirm`（伙伴认“好 / 不要”这类说法）；换过的选项照说的话（去掉标点和空白）
/// 和某一项一样。
fn spoken_choice(
    choices: &[String],
    yes_no: bool,
    text: &str,
    confirm: &impl Fn(&str) -> Option<bool>,
) -> Option<String> {
    if yes_no {
        return confirm(text).map(|yes| choices[usize::from(!yes)].clone());
    }
    let bare: String = text
        .chars()
        .filter(|c| {
            !c.is_whitespace() && !c.is_ascii_punctuation() && !"，。！？、～…".contains(*c)
        })
        .collect::<String>()
        .to_lowercase();
    choices.iter().find(|c| c.to_lowercase() == bare).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn confirm(t: &str) -> Option<bool> {
        match t {
            "好" | "可以" => Some(true),
            "不要" => Some(false),
            _ => None,
        }
    }

    fn ask(text: &str, choices: &[&str]) -> AskPlayer {
        AskPlayer {
            text: text.into(),
            choices: choices.iter().map(|c| c.to_string()).collect(),
            timeout: Duration::from_secs(30),
        }
    }

    /// 通话里说的回答：缺省两项照“可以 / 不要”的说法认，换过的选项照说的话认；别的话不算回答（交给伙伴）。
    #[test]
    fn a_spoken_answer_picks_a_choice() {
        let yes_no: Vec<String> = ["可以", "不要"].iter().map(|s| s.to_string()).collect();
        assert_eq!(
            spoken_choice(&yes_no, true, "好", &confirm),
            Some("可以".into())
        );
        assert_eq!(
            spoken_choice(&yes_no, true, "不要", &confirm),
            Some("不要".into())
        );
        assert_eq!(spoken_choice(&yes_no, true, "放首歌吧", &confirm), None);
        let lanes: Vec<String> = ["上路", "中路", "下路"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            spoken_choice(&lanes, false, "中路。", &confirm),
            Some("中路".into())
        );
        assert_eq!(spoken_choice(&lanes, false, "好", &confirm), None);
        assert_eq!(spoken_choice(&lanes, false, "去中路吧", &confirm), None);
    }

    /// 卡片上点的只认这张卡片的选项；回答以后不再认。
    #[test]
    fn only_a_choice_of_that_card_answers_it() {
        let mut asks = Asks::default();
        let (tx, mut rx) = oneshot::channel();
        let q = asks.add(&ask("打哪条路？", &["上", "下"]), "自动化 · 分路", tx);
        assert_eq!(asks.pending(), std::slice::from_ref(&q));
        assert!(!asks.answer(&q.ask_id, "中"));
        assert!(!asks.answer("ask-player-nope", "上"));
        assert!(asks.answer(&q.ask_id, "下"));
        assert_eq!(rx.try_recv().unwrap(), "下");
        assert!(!asks.answer(&q.ask_id, "上"));
        assert!(asks.pending().is_empty());
    }

    /// 两个问题同时在等：说的话只对上一个就交给它；两个都对得上（都是“可以 / 不要”）就都不算（不截走玩家对她说的话）；
    /// 回答了一个以后剩下那个对得上就交给它。
    #[test]
    fn two_questions_waiting_take_only_an_unambiguous_answer() {
        let mut asks = Asks::default();
        let (tx1, mut rx1) = oneshot::channel();
        let (tx2, mut rx2) = oneshot::channel();
        let (tx3, mut rx3) = oneshot::channel();
        let song = asks.add(&ask("放首歌？", &["可以", "不要"]), "自动化 · a", tx1);
        let recall = asks.add(&ask("回城？", &["可以", "不要"]), "自动化 · b", tx2);
        let lane = asks.add(&ask("打哪条路？", &["上路", "中路"]), "自动化 · c", tx3);
        for q in [&song, &recall, &lane] {
            asks.mark_spoken(&q.ask_id);
        }
        // “中路”只对上分路那个
        assert_eq!(
            asks.answer_by_voice("中路", &confirm),
            Some((lane.ask_id.clone(), "中路".into()))
        );
        assert_eq!(rx3.try_recv().unwrap(), "中路");
        // “好”两个都对得上：都不算
        assert_eq!(asks.answer_by_voice("好", &confirm), None);
        assert!(rx1.try_recv().is_err() && rx2.try_recv().is_err());
        // 卡片上答了一个，剩下那个就只有一个对得上了
        assert!(asks.answer(&song.ask_id, "不要"));
        assert_eq!(rx1.try_recv().unwrap(), "不要");
        assert_eq!(
            asks.answer_by_voice("好", &confirm),
            Some((recall.ask_id.clone(), "可以".into()))
        );
        assert_eq!(rx2.try_recv().unwrap(), "可以");
    }

    /// 问题没念出来（过时改成弹幕、语音出错）：玩家之后说“好”不当成回答，照旧交给她；卡片上照样能点。
    #[test]
    fn an_unspoken_question_does_not_take_what_the_player_says() {
        let mut asks = Asks::default();
        let (tx, mut rx) = oneshot::channel();
        let q = asks.add(&ask("放首歌？", &["可以", "不要"]), "自动化 · a", tx);
        assert!(!asks.has_spoken());
        assert_eq!(asks.answer_by_voice("好", &confirm), None);
        assert!(rx.try_recv().is_err());
        assert!(asks.answer(&q.ask_id, "可以"));
        assert_eq!(rx.try_recv().unwrap(), "可以");
    }

    #[test]
    fn the_floating_line_is_one_short_sentence() {
        let line = floating_line("要不要放首歌？");
        assert_eq!(line.cells[0].text, "问你：要不要放首歌？");
        let long = floating_line(&"长".repeat(120));
        assert_eq!(
            long.cells[0].text.chars().count(),
            kotone_plugin_api::PushCell::ONE_CELL_MAX_CHARS
        );
    }
}
