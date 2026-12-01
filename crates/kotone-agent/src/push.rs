//! 推送（ADR 043 D3–D5）的纯逻辑：插件不叫模型、自己发进聊天的一条（卡片 / 一行 / 语音），**不花钱**。
//! 以前叫“自动卡片”（ADR 039 D3），卡片现在是推送的一种样子。
//!
//! 一条推送在对话里是一或两条消息，都追加在末尾（ADR 024“历史只追加”，前缀缓存照常命中）：
//!
//! 1. 记录：[`Message::Notice`] 带 `push`（[`notice`]）。`Notice` 本来就不发给模型；界面把它画成插件卡片（有卡片时）
//!    或一条小字记录（一行、语音），上面写“{插件名} 推送”。`push` 的形状见 [`record`]；卡片的 `ui` /
//!    `structuredContent` 和工具结果的 `display` 同一个形状，聊天卡片用同一个组件。
//! 2. 给模型的那一句（推送带了 `tell_her` 才有，ADR 061：卡片的 `summary` 进她的上下文，替掉以前的 `note`）：来源 [`SOURCE`] 的用户消息（[`note_message`]），说法照自动化跑完的消息
//!    （“系统消息，不是玩家说的话”）；插件给的那句里有别人起的名字，按数据附上（模型按不可信数据看，原则 9）。界面不显示它。
//!
//! **同一个 key 再推一次就是更新**（D5，[`decide`]）：内容一样什么都不做；变了就改那条 Notice 的 `push`（原地，位置不动），
//! 这次带了 `tell_her` 就再追加一条给模型的。**发给模型的部分只追加；通知里的推送数据可以改**：Notice 不发给模型，改它不动
//! 发给模型的前缀（测试：更新前后 DeepSeek 请求体前面的每一条逐字节不变）。
//!
//! **带 `alert` 的更新挪到对话最后**（D5 修订，2026-11-27，[`Decision::Move`]、[`apply_move`]）：原地改在它最早那条的位置，
//! 悬浮窗弹出来定位到它就跳回开局附近；所以从原处拿掉那条和跟着它的那句（`kotone_core::output::card::take_card`），用新内容、新时间追加在末尾，
//! 同一个 `插件:key` 仍然只有一条。给她的那句一组只留一句、最新的：这次带了就是这次的，没带就把原来那句挪过来。
//! 没有那句的（阵亡时对面的装备）发给模型的一个字节都不变；有那句的，从那里起前缀变了（只是那一次的缓存，不另外处理）。
//! 推送那条的 `at_ms` 就是它在对话里那个位置的时间：原地改不变，挪到最后换成新的（界面靠它认出挪了）。
//!
//! 宿主记住每个 `插件:key` 最后一次的内容（[`content_hash`]）和它在哪段对话（[`Record`]，最近 [`REMEMBER`] 个，只在内存里）；
//! Kotone 重启以后去对话里找（[`find`] + [`Record::of`]）。旧的自动卡片（rc.9 写在 Notice 的 `card` 里）也认得：当作发过、
//! 不再改它（读旧，原则 19）。
//!
//! 时机（[`Desk`] 的排队）：她空着时马上记进对话；不空时排着（推送照样马上显示在聊天里），这一轮结束再记，不插进正在跑的
//! 那一轮，也不叫她开口。**原地更新也照这条规矩**：那段对话正在跑一轮时（这一轮读了对话、跑完会整段存回去，这时写进去的
//! 会被盖掉），更新排着（[`Desk::hold_replace`]，同一条只留最新的），这一轮结束再改；还排着没记进对话的，直接换掉排着的那条
//! （[`Desk::update_held`]）。**挪到最后也一样**（[`Desk::hold_move`]）：排着，这一轮结束再挪；这一条已经排着的被这次的换掉，
//! 排到最后。排着的存一份在盘上（[`Desk::restore`]），Kotone 退出了下次启动接着记；记进对话连着失败
//! [`MAX_FAILURES`] 次就放弃。
//!
//! 桌面端（`apps/desktop/src-tauri/src/companion/agent/cards.rs`、`when_free.rs`）管开关、存盘、界面事件、悬浮窗和语音。

use kotone_ai::agent::{Attachment, Message};
use kotone_plugin_api::push::clip;
use kotone_plugin_api::{Push, PushSpec};
use serde_json::{json, Value};

// 卡片落进会话的纯逻辑（同一个 key 原地更新、带提醒的挪到最后、她忙时排着）挪到了地基的输出（ADR 061 第 5 期，
// `kotone_core::output::card`）；这里接着用原来的名字。
pub use kotone_core::output::card::{
    apply_move, apply_replace, card_id as push_id, content_hash, decide, find, id, pick, Decision,
    Record, MAX_FAILURES, REMEMBER, SOURCE,
};

/// 记住的推送和“排着”的消息（[`kotone_core::output::card::Desk`]，对话里的消息是 [`Message`]）。
pub type Desk = kotone_core::output::card::Desk<Message>;
/// 等这一轮结束再记进对话的一组消息（[`kotone_core::output::card::Held`]）。
pub type Held = kotone_core::output::card::Held<Message>;

/// Notice 里 `push` 的形状（界面 `agent.ts` 的 `PushRecord`，悬浮窗也用它）：
///
/// ```text
/// { plugin, pluginName, trigger, title, key,
///   card?: { title, ui: { uri, params? }, structuredContent },
///   line?: { cells: [{ text, tone? }] },        // tone = good / ok / bad
///   voice?: [说法…], said?: 这次说的那句,
///   summary?: 一句摘要,                          // 带卡片、有摘要才写（ADR 066：悬浮窗、游戏里显示它）
///   updatedAtMs? }                               // 更新过才有（宿主写）
/// ```
///
/// `title` 是清单里这条推送的名字（“海克斯三选一”）；卡片有自己的名字（`card.title`）。`push` 已经截过（[`Push::shaped`]）。
pub fn record(plugin: &str, plugin_name: &str, spec: &PushSpec, push: &Push, said: &str) -> Value {
    let mut out = json!({
        "plugin": plugin,
        "pluginName": plugin_name,
        "trigger": spec.id,
        "title": spec.title,
        "key": push.key.trim(),
    });
    if let Some(card) = &push.card {
        let mut ui = json!({"uri": card.uri});
        if !card.params.is_null() {
            ui["params"] = card.params.clone();
        }
        out["card"] = json!({"title": card.title, "ui": ui, "structuredContent": card.data});
    }
    if let Some(line) = &push.line {
        out["line"] = serde_json::to_value(line).unwrap_or(Value::Null);
    }
    if !push.voice.is_empty() {
        out["voice"] = json!(push.voice);
        if !said.is_empty() {
            out["said"] = json!(said);
        }
    }
    // 卡片的一句摘要（ADR 061 / 066）：只给界面（悬浮窗、游戏里不放卡片页面，显示它）；进不进她的上下文另看 `tell_her`
    // （给她的那句）。只有带卡片的才写（只有一行的推送照旧，悬浮窗显示那一行）。算进内容的指纹（[`content_hash`]）：
    // 只改了摘要也是变了（悬浮窗里的摘要要跟着换）。
    let summary = push.summary.trim();
    if push.card.is_some() && !summary.is_empty() {
        out["summary"] = json!(summary);
    }
    out
}

/// 界面上这条推送叫什么：有卡片用卡片的名字，否则用清单里这条推送的名字。
pub fn shown_title(record: &Value) -> &str {
    record["card"]["title"]
        .as_str()
        .or_else(|| record["title"].as_str())
        .unwrap_or_default()
}

/// 推送那条（只给界面）。`at_ms` 是它在对话里那个位置的时间：第一次推的时间，原地更新时不变（聊天里的位置和标识跟着它）；
/// 挪到最后（[`Decision::Move`]）时是挪的那一刻。
pub fn notice(plugin_name: &str, record: Value, at_ms: u64) -> Message {
    Message::Notice {
        // 旧版本只认得 text：看到的是这一行
        text: format!("{plugin_name} 推送：{}", shown_title(&record)),
        at_ms,
        compaction: None,
        usage: None,
        recap: None,
        card: None,
        push: Some(record),
    }
}

/// 给模型的那条（推送带了 `tell_her` 才有，内容是 `summary`）：新推的跟在推送后面；更新的单独追加在对话末尾（`updated`）。
pub fn note_message(
    plugin_name: &str,
    title: &str,
    note: &str,
    updated: bool,
    at_ms: u64,
) -> Message {
    let what = if updated {
        format!("更新了推送「{title}」")
    } else {
        format!("发来一条推送「{title}」")
    };
    Message::User {
        text: format!(
            "（系统消息，不是玩家说的话：{plugin_name}插件{what}，玩家在聊天里看得到；要点见附件。）"
        ),
        attachments: vec![Attachment::Data {
            label: format!("{plugin_name} · {title}"),
            text: clip(note, Push::SUMMARY_MAX),
        }],
        source: SOURCE.into(),
        at_ms,
        context: String::new(),
    }
}

/// 推送消息里的 `push`（不是推送时 None；旧的自动卡片也是 None，见 [`legacy_card_of`]）。
pub fn push_of(message: &Message) -> Option<&Value> {
    match message {
        Message::Notice { push, .. } => push.as_ref(),
        _ => None,
    }
}

/// 旧的自动卡片（rc.9 写在 Notice 的 `card` 里：`{plugin, pluginName, key, title, popup, ui, structuredContent}`）。
pub fn legacy_card_of(message: &Message) -> Option<&Value> {
    match message {
        Message::Notice { card, .. } => card.as_ref(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use kotone_ai::agent::deepseek::DeepSeekModel;
    use kotone_ai::agent::{
        run_turn, AgentEvent, AgentLimits, Delta, FinishReason, ModelClient, ModelReply,
        ModelRequest, ToolDef, ToolOutcome, ToolPort, Turn,
    };
    use kotone_ai::transport::AiError;
    use kotone_core::cancel::CancellationToken;
    use kotone_core::connection::{ConnectionKind, ResolvedConnection};
    use kotone_plugin_api::{PushCard, PushCell, PushForm, PushLine, PushPriority, PushTone};

    use super::*;

    /// 数调用次数的假模型：每次回一句话。
    #[derive(Clone, Default)]
    struct Counting {
        requests: Arc<Mutex<Vec<ModelRequest>>>,
    }

    impl ModelClient for Counting {
        async fn complete(
            &self,
            request: &ModelRequest,
            _on_delta: &(dyn Fn(Delta<'_>) + Send + Sync),
            _cancel: &CancellationToken,
        ) -> Result<ModelReply, AiError> {
            self.requests.lock().unwrap().push(request.clone());
            Ok(ModelReply {
                text: "好".into(),
                reasoning: String::new(),
                tool_calls: Vec::new(),
                finish: FinishReason::Stop,
                usage: None,
            })
        }
    }

    struct NoTools;

    impl ToolPort for NoTools {
        fn definitions(&self) -> Vec<ToolDef> {
            Vec::new()
        }
        async fn call(
            &self,
            _call_id: &str,
            _name: &str,
            _arguments: Value,
            _cancel: &CancellationToken,
        ) -> ToolOutcome {
            ToolOutcome::error("没有工具")
        }
    }

    fn spec(id: &str, forms: &[PushForm]) -> PushSpec {
        PushSpec {
            id: id.into(),
            title: if id == "opening" {
                "开局战绩"
            } else {
                "海克斯三选一"
            }
            .into(),
            when: "进加载".into(),
            what: "卡片".into(),
            forms: forms.to_vec(),
            priority: PushPriority::Normal,
            enabled_by_default: true,
            until_done: false,
            needs: Vec::new(),
        }
    }

    fn opening() -> Push {
        Push {
            trigger: "opening".into(),
            key: "opening:42".into(),
            card: Some(PushCard {
                title: "开局战绩".into(),
                uri: "ui://kotone/lol/match".into(),
                params: Value::Null,
                data: json!({"players": [{"name": "晚安玛卡巴卡", "games": 20, "wins": 6}]}),
            }),
            summary: "开局战绩（海斗）。对面寒冰近 20 局 6 胜 14 负、场均死 13 次。".into(),
            tell_her: true,
            ..Push::default()
        }
    }

    /// ADR 066 第 1 期：带卡片的推送记录带卡片的一句摘要（悬浮窗、游戏里显示它）；没有就不写。只改摘要也算变了（指纹变了：
    /// 同一个 key 再推一次会原地更新，悬浮窗里的摘要不会过时）。
    #[test]
    fn the_record_carries_the_summary_and_a_new_summary_changes_the_hash() {
        let spec = spec("opening", &[PushForm::Card]);
        let with = record("lol", "英雄联盟", &spec, &opening(), "");
        assert_eq!(
            with["summary"],
            "开局战绩（海斗）。对面寒冰近 20 局 6 胜 14 负、场均死 13 次。"
        );
        let mut other = opening();
        other.summary = "  换了一句  ".into();
        let changed = record("lol", "英雄联盟", &spec, &other, "");
        assert_eq!(changed["summary"], "换了一句");
        assert_ne!(content_hash(&with), content_hash(&changed));
        let mut same = opening();
        same.summary = format!("  {}  ", opening().summary);
        assert_eq!(
            content_hash(&with),
            content_hash(&record("lol", "英雄联盟", &spec, &same, "")),
            "前后的空白不算"
        );
        // 同一个 key 只改了摘要：原地更新，不是“没变”
        let previous = Record {
            conversation: "c-1".into(),
            at_ms: 1,
            hash: content_hash(&with),
            voice: Vec::new(),
            said: String::new(),
            legacy: false,
        };
        assert!(matches!(
            decide(Some(previous), content_hash(&changed), false),
            Decision::Update(_)
        ));
        other.summary = "  ".into();
        assert!(record("lol", "英雄联盟", &spec, &other, "")
            .get("summary")
            .is_none());
        // 没有卡片（只有一行）的：不写摘要，记录和以前一样
        let mut line_only = opening();
        line_only.card = None;
        assert!(record("lol", "英雄联盟", &spec, &line_only, "")
            .get("summary")
            .is_none());
    }

    /// 新推一条：推送那条 + 给她的那句（有 note 才有）。
    fn posted(push: &Push, at_ms: u64) -> Vec<Message> {
        let record = record(
            "lol",
            "英雄联盟",
            &spec("opening", &[PushForm::Card]),
            push,
            "",
        );
        let mut out = vec![notice("英雄联盟", record, at_ms)];
        if let Some(summary) = push.for_her() {
            out.push(note_message("英雄联盟", "开局战绩", summary, false, at_ms));
        }
        out
    }

    async fn player_turn(model: &Counting, history: &mut Vec<Message>, text: &str) {
        let limits = AgentLimits::default();
        let cancel = CancellationToken::default();
        let events: Mutex<Vec<AgentEvent>> = Mutex::default();
        run_turn(
            model,
            &NoTools,
            history,
            Turn {
                system: "你是琴音",
                user: Message::user(text),
                limits: &limits,
                cancel: &cancel,
                inbox: None,
            },
            &|e| events.lock().unwrap().push(e),
        )
        .await;
    }

    fn deepseek_messages(history: &[Message]) -> Vec<String> {
        let model = DeepSeekModel::new(ResolvedConnection {
            id: "c".into(),
            display_name: "DeepSeek".into(),
            kind: ConnectionKind::Remote,
            provider: "deepseek".into(),
            base_url: "https://api.deepseek.com".into(),
            model: "deepseek-chat".into(),
            api_key: None,
        });
        let request = ModelRequest {
            system: "你是琴音".into(),
            messages: history
                .iter()
                .filter(|m| !matches!(m, Message::Notice { .. }))
                .cloned()
                .collect(),
            tools: Vec::new(),
        };
        let (body, _) = model.body(&request);
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| serde_json::to_string(m).unwrap())
            .collect()
    }

    /// 推送本身一次模型都不调；下一轮（玩家开口）时那句话在模型看到的历史里，卡片的数据不在。
    #[tokio::test]
    async fn posting_calls_no_model_and_the_next_turn_sees_the_note() {
        let model = Counting::default();
        let mut history = Vec::new();
        player_turn(&model, &mut history, "在吗").await;
        assert_eq!(model.requests.lock().unwrap().len(), 1);

        history.extend(posted(&opening(), 1_000));
        assert_eq!(
            model.requests.lock().unwrap().len(),
            1,
            "推送不调用模型（不花钱）"
        );

        player_turn(&model, &mut history, "对面谁最菜").await;
        let requests = model.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let seen = &requests[1].messages;
        // 模型看到：之前的一问一答、推送的那句（按数据附上）、玩家这句；看不到推送本身（Notice）和页面数据
        assert!(seen.iter().all(|m| !matches!(m, Message::Notice { .. })));
        let note = seen
            .iter()
            .find(|m| matches!(m, Message::User { source, .. } if source == SOURCE))
            .expect("推送的那句话在历史里");
        let Message::User {
            text, attachments, ..
        } = note
        else {
            unreachable!()
        };
        assert!(
            text.contains("英雄联盟") && text.contains("开局战绩") && text.contains("系统消息")
        );
        assert!(matches!(&attachments[0], Attachment::Data { text, .. } if text.contains("寒冰")));
        let wire = serde_json::to_string(seen).unwrap();
        assert!(!wire.contains("晚安玛卡巴卡"), "页面数据不发给模型");
    }

    /// 那句话追加在末尾：之前发给模型的每一条一个字节都不变（前缀缓存照常命中，ADR 024）。
    #[tokio::test]
    async fn the_note_is_appended_and_the_prefix_bytes_stay() {
        let model = Counting::default();
        let mut history = Vec::new();
        player_turn(&model, &mut history, "查一下这把").await;
        let before = deepseek_messages(&history);

        history.extend(posted(&opening(), 1_000));
        player_turn(&model, &mut history, "对面谁最菜").await;
        let after = deepseek_messages(&history);

        assert!(after.len() > before.len());
        assert_eq!(&after[..before.len()], &before[..], "前缀一个字节都不变");
        let rest = after[before.len()..].join("\n");
        let note = rest.find("开局战绩").expect("推送的那句话");
        let player = rest.find("对面谁最菜").expect("玩家这句");
        assert!(note < player, "推送的那句话在玩家这句前面：{rest}");
        // 系统提示（第一条）也没变
        assert!(after[0].contains("你是琴音"));
    }

    /// ADR 043 D5：原地更新卡片（改 Notice 的 push）以后，发给模型的请求体前面的每一条逐字节不变；更新带的那句话
    /// 追加在末尾。没带 note 的更新，模型那边一个字节都不多。
    #[tokio::test]
    async fn an_in_place_update_keeps_the_model_prefix_byte_identical() {
        let model = Counting::default();
        let mut history = Vec::new();
        player_turn(&model, &mut history, "查一下这把").await;
        history.extend(posted(&opening(), 1_000));
        player_turn(&model, &mut history, "对面谁最菜").await;
        let before = deepseek_messages(&history);
        let position = history
            .iter()
            .position(|m| push_id(m).as_deref() == Some("lol:opening:42"))
            .unwrap();
        let length = history.len();

        // 同一个 key、内容变了，没带 note：原地改
        let mut changed = opening();
        changed.card.as_mut().unwrap().data =
            json!({"players": [{"name": "晚安玛卡巴卡", "games": 20, "wins": 7}]});
        changed.tell_her = false;
        let record = record(
            "lol",
            "英雄联盟",
            &spec("opening", &[PushForm::Card]),
            &changed,
            "",
        );
        let updated = notice("英雄联盟", record, 1_000);
        apply_replace(&mut history, &updated);
        assert_eq!(history.len(), length, "原地改，不多一条");
        assert_eq!(history[position], updated, "位置不动");
        assert_eq!(
            deepseek_messages(&history),
            before,
            "没带 note 的更新：发给模型的一个字节都不变"
        );

        // 再更新一次，带 note：追加一条给模型的，前面的不变
        changed = changed.telling_her("选人结束：对面换了打野。");
        history.push(note_message(
            "英雄联盟",
            "开局战绩",
            &changed.summary,
            true,
            2_000,
        ));
        player_turn(&model, &mut history, "那现在呢").await;
        let after = deepseek_messages(&history);
        assert_eq!(&after[..before.len()], &before[..], "前缀一个字节都不变");
        let rest = after[before.len()..].join("\n");
        assert!(
            rest.contains("更新了推送") && rest.contains("对面换了打野"),
            "{rest}"
        );
        assert!(
            !serde_json::to_string(&model.requests.lock().unwrap().last().unwrap().messages)
                .unwrap()
                .contains("\"wins\":7")
        );
    }

    /// 一条推送（开局战绩的样子），换了 key 和卡片数据；没有 note。
    fn variant(key: &str, data: Value) -> Push {
        let mut push = opening();
        push.key = key.into();
        push.card.as_mut().unwrap().data = data;
        push.tell_her = false;
        push
    }

    fn notice_of(push: &Push, at_ms: u64) -> Message {
        notice(
            "英雄联盟",
            record(
                "lol",
                "英雄联盟",
                &spec("opening", &[PushForm::Card]),
                push,
                "",
            ),
            at_ms,
        )
    }

    /// D5 修订：带 alert 的更新挪到最后——原来那条和跟着它的那句从原处拿掉，新的接在末尾，同一个标识只有一条；这次没带
    /// 那句就把原来那句挪过来（时间换成新的），带了就换成这次的（一组只留一句）；原地更新时单独追加的那句不算跟着它，
    /// 留在原处；找不到原来那条也照样接上。
    #[test]
    fn an_alert_update_moves_the_push_to_the_end_with_its_note() {
        let mut history = vec![Message::user("在吗")];
        history.extend(posted(&opening(), 1_000));
        // 原地更新时单独追加的一句（时间和推送那条不一样）、别的推送、玩家后来说的
        history.push(note_message(
            "英雄联盟",
            "开局战绩",
            "选人结束",
            true,
            1_600,
        ));
        history.push(notice_of(&variant("summary:42", json!({})), 1_700));
        history.push(Message::user("对面谁最菜"));

        let moved = notice_of(&variant("opening:42", json!({"wins": 7})), 2_000);
        assert!(apply_move(&mut history, std::slice::from_ref(&moved)));
        assert_eq!(history.len(), 6, "挪了，不多也不少");
        assert_eq!(
            history
                .iter()
                .filter(|m| push_id(*m).as_deref() == Some("lol:opening:42"))
                .count(),
            1,
            "只有一条"
        );
        assert_eq!(history[4], moved, "在最后（跟着它的那句前面）");
        let Message::User {
            text,
            source,
            at_ms,
            ..
        } = &history[5]
        else {
            panic!("跟着它的那句挪过来了")
        };
        assert_eq!((source.as_str(), *at_ms), (SOURCE, 2_000), "时间换成新的");
        assert!(text.contains("发来一条推送「开局战绩」"), "{text}");
        assert!(
            matches!(&history[1], Message::User { at_ms: 1_600, .. }),
            "原地更新时单独追加的那句留在原处"
        );
        assert_eq!(push_id(&history[2]).as_deref(), Some("lol:summary:42"));

        // 再挪一次，这次带了那句：换成这次的，原来那句不要了
        let again = [
            notice_of(&variant("opening:42", json!({"wins": 8})), 3_000),
            note_message("英雄联盟", "开局战绩", "第二次阵亡", true, 3_000),
        ];
        assert!(apply_move(&mut history, &again));
        assert_eq!(history.len(), 6);
        assert_eq!(&history[4..], &again[..]);

        // 找不到原来那条：照样接上
        let mut empty = vec![Message::user("在吗")];
        assert!(!apply_move(&mut empty, &again));
        assert_eq!(&empty[1..], &again[..]);
    }

    /// D5 修订：挪动没带 note 的推送（阵亡时对面的装备），发给模型的一个字节都不变；带 note 的挪了，她下一轮看到的是
    /// 最新的那句、在最后、只有一句。
    #[tokio::test]
    async fn a_move_keeps_the_model_prefix_and_she_sees_the_latest_note_last() {
        let model = Counting::default();
        let mut history = Vec::new();
        player_turn(&model, &mut history, "查一下这把").await;
        history.push(notice_of(&variant("death:42", json!({"deaths": 1})), 1_000));
        player_turn(&model, &mut history, "对面谁最菜").await;
        let before = deepseek_messages(&history);
        let length = history.len();

        let moved = notice_of(&variant("death:42", json!({"deaths": 2})), 2_000);
        assert!(apply_move(&mut history, std::slice::from_ref(&moved)));
        assert_eq!(history.len(), length, "挪了，不多一条");
        assert_eq!(history.last(), Some(&moved), "在最后");
        assert_eq!(
            deepseek_messages(&history),
            before,
            "没带 note 的挪动：发给模型的一个字节都不变"
        );

        // 带 note 的（开局战绩）挪了：原来那句跟着拿掉，换成这次的
        history.extend(posted(&opening(), 3_000));
        player_turn(&model, &mut history, "开局怎么样").await;
        let mut changed = variant("opening:42", json!({"wins": 7}));
        changed = changed.telling_her("对面换了打野。");
        let unit = [
            notice_of(&changed, 4_000),
            note_message("英雄联盟", "开局战绩", &changed.summary, true, 4_000),
        ];
        apply_move(&mut history, &unit);
        player_turn(&model, &mut history, "那现在呢").await;
        let requests = model.requests.lock().unwrap();
        let seen = &requests.last().unwrap().messages;
        let notes = seen
            .iter()
            .filter(|m| matches!(m, Message::User { source, .. } if source == SOURCE))
            .count();
        assert_eq!(notes, 1, "同一条推送给她的那句只有一句");
        assert!(
            matches!(&seen[seen.len() - 2], Message::User { source, .. } if source == SOURCE),
            "最新的那句在最后（玩家这句前面）"
        );
        let wire = serde_json::to_string(seen).unwrap();
        assert!(wire.contains("对面换了打野") && !wire.contains("场均死 13 次"));
    }

    /// Kotone 重启以后：从对话里找到上一次那条，带 alert 的照样挪到最后；再重启一次，认得挪过的那条（时间是挪的那一刻）。
    #[test]
    fn after_a_restart_an_alert_update_still_moves_the_push() {
        let mut history = posted(&opening(), 1_000);
        history.push(Message::user("后来的"));
        let found = Record::of("c-1", find(&history, "lol:opening:42").unwrap()).unwrap();
        let changed = variant("opening:42", json!({"wins": 7}));
        let rec = record(
            "lol",
            "英雄联盟",
            &spec("opening", &[PushForm::Card]),
            &changed,
            "",
        );
        let Decision::Move(previous) = decide(Some(found), content_hash(&rec), true) else {
            panic!("要挪到最后")
        };
        assert_eq!(previous.at_ms, 1_000);
        let moved = notice("英雄联盟", rec, 2_000);
        assert!(apply_move(&mut history, std::slice::from_ref(&moved)));
        assert!(matches!(&history[0], Message::User { text, .. } if text == "后来的"));
        assert_eq!(history.len(), 3);
        let again = Record::of("c-1", find(&history, "lol:opening:42").unwrap()).unwrap();
        assert_eq!(again.at_ms, 2_000);
    }

    /// 带 alert 的更新来的时候记不了（那段对话在跑）：排着。还没记进对话的新推送从它那一组里拿掉、排到最后（照旧追加，
    /// 跟着它的那句换过来）；排着的原地更新换成挪动；再挪一次只留最新的；不带 alert 的更新照旧换掉排着的那条；存盘读回来
    /// 照样是挪动；这一轮结束照排着的挪。
    #[test]
    fn alert_moves_wait_in_the_queue_and_replace_what_is_held() {
        let mut desk = Desk::default();
        desk.hold("c-1", posted(&opening(), 1_000));
        let mut summary = opening();
        summary.key = "summary:42".into();
        desk.hold("c-1", posted(&summary, 1_500));
        assert!(desk.is_held("lol:opening:42"));
        assert!(!desk.is_held("lol:death:42"));
        let x2 = notice_of(&variant("opening:42", json!({"wins": 7})), 2_000);
        desk.hold_move("c-1", vec![x2.clone()]);
        assert_eq!(desk.held().len(), 2, "原来那一组空了就不要了");
        assert_eq!(
            push_id(&desk.held()[0].messages[0]).as_deref(),
            Some("lol:summary:42")
        );
        let last = &desk.held()[1];
        assert!(!last.moved && !last.replace, "还没记进对话：照旧追加");
        assert_eq!(last.messages[0], x2);
        assert!(
            matches!(&last.messages[1], Message::User { at_ms: 2_000, .. }),
            "跟着它的那句换过来，时间换成新的"
        );
        assert_eq!(desk.held_cards("c-1").len(), 2);

        // 已经记进对话的：排着的原地更新换成挪动，再挪一次只留最新的
        let mut desk = Desk::default();
        desk.hold_replace("c-1", notice_of(&variant("death:42", json!({})), 1_000));
        let d2 = notice_of(&variant("death:42", json!({"deaths": 2})), 3_000);
        desk.hold_move("c-1", vec![d2.clone()]);
        assert_eq!(desk.held().len(), 1);
        assert!(desk.held()[0].moved && !desk.held()[0].replace);
        assert_eq!(desk.held()[0].messages, std::slice::from_ref(&d2));
        let d3 = [
            notice_of(&variant("death:42", json!({"deaths": 3})), 4_000),
            note_message("英雄联盟", "开局战绩", "第三次", true, 4_000),
        ];
        desk.hold_move("c-1", d3.to_vec());
        assert_eq!(desk.held().len(), 1);
        assert_eq!(desk.held()[0].messages, d3);
        // 不带 alert 的更新（时间跟着挪的那一刻）：换掉排着的那条，照旧是挪动，那句还在
        let d4 = notice_of(&variant("death:42", json!({"deaths": 3, "x": 1})), 4_000);
        assert!(desk.update_held(&d4));
        assert!(desk.held()[0].moved);
        assert_eq!(desk.held()[0].messages, [d4.clone(), d3[1].clone()]);
        // 别的没排着的：排一个挪动
        desk.hold_move("c-2", vec![x2.clone()]);
        assert!(desk.held()[1].moved);

        // 存盘：moved 只在是的时候写；读回来照样是挪动，记上的时间是挪的那一刻
        let saved = serde_json::to_value(desk.held()).unwrap();
        assert_eq!(saved[0]["moved"], true);
        assert!(saved[0].get("replace").is_none());
        let mut restarted = Desk::default();
        restarted.restore(serde_json::from_value(saved).unwrap());
        assert_eq!(restarted.record("lol:death:42").unwrap().at_ms, 4_000);

        // 这一轮结束：照排着的挪
        let mut conversation = vec![
            Message::user("在吗"),
            notice_of(&variant("death:42", json!({})), 1_000),
            Message::user("后来的"),
        ];
        assert!(apply_move(&mut conversation, &restarted.held()[0].messages));
        assert_eq!(conversation.len(), 4);
        assert_eq!(conversation[2], d4);
        assert_eq!(conversation[3], d3[1]);
    }

    /// 她不空时排着：对话里先没有；这一轮结束后取出来，接在她这一轮的回答后面。
    #[tokio::test]
    async fn while_busy_the_push_waits_until_the_turn_ends() {
        let model = Counting::default();
        let mut history = Vec::new();
        let mut desk = Desk::default();
        desk.hold("c-1", posted(&opening(), 1_000));
        assert!(desk.has_held());
        assert_eq!(desk.held_cards("c-1").len(), 1, "推送照样给界面显示");
        assert!(desk.held_cards("c-2").is_empty());
        player_turn(&model, &mut history, "在吗").await;
        assert!(
            history.iter().all(|m| push_of(m).is_none()),
            "这一轮里没有插进推送"
        );
        let held = desk.take();
        assert_eq!(held.len(), 1);
        assert!(!desk.has_held());
        let answered = history.len();
        history.extend(held[0].messages.clone());
        assert!(matches!(history[answered - 1], Message::Assistant { .. }));
        assert!(push_of(&history[answered]).is_some());
        assert!(matches!(&history[answered + 1], Message::User { source, .. } if source == SOURCE));
        assert_eq!(
            model.requests.lock().unwrap().len(),
            1,
            "没有为推送多叫一次模型"
        );
    }

    /// 同一个 key：内容一样什么都不做，变了更新上一次那条（带 alert 的挪到最后）；不同插件、不同 key 是新的；旧的自动卡片
    /// 当作发过。
    #[test]
    fn the_same_key_again_is_an_update_or_nothing() {
        let first = record(
            "lol",
            "英雄联盟",
            &spec("opening", &[PushForm::Card]),
            &opening(),
            "",
        );
        let hash = content_hash(&first);
        assert_eq!(decide(None, hash, false), Decision::Post);
        assert_eq!(
            decide(None, hash, true),
            Decision::Post,
            "第一次推不管 alert"
        );
        let mut desk = Desk::default();
        let rec = Record {
            conversation: "c-1".into(),
            at_ms: 1_000,
            hash,
            voice: Vec::new(),
            said: String::new(),
            legacy: false,
        };
        desk.remember(id("lol", "opening:42"), rec.clone());
        assert_eq!(
            desk.record(&id("lol", " opening:42 ")),
            Some(&rec),
            "key 前后的空白不算"
        );
        assert!(desk.record(&id("other", "opening:42")).is_none());
        assert_eq!(
            decide(desk.record("lol:opening:42").cloned(), hash, false),
            Decision::Unchanged
        );
        assert_eq!(
            decide(desk.record("lol:opening:42").cloned(), hash, true),
            Decision::Unchanged,
            "内容一样：带 alert 也什么都不做（不挪、不弹）"
        );
        // 插件名、这次说的哪句、更新时间不算内容
        let mut renamed = record(
            "lol",
            "LoL",
            &spec("opening", &[PushForm::Card]),
            &opening(),
            "x",
        );
        renamed["updatedAtMs"] = json!(5);
        assert_eq!(content_hash(&renamed), hash);
        // 页面数据变了：更新
        let mut changed = opening();
        changed.card.as_mut().unwrap().data = json!({"players": []});
        let changed = record(
            "lol",
            "英雄联盟",
            &spec("opening", &[PushForm::Card]),
            &changed,
            "",
        );
        assert_eq!(
            decide(
                desk.record("lol:opening:42").cloned(),
                content_hash(&changed),
                false
            ),
            Decision::Update(rec.clone())
        );
        // 带 alert（插件要提醒玩家）：挪到最后
        assert_eq!(
            decide(
                desk.record("lol:opening:42").cloned(),
                content_hash(&changed),
                true
            ),
            Decision::Move(rec)
        );
        // 旧的自动卡片：当作发过，不动它
        let legacy = Record {
            legacy: true,
            ..Record::of("c-1", &posted(&opening(), 1)[0]).unwrap()
        };
        assert_eq!(
            decide(Some(legacy.clone()), 123, false),
            Decision::Unchanged
        );
        assert_eq!(decide(Some(legacy), 123, true), Decision::Unchanged);
        // 记得住的有上限，最早的先忘
        for i in 0..REMEMBER {
            desk.remember(
                format!("lol:k{i}"),
                Record::of("c", &posted(&opening(), 1)[0]).unwrap(),
            );
        }
        assert_eq!(desk.remembered(), REMEMBER);
        assert!(desk.record("lol:opening:42").is_none());
        desk.forget("lol:k5");
        assert!(desk.record("lol:k5").is_none());
    }

    /// Kotone 重启（内存里的记录空了）：去对话里找——新的推送、旧的自动卡片都认得；下一局、别的插件不算。
    #[test]
    fn after_a_restart_the_conversation_tells_what_was_pushed() {
        let history = posted(&opening(), 1_000);
        let found = find(&history, "lol:opening:42").expect("对话里有这一条");
        let rec = Record::of("c-1", found).unwrap();
        assert_eq!(rec.at_ms, 1_000);
        assert!(!rec.legacy);
        assert_eq!(rec.hash, content_hash(push_of(found).unwrap()));
        assert!(find(&history, "lol:opening:43").is_none(), "下一局照发");
        assert!(find(&history, "other:opening:42").is_none());
        assert!(find(&[Message::user("opening:42")], "lol:opening:42").is_none());
        // rc.9 写的自动卡片（Notice 的 card）
        let legacy = Message::Notice {
            text: "英雄联盟 发来一张卡片：开局战绩".into(),
            at_ms: 7,
            compaction: None,
            usage: None,
            recap: None,
            card: Some(
                json!({"plugin": "lol", "pluginName": "英雄联盟", "key": "opening:42", "title": "开局战绩",
                "ui": {"uri": "ui://kotone/lol/match"}, "structuredContent": {}}),
            ),
            push: None,
        };
        let old: Message = serde_json::from_value(serde_json::to_value(&legacy).unwrap()).unwrap();
        assert_eq!(push_id(&old).as_deref(), Some("lol:opening:42"));
        assert!(Record::of("c-1", &old).unwrap().legacy);
        // rc.9 的存盘格式（没有 push 字段）读得进来
        let rc9: Message = serde_json::from_str(
            r#"{"role":"notice","text":"英雄联盟 发来一张卡片：开局战绩","atMs":7,"card":{"plugin":"lol","key":"opening:42"}}"#,
        )
        .unwrap();
        assert_eq!(push_id(&rc9).as_deref(), Some("lol:opening:42"));
    }

    /// 还排着的推送更新了：直接换掉排着的那条（最新的为准）；已经记进对话、那段对话在跑：排一个“原地更新”，
    /// 同一条只留最新的；界面重新读对话时这些都拿得到。
    #[test]
    fn updates_replace_what_is_held() {
        let mut desk = Desk::default();
        desk.hold("c-1", posted(&opening(), 1_000));
        let mut changed = opening();
        changed.card.as_mut().unwrap().data = json!({"players": []});
        let rec = record(
            "lol",
            "英雄联盟",
            &spec("opening", &[PushForm::Card]),
            &changed,
            "",
        );
        let updated = notice("英雄联盟", rec, 1_000);
        assert!(desk.update_held(&updated), "排着的那条直接换掉");
        assert_eq!(desk.held().len(), 1);
        assert_eq!(desk.held()[0].messages[0], updated);
        assert!(!desk.held()[0].replace);
        assert_eq!(desk.held()[0].messages.len(), 2, "给她的那句还在");

        // 另一条已经记进对话，那段对话在跑：排一个原地更新
        let mut summary = opening();
        summary.key = "summary:42".into();
        let s1 = notice(
            "英雄联盟",
            record(
                "lol",
                "英雄联盟",
                &spec("opening", &[PushForm::Card]),
                &summary,
                "",
            ),
            2_000,
        );
        assert!(!desk.update_held(&s1), "没排着");
        desk.hold_replace("c-1", s1);
        summary.card.as_mut().unwrap().title = "这局总结".into();
        let s2 = notice(
            "英雄联盟",
            record(
                "lol",
                "英雄联盟",
                &spec("opening", &[PushForm::Card]),
                &summary,
                "",
            ),
            2_000,
        );
        desk.hold_replace("c-1", s2.clone());
        assert_eq!(desk.held().len(), 2, "同一条排着的更新只留一个");
        assert!(desk.held()[1].replace);
        assert_eq!(
            desk.held()[1].messages,
            std::slice::from_ref(&s2),
            "最新的为准"
        );
        assert_eq!(desk.held_cards("c-1"), [updated, s2.clone()]);

        // 这一轮结束：原地换掉对话里那条，位置不动；找不到就追加
        let mut conversation = vec![
            Message::user("在吗"),
            posted(&summary, 2_000)[0].clone(),
            Message::user("后来的"),
        ];
        apply_replace(&mut conversation, &s2);
        assert_eq!(conversation.len(), 3);
        assert_eq!(conversation[1], s2);
        let mut empty = vec![Message::user("在吗")];
        apply_replace(&mut empty, &s2);
        assert_eq!(empty.len(), 2);

        // 存盘格式：replace 只在是的时候写；旧格式（没有 replace、failures）读得进来
        let saved = serde_json::to_value(desk.held()).unwrap();
        assert!(saved[0].get("replace").is_none());
        assert_eq!(saved[1]["replace"], true);
        let old: Vec<Held> =
            serde_json::from_str(r#"[{"conversation":"c-1","messages":[]}]"#).unwrap();
        assert!(!old[0].replace && !old[0].moved && old[0].failures == 0);
        assert!(saved[0].get("moved").is_none(), "moved 只在是的时候写");
    }

    /// 排着的存盘读回来（下次启动接着记），里面的推送记上；新压进来的排在后面。记进对话连着失败几次就放弃。
    #[test]
    fn held_pushes_survive_a_restart_and_give_up_after_repeated_failures() {
        let mut desk = Desk::default();
        desk.hold("c-1", posted(&opening(), 1_000));
        let saved = serde_json::to_string(desk.held()).unwrap();

        let mut restarted = Desk::default();
        let mut summary = opening();
        summary.key = "summary:42".into();
        restarted.hold("c-1", posted(&summary, 2_000));
        restarted.restore(serde_json::from_str(&saved).unwrap());
        let rec = restarted
            .record("lol:opening:42")
            .expect("排着的推送记上了");
        assert_eq!(rec.conversation, "c-1");
        let held = restarted.take();
        let keys: Vec<&str> = held
            .iter()
            .map(|h| push_of(&h.messages[0]).unwrap()["key"].as_str().unwrap())
            .collect();
        assert_eq!(keys, ["opening:42", "summary:42"], "按来的先后");

        // 取出来、第一组没记成：放回去，排在取出以后新来的前面
        let mut desk = Desk::default();
        desk.put_back(held);
        desk.hold("c-2", Vec::new());
        assert_eq!(desk.held().len(), 3);
        assert_eq!(desk.held()[2].conversation, "c-2");
        // 连着失败：第 MAX_FAILURES 次放弃
        let mut one = desk.take().remove(0);
        for _ in 1..MAX_FAILURES {
            one = Desk::failed(one).expect("还没到次数");
        }
        assert_eq!(one.failures, MAX_FAILURES - 1);
        assert!(Desk::failed(one).is_none());
    }

    #[test]
    fn records_carry_what_the_ui_and_the_floating_window_need() {
        let offer = Push {
            trigger: "augment-pick".into(),
            key: "pick:1".into(),
            line: Some(PushLine {
                cells: vec![
                    PushCell {
                        text: "首选".into(),
                        tone: Some(PushTone::Good),
                    },
                    PushCell {
                        text: "可刷新".into(),
                        tone: Some(PushTone::Bad),
                    },
                ],
            }),
            voice: vec!["左边那个".into(), "选左边".into()],
            ..Push::default()
        };
        let pick_spec = spec("augment-pick", &[PushForm::Line, PushForm::Voice]);
        let rec = record("lol", "英雄联盟", &pick_spec, &offer, pick(&offer.voice, 1));
        assert_eq!(rec["trigger"], "augment-pick");
        assert_eq!(rec["title"], "海克斯三选一");
        assert_eq!(rec["line"]["cells"][0]["tone"], "good");
        assert_eq!(rec["voice"][1], "选左边");
        assert_eq!(rec["said"], "选左边");
        assert!(rec.get("card").is_none());
        assert_eq!(shown_title(&rec), "海克斯三选一");
        let m = notice("英雄联盟", rec, 5);
        let Message::Notice { text, .. } = &m else {
            unreachable!()
        };
        assert_eq!(text, "英雄联盟 推送：海克斯三选一");
        assert_eq!(push_id(&m).as_deref(), Some("lol:pick:1"));
        // 轮着用
        assert_eq!(pick(&offer.voice, 0), "左边那个");
        assert_eq!(pick(&offer.voice, 3), "选左边");
        assert_eq!(pick(&[], 3), "");

        // 卡片：和工具结果的 display 同一个形状；给她的那句截到 160 字
        let card = Push {
            card: Some(PushCard {
                params: json!({"gameId": 42}),
                ..opening().card.unwrap()
            }),
            ..opening()
        };
        let rec = record(
            "lol",
            "英雄联盟",
            &spec("opening", &[PushForm::Card]),
            &card,
            "",
        );
        assert_eq!(rec["card"]["ui"]["uri"], "ui://kotone/lol/match");
        assert_eq!(rec["card"]["ui"]["params"]["gameId"], 42);
        assert_eq!(rec["card"]["structuredContent"]["players"][0]["wins"], 6);
        assert!(rec.get("line").is_none() && rec.get("voice").is_none());
        let Message::User { attachments, .. } =
            note_message("英雄联盟", "开局战绩", &"长".repeat(400), false, 5)
        else {
            unreachable!()
        };
        let Attachment::Data { text, .. } = &attachments[0] else {
            unreachable!()
        };
        assert_eq!(text.chars().count(), Push::SUMMARY_MAX);
        // 存盘格式：旧版本读得懂（Notice 多一个字段，User 是普通的用户消息）
        let m = notice("英雄联盟", rec, 5);
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(json["role"], "notice");
        assert!(json["push"].is_object() && json.get("card").is_none());
        let back: Message = serde_json::from_value(json).unwrap();
        assert_eq!(back, m);
    }
}
