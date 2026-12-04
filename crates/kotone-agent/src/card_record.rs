//! 卡片那条和给她的那句（ADR 061 输出 `card`）：自动化、外部 Agent、她的后台、配置改动的回执放的卡片 / 一行字，记进聊天，
//! **不叫模型、不花钱**。以前叫 `push.rs`（插件的推送，ADR 043；再以前叫“自动卡片”，ADR 039 D3）；ADR 068 收尾（第 9b 期）删了
//! 推送这个概念，这里只剩记录卡片的几个函数，卡片的样子和记录（[`Post`]、[`Post::record`]）、同一个 key 原地更新、带提醒的挪到
//! 最后、她忙时排着在地基（`kotone_core::output::card`）。
//!
//! 一张卡片在对话里是一或两条消息，都追加在末尾（ADR 024“历史只追加”，前缀缓存照常命中）：
//!
//! 1. 卡片那条：[`Message::Notice`] 带 `push`（[`notice`]；键名和里面的形状是存盘格式，旧对话靠它读回来，一个字节都不改）。
//!    `Notice` 本来就不发给模型；界面把它画成卡片（有页面时）或一条小字记录（只有一行字）。卡片的 `ui` / `structuredContent`
//!    和工具结果的 `display` 同一个形状，聊天卡片用同一个组件。
//! 2. 给她的那句（带了 `tell_her` 才有，ADR 061：卡片的 `summary` 进她的上下文）：来源 [`SOURCE`] 的用户消息（[`card_note`]），
//!    说法照自动化跑完的消息（“系统消息，不是玩家说的话”）；摘要里可能有别人起的名字，按数据附上（模型按不可信数据看，原则 9）。
//!    界面不显示它。
//!
//! **同一个 key 再放一次就是更新**（[`decide`]）：内容一样什么都不做；变了就改那条 Notice 的 `push`（原地，位置不动），
//! 这次带了 `tell_her` 就再追加一条给她的。**发给模型的部分只追加；Notice 里的数据可以改**：Notice 不发给模型，改它不动
//! 发给模型的前缀（测试：更新前后 DeepSeek 请求体前面的每一条逐字节不变）。带 `alert` 的更新挪到对话最后（[`apply_move`]）。
//!
//! 宿主记住每个 `来源:key` 最后一次的内容（[`content_hash`]）和它在哪段对话（[`Record`]，最近 [`REMEMBER`] 个，只在内存里）；
//! Kotone 重启以后去对话里找（[`find`] + [`Record::of`]）。旧的自动卡片（rc.9 写在 Notice 的 `card` 里）也认得：当作发过、
//! 不再改它（读旧，原则 19）。以前推送写的记录（带 `voice` / `said` 的一行）照样读得回来、照样画。
//!
//! 桌面端（`apps/desktop/src-tauri/src/companion/agent/cards.rs`、`when_free.rs`）管存盘、界面事件、悬浮窗。

use kotone_ai::agent::{Attachment, Message};
use serde_json::Value;

// 卡片落进会话的纯逻辑（同一个 key 原地更新、带提醒的挪到最后、她忙时排着）和卡片的样子在地基的输出
// （ADR 061 第 5 期、ADR 068 收尾，`kotone_core::output::card`）。
pub use kotone_core::output::card::{
    apply_move, apply_replace, card_id, content_hash, decide, find, id, shown_title, Decision,
    Post, Record, MAX_FAILURES, REMEMBER, SOURCE,
};

/// 记住的卡片和“排着”的消息（[`kotone_core::output::card::Desk`]，对话里的消息是 [`Message`]）。
pub type Desk = kotone_core::output::card::Desk<Message>;
/// 等这一轮结束再记进对话的一组消息（[`kotone_core::output::card::Held`]）。
pub type Held = kotone_core::output::card::Held<Message>;

/// 卡片那条（只给界面）。`record` 是 [`Post::record`] 写的；`at_ms` 是它在对话里那个位置的时间：第一次放的时间，原地更新时
/// 不变（聊天里的位置和标识跟着它）；挪到最后（[`Decision::Move`]）时是挪的那一刻。
pub fn notice(plugin_name: &str, record: Value, at_ms: u64) -> Message {
    Message::Notice {
        // 旧版本只认得 text：看到的是这一行（存盘的，说法照以前，一个字都不改）
        text: format!("{plugin_name} 推送：{}", shown_title(&record)),
        at_ms,
        compaction: None,
        usage: None,
        recap: None,
        card: None,
        push: Some(record),
    }
}

/// 给她的那句（带了 `tell_her` 才有；不叫模型，她之后在对话里看得到）：说法照自动化跑完的消息（“系统消息，不是玩家说的话”），
/// 摘要按数据附上（可能有从游戏事件填进来的、别人起的名字）。`in_text` 是正文里的称呼（“自动化 · 名字”；外部 Agent 只写
/// “外部 Agent”——名字是它自报的），`source` 是附件的标签（“自动化 · 名字”“外部 Agent · 名字”）。
pub fn card_note(in_text: &str, source: &str, summary: &str, at_ms: u64) -> Message {
    Message::User {
        text: format!(
            "（系统消息，不是玩家说的话：{in_text} 放了一张卡片，玩家在聊天里看得到；摘要见附件。）"
        ),
        attachments: vec![Attachment::Data {
            label: source.to_string(),
            text: summary.to_string(),
        }],
        source: SOURCE.into(),
        at_ms,
        context: String::new(),
    }
}

/// 卡片那条里的记录（Notice 的 `push`；不是卡片时 None；旧的自动卡片也是 None，见 [`legacy_card_of`]）。
pub fn record_of(message: &Message) -> Option<&Value> {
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
    use kotone_core::output::card::{Cell, Line, Page, Tone};
    use serde_json::json;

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

    /// 英雄联盟带的自动化放的“开局战绩”那样的卡片（有页面、有摘要、告诉她）。
    fn opening() -> Post {
        Post {
            trigger: "opening".into(),
            title: "开局战绩".into(),
            key: "opening:42".into(),
            page: Some(Page {
                title: "开局战绩".into(),
                uri: "ui://kotone/lol/match".into(),
                params: Value::Null,
                data: json!({"players": [{"name": "晚安玛卡巴卡", "games": 20, "wins": 6}]}),
            }),
            summary: "开局战绩（海斗）。对面寒冰近 20 局 6 胜 14 负、场均死 13 次。".into(),
            tell_her: true,
            ..Post::default()
        }
    }

    fn record(post: &Post) -> Value {
        post.record("lol", "英雄联盟")
    }

    /// 给她的那句（说是“英雄联盟 · 开局战绩”放的）。
    fn note(summary: &str, at_ms: u64) -> Message {
        card_note("英雄联盟 · 开局战绩", "英雄联盟 · 开局战绩", summary, at_ms)
    }

    /// ADR 066 第 1 期：带页面的卡片记录带卡片的一句摘要（悬浮窗、游戏里显示它）；没有就不写。只改摘要也算变了（指纹变了：
    /// 同一个 key 再放一次会原地更新，悬浮窗里的摘要不会过时）。
    #[test]
    fn the_record_carries_the_summary_and_a_new_summary_changes_the_hash() {
        let with = record(&opening());
        assert_eq!(
            with["summary"],
            "开局战绩（海斗）。对面寒冰近 20 局 6 胜 14 负、场均死 13 次。"
        );
        let mut other = opening();
        other.summary = "  换了一句  ".into();
        let changed = record(&other);
        assert_eq!(changed["summary"], "换了一句");
        assert_ne!(content_hash(&with), content_hash(&changed));
        let mut same = opening();
        same.summary = format!("  {}  ", opening().summary);
        assert_eq!(
            content_hash(&with),
            content_hash(&record(&same)),
            "前后的空白不算"
        );
        // 同一个 key 只改了摘要：原地更新，不是“没变”
        let previous = Record {
            conversation: "c-1".into(),
            at_ms: 1,
            hash: content_hash(&with),
            legacy: false,
        };
        assert!(matches!(
            decide(Some(previous), content_hash(&changed), false),
            Decision::Update(_)
        ));
        other.summary = "  ".into();
        assert!(record(&other).get("summary").is_none());
        // 没有页面（只有一行）的：不写摘要，记录和以前一样
        let mut line_only = opening();
        line_only.page = None;
        assert!(record(&line_only).get("summary").is_none());
    }

    /// 新放一张：卡片那条 + 给她的那句（带 tell_her 才有）。
    fn posted(post: &Post, at_ms: u64) -> Vec<Message> {
        let mut out = vec![notice("英雄联盟", record(post), at_ms)];
        if let Some(summary) = post.for_her() {
            out.push(note(summary, at_ms));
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

    /// 放卡片本身一次模型都不调；下一轮（玩家开口）时那句话在模型看到的历史里，卡片的数据不在。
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
            "放卡片不调用模型（不花钱）"
        );

        player_turn(&model, &mut history, "对面谁最菜").await;
        let requests = model.requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let seen = &requests[1].messages;
        // 模型看到：之前的一问一答、给她的那句（按数据附上）、玩家这句；看不到卡片本身（Notice）和页面数据
        assert!(seen.iter().all(|m| !matches!(m, Message::Notice { .. })));
        let note = seen
            .iter()
            .find(|m| matches!(m, Message::User { source, .. } if source == SOURCE))
            .expect("给她的那句在历史里");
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
        let note = rest.find("开局战绩").expect("给她的那句");
        let player = rest.find("对面谁最菜").expect("玩家这句");
        assert!(note < player, "给她的那句在玩家这句前面：{rest}");
        // 系统提示（第一条）也没变
        assert!(after[0].contains("你是琴音"));
    }

    /// ADR 043 D5：原地更新卡片（改 Notice 的 push）以后，发给模型的请求体前面的每一条逐字节不变；更新带的那句话
    /// 追加在末尾。没带 tell_her 的更新，模型那边一个字节都不多。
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
            .position(|m| card_id(m).as_deref() == Some("lol:opening:42"))
            .unwrap();
        let length = history.len();

        // 同一个 key、内容变了，没带 tell_her：原地改
        let mut changed = opening();
        changed.page.as_mut().unwrap().data =
            json!({"players": [{"name": "晚安玛卡巴卡", "games": 20, "wins": 7}]});
        changed.tell_her = false;
        let updated = notice("英雄联盟", record(&changed), 1_000);
        apply_replace(&mut history, &updated);
        assert_eq!(history.len(), length, "原地改，不多一条");
        assert_eq!(history[position], updated, "位置不动");
        assert_eq!(
            deepseek_messages(&history),
            before,
            "没带 tell_her 的更新：发给模型的一个字节都不变"
        );

        // 再更新一次，带 tell_her：追加一条给她的，前面的不变
        history.push(note("选人结束：对面换了打野。", 2_000));
        player_turn(&model, &mut history, "那现在呢").await;
        let after = deepseek_messages(&history);
        assert_eq!(&after[..before.len()], &before[..], "前缀一个字节都不变");
        let rest = after[before.len()..].join("\n");
        assert!(
            rest.contains("放了一张卡片") && rest.contains("对面换了打野"),
            "{rest}"
        );
        assert!(
            !serde_json::to_string(&model.requests.lock().unwrap().last().unwrap().messages)
                .unwrap()
                .contains("\"wins\":7")
        );
    }

    /// 一张卡片（开局战绩的样子），换了 key 和页面数据；不告诉她。
    fn variant(key: &str, data: Value) -> Post {
        let mut post = opening();
        post.key = key.into();
        post.page.as_mut().unwrap().data = data;
        post.tell_her = false;
        post
    }

    fn notice_of(post: &Post, at_ms: u64) -> Message {
        notice("英雄联盟", record(post), at_ms)
    }

    /// D5 修订：带 alert 的更新挪到最后——原来那条和跟着它的那句从原处拿掉，新的接在末尾，同一个标识只有一条；这次没带
    /// 那句就把原来那句挪过来（时间换成新的），带了就换成这次的（一组只留一句）；原地更新时单独追加的那句不算跟着它，
    /// 留在原处；找不到原来那条也照样接上。
    #[test]
    fn an_alert_update_moves_the_card_to_the_end_with_its_note() {
        let mut history = vec![Message::user("在吗")];
        history.extend(posted(&opening(), 1_000));
        // 原地更新时单独追加的一句（时间和卡片那条不一样）、别的卡片、玩家后来说的
        history.push(note("选人结束", 1_600));
        history.push(notice_of(&variant("summary:42", json!({})), 1_700));
        history.push(Message::user("对面谁最菜"));

        let moved = notice_of(&variant("opening:42", json!({"wins": 7})), 2_000);
        assert!(apply_move(&mut history, std::slice::from_ref(&moved)));
        assert_eq!(history.len(), 6, "挪了，不多也不少");
        assert_eq!(
            history
                .iter()
                .filter(|m| card_id(*m).as_deref() == Some("lol:opening:42"))
                .count(),
            1,
            "只有一条"
        );
        assert_eq!(history[4], moved, "在最后（跟着它的那句前面）");
        let Message::User {
            text,
            source,
            at_ms,
            attachments,
            ..
        } = &history[5]
        else {
            panic!("跟着它的那句挪过来了")
        };
        assert_eq!((source.as_str(), *at_ms), (SOURCE, 2_000), "时间换成新的");
        assert!(text.contains("放了一张卡片"), "{text}");
        assert!(
            matches!(&attachments[..], [Attachment::Data { text, .. }] if text.contains("寒冰")),
            "是原来跟着它的那句"
        );
        assert!(
            matches!(&history[1], Message::User { at_ms: 1_600, .. }),
            "原地更新时单独追加的那句留在原处"
        );
        assert_eq!(card_id(&history[2]).as_deref(), Some("lol:summary:42"));

        // 再挪一次，这次带了那句：换成这次的，原来那句不要了
        let again = [
            notice_of(&variant("opening:42", json!({"wins": 8})), 3_000),
            note("第二次阵亡", 3_000),
        ];
        assert!(apply_move(&mut history, &again));
        assert_eq!(history.len(), 6);
        assert_eq!(&history[4..], &again[..]);

        // 找不到原来那条：照样接上
        let mut empty = vec![Message::user("在吗")];
        assert!(!apply_move(&mut empty, &again));
        assert_eq!(&empty[1..], &again[..]);
    }

    /// D5 修订：挪动不告诉她的卡片（阵亡时对面的装备），发给模型的一个字节都不变；告诉她的挪了，她下一轮看到的是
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
            "不告诉她的挪动：发给模型的一个字节都不变"
        );

        // 告诉她的（开局战绩）挪了：原来那句跟着拿掉，换成这次的
        history.extend(posted(&opening(), 3_000));
        player_turn(&model, &mut history, "开局怎么样").await;
        let unit = [
            notice_of(&variant("opening:42", json!({"wins": 7})), 4_000),
            note("对面换了打野。", 4_000),
        ];
        apply_move(&mut history, &unit);
        player_turn(&model, &mut history, "那现在呢").await;
        let requests = model.requests.lock().unwrap();
        let seen = &requests.last().unwrap().messages;
        let notes = seen
            .iter()
            .filter(|m| matches!(m, Message::User { source, .. } if source == SOURCE))
            .count();
        assert_eq!(notes, 1, "同一张卡片给她的那句只有一句");
        assert!(
            matches!(&seen[seen.len() - 2], Message::User { source, .. } if source == SOURCE),
            "最新的那句在最后（玩家这句前面）"
        );
        let wire = serde_json::to_string(seen).unwrap();
        assert!(wire.contains("对面换了打野") && !wire.contains("场均死 13 次"));
    }

    /// Kotone 重启以后：从对话里找到上一次那条，带 alert 的照样挪到最后；再重启一次，认得挪过的那条（时间是挪的那一刻）。
    #[test]
    fn after_a_restart_an_alert_update_still_moves_the_card() {
        let mut history = posted(&opening(), 1_000);
        history.push(Message::user("后来的"));
        let found = Record::of("c-1", find(&history, "lol:opening:42").unwrap()).unwrap();
        let rec = record(&variant("opening:42", json!({"wins": 7})));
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

    /// 带 alert 的更新来的时候记不了（那段对话在跑）：排着。还没记进对话的新卡片从它那一组里拿掉、排到最后（照旧追加，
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
            card_id(&desk.held()[0].messages[0]).as_deref(),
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
            note("第三次", 4_000),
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
    async fn while_busy_the_card_waits_until_the_turn_ends() {
        let model = Counting::default();
        let mut history = Vec::new();
        let mut desk = Desk::default();
        desk.hold("c-1", posted(&opening(), 1_000));
        assert!(desk.has_held());
        assert_eq!(desk.held_cards("c-1").len(), 1, "卡片照样给界面显示");
        assert!(desk.held_cards("c-2").is_empty());
        player_turn(&model, &mut history, "在吗").await;
        assert!(
            history.iter().all(|m| record_of(m).is_none()),
            "这一轮里没有插进卡片"
        );
        let held = desk.take();
        assert_eq!(held.len(), 1);
        assert!(!desk.has_held());
        let answered = history.len();
        history.extend(held[0].messages.clone());
        assert!(matches!(history[answered - 1], Message::Assistant { .. }));
        assert!(record_of(&history[answered]).is_some());
        assert!(matches!(&history[answered + 1], Message::User { source, .. } if source == SOURCE));
        assert_eq!(
            model.requests.lock().unwrap().len(),
            1,
            "没有为卡片多叫一次模型"
        );
    }

    /// 同一个 key：内容一样什么都不做，变了更新上一次那条（带 alert 的挪到最后）；不同来源、不同 key 是新的；旧的自动卡片
    /// 当作发过。
    #[test]
    fn the_same_key_again_is_an_update_or_nothing() {
        let first = record(&opening());
        let hash = content_hash(&first);
        assert_eq!(decide(None, hash, false), Decision::Post);
        assert_eq!(
            decide(None, hash, true),
            Decision::Post,
            "第一次放不管 alert"
        );
        let mut desk = Desk::default();
        let rec = Record {
            conversation: "c-1".into(),
            at_ms: 1_000,
            hash,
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
        // 来源名、以前推送说的哪句、更新时间不算内容
        let mut renamed = opening().record("lol", "LoL");
        renamed["said"] = json!("x");
        renamed["updatedAtMs"] = json!(5);
        assert_eq!(content_hash(&renamed), hash);
        // 页面数据变了：更新
        let mut changed = opening();
        changed.page.as_mut().unwrap().data = json!({"players": []});
        let changed = record(&changed);
        assert_eq!(
            decide(
                desk.record("lol:opening:42").cloned(),
                content_hash(&changed),
                false
            ),
            Decision::Update(rec.clone())
        );
        // 带 alert（要提醒玩家）：挪到最后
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

    /// Kotone 重启（内存里的记录空了）：去对话里找——新的卡片、旧的自动卡片都认得；下一局、别的来源不算。
    #[test]
    fn after_a_restart_the_conversation_tells_what_was_posted() {
        let history = posted(&opening(), 1_000);
        let found = find(&history, "lol:opening:42").expect("对话里有这一条");
        let rec = Record::of("c-1", found).unwrap();
        assert_eq!(rec.at_ms, 1_000);
        assert!(!rec.legacy);
        assert_eq!(rec.hash, content_hash(record_of(found).unwrap()));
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
        assert_eq!(card_id(&old).as_deref(), Some("lol:opening:42"));
        assert!(Record::of("c-1", &old).unwrap().legacy);
        assert!(legacy_card_of(&old).is_some() && record_of(&old).is_none());
        // rc.9 的存盘格式（没有 push 字段）读得进来
        let rc9: Message = serde_json::from_str(
            r#"{"role":"notice","text":"英雄联盟 发来一张卡片：开局战绩","atMs":7,"card":{"plugin":"lol","key":"opening:42"}}"#,
        )
        .unwrap();
        assert_eq!(card_id(&rc9).as_deref(), Some("lol:opening:42"));
    }

    /// 还排着的卡片更新了：直接换掉排着的那条（最新的为准）；已经记进对话、那段对话在跑：排一个“原地更新”，
    /// 同一条只留最新的；界面重新读对话时这些都拿得到。
    #[test]
    fn updates_replace_what_is_held() {
        let mut desk = Desk::default();
        desk.hold("c-1", posted(&opening(), 1_000));
        let mut changed = opening();
        changed.page.as_mut().unwrap().data = json!({"players": []});
        let updated = notice("英雄联盟", record(&changed), 1_000);
        assert!(desk.update_held(&updated), "排着的那条直接换掉");
        assert_eq!(desk.held().len(), 1);
        assert_eq!(desk.held()[0].messages[0], updated);
        assert!(!desk.held()[0].replace);
        assert_eq!(desk.held()[0].messages.len(), 2, "给她的那句还在");

        // 另一条已经记进对话，那段对话在跑：排一个原地更新
        let mut summary = opening();
        summary.key = "summary:42".into();
        let s1 = notice("英雄联盟", record(&summary), 2_000);
        assert!(!desk.update_held(&s1), "没排着");
        desk.hold_replace("c-1", s1);
        summary.page.as_mut().unwrap().title = "这局总结".into();
        let s2 = notice("英雄联盟", record(&summary), 2_000);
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

    /// 排着的存盘读回来（下次启动接着记），里面的卡片记上；新压进来的排在后面。记进对话连着失败几次就放弃。
    #[test]
    fn held_cards_survive_a_restart_and_give_up_after_repeated_failures() {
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
            .expect("排着的卡片记上了");
        assert_eq!(rec.conversation, "c-1");
        let held = restarted.take();
        let keys: Vec<&str> = held
            .iter()
            .map(|h| record_of(&h.messages[0]).unwrap()["key"].as_str().unwrap())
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
        // 一行字（三选一那样分几格的）
        let offer = Post {
            trigger: "lol.augment-pick".into(),
            title: "海克斯三选一".into(),
            key: "pick:1".into(),
            line: Some(Line {
                cells: vec![
                    Cell {
                        text: "首选".into(),
                        tone: Some(Tone::Good),
                    },
                    Cell {
                        text: "可刷新".into(),
                        tone: Some(Tone::Bad),
                    },
                ],
            }),
            ..Post::default()
        }
        .shaped();
        let rec = record(&offer);
        assert_eq!(rec["trigger"], "lol.augment-pick");
        assert_eq!(rec["title"], "海克斯三选一");
        assert_eq!(rec["line"]["cells"][0]["tone"], "good");
        assert!(rec.get("card").is_none() && rec.get("voice").is_none());
        assert_eq!(shown_title(&rec), "海克斯三选一");
        let m = notice("英雄联盟", rec, 5);
        let Message::Notice { text, .. } = &m else {
            unreachable!()
        };
        assert_eq!(text, "英雄联盟 推送：海克斯三选一", "存盘的 text 照以前");
        assert_eq!(card_id(&m).as_deref(), Some("lol:pick:1"));
        // 以前推送写的一行 + 语音（旧对话里有）：照样认得，说法算进内容
        let old = json!({"plugin": "lol", "pluginName": "英雄联盟", "trigger": "augment-pick", "title": "海克斯三选一",
            "key": "pick:1", "line": {"cells": [{"text": "首选", "tone": "good"}]}, "voice": ["左边那个", "选左边"], "said": "选左边"});
        let mut other_voice = old.clone();
        other_voice["voice"] = json!(["右边那个"]);
        assert_ne!(content_hash(&old), content_hash(&other_voice));
        let old_line: Line = serde_json::from_value(old["line"].clone()).unwrap();
        assert_eq!(old_line.cells[0].tone, Some(Tone::Good));

        // 卡片：和工具结果的 display 同一个形状；给她的那句截到 160 字
        let card = Post {
            page: Some(Page {
                params: json!({"gameId": 42}),
                ..opening().page.unwrap()
            }),
            ..opening()
        };
        let rec = record(&card);
        assert_eq!(rec["card"]["ui"]["uri"], "ui://kotone/lol/match");
        assert_eq!(rec["card"]["ui"]["params"]["gameId"], 42);
        assert_eq!(rec["card"]["structuredContent"]["players"][0]["wins"], 6);
        assert!(rec.get("line").is_none() && rec.get("voice").is_none());
        let long = Post {
            summary: "长".repeat(400),
            ..opening()
        }
        .shaped();
        assert_eq!(long.for_her().unwrap().chars().count(), Post::SUMMARY_MAX);
        // 存盘格式：旧版本读得懂（Notice 多一个字段，User 是普通的用户消息）
        let m = notice("英雄联盟", rec, 5);
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(json["role"], "notice");
        assert!(json["push"].is_object() && json.get("card").is_none());
        let back: Message = serde_json::from_value(json).unwrap();
        assert_eq!(back, m);
    }

    /// 第 9b 期（ADR 068 收尾删推送）：存盘格式一个字节都不变。夹具是改之前的代码（插件推送那一套，
    /// 2026-12-05 当场生成）写出来的一段对话：插件推送的卡片（带摘要、给她的那句）、带语音的一行、rc.9 的自动卡片、自动化的
    /// 一行、插件带的自动化的页面卡片（更新过）、配置改动的回执（撤销过）。读进来再写出去逐字节一样；现在的代码照同样的内容
    /// 写出来的卡片那条（`Post::record` + 宿主加的 `receipt` / `updatedAtMs`）和夹具里的也逐字节一样。
    #[test]
    fn old_conversations_round_trip_byte_for_byte() {
        use kotone_ai::agent::store::Conversation;
        let fixture = include_str!("../tests/fixtures/conversation-with-cards.json").trim_end();
        let conversation: Conversation = serde_json::from_str(fixture).unwrap();
        assert_eq!(serde_json::to_string(&conversation).unwrap(), fixture);
        let messages = &conversation.messages;
        assert_eq!(messages.len(), 10);
        let stored = |i: usize| serde_json::to_string(&messages[i]).unwrap();

        // 插件推送那样的页面卡片（现在只有自带的自动化放，卡片那条一样）
        let opening = Post {
            trigger: "opening".into(),
            title: "开局战绩".into(),
            key: "opening:42".into(),
            page: Some(Page {
                title: "开局战绩".into(),
                uri: "ui://kotone/lol/match".into(),
                params: json!({"gameId": 42}),
                data: json!({"players": [{"name": "晚安玛卡巴卡", "games": 20, "wins": 6}]}),
            }),
            summary: "开局战绩（海斗）。对面寒冰近 20 局 6 胜 14 负。".into(),
            tell_her: true,
            ..Post::default()
        }
        .shaped();
        let now = notice("英雄联盟", opening.record("lol", "英雄联盟"), 2_000);
        assert_eq!(serde_json::to_string(&now).unwrap(), stored(2));
        assert_eq!(
            Record::of("c-old", &messages[2]).unwrap().hash,
            content_hash(record_of(&now).unwrap())
        );
        // 以前推送的一行 + 语音：读得回来，认得是哪一张
        assert_eq!(record_of(&messages[4]).unwrap()["said"], "中间那个");
        assert!(std::ptr::eq(
            find(messages, "lol:pick:1").unwrap(),
            &messages[4]
        ));
        // rc.9 的自动卡片
        assert!(Record::of("c-old", &messages[5]).unwrap().legacy);
        // 自动化的一行
        let line = Post {
            trigger: "a-1".into(),
            title: "提醒买眼".into(),
            key: "run-7-2".into(),
            line: Some(Line::sentence("记得买真眼")),
            summary: "记得买真眼".into(),
            tell_her: true,
            ..Post::default()
        }
        .shaped();
        let now = notice(
            "自动化 · 提醒买眼",
            line.record("automation", "自动化 · 提醒买眼"),
            4_000,
        );
        assert_eq!(serde_json::to_string(&now).unwrap(), stored(6));
        // 插件带的自动化放的页面卡片（带页面的不写一行字），更新过
        let page = Post {
            trigger: "lol.enemy-build".into(),
            title: "我阵亡时看对面装备".into(),
            key: "lol.enemy-build:death:42".into(),
            page: Some(Page {
                title: "我阵亡时看对面装备".into(),
                uri: "ui://lol/enemy-build".into(),
                params: Value::Null,
                data: json!({"kind": "enemy-build", "key": "death:42"}),
            }),
            summary: "对面亚索出了无尽".into(),
            ..Post::default()
        }
        .shaped();
        let mut rec = page.record("lol", "英雄联盟 · 我阵亡时看对面装备");
        rec["updatedAtMs"] = json!(5_500);
        let now = notice("英雄联盟 · 我阵亡时看对面装备", rec, 5_000);
        assert_eq!(serde_json::to_string(&now).unwrap(), stored(7));
        // 配置改动的回执（撤销过）
        let receipt = Post {
            trigger: "config".into(),
            title: "设置改动".into(),
            key: "cfg-1".into(),
            line: Some(Line::sentence(
                "已撤销：把低紧急度提醒合并等待 300 → 800 毫秒",
            )),
            ..Post::default()
        }
        .shaped();
        let mut rec = receipt.record("config", "设置改动");
        rec["receipt"] = record_of(&messages[8]).unwrap()["receipt"].clone();
        rec["updatedAtMs"] = json!(6_500);
        let now = notice("设置改动", rec, 6_000);
        assert_eq!(serde_json::to_string(&now).unwrap(), stored(8));
    }
}
