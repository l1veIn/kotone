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
    /// 配置改动的回执（[`post_config_receipt`]，ADR 073 第 2 期）：记录里多一个 `receipt`（界面照它画摘要和「撤销」）；
    /// `fresh` = 第一次放（`key` 是新的 `change_id`，不用去对话里找）。
    Receipt {
        receipt: Value,
        fresh: bool,
    },
}

/// 自动化卡片在聊天记录里的插件 id（界面按它显示本地化的“自动化”，ADR 045 D2）。
pub const AUTOMATION_PUSH_PLUGIN: &str = "automation";
/// 外部 Agent 卡片在聊天记录里的插件 id（ADR 061）。
pub const EXTERNAL_AGENT_PUSH_PLUGIN: &str = "external-agent";
/// 她（后台的事）放的卡片在聊天记录里的插件 id（第 4 步 6b，ADR 071：同传的“这局的同传”）。界面按它显示本体的“她”。
pub const COMPANION_PUSH_PLUGIN: &str = "companion";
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
    /// 她的后台的事（第 4 步 6b，ADR 071：当同传时 `card {key: "interpreter.match"}` 原地更新“这局的同传”）：哪件后台的事（它那段
    /// 对话的 id）、它的名字（派它时写的 `label`，卡片的标题）。带 key 的按这件后台的事分：下一次同传（新的一件）另起一张。
    Companion { task: String, label: String },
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
            CardFrom::Companion { label, .. } => (
                COMPANION_PUSH_PLUGIN.to_string(),
                COMPANION_SOURCE.to_string(),
                COMPANION_PUSH_PLUGIN.to_string(),
                match label.trim() {
                    "" => COMPANION_SOURCE.to_string(),
                    label => label.to_string(),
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
            CardFrom::Companion { .. } => COMPANION_SOURCE.to_string(),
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
            (CardFrom::Companion { task, .. }, Some(key)) => (format!("{task}:{key}"), false),
            (CardFrom::Companion { .. }, None) => (kotone_tools::ids::new_id("card"), true),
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
    let (_, fresh, spec, push) = card_parts(from, card, &mut rows().lock().unwrap(), now_ms());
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
        shows_in_floating(card),
    )
}

/// 这张卡片在不在悬浮窗显示：缺省显示；带了 `floating: false` 的只记进聊天（同传玩家选了弹幕时，第 4 步 6b 审查）。
fn shows_in_floating(card: &kotone_core::output::args::Card) -> bool {
    !card.hide_floating
}

/// 一张卡片的 key、是不是新的（[`CardFrom::key`]）、样子（[`card_push`]）。带了 `append` 的先把这一行记进那张卡片的行里
/// （[`append_row`]：key 换成这一张的）。
fn card_parts(
    from: &CardFrom,
    card: &kotone_core::output::args::Card,
    rows: &mut HashMap<String, Rows>,
    now_ms: u64,
) -> (String, bool, PushSpec, Push) {
    let (key, fresh) = from.key(card.key.as_deref());
    let (key, lines) = match &card.append {
        Some(line) => {
            let (key, data) = append_row(rows, &key, line, now_ms);
            (key, Some(data))
        }
        None => (key, None),
    };
    let (spec, push) = card_push(from, &key, card, lines);
    (key, fresh, spec, push)
}

/// 追加行的卡片（`card {append}`，第 4 步 6b 审查：她当同传时一句一行，和以前“这局的同传”一样）的界面：Kotone 自己画（聊天里的
/// 卡片、点开后右侧栏），数据 `{ total, lines: [{ text, detail?, atMs }] }`（`total` = 一共几行，`lines` 只留最近
/// [`kotone_core::output::args::CARD_LINES_KEPT`] 行，新的在后面）。
pub(crate) const ROWS_PAGE: &str = "ui://kotone/companion/lines";
/// 上一行追加后多久没有新的，下一行另起一张（和以前“这局的同传”分不出局时一样：10 分钟；Kotone 现在不知道是哪一局——游戏库
/// 不合成局，ADR 069 第 4 期——所以按时间分局）。
pub(crate) const ROWS_GAP_MS: u64 = 10 * 60 * 1000;

/// 一张追加行的卡片（按 [`CardFrom::key`] 那个 key 记；只在内存里，Kotone 重开以后下一行另起一张）。
#[derive(Debug, Default)]
pub(crate) struct Rows {
    /// 这一张的第一行是什么时候（这一张的 key 是 `<key>@<它>`：重开以后也不会和以前的撞上）。
    started_at_ms: u64,
    last_at_ms: u64,
    total: u64,
    lines: std::collections::VecDeque<Value>,
}

fn rows() -> &'static Mutex<HashMap<String, Rows>> {
    static ROWS: OnceLock<Mutex<HashMap<String, Rows>>> = OnceLock::new();
    ROWS.get_or_init(Default::default)
}

/// 往 `key` 那张卡片里追加一行：上一行追加后 [`ROWS_GAP_MS`] 以内的进同一张，再晚的另起一张。回这一行进的那一张的 key 和卡片的
/// 数据（[`ROWS_PAGE`]）。
pub(crate) fn append_row(
    all: &mut HashMap<String, Rows>,
    key: &str,
    line: &kotone_core::output::args::CardLine,
    now_ms: u64,
) -> (String, Value) {
    let rows = all.entry(key.to_string()).or_default();
    if rows.total == 0 || now_ms.saturating_sub(rows.last_at_ms) > ROWS_GAP_MS {
        *rows = Rows {
            started_at_ms: now_ms,
            ..Rows::default()
        };
    }
    let mut row = json!({"text": line.text, "atMs": now_ms});
    if let Some(detail) = &line.detail {
        row["detail"] = json!(detail);
    }
    rows.lines.push_back(row);
    while rows.lines.len() > kotone_core::output::args::CARD_LINES_KEPT {
        rows.lines.pop_front();
    }
    rows.total += 1;
    rows.last_at_ms = now_ms;
    (
        format!("{key}@{}", rows.started_at_ms),
        json!({"total": rows.total, "lines": rows.lines}),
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
    let (_, fresh, spec, push) = card_parts(from, card, &mut rows().lock().unwrap(), now_ms());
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
///
/// **追加行的**（`lines`，[`append_row`] 算好的数据）：一张 Kotone 自己画的卡片（[`ROWS_PAGE`]，聊天里一行一行），同时还是一行
/// （`summary`，悬浮窗的气泡里显示的那句）。
fn card_push(
    from: &CardFrom,
    key: &str,
    card: &kotone_core::output::args::Card,
    lines: Option<Value>,
) -> (PushSpec, Push) {
    let (_, _, id, title) = from.shape();
    let rows = lines.is_some();
    let page = match lines {
        Some(data) => Some(kotone_plugin_api::PushCard {
            title: title.clone(),
            uri: ROWS_PAGE.to_string(),
            params: Value::Null,
            data,
        }),
        None => card.ui.as_ref().map(|ui| kotone_plugin_api::PushCard {
            title: title.clone(),
            uri: ui.uri.clone(),
            params: ui.params.clone(),
            data: ui.data.clone(),
        }),
    };
    let spec = PushSpec {
        id: id.clone(),
        title,
        when: String::new(),
        what: String::new(),
        forms: if rows {
            vec![PushForm::Card, PushForm::Line]
        } else if page.is_some() {
            vec![PushForm::Card]
        } else {
            vec![PushForm::Line]
        },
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

/// 她放的卡片的来源（记录里的 `pluginName`；界面照插件 id [`COMPANION_PUSH_PLUGIN`] 换成本体的“她”）。
const COMPANION_SOURCE: &str = "伙伴";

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
        Sender::Receipt { .. } => {
            card_note(CONFIG_RECEIPT_NAME, CONFIG_RECEIPT_NAME, summary, at_ms)
        }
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
    post_from(
        app,
        Sender::Plugin,
        plugin,
        plugin_name,
        spec,
        push,
        &by,
        true,
    )
}

/// `by`：念出来时算谁说的（合成费用记给它，ADR 067）。
#[allow(clippy::too_many_arguments)]
fn post_from(
    app: &AppHandle,
    from: Sender,
    plugin: &str,
    plugin_name: &str,
    spec: &PushSpec,
    push: Push,
    by: &kotone_core::catalog::Caller,
    floating: bool,
) -> Result<PushOutcome, String> {
    let _one = serial().lock().unwrap();
    let id = pushes::id(plugin, &push.key);
    let remembered = desk().lock().unwrap().record(&id).cloned();
    let previous = match remembered {
        Some(r) => Some(r),
        // 卡片没带 key 的每张都是新的（带执行记录 id / 新编号）：不用去对话里找
        None if matches!(
            from,
            Sender::Card { fresh: true, .. } | Sender::Receipt { fresh: true, .. }
        ) =>
        {
            None
        }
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
    let mut record = pushes::record(plugin, plugin_name, spec, &push, &said);
    if let Sender::Receipt { receipt, .. } = &from {
        record["receipt"] = receipt.clone();
    }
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
    // 悬浮窗（ADR 043 D6）：一行显示在气泡里；新卡片、带 alert 的更新开着“推送时弹出小窗”时弹出小窗。卡片带了 floating = false
    // 的（例如玩家选了弹幕，这一句已经用弹幕显示过了）不显示
    if floating {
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
    }
    // 最近的输出（ADR 073 第 2 期）：一行字、卡片记下是谁发的、摘要（念出来的那句由说话队列自己记）。配置改动的回执不记：
    // 它是改设置的结果，不是谁在往外说话；记了她查“最近太吵”时会把自己的回执也算进去
    if record_in_recent(&from) {
        crate::foundation::output::remember(
            app,
            if push.card.is_some() {
                kotone_core::output::OutputKind::Card
            } else {
                kotone_core::output::OutputKind::Line
            },
            by.clone(),
            &output_summary(&push, &title),
            kotone_core::output::OutputStatus::Delivered,
        );
    }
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

/// 这条要不要记进最近的输出（`output.recent`）：插件推送、卡片记，配置改动的回执不记。
fn record_in_recent(from: &Sender) -> bool {
    !matches!(from, Sender::Receipt { .. })
}

/// 一行字、卡片在最近的输出里的摘要：卡片的 `summary`，没有就是那一行的几格，再没有就是名字。
fn output_summary(push: &Push, title: &str) -> String {
    let summary = push.summary.trim();
    if !summary.is_empty() {
        return summary.to_string();
    }
    let cells: Vec<&str> = push
        .line
        .iter()
        .flat_map(|l| l.cells.iter().map(|c| c.text.trim()))
        .filter(|t| !t.is_empty())
        .collect();
    if cells.is_empty() {
        title.to_string()
    } else {
        cells.join(" · ")
    }
}

// ---------- 配置改动的回执（ADR 073 第 2 期） ----------

/// 回执在聊天记录里的插件 id：界面按它画成回执（摘要、谁改的、「撤销」），不当插件推送。
pub const CONFIG_RECEIPT_PLUGIN: &str = "config";
/// 回执的来源名（界面照 `messages/` 换语言；悬浮窗那一行的来源）。
const CONFIG_RECEIPT_NAME: &str = "设置改动";

/// 一张回执：哪次改动、谁改的、改了哪几项、撤销了没有。
pub struct ConfigReceipt<'a> {
    pub change_id: &'a str,
    /// 谁改的（她、外部 Agent、自动化）。
    pub by: &'a kotone_core::catalog::Caller,
    pub items: &'a [kotone_core::config::ops::Item],
    /// 一句话：“把低紧急度提醒合并等待 300 → 800 毫秒”。
    pub summary: &'a str,
    pub reason: &'a str,
    /// 这次本身是撤销哪一次（`config.revert{change_id}`）。
    pub reverts: Option<&'a str>,
    /// 已经撤销了：谁撤销的、撤销那次的编号。
    pub undone: Option<(&'a kotone_core::catalog::Caller, &'a str)>,
}

/// `config.set` / `config.revert` 改好以后在当前会话落一张回执（ADR 073“玩家定的”第一条：必出、带「撤销」）；撤销以后用同
/// 一个 `change_id` 再放一次就是原地更新成“已撤销”（同一个 key，内容变了）。和卡片同一条路：聊天里一条（不叫模型、不给她
/// 那句）、悬浮窗和游戏里只显示那一行摘要（ADR 066）。
pub fn post_config_receipt(
    app: &AppHandle,
    receipt: &ConfigReceipt<'_>,
) -> Result<PushOutcome, String> {
    let (spec, push, extra) = config_receipt_push(receipt);
    post_from(
        app,
        Sender::Receipt {
            receipt: extra,
            fresh: receipt.undone.is_none(),
        },
        CONFIG_RECEIPT_PLUGIN,
        CONFIG_RECEIPT_NAME,
        &spec,
        push,
        receipt.by,
        true,
    )
}

/// 回执的样子：只有一行（摘要，撤销了前面写“已撤销”），记录里的 `receipt` 给界面画。
fn config_receipt_push(receipt: &ConfigReceipt<'_>) -> (PushSpec, Push, Value) {
    let spec = PushSpec {
        id: CONFIG_RECEIPT_PLUGIN.to_string(),
        title: CONFIG_RECEIPT_NAME.to_string(),
        when: String::new(),
        what: String::new(),
        forms: vec![PushForm::Line],
        until_done: false,
        priority: PushPriority::Normal,
        enabled_by_default: true,
        needs: Vec::new(),
    };
    let line = match receipt.undone {
        Some(_) => format!("已撤销：{}", receipt.summary),
        None => receipt.summary.to_string(),
    };
    let push = Push {
        trigger: CONFIG_RECEIPT_PLUGIN.to_string(),
        key: receipt.change_id.to_string(),
        line: Some(PushLine {
            cells: vec![PushCell {
                text: line,
                tone: None,
            }],
        }),
        tell_her: false,
        ..Push::default()
    }
    .shaped(&spec);
    let extra = json!({
        "changeId": receipt.change_id,
        "by": receipt.by,
        "items": receipt.items,
        "summary": receipt.summary,
        "reason": receipt.reason,
        "reverts": receipt.reverts,
        "state": if receipt.undone.is_some() { "reverted" } else { "applied" },
        "undoneBy": receipt.undone.map(|(by, _)| by),
        "undoneChangeId": receipt.undone.map(|(_, id)| id),
    });
    let mut extra = extra;
    if let Some(name) = caller_name(receipt.by) {
        extra["byName"] = json!(name);
    }
    if let Some(name) = receipt.undone.and_then(|(by, _)| caller_name(by)) {
        extra["undoneByName"] = json!(name);
    }
    (spec, push, extra)
}

/// 回执上“谁改的”要带的名字：自动化是它保存的名字（插件带的、临时程序找不到就是 id），插件是权限表里记的名字（没有就是
/// id）。别的调用方不用（她、玩家、Kotone 自己；外部 Agent 的名字在 `by` 里）。
fn caller_name(caller: &kotone_core::catalog::Caller) -> Option<String> {
    use kotone_core::catalog::Caller;
    match caller {
        Caller::Automation { id, .. } => Some(
            crate::automation::saved_get(id)
                .map(|a| a.name.trim().to_string())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| id.clone()),
        ),
        Caller::Plugin { id } => Some(crate::automation::grants::plugin_name(id)),
        _ => None,
    }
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
/// 卡片在清单里写了点开去哪一页（`[[cards]] page`，第 4 步 8e；英雄联盟的开局战绩进「这局」）：打开插件页的那一页。`card` 是那张
/// 卡片的地址（旧地址也认）。悬浮窗的小窗和几行一起收起。
#[tauri::command]
pub fn auto_card_open(
    app: AppHandle,
    conversation_id: String,
    key: String,
    card: Option<String>,
) -> Result<(), String> {
    crate::foundation::overlay::floating::opened(&app);
    if let Some(win) = app.get_webview_window("main") {
        crate::show_and_focus(&win);
    }
    if let Some((plugin, page)) = card
        .as_deref()
        .and_then(crate::plugins::host::builtin::card_page_of)
    {
        return app
            .emit_to(
                "main",
                crate::plugins::plugins::UI_OPEN_EVENT,
                json!({"uri": page, "plugin": plugin, "byPlayer": true, "standalone": true}),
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

    /// 旧对话里同传以前推送的“这局的同传”卡片（`ui://kotone/interpreter/lines`，第 4 步 6c 随推送删）照同传插件的 `OLD_PAGES` 落到
    /// 这一种一行一行的卡片：地址和这里的一样（界面照它找视图）。
    #[test]
    fn the_old_interpreter_lines_card_lands_on_the_rows_card() {
        assert_eq!(kotone_plugin_interpreter::LINES_CARD, ROWS_PAGE);
        assert_eq!(
            crate::plugins::host::builtin::moved_page(kotone_plugin_interpreter::OLD_LINES_PAGE),
            Some(ROWS_PAGE)
        );
    }

    fn card(summary: &str, key: Option<&str>, tell_her: bool) -> kotone_core::output::args::Card {
        kotone_core::output::args::Card {
            summary: summary.into(),
            key: key.map(str::to_string),
            tell_her,
            ui: None,
            append: None,
            hide_floating: false,
        }
    }

    /// 第 4 步 6b 审查（ADR 071“记进聊天里一局一张的‘这局的同传’卡片”“和现在一样”）：她当同传时每翻好一句
    /// `card {key: "interpreter.match", summary, append: {text: 译文, detail: 原话}}`——同一件事同一个 key、上一句后 10 分钟内的
    /// 进同一张（key 一样，原地更新），卡片里一行一行累积（译文 + 原话，新的在后面），只留最近 30 行、写着一共几行；摘要（悬浮窗
    /// 那一行）是最新一句。隔了 10 分钟以上（下一局）另起一张；别的事（下一次同传）另起一张。没带 append 的照旧只有一行。
    #[test]
    fn her_appended_lines_accumulate_in_one_card_per_match() {
        use kotone_core::output::args::{parse_card, CARD_LINES_KEPT};
        let from = CardFrom::Companion {
            task: "c-task-1".into(),
            label: "这局的同传".into(),
        };
        let said = |text: &str, heard: &str| {
            parse_card(&json!({
                "key": "interpreter.match", "summary": text, "floating": false,
                "append": {"text": text, "detail": heard}
            }))
            .unwrap()
        };
        let mut rows = HashMap::new();
        let t = 1_000_000;
        let (first, fresh, spec, push) = card_parts(
            &from,
            &said("敌人在红房子后面", "Enemy behind the red house"),
            &mut rows,
            t,
        );
        assert!(!fresh);
        assert_eq!(first, format!("c-task-1:interpreter.match@{t}"));
        assert_eq!(spec.forms, [PushForm::Card, PushForm::Line]);
        let (second, _, _, _) = card_parts(
            &from,
            &said("我需要医疗包", "I need a medkit"),
            &mut rows,
            t + 60_000,
        );
        let (third, _, _, push3) = card_parts(
            &from,
            &said("他们从左边绕过来了", "They're flanking left"),
            &mut rows,
            t + 120_000,
        );
        assert_eq!(
            [&second, &third],
            [&first, &first],
            "同一局：同一张，原地更新"
        );
        assert_eq!(push.card.as_ref().unwrap().uri, ROWS_PAGE);
        let page = push3.card.as_ref().unwrap();
        assert_eq!(page.title, "这局的同传");
        assert_eq!(page.data["total"], 3);
        let lines = page.data["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 3, "多行累积，不是只剩最新一句");
        assert_eq!(lines[0]["text"], "敌人在红房子后面");
        assert_eq!(lines[0]["detail"], "Enemy behind the red house");
        assert_eq!(lines[2]["text"], "他们从左边绕过来了");
        assert_eq!(lines[2]["atMs"], t + 120_000);
        assert_eq!(push3.summary, "他们从左边绕过来了", "摘要是最新一句");
        assert_eq!(
            push3.line.as_ref().unwrap().cells[0].text,
            "他们从左边绕过来了"
        );
        // 只留最近 30 行，写着一共几行
        for i in 0..40 {
            card_parts(
                &from,
                &said(&format!("第 {i} 句"), "x"),
                &mut rows,
                t + 130_000 + i,
            );
        }
        let (_, _, _, many) = card_parts(&from, &said("最后一句", "last"), &mut rows, t + 200_000);
        let data = &many.card.as_ref().unwrap().data;
        assert_eq!(data["total"], 44);
        assert_eq!(data["lines"].as_array().unwrap().len(), CARD_LINES_KEPT);
        assert_eq!(data["lines"][CARD_LINES_KEPT - 1]["text"], "最后一句");
        // 下一局（隔了 10 分钟以上）：另起一张
        let later = t + 200_000 + ROWS_GAP_MS + 1;
        let (next, _, _, push) = card_parts(&from, &said("新的一局", "new game"), &mut rows, later);
        assert_eq!(next, format!("c-task-1:interpreter.match@{later}"));
        assert_eq!(push.card.as_ref().unwrap().data["total"], 1);
        // 下一次同传（别的事）：另起一张
        let other = CardFrom::Companion {
            task: "c-task-2".into(),
            label: "这局的同传".into(),
        };
        let (key, _, _, _) = card_parts(&other, &said("另一件", "other"), &mut rows, later);
        assert!(key.starts_with("c-task-2:interpreter.match@"), "{key}");
        // 没带 append：照旧只有一行
        let (key, _, spec, push) =
            card_parts(&from, &card("一句", Some("k"), false), &mut rows, later);
        assert_eq!(key, "c-task-1:k");
        assert_eq!(spec.forms, [PushForm::Line]);
        assert!(push.card.is_none());
    }

    /// 第 4 步 6b 审查（以前 `interpreter.show` 写明“选了弹幕时不显示”）：玩家选了弹幕时同传只出弹幕、不出气泡——技能照设置给
    /// `card` 带 `floating: false`，这张卡片只记进聊天、不在悬浮窗显示（`post_card` 照 [`shows_in_floating`] 定）；缺省照旧显示。
    #[test]
    fn a_card_with_floating_off_stays_out_of_the_floating_window() {
        use kotone_core::output::args::parse_card;
        let skill = kotone_plugin_interpreter::SKILLS[0].1;
        let danmaku = skill
            .lines()
            .find(|l| l.contains("**显示**"))
            .expect("技能里写着怎么显示");
        assert!(
            danmaku.contains("`danmaku` 时：`card` 加上 `floating: false`"),
            "{danmaku}"
        );
        let quiet = parse_card(
            &json!({"summary": "他们从左边来", "key": "interpreter.match", "floating": false}),
        )
        .unwrap();
        assert!(!shows_in_floating(&quiet));
        let shown =
            parse_card(&json!({"summary": "他们从左边来", "key": "interpreter.match"})).unwrap();
        assert!(shows_in_floating(&shown));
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
        let (spec, push) = card_push(&from, &key, &card(" 记得买真眼 ", None, false), None);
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
        let (_, push) = card_push(&from, "k", &card("对面打野 6 级了", None, true), None);
        assert_eq!(push.for_her(), Some("对面打野 6 级了"));

        // 临时程序、没名字的
        let from = automation(None, " ", "run-8", 1);
        let (spec, push) = card_push(&from, "run-8-1", &card("x", None, false), None);
        assert_eq!(
            (spec.id.as_str(), push.trigger.as_str()),
            ("adhoc", "adhoc")
        );
        assert_eq!(spec.title, "自动化");
        assert_eq!(from.shape().1, "自动化");
        // 一行最多 40 字（脚本引擎、参数检查已经挡过，这里再截一次）
        let (_, push) = card_push(&from, "k", &card(&"长".repeat(60), None, false), None);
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
            let (spec, push) = card_push(
                &from,
                "run-3-1",
                &card("对面打野 6 级了", None, tell_her),
                None,
            );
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

    /// 一行字、卡片记进最近的输出（ADR 073 第 2 期）的摘要：卡片的摘要，没有就是那一行的几格，再没有就是名字。
    #[test]
    fn lines_and_cards_are_remembered_by_their_summary() {
        let line = |cells: &[&str]| PushLine {
            cells: cells
                .iter()
                .map(|t| PushCell {
                    text: (*t).into(),
                    tone: None,
                })
                .collect(),
        };
        let with_summary = Push {
            summary: "对面打野 6 级了".into(),
            line: Some(line(&["别的"])),
            ..Push::default()
        };
        assert_eq!(output_summary(&with_summary, "名字"), "对面打野 6 级了");
        let cells = Push {
            line: Some(line(&["大龙 30 秒", " ", "小龙刷新"])),
            ..Push::default()
        };
        assert_eq!(output_summary(&cells, "名字"), "大龙 30 秒 · 小龙刷新");
        assert_eq!(output_summary(&Push::default(), "开局战绩"), "开局战绩");
    }

    /// ADR 073 第 2 期的回执：记录里插件是 `config`、key 是 `change_id`、一行是那句摘要（悬浮窗、游戏里只显示它，ADR 066）、
    /// `receipt` 给界面画「撤销」；不给她那句、不出声。撤销以后同一个 key 再放一次：内容变了（原地更新），一行前面写“已撤销”，
    /// `receipt.state` 是 `reverted`、带谁撤销的。
    #[test]
    fn a_config_receipt_is_a_line_with_an_undo_and_updates_in_place_when_undone() {
        use kotone_core::catalog::Caller;
        use kotone_core::config::ops::Item;
        let her = Caller::companion();
        let items = [Item {
            key: "kotone.output.speech.merge_window_ms".into(),
            label: "低紧急度提醒合并等待".into(),
            before: json!(300),
            after: json!(800),
        }];
        let summary = "把低紧急度提醒合并等待 300 → 800 毫秒";
        let receipt = ConfigReceipt {
            change_id: "cfg-1",
            by: &her,
            items: &items,
            summary,
            reason: "玩家说推送太频繁了",
            reverts: None,
            undone: None,
        };
        let (spec, push, extra) = config_receipt_push(&receipt);
        assert!(push.voice.is_empty() && !push.tell_her && push.card.is_none());
        let mut record =
            pushes::record(CONFIG_RECEIPT_PLUGIN, CONFIG_RECEIPT_NAME, &spec, &push, "");
        record["receipt"] = extra;
        assert_eq!(record["plugin"], "config");
        assert_eq!(record["key"], "cfg-1");
        assert_eq!(record["line"]["cells"][0]["text"], summary);
        assert_eq!(record["receipt"]["state"], "applied");
        assert_eq!(record["receipt"]["changeId"], "cfg-1");
        assert_eq!(record["receipt"]["items"][0]["after"], 800);
        assert_eq!(record["receipt"]["by"]["kind"], "companion");

        let player = Caller::Player;
        let undone = ConfigReceipt {
            undone: Some((&player, "cfg-2")),
            ..receipt
        };
        let (spec, push, extra) = config_receipt_push(&undone);
        let mut again =
            pushes::record(CONFIG_RECEIPT_PLUGIN, CONFIG_RECEIPT_NAME, &spec, &push, "");
        again["receipt"] = extra;
        assert_eq!(again["key"], "cfg-1");
        assert_eq!(
            again["line"]["cells"][0]["text"],
            format!("已撤销：{summary}")
        );
        assert_eq!(again["receipt"]["state"], "reverted");
        assert_eq!(again["receipt"]["undoneChangeId"], "cfg-2");
        assert_ne!(pushes::content_hash(&record), pushes::content_hash(&again));
        assert!(matches!(
            pushes::decide(
                Some(Record {
                    conversation: "c".into(),
                    at_ms: 1,
                    hash: pushes::content_hash(&record),
                    voice: Vec::new(),
                    said: String::new(),
                    legacy: false,
                }),
                pushes::content_hash(&again),
                false
            ),
            Decision::Update(_)
        ));
        // 她改的不带名字（界面写“{名字}改的”）
        assert!(record["receipt"].get("byName").is_none());
    }

    /// 回执上“谁改的”：自动化带名字（这里没有打开自动化库，找不到名字就是 id，不会落成“你改的”）；撤销的人也一样。
    #[test]
    fn a_config_receipt_names_the_automation_that_made_it() {
        use kotone_core::catalog::{Author, Caller};
        let by = Caller::automation("a-1", Author::Player);
        let player = Caller::Player;
        let receipt = ConfigReceipt {
            change_id: "cfg-1",
            by: &by,
            items: &[],
            summary: "把弹幕字号 28 → 32",
            reason: "玩家说弹幕太小",
            reverts: None,
            undone: Some((&player, "cfg-2")),
        };
        let (_, _, extra) = config_receipt_push(&receipt);
        assert_eq!(extra["by"]["kind"], "automation");
        assert_eq!(extra["byName"], "a-1");
        assert!(extra.get("undoneByName").is_none());
    }

    /// 配置改动的回执不记进最近的输出（`output.recent`）：它是改设置的结果，不是谁在往外说话；插件推送、卡片照记。
    #[test]
    fn config_receipts_stay_out_of_recent_outputs() {
        assert!(!record_in_recent(&Sender::Receipt {
            receipt: json!({}),
            fresh: true
        }));
        assert!(record_in_recent(&Sender::Plugin));
        assert!(record_in_recent(&Sender::Card {
            source: "自动化 · 测试".into(),
            in_text: "自动化 · 测试".into(),
            fresh: true
        }));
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
