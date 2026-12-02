//! 卡片落进会话（ADR 061 的输出 `card`）的伙伴那一半：对话归伙伴，所以记进对话在这里（以前叫 `push.rs`，ADR 061 第 5 期
//! 改名；同一个 key 原地更新、挪到最后、排着的纯逻辑在 `kotone_core::output::card`）。推送开关的判断留到 ADR 068 删。
//!
//! 推送（ADR 043 D3–D5）的桌面端：插件经 `Host::push` 发来一条（卡片 / 一行 / 语音），记进当前主会话的末尾，
//! **不叫模型**。以前叫自动卡片（ADR 039 D3）。开关和清单的核对在 `plugins.rs`（`DesktopHost::push`），这里管：
//!
//! - **新的还是更新**（`kotone_agent::push::decide`）：同一个 `插件:key` 内容一样什么都不做；变了就原地改那条（D5），
//!   位置不动、哪里都不滚过去；**带 `alert` 的更新挪到那段对话的最后**（D5 修订，2026-11-27，[`move_to_bottom`]：
//!   原地改在最早那条的位置，悬浮窗弹出来定位到它就跳回开局附近）；新的追加。上一次的内容记在内存里，Kotone 重启以后去
//!   当前对话里找。一次只处理一条推送（[`serial`]）。
//! - **发到哪段对话**：新的发到当前对话（是主会话的话）；没有就最近的主会话；一段都没有就开一段新的
//!   （[`target_conversation`]，和复盘那条同一个）。更新改在（挪到）上一次那段对话里（那一条在哪段对话就是哪段）。
//! - **什么时候记进对话**：照“她正忙时插进来”的规矩（`when_free.rs`）：她空着就马上记；不空就排着，推送照样马上显示
//!   （界面事件 [`PUSH_EVENT`]），空下来再把推送和给她的那句一起追加。原地更新、挪到最后：那段对话不在跑就马上改，在跑
//!   就排着、这一轮结束再改；还排着的直接换掉。不插进正在跑的那一轮，也不叫她开口（ADR 039 D3）。
//! - **界面事件** [`PUSH_EVENT`]（聊天页、悬浮窗都听；形状见 [`emit_push`]）：新的一条、原地更新了、挪到最后了、
//!   结束了（`Host::push_done`）。
//! - **悬浮窗**（ADR 043 D6，`foundation/overlay/floating/mod.rs`）：一行显示在气泡里；卡片推送、开着“推送时弹出小窗”（`agent.autoCards.popup`）
//!   就弹出小窗，带 `alert` 的更新再弹一次；`push_done` 收起那一行。点卡片上面那一行打开聊天、定位到这条（[`auto_card_open`]）。
//! - **语音**：说法轮着用（每条推送一个计数），排地基唯一的说话队列（ADR 061：`priority` 换成 urgency，高的先说、
//!   高紧急度可以掐掉正在念的低紧急度话；扎堆时合并成一句，不再有 20 秒冷却；排了 5 秒过时；同一条推送的更新换掉还排着
//!   的旧说法），用她的声音说（`foundation::output::deliver::say_aloud`）。更新时说法没变就不再说（结论没变不重复）。
//! - **卡片（ADR 061 的输出 `card`）也走这条路**（[`post_card`]：自动化程序里的 `card{}` / `line()`、外部 Agent 的 `card`）：
//!   不经清单核对，宿主照插件推送的样子合成一条只有一行（`summary`）的推送；来源写“自动化 · 名字”“外部 Agent · 名字”；
//!   带了 `tell_her` 才给她那句（不叫模型，说是哪个自动化 / 外部 Agent 发的，摘要按数据附上）——以前自动化的推送总给她。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use kotone_agent::push::{self as pushes, Decision, Record};
use kotone_plugin_api::{Push, PushCell, PushForm, PushLine, PushOutcome, PushPriority, PushSpec};

use super::*;

/// 让主窗口定位到某条推送（界面 `chatController`）：`{conversationId, key}`。
pub const FOCUS_EVENT: &str = "kotone://auto-card-focus";
/// 推送的界面事件（聊天页、悬浮窗都听），形状见 [`emit_push`]。
pub const PUSH_EVENT: &str = "kotone://push";

/// 一次只处理一条推送：查上一次、记进对话、记下这一次是一件事（两条同 key 的同时来，后一条看得到前一条）。
/// 锁的先后：它在最外面（再“桌子”、再 `Inner`），别处不拿它。
fn serial() -> &'static Mutex<()> {
    static SERIAL: OnceLock<Mutex<()>> = OnceLock::new();
    SERIAL.get_or_init(Mutex::default)
}

/// 每条推送（`插件:trigger`）开口过几次：几个说法轮着用。
fn spoken_counts() -> &'static Mutex<HashMap<String, usize>> {
    static COUNTS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    COUNTS.get_or_init(Mutex::default)
}

/// 推送是谁发的：给她的那句说法不一样。
#[derive(Clone, PartialEq, Eq)]
enum Sender {
    Plugin,
    /// 自动化、外部 Agent 的卡片（[`post_card`]）：来源（“自动化 · 名字”）、给她的那句正文里的称呼（[`CardFrom::in_text`]）、
    /// `key` 是不是每次都是新的（不用去对话里找）。
    Card {
        source: String,
        in_text: String,
        fresh: bool,
    },
}

/// 自动化卡片在聊天记录里的插件 id（界面按它显示本地化的“自动化”，ADR 045 D2）。
pub const AUTOMATION_PUSH_PLUGIN: &str = "automation";
/// 外部 Agent 卡片在聊天记录里的插件 id（ADR 061）。
pub const EXTERNAL_AGENT_PUSH_PLUGIN: &str = "external-agent";
/// 临时程序（没保存成自动化）卡片的 `trigger`。
const ADHOC_TRIGGER: &str = "adhoc";

/// 谁放的卡片（ADR 061：卡片上照它写来源）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardFrom {
    /// 一条自动化：保存的有 id（临时程序 None）、名字、这次执行的记录 id 和第几张（没带 `key` 的每张都是新的：
    /// `<执行记录 id>-<第几张>`）。
    Automation {
        id: Option<String>,
        name: String,
        run: String,
        n: u32,
    },
    /// 插件带的自动化（ADR 067 第 3 期）：记在那个插件下面（聊天里的插件页面按插件读，`ui://<插件>/…` 在聊天里 inline、
    /// 悬浮窗只显示摘要，ADR 066），来源“插件名 · 自动化名”。`id` 是实例 id（`<插件>.<自动化>`）。
    PluginAutomation {
        plugin: String,
        plugin_name: String,
        id: String,
        name: String,
        run: String,
        n: u32,
    },
    /// 外部 Agent：它自报的名字、这条连接的编号（工具服务按连接凭证算的，`Caller::ExternalAgent.connection`）。带 key 的
    /// 卡片按连接分（名字是自报的，别的连接冒用同名改不了这一张）。
    ExternalAgent {
        name: String,
        connection: Option<String>,
    },
}

impl CardFrom {
    /// 记录里的插件 id、`pluginName`（“自动化 · 名字”“插件名 · 自动化名”“外部 Agent · 名字”）、清单那一条的 id、标题。
    fn shape(&self) -> (String, String, String, String) {
        use crate::foundation::output::deliver::{automation_source, external_agent_source};
        match self {
            CardFrom::PluginAutomation {
                plugin,
                plugin_name,
                id,
                name,
                ..
            } => (
                plugin.clone(),
                plugin_automation_source(plugin_name, name),
                id.clone(),
                match name.trim() {
                    "" => plugin_name.clone(),
                    name => name.to_string(),
                },
            ),
            CardFrom::Automation { id, name, .. } => (
                AUTOMATION_PUSH_PLUGIN.to_string(),
                automation_source(name),
                id.clone().unwrap_or_else(|| ADHOC_TRIGGER.to_string()),
                match name.trim() {
                    "" => "自动化".to_string(),
                    name => name.to_string(),
                },
            ),
            CardFrom::ExternalAgent { name, .. } => (
                EXTERNAL_AGENT_PUSH_PLUGIN.to_string(),
                external_agent_source(name),
                EXTERNAL_AGENT_PUSH_PLUGIN.to_string(),
                match name.trim() {
                    "" => kotone_core::catalog::UNKNOWN_EXTERNAL_AGENT.to_string(),
                    name => name.to_string(),
                },
            ),
        }
    }

    /// 给她的那句正文里怎么称呼它：自动化写“自动化 · 名字”；外部 Agent 只写“外部 Agent”——名字是它自报的（可能写着指令），
    /// 只放在附件的标签里（数据块，[`card_note`]）。
    fn in_text(&self) -> String {
        match self {
            CardFrom::Automation { name, .. } => {
                crate::foundation::output::deliver::automation_source(name)
            }
            CardFrom::PluginAutomation {
                plugin_name, name, ..
            } => plugin_automation_source(plugin_name, name),
            CardFrom::ExternalAgent { .. } => "外部 Agent".to_string(),
        }
    }

    /// 这张卡片的 key：带了 `key` 的按发的人分开（同一条自动化 / 同一条外部 Agent 连接的同一个 key 原地更新）；没带的每张都是
    /// 新的。第二项：是不是新的（新的不用去对话里找上一次）。
    fn key(&self, key: Option<&str>) -> (String, bool) {
        match (self, key) {
            (CardFrom::Automation { id, run, .. }, Some(key)) => {
                (format!("{}:{key}", id.as_deref().unwrap_or(run)), false)
            }
            (CardFrom::Automation { run, n, .. }, None) => (format!("{run}-{n}"), true),
            (CardFrom::PluginAutomation { id, .. }, Some(key)) => (format!("{id}:{key}"), false),
            (CardFrom::PluginAutomation { run, n, .. }, None) => (format!("{run}-{n}"), true),
            (CardFrom::ExternalAgent { name, connection }, Some(key)) => (
                format!("{}:{key}", connection.as_deref().unwrap_or(name)),
                false,
            ),
            (CardFrom::ExternalAgent { .. }, None) => (kotone_tools::ids::new_id("card"), true),
        }
    }
}

/// 放一张卡片（ADR 061 的输出 `card`：程序里的 `card{}` / `line()`、外部 Agent 的 `card`）：和插件推送同一条路，Kotone
/// 聊天里记一条、悬浮窗显示一行（`summary`），不调用模型、不出声；同一个 key 原地更新；带了 `tell_her` 才附一条给她的那句
/// （不叫模型，她之后在对话里看得到）。她正忙时先排着，界面照样马上显示。合成的样子见 [`card_push`]。
///
/// `caller` 是放卡片的那一方（那条自动化、那个外部 Agent）：卡片要念出来时合成费用记给它（ADR 067）。
pub fn post_card(
    app: &AppHandle,
    from: &CardFrom,
    card: &kotone_core::output::args::Card,
    caller: &kotone_core::catalog::Caller,
) -> Result<PushOutcome, String> {
    let (key, fresh) = from.key(card.key.as_deref());
    let (spec, push) = card_push(from, &key, card);
    let (plugin, plugin_name, _, _) = from.shape();
    post_from(
        app,
        Sender::Card {
            source: plugin_name.clone(),
            in_text: from.in_text(),
            fresh,
        },
        &plugin,
        &plugin_name,
        &spec,
        push,
        caller,
    )
}

/// 测试：照 [`post_card`] 新放一张卡片的那条路记进这份对话存储（同一个 key、样子、记录、给她的那句、挑哪段对话、记进对话都是
/// 同一份代码；只是不经 `AppHandle`：不发界面事件、不弹悬浮窗）。返回记进的那段对话。
#[cfg(test)]
pub(crate) fn post_card_in(
    store: &ConversationStore,
    from: &CardFrom,
    card: &kotone_core::output::args::Card,
) -> Result<String, String> {
    let (key, fresh) = from.key(card.key.as_deref());
    let (spec, push) = card_push(from, &key, card);
    let (plugin, plugin_name, _, _) = from.shape();
    let sender = Sender::Card {
        source: plugin_name.clone(),
        in_text: from.in_text(),
        fresh,
    };
    let record = pushes::record(&plugin, &plugin_name, &spec, &push, "");
    let messages = new_messages(&sender, &plugin_name, &push, record, now_ms());
    let conversation = target_conversation(store)?;
    super::when_free::post_locked(
        &Mutex::new(Inner::default()),
        store,
        &mut kotone_agent::push::Desk::default(),
        &conversation,
        &messages,
        IfBusy::Wait,
        // 她空着（测试里没有在跑的一轮）：马上记进对话
        true,
    );
    Ok(conversation)
}

/// 卡片的样子：插件 `automation`（外部 Agent 是 `external-agent`，插件带的自动化是那个插件），清单里那一条的 id = 自动化 id
/// （临时程序 `adhoc`）、名字 = 自动化的名字（外部 Agent 的名字），只有一行（显示几秒就收起），一格就是 `summary`（最多 40 字，
/// [`PushCell::ONE_CELL_MAX_CHARS`]）；`tell_her` 才给她那句（就是这句摘要）。**带了界面**（`ui`，只有插件带的自动化能带，
/// ADR 067 第 3 期）：是一张插件页面的卡片（聊天里 inline，悬浮窗只显示 `summary`，ADR 066），不另写一行。
fn card_push(
    from: &CardFrom,
    key: &str,
    card: &kotone_core::output::args::Card,
) -> (PushSpec, Push) {
    let (_, _, id, title) = from.shape();
    let page = card.ui.as_ref().map(|ui| kotone_plugin_api::PushCard {
        title: title.clone(),
        uri: ui.uri.clone(),
        params: ui.params.clone(),
        data: ui.data.clone(),
    });
    let spec = PushSpec {
        id: id.clone(),
        title,
        when: String::new(),
        what: String::new(),
        forms: vec![if page.is_some() {
            PushForm::Card
        } else {
            PushForm::Line
        }],
        until_done: false,
        priority: PushPriority::Normal,
        enabled_by_default: true,
        needs: Vec::new(),
    };
    let push = Push {
        trigger: id,
        key: key.to_string(),
        line: Some(PushLine {
            cells: vec![PushCell {
                text: card.summary.clone(),
                tone: None,
            }],
        }),
        card: page,
        summary: card.summary.clone(),
        tell_her: card.tell_her,
        ..Push::default()
    }
    .shaped(&spec);
    (spec, push)
}

/// 插件带的自动化的卡片、给她那句里的来源：“插件名 · 自动化名”（ADR 061：“英雄联盟 · 成装提醒”）。
fn plugin_automation_source(plugin_name: &str, name: &str) -> String {
    match (plugin_name.trim(), name.trim()) {
        ("", name) => crate::foundation::output::deliver::automation_source(name),
        (plugin, "") => plugin.to_string(),
        (plugin, name) => format!("{plugin} · {name}"),
    }
}

/// 自动化、外部 Agent 的卡片给她的那句（带了 `tell_her` 才有；不叫模型，她之后在对话里看得到）：说法照插件推送（“系统消息，
/// 不是玩家说的话”），摘要按数据附上（可能有从游戏事件填进来的、别人起的名字）。`in_text` 是正文里的称呼（“自动化 · 名字”；
/// 外部 Agent 只写“外部 Agent”，[`CardFrom::in_text`]），`source` 是附件的标签（“自动化 · 名字”“外部 Agent · 名字”）。
fn card_note(in_text: &str, source: &str, summary: &str, at_ms: u64) -> Message {
    Message::User {
        text: format!(
            "（系统消息，不是玩家说的话：{in_text} 放了一张卡片，玩家在聊天里看得到；摘要见附件。）"
        ),
        attachments: vec![Attachment::Data {
            label: source.to_string(),
            text: summary.to_string(),
        }],
        source: pushes::SOURCE.into(),
        at_ms,
        context: String::new(),
    }
}

/// 给她的那句（推送带了 `tell_her` 才有，内容是 `summary`）。
fn note_for(
    from: &Sender,
    plugin_name: &str,
    title: &str,
    summary: &str,
    updated: bool,
    at_ms: u64,
) -> Message {
    match from {
        Sender::Plugin => pushes::note_message(plugin_name, title, summary, updated, at_ms),
        Sender::Card {
            source, in_text, ..
        } => card_note(in_text, source, summary, at_ms),
    }
}

/// 插件发来一条推送（`Host::push`；只有内置插件的宿主、开关和清单都核对过、`push` 已经按清单截过时才到这里）。
/// `plugin_name` 是清单里的名字。
pub fn post_push(
    app: &AppHandle,
    plugin: &str,
    plugin_name: &str,
    spec: &PushSpec,
    push: Push,
) -> Result<PushOutcome, String> {
    let by = kotone_core::catalog::Caller::plugin(plugin);
    post_from(app, Sender::Plugin, plugin, plugin_name, spec, push, &by)
}

/// `by`：念出来时算谁说的（合成费用记给它，ADR 067）。
fn post_from(
    app: &AppHandle,
    from: Sender,
    plugin: &str,
    plugin_name: &str,
    spec: &PushSpec,
    push: Push,
    by: &kotone_core::catalog::Caller,
) -> Result<PushOutcome, String> {
    let _one = serial().lock().unwrap();
    let id = pushes::id(plugin, &push.key);
    let remembered = desk().lock().unwrap().record(&id).cloned();
    let previous = match remembered {
        Some(r) => Some(r),
        // 卡片没带 key 的每张都是新的（带执行记录 id / 新编号）：不用去对话里找
        None if matches!(from, Sender::Card { fresh: true, .. }) => None,
        // 内存里没有（Kotone 重启过）：看当前对话里有没有
        None => looked_up(app, &id)?,
    };
    // 说法变了（或者是新的）才开口；没变照旧写上次说的那句
    let speak = !push.voice.is_empty() && previous.as_ref().map_or(true, |p| p.voice != push.voice);
    let said = if speak {
        let mut counts = spoken_counts().lock().unwrap();
        let n = counts.entry(format!("{plugin}:{}", spec.id)).or_default();
        let said = pushes::pick(&push.voice, *n).to_string();
        *n += 1;
        said
    } else {
        previous
            .as_ref()
            .map(|p| p.said.clone())
            .unwrap_or_default()
    };
    let record = pushes::record(plugin, plugin_name, spec, &push, &said);
    let hash = pushes::content_hash(&record);
    let posted = match pushes::decide(previous, hash, push.alert) {
        Decision::Unchanged => return Ok(PushOutcome::Unchanged),
        Decision::Post => post_new(app, &from, plugin_name, &push, record, &id)?,
        Decision::Update(previous) => {
            update(app, &from, plugin_name, &push, record, &id, previous)?
        }
        Decision::Move(previous) => {
            move_to_bottom(app, &from, plugin_name, &push, record, &id, previous)?
        }
    };
    desk().lock().unwrap().remember(
        id.clone(),
        Record {
            conversation: posted.conversation.clone(),
            at_ms: posted.at_ms,
            hash,
            voice: push.voice.clone(),
            said: said.clone(),
            legacy: false,
        },
    );
    let title = pushes::shown_title(push_record(&posted.notice)).to_string();
    // 悬浮窗（ADR 043 D6）：一行显示在气泡里；新卡片、带 alert 的更新开着“推送时弹出小窗”时弹出小窗
    crate::foundation::overlay::floating::pushed(
        app,
        crate::foundation::overlay::floating::Pushed {
            plugin,
            plugin_name,
            conversation_id: &posted.conversation,
            key: push.key.trim(),
            line: push.line.as_ref(),
            until_done: spec.until_done,
            card: push.card.is_some(),
            posted: posted.outcome == PushOutcome::Posted,
            alert: push.alert,
        },
    );
    if speak && !said.is_empty() {
        // 同一条推送的更新（说法变了）换掉还排着的旧说法：三选一刷新以后最好的那张变了，玩家在等新的判断
        speak_in_order(app, by, plugin, &id, spec.priority, said);
    }
    log::log(&format!(
        "push: {plugin} {}「{title}」（{}，对话 {}{}）",
        match posted.outcome {
            PushOutcome::Updated if posted.moved => "更新了（挪到最后）",
            PushOutcome::Updated => "更新了",
            _ => "推送",
        },
        push.key.trim(),
        posted.conversation,
        if posted.held {
            "，等她这一轮说完再记进对话"
        } else {
            ""
        }
    ));
    Ok(posted.outcome)
}

/// 记进（或排进）对话以后的样子。
struct Pushed {
    outcome: PushOutcome,
    conversation: String,
    at_ms: u64,
    notice: Message,
    /// 还排着（她在忙、那段对话在跑）。
    held: bool,
    /// 带提醒的更新：挪到了那段对话的最后。
    moved: bool,
}

fn push_record(notice: &Message) -> &Value {
    static EMPTY: Value = Value::Null;
    pushes::push_of(notice).unwrap_or(&EMPTY)
}

/// 内存里没有这条（Kotone 重启过）：去当前对话里找上一次那条（新的推送、旧的自动卡片都认得）。
fn looked_up(app: &AppHandle, id: &str) -> Result<Option<Record>, String> {
    let store = store(app)?;
    let target = target_conversation(&store)?;
    Ok(store
        .load(&target)?
        .and_then(|c| pushes::find(&c.messages, id).and_then(|m| Record::of(&target, m))))
}

/// 新的一条记进对话的样子：推送那条（`Notice`，不发给模型）+ 给她的那句（带了 `tell_her` 才有，ADR 061）。
fn new_messages(
    from: &Sender,
    plugin_name: &str,
    push: &Push,
    record: Value,
    at_ms: u64,
) -> Vec<Message> {
    let title = pushes::shown_title(&record).to_string();
    let mut messages = vec![pushes::notice(plugin_name, record, at_ms)];
    if let Some(summary) = push.for_her() {
        messages.push(note_for(from, plugin_name, &title, summary, false, at_ms));
    }
    messages
}

/// 新的一条：推送那条 + 给她的那句（带了 `tell_her` 才有），追加在当前主会话末尾。
fn post_new(
    app: &AppHandle,
    from: &Sender,
    plugin_name: &str,
    push: &Push,
    record: Value,
    id: &str,
) -> Result<Pushed, String> {
    let store = store(app)?;
    let conversation = target_conversation(&store)?;
    let at_ms = now_ms();
    let messages = new_messages(from, plugin_name, push, record, at_ms);
    let notice = messages[0].clone();
    let held = match post(app, &conversation, &messages, IfBusy::Wait)? {
        Posted::Saved => false,
        Posted::Held | Posted::Steered => true,
        Posted::Gone => {
            desk().lock().unwrap().forget(id);
            return Err("那段对话刚被删了".into());
        }
    };
    emit_push(app, "posted", &conversation, &notice, held, false);
    Ok(Pushed {
        outcome: PushOutcome::Posted,
        conversation,
        at_ms,
        notice,
        held,
        moved: false,
    })
}

/// 同一个 key、内容变了、不带 alert：原地改上一次那条（D5），位置不动。带了 note 再追加一条给她的；那段对话没了就当新的发。
fn update(
    app: &AppHandle,
    from: &Sender,
    plugin_name: &str,
    push: &Push,
    mut record: Value,
    id: &str,
    previous: Record,
) -> Result<Pushed, String> {
    let now = now_ms();
    record["updatedAtMs"] = json!(now);
    let title = pushes::shown_title(&record).to_string();
    let notice = pushes::notice(plugin_name, record.clone(), previous.at_ms);
    let conversation = previous.conversation;
    let held = match replace(app, &conversation, &notice)? {
        Posted::Saved | Posted::Steered => false,
        Posted::Held => true,
        Posted::Gone => {
            // 上一次那段对话被删了：当成新的一条发到当前对话
            desk().lock().unwrap().forget(id);
            record.as_object_mut().map(|r| r.remove("updatedAtMs"));
            return post_new(app, from, plugin_name, push, record, id);
        }
    };
    emit_push(app, "updated", &conversation, &notice, held, push.alert);
    if let Some(summary) = push.for_her() {
        let note = note_for(from, plugin_name, &title, summary, true, now);
        if let Err(e) = post(app, &conversation, &[note], IfBusy::Wait) {
            log::log(&format!("push: 更新带的那句没记进对话：{e}"));
        }
    }
    Ok(Pushed {
        outcome: PushOutcome::Updated,
        conversation,
        at_ms: previous.at_ms,
        notice,
        held,
        moved: false,
    })
}

/// 同一个 key、内容变了、带 alert（插件要提醒玩家，例如又阵亡了一次）：挪到上一次那段对话的最后（D5 修订）——拿掉原来
/// 那条和跟着它的那句，用新内容、新时间追加在末尾，同一个 `插件:key` 仍然只有一条；带了 note 就是这次的那句跟在后面，
/// 没带就把原来那句挪过来（`kotone_agent::push::apply_move`）。于是聊天页、悬浮窗看到它都在最新的位置，不跳回原处。
/// 那段对话没了就当新的发。
fn move_to_bottom(
    app: &AppHandle,
    from: &Sender,
    plugin_name: &str,
    push: &Push,
    mut record: Value,
    id: &str,
    previous: Record,
) -> Result<Pushed, String> {
    let now = now_ms();
    record["updatedAtMs"] = json!(now);
    let title = pushes::shown_title(&record).to_string();
    let notice = pushes::notice(plugin_name, record.clone(), now);
    let mut moved = vec![notice.clone()];
    if let Some(summary) = push.for_her() {
        moved.push(note_for(from, plugin_name, &title, summary, true, now));
    }
    let conversation = previous.conversation;
    let held = match move_to_end(app, &conversation, &moved)? {
        Posted::Saved | Posted::Steered => false,
        Posted::Held => true,
        Posted::Gone => {
            // 上一次那段对话被删了：当成新的一条发到当前对话
            desk().lock().unwrap().forget(id);
            record.as_object_mut().map(|r| r.remove("updatedAtMs"));
            return post_new(app, from, plugin_name, push, record, id);
        }
    };
    emit_push(app, "moved", &conversation, &notice, held, true);
    Ok(Pushed {
        outcome: PushOutcome::Updated,
        conversation,
        at_ms: now,
        notice,
        held,
        moved: true,
    })
}

/// 推送结束了（`Host::push_done`，例如三选一的卡片从屏幕上消失）：悬浮窗收起那一行，聊天里的记录留着。
pub fn push_done(app: &AppHandle, plugin: &str, trigger: &str, key: &str) {
    crate::foundation::overlay::floating::done(app, plugin, key);
    let _ = app.emit(
        PUSH_EVENT,
        json!({"kind": "done", "plugin": plugin, "trigger": trigger, "key": key.trim()}),
    );
}

/// 推送的界面事件 [`PUSH_EVENT`]（聊天页、悬浮窗都听）：
///
/// ```text
/// { kind: "posted" | "updated" | "moved", conversationId, plugin, trigger, key,
///   held,      // 还排着没记进对话（她在忙）；界面照样马上显示
///   alert,     // 带 alert 的更新（moved 总是 true）：悬浮窗把卡片再弹一次
///   message }  // 整条 Notice（role = notice，push 字段见 kotone_agent::push::record）
/// { kind: "done", plugin, trigger, key }        // Host::push_done
/// ```
///
/// `posted`：这个 key 第一次推（记进对话时还会照常来一条 `kotone://agent-event` 的 `appended`，同一条，界面按标识去重）。
/// `updated`：原地换掉同一个标识（`plugin:key`）的那条，位置不动、时间不变，哪里都不滚过去。
/// `moved`：带提醒的更新（D5 修订）：从原处拿掉同一个标识的那条，这条放在最后（`message` 的时间是挪的那一刻）。
/// 记进对话以后不再来 `appended`（和 `updated` 一样）。
fn emit_push(
    app: &AppHandle,
    kind: &str,
    conversation: &str,
    notice: &Message,
    held: bool,
    alert: bool,
) {
    let record = push_record(notice);
    let _ = app.emit(
        PUSH_EVENT,
        json!({
            "kind": kind,
            "conversationId": conversation,
            "plugin": record["plugin"],
            "trigger": record["trigger"],
            "key": record["key"],
            "held": held,
            "alert": alert,
            "message": notice,
        }),
    );
}

/// 推送的语音排了多久还没轮到就不说了（过时了；一行和聊天里的记录照旧）。
pub const PUSH_VOICE_EXPIRES: Duration = Duration::from_secs(5);

/// 推送的 `priority` 在说话队列里有多要紧：低 0、普通 1、高 2（高的可以掐掉正在念的低紧急度话，ADR 061）。
pub fn push_urgency(priority: PushPriority) -> u8 {
    match priority {
        PushPriority::Low => 0,
        PushPriority::Normal => 1,
        PushPriority::High => 2,
    }
}

/// 推送的语音在说话队列里的那一句：来源“插件 · <插件>”、urgency 照 `priority`、5 秒过时、念不出来不改弹幕（一行和聊天里
/// 的记录照旧）、能和别的不那么要紧的合并、key `push:<插件:key>`（同一条推送的更新换掉还排着的旧说法）。
/// `by` 是谁说的（插件的推送是那个插件；自动化、外部 Agent 放的卡片是放卡片的那一方）：合成费用记给它（ADR 067）。
pub fn push_offer(
    by: &kotone_core::catalog::Caller,
    plugin: &str,
    id: &str,
    priority: PushPriority,
    text: String,
) -> kotone_core::output::Offer {
    kotone_core::output::Offer::others(
        by.clone(),
        format!("插件 · {plugin}"),
        text,
        push_urgency(priority),
    )
    .expires(Some(PUSH_VOICE_EXPIRES))
    .fallback(false)
    .mergeable(true)
    .key(format!("push:{id}"))
}

/// 推送的语音排进地基唯一的说话队列（ADR 061），轮到了用她的声音说；过时了、被更新换掉了就不说，被更要紧的掐掉了不再念
/// （只记日志：一行和聊天里的记录照旧）。放不出来（出错）时和以前一样改用弹幕显示这句。
fn speak_in_order(
    app: &AppHandle,
    by: &kotone_core::catalog::Caller,
    plugin: &str,
    id: &str,
    priority: PushPriority,
    text: String,
) {
    let offer = push_offer(by, plugin, id, priority, text.clone());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        use crate::foundation::output::speech::Unspoken;
        let said = crate::foundation::output::deliver::say_aloud(&app, offer).await;
        match said.result {
            Ok(()) => {}
            Err(Unspoken::Failed(error)) if said.led => {
                log::log(&format!(
                    "assistant: 推送的语音没能放出来，改用弹幕：{error}"
                ));
                if let Err(e) = crate::foundation::output::deliver::deliver(
                    &app,
                    said.text,
                    vec![DeliveryKind::Danmaku],
                    crate::foundation::output::deliver::By::Her,
                )
                .await
                {
                    log::log(&format!("assistant: 弹幕也没能显示：{e}"));
                }
            }
            Err(unspoken) => log::log(&format!("push: 这句不说（{}）：{text}", unspoken.reason())),
        }
    });
}

/// 某段对话里排着、还没记进对话的推送（新的、排着的更新；界面重新读对话时照样显示：同一个标识的原地换掉，没有的放在
/// 最后面）。命令名是只有自动卡片时起的，不改。
#[tauri::command]
pub fn agent_held_cards(id: String) -> Vec<Message> {
    held_cards(&id)
}

/// 玩家在悬浮窗里点了卡片上面那一行（或“打开 Kotone”）：打开 Kotone 的聊天页，定位到那条推送。这是玩家自己的动作，
/// 照“点托盘打开窗口”把主窗口拿到前面；她不在回答时顺便把那段对话切成当前对话（在回答时不切，和对话列表的规矩一样）。
/// 开局战绩展开到英雄联盟插件的「这局」。悬浮窗的小窗和几行一起收起。
#[tauri::command]
pub fn auto_card_open(
    app: AppHandle,
    conversation_id: String,
    key: String,
    open_match: Option<bool>,
) -> Result<(), String> {
    crate::foundation::overlay::floating::opened(&app);
    if let Some(win) = app.get_webview_window("main") {
        crate::show_and_focus(&win);
    }
    if open_match == Some(true) {
        return app
            .emit_to(
                "main",
                crate::plugins::plugins::UI_OPEN_EVENT,
                json!({"uri": kotone_plugin_lol::pages::PAGE_MATCH, "plugin": "lol", "byPlayer": true, "standalone": true}),
            )
            .map_err(|error| error.to_string());
    }
    if !is_running(&app) {
        let store = store(&app)?;
        if store.load(&conversation_id)?.is_some() {
            store.set_current(Some(&conversation_id))?;
        }
    }
    let _ = app.emit_to(
        "main",
        FOCUS_EVENT,
        json!({"conversationId": conversation_id, "key": key}),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(summary: &str, key: Option<&str>, tell_her: bool) -> kotone_core::output::args::Card {
        kotone_core::output::args::Card {
            summary: summary.into(),
            key: key.map(str::to_string),
            tell_her,
            ui: None,
        }
    }

    fn automation(id: Option<&str>, name: &str, run: &str, n: u32) -> CardFrom {
        CardFrom::Automation {
            id: id.map(str::to_string),
            name: name.into(),
            run: run.into(),
            n,
        }
    }

    /// 测试清单 19 + ADR 061：自动化的卡片（程序里的 `card{}` / `line()`，以前的 `push()`）在聊天里的记录和插件推送同一个形状
    /// （界面照 `PushRecord` 画、悬浮窗显示一行）：插件 `automation`、来源写“自动化 · 名字”（ADR 061 卡片上写哪条自动化发的）、
    /// trigger = 自动化 id（临时程序 `adhoc`）、title = 自动化名字、只有一行（summary）；没带 key 的每张都是新的
    /// （`<执行记录 id>-<第几张>`），带了 key 的按这条自动化分开、原地更新。
    #[test]
    fn an_automation_card_is_a_one_line_push_from_the_automation() {
        let from = automation(Some("a-1"), "提醒买眼", "run-7", 2);
        let (key, fresh) = from.key(None);
        assert_eq!((key.as_str(), fresh), ("run-7-2", true));
        let (spec, push) = card_push(&from, &key, &card(" 记得买真眼 ", None, false));
        let (plugin, plugin_name, _, _) = from.shape();
        let record = pushes::record(&plugin, &plugin_name, &spec, &push, "");
        assert_eq!(
            record,
            json!({
                "plugin": "automation", "pluginName": "自动化 · 提醒买眼", "trigger": "a-1", "title": "提醒买眼",
                "key": "run-7-2", "line": {"cells": [{"text": "记得买真眼"}]},
            })
        );
        assert!(!spec.until_done, "一行显示几秒就收起");
        assert!(
            push.voice.is_empty() && push.card.is_none(),
            "不出声、没有页面"
        );
        assert_eq!(push.for_her(), None, "没带 tell_her 她看不到");
        assert_eq!(
            pushes::id(AUTOMATION_PUSH_PLUGIN, &push.key),
            "automation:run-7-2"
        );
        // 带了 key：同一条自动化的同一个 key 原地更新（要去对话里找上一次）；临时程序按执行记录分
        assert_eq!(from.key(Some("jungle")), ("a-1:jungle".to_string(), false));
        assert_eq!(
            automation(None, "x", "run-9", 1).key(Some("jungle")),
            ("run-9:jungle".to_string(), false)
        );
        // tell_her：给她的那句就是摘要
        let (_, push) = card_push(&from, "k", &card("对面打野 6 级了", None, true));
        assert_eq!(push.for_her(), Some("对面打野 6 级了"));

        // 临时程序、没名字的
        let from = automation(None, " ", "run-8", 1);
        let (spec, push) = card_push(&from, "run-8-1", &card("x", None, false));
        assert_eq!(
            (spec.id.as_str(), push.trigger.as_str()),
            ("adhoc", "adhoc")
        );
        assert_eq!(spec.title, "自动化");
        assert_eq!(from.shape().1, "自动化");
        // 一行最多 40 字（脚本引擎、参数检查已经挡过，这里再截一次）
        let (_, push) = card_push(&from, "k", &card(&"长".repeat(60), None, false));
        let cell = &push.line.unwrap().cells[0].text;
        assert_eq!(cell.chars().count(), PushCell::ONE_CELL_MAX_CHARS);
    }

    /// ADR 061 验收：自动化的 `card{summary = "对面打野 6 级了", tell_her = true}` 记进对话的是卡片（`Notice`，标“自动化 ·
    /// 名字”，不发给模型）加一条给她的话（摘要按数据附上，她下一轮看得到）；不带 `tell_her` 只有卡片，她看不到。
    #[test]
    fn the_summary_reaches_her_only_with_tell_her() {
        let from = automation(Some("a-9"), "打野提醒", "run-3", 1);
        let (plugin, plugin_name, _, _) = from.shape();
        let sender = Sender::Card {
            source: plugin_name.clone(),
            in_text: from.in_text(),
            fresh: true,
        };
        for tell_her in [true, false] {
            let (spec, push) =
                card_push(&from, "run-3-1", &card("对面打野 6 级了", None, tell_her));
            let record = pushes::record(&plugin, &plugin_name, &spec, &push, "");
            assert_eq!(record["pluginName"], "自动化 · 打野提醒");
            let messages = new_messages(&sender, &plugin_name, &push, record, 7);
            assert!(
                matches!(messages[0], Message::Notice { .. }),
                "卡片不发给模型"
            );
            let for_her: Vec<&Message> = messages
                .iter()
                .filter(|m| !matches!(m, Message::Notice { .. }))
                .collect();
            if tell_her {
                let [Message::User {
                    text,
                    attachments,
                    source,
                    ..
                }] = &for_her[..]
                else {
                    panic!("带 tell_her 有一条给她的：{messages:?}")
                };
                assert_eq!(source, pushes::SOURCE);
                assert!(text.contains("自动化 · 打野提醒 放了一张卡片"), "{text}");
                assert!(matches!(
                    &attachments[..],
                    [Attachment::Data { text, .. }] if text == "对面打野 6 级了"
                ));
            } else {
                assert!(for_her.is_empty(), "不带 tell_her 她看不到：{messages:?}");
            }
        }
    }

    /// ADR 061：外部 Agent 的卡片：插件 `external-agent`、来源“外部 Agent · Claude”；没带 key 的每张都是新的。
    #[test]
    fn an_external_agent_card_names_the_agent() {
        let from = CardFrom::ExternalAgent {
            name: "Claude".into(),
            connection: Some("c-0123456789ab".into()),
        };
        let (plugin, plugin_name, id, title) = from.shape();
        assert_eq!(
            (
                plugin.as_str(),
                plugin_name.as_str(),
                id.as_str(),
                title.as_str()
            ),
            (
                "external-agent",
                "外部 Agent · Claude",
                "external-agent",
                "Claude"
            )
        );
        // 带 key 的按连接分（名字是自报的），没带的每张都是新的
        assert_eq!(from.key(Some("k")), ("c-0123456789ab:k".to_string(), false));
        let impostor = CardFrom::ExternalAgent {
            name: "Claude".into(),
            connection: Some("c-ffffffffffff".into()),
        };
        assert_ne!(impostor.key(Some("k")).0, from.key(Some("k")).0);
        let (a, fresh) = from.key(None);
        assert!(fresh && a != from.key(None).0, "每张都是新的");
        // 给她的那句：正文只写“外部 Agent”，自报的名字只在附件标签里（数据块）
        let sender = Sender::Card {
            source: plugin_name.clone(),
            in_text: from.in_text(),
            fresh: true,
        };
        let Message::User {
            text, attachments, ..
        } = note_for(&sender, &plugin_name, &title, "查好了", false, 1)
        else {
            panic!()
        };
        assert!(
            text.contains("外部 Agent 放了一张卡片") && !text.contains("Claude"),
            "{text}"
        );
        assert!(matches!(
            &attachments[..],
            [Attachment::Data { label, .. }] if label == "外部 Agent · Claude"
        ));
    }

    /// 给她的那句（带了 `tell_her` 才有；不叫模型、界面不显示）：说是哪个自动化 / 外部 Agent 放的，摘要按数据附上（可能有
    /// 别人起的名字）。
    #[test]
    fn the_note_for_her_says_who_posted_the_card_and_attaches_the_summary() {
        let sender = Sender::Card {
            source: "自动化 · 提醒买眼".into(),
            in_text: "自动化 · 提醒买眼".into(),
            fresh: true,
        };
        let Message::User {
            text,
            attachments,
            source,
            ..
        } = note_for(
            &sender,
            "自动化 · 提醒买眼",
            "提醒买眼",
            "某人拿了龙",
            false,
            1,
        )
        else {
            panic!("要是给她的用户消息")
        };
        assert_eq!(source, pushes::SOURCE);
        assert!(
            text.starts_with("（系统消息，不是玩家说的话：自动化 · 提醒买眼 放了一张卡片"),
            "{text}"
        );
        assert!(!text.contains("某人"), "摘要不进正文");
        assert!(!text.contains("插件"), "自动化不是插件");
        assert!(matches!(
            &attachments[..],
            [Attachment::Data { label, text }] if label == "自动化 · 提醒买眼" && text == "某人拿了龙"
        ));
        // 插件的照旧
        let Message::User { text, .. } =
            note_for(&Sender::Plugin, "英雄联盟", "开局战绩", "x", false, 1)
        else {
            panic!()
        };
        assert!(
            text.contains("英雄联盟插件发来一条推送「开局战绩」"),
            "{text}"
        );
    }
}

#[cfg(test)]
mod voice_tests {
    use super::*;
    use kotone_core::output::{Offer, Who};

    /// 推送的语音怎么排（ADR 061）：priority 低 / 普通 / 高 → urgency 0 / 1 / 2（高的能掐掉正在念的低紧急度话）；
    /// 5 秒过时、不改弹幕、能合并、key 是 `push:<插件:key>`。
    #[test]
    fn a_push_voice_is_offered_like_this() {
        assert_eq!(push_urgency(PushPriority::Low), 0);
        assert_eq!(push_urgency(PushPriority::Normal), 1);
        assert_eq!(push_urgency(PushPriority::High), 2);
        let id = pushes::id("lol", "augment");
        let offer = push_offer(
            &kotone_core::catalog::Caller::plugin("lol"),
            "lol",
            &id,
            PushPriority::High,
            "选中间那个".into(),
        );
        assert_eq!(
            offer,
            Offer {
                who: Who::Others { urgency: 2 },
                text: "选中间那个".into(),
                source: "插件 · lol".into(),
                caller: kotone_core::catalog::Caller::plugin("lol"),
                expires: Some(std::time::Duration::from_secs(5)),
                fallback: false,
                mergeable: true,
                key: Some(format!("push:{id}")),
                only_if_idle: false,
            }
        );
        assert_eq!(PUSH_VOICE_EXPIRES, std::time::Duration::from_secs(5));
    }

    /// ADR 067：自动化、外部 Agent 放的卡片念出来时，合成费用算放卡片的那一方，不算成叫“automation”的插件。
    #[test]
    fn a_card_read_aloud_is_spoken_by_whoever_posted_it() {
        use kotone_core::catalog::caller::{Author, Caller};
        let by = Caller::automation("a-1", Author::Companion);
        let offer = push_offer(
            &by,
            AUTOMATION_PUSH_PLUGIN,
            "automation:k",
            PushPriority::Normal,
            "该买眼了".into(),
        );
        assert_eq!(offer.caller, by);
    }
}
