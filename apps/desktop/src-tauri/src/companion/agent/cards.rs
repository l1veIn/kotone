//! 卡片落进会话（ADR 061 的输出 `card`）的伙伴那一半：对话归伙伴，所以记进对话在这里（以前叫 `push.rs`，ADR 061 第 5 期
//! 改名；同一个 key 原地更新、挪到最后、排着的纯逻辑和卡片的样子在 `kotone_core::output::card`）。ADR 068 收尾（第 9b 期）删了
//! 插件的推送（插件契约里的推送那一路、推送开关、推送的语音），这里只剩卡片：自动化程序里的 `card{}` / `line()`、插件带的自动化的
//! 卡片、外部 Agent 的 `card`、她的后台的 `card`、配置改动的回执。都**不叫模型**，这里管：
//!
//! - **新的还是更新**（`kotone_core::output::card::decide`）：同一个 `来源:key` 内容一样什么都不做；变了就原地改那条（D5），
//!   位置不动、哪里都不滚过去；**带 `alert` 的更新挪到那段对话的最后**（D5 修订，2026-11-27，[`move_to_bottom`]）；新的追加。
//!   目前没有调用方带 `alert`（地基的 `card{}` 没有这一项；英雄联盟阵亡时对面的装备以前靠它挪到最后，加不加待玩家定，见
//!   `automation/lol_tests.rs` 的 `DIFFERENT`），挪到最后这一路留着、测试照查。
//!   上一次的内容记在内存里，Kotone 重启以后去当前对话里找。一次只处理一张（[`serial`]）。
//! - **发到哪段对话**：新的发到当前对话（是主会话的话）；没有就最近的主会话；一段都没有就开一段新的
//!   （[`target_conversation`]，和复盘那条同一个）。普通卡片（`Sender::Card`）只在当前对话里原地更新或挪到最后，
//!   玩家切到新对话后不再回写旧对话，直接按新卡落进当前对话；配置改动的回执（`Sender::Receipt`）撤销时照旧更新原回执卡。
//! - **什么时候记进对话**：照“她正忙时插进来”的规矩（`when_free.rs`）：她空着就马上记；不空就排着，卡片照样马上显示
//!   （界面事件 [`PUSH_EVENT`]），空下来再把卡片和给她的那句一起追加。原地更新、挪到最后：那段对话不在跑就马上改，在跑
//!   就排着、这一轮结束再改；还排着的直接换掉。不插进正在跑的那一轮，也不叫她开口（ADR 039 D3）。
//! - **界面事件** [`PUSH_EVENT`]（聊天页、悬浮窗都听；形状见 [`emit_push`]；事件名是只有推送时起的，不改）：新的一张、原地
//!   更新了、挪到最后了。
//! - **悬浮窗**（ADR 043 D6，`foundation/overlay/floating/mod.rs`）：一行字显示在气泡里；新卡片、开着“来卡片时弹出小窗”
//!   （`agent.autoCards.popup`）就弹出小窗，带 `alert` 的更新再弹一次。点卡片上面那一行打开聊天、定位到这张（[`auto_card_open`]）。
//! - **样子**（[`card_push`]）：宿主照调用方给的合成一张卡片（[`Post`]）：只有一行（`summary`）的一行字，或者带页面的卡片；来源写
//!   “自动化 · 名字”“插件名 · 自动化名”“外部 Agent · 名字”；带了 `tell_her` 才给她那句（不叫模型，说是哪个自动化 / 外部 Agent
//!   放的，摘要按数据附上）。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use kotone_agent::card_record::{self as records, Decision, Record};
use kotone_core::output::card::{Line, Outcome, Page, Post};

use super::*;

/// 让主窗口定位到某张卡片（界面 `chatController`）：`{conversationId, key}`。
pub const FOCUS_EVENT: &str = "kotone://auto-card-focus";
/// 卡片的界面事件（聊天页、悬浮窗都听），形状见 [`emit_push`]。事件名是只有推送时起的，界面照它听，不改。
pub const PUSH_EVENT: &str = "kotone://push";

/// 一次只处理一张卡片：查上一次、记进对话、记下这一次是一件事（两张同 key 的同时来，后一张看得到前一张）。
/// 锁的先后：它在最外面（再“桌子”、再 `Inner`），别处不拿它。
fn serial() -> &'static Mutex<()> {
    static SERIAL: OnceLock<Mutex<()>> = OnceLock::new();
    SERIAL.get_or_init(Mutex::default)
}

/// 卡片是谁放的：给她的那句说法不一样、回执另外带一份数据。
#[derive(Clone, PartialEq, Eq)]
enum Sender {
    /// 自动化、外部 Agent 的卡片（[`post_card`]）：来源（“自动化 · 名字”）、给她的那句正文里的称呼（[`CardFrom::in_text`]）、
    /// `key` 是不是每次都是新的（不用去对话里找）。
    Card {
        source: String,
        in_text: String,
        fresh: bool,
    },
    /// 配置改动的回执（[`post_config_receipt`]，ADR 073 第 2 期）：记录里多一个 `receipt`（界面照它画摘要和「撤销」）；
    /// `fresh` = 第一次放（`key` 是新的 `change_id`，不用去对话里找）。
    Receipt { receipt: Value, fresh: bool },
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

/// 放一张卡片（ADR 061 的输出 `card`：程序里的 `card{}` / `line()`、外部 Agent 的 `card`）：Kotone
/// 聊天里记一条、悬浮窗显示一行（`summary`），不调用模型、不出声；同一个 key 原地更新；带了 `tell_her` 才附一条给她的那句
/// （不叫模型，她之后在对话里看得到）。她正忙时先排着，界面照样马上显示。合成的样子见 [`card_push`]。
///
/// `caller` 是放卡片的那一方（那条自动化、那个外部 Agent）：记进最近的输出（`output.recent`，ADR 073 第 2 期）时记的是它。
/// 卡片不出声，没有合成费用。
pub fn post_card(
    app: &AppHandle,
    from: &CardFrom,
    card: &kotone_core::output::args::Card,
    caller: &kotone_core::catalog::Caller,
) -> Result<Outcome, String> {
    let (_, fresh, post) = card_parts(from, card, &mut rows().lock().unwrap(), now_ms());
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
        post,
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
) -> (String, bool, Post) {
    let (key, fresh) = from.key(card.key.as_deref());
    let (key, lines) = match &card.append {
        Some(line) => {
            let (key, data) = append_row(rows, &key, line, now_ms);
            (key, Some(data))
        }
        None => (key, None),
    };
    let post = card_push(from, &key, card, lines);
    (key, fresh, post)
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
    let (_, fresh, post) = card_parts(from, card, &mut rows().lock().unwrap(), now_ms());
    let (plugin, plugin_name, _, _) = from.shape();
    let sender = Sender::Card {
        source: plugin_name.clone(),
        in_text: from.in_text(),
        fresh,
    };
    let record = post.record(&plugin, &plugin_name);
    let messages = new_messages(&sender, &post, record, now_ms());
    let conversation = target_conversation(store)?;
    super::when_free::post_locked(
        &Mutex::new(Inner::default()),
        store,
        &mut records::Desk::default(),
        &conversation,
        &messages,
        IfBusy::Wait,
        // 她空着（测试里没有在跑的一轮）：马上记进对话
        true,
    );
    Ok(conversation)
}

/// 卡片的样子：插件 `automation`（外部 Agent 是 `external-agent`，插件带的自动化是那个插件），`trigger` = 自动化 id
/// （临时程序 `adhoc`）、`title` = 自动化的名字（外部 Agent 的名字），只有一行（显示几秒就收起），一格就是 `summary`（最多 40 字，
/// [`kotone_core::output::card::Cell::ONE_CELL_MAX_CHARS`]）；`tell_her` 才给她那句（就是这句摘要）。**带了界面**（`ui`，只有插件
/// 带的自动化能带，ADR 067 第 3 期）：是一张插件页面的卡片（聊天里 inline，悬浮窗只显示 `summary`，ADR 066），不另写一行。
///
/// **追加行的**（`lines`，[`append_row`] 算好的数据）：一张 Kotone 自己画的卡片（[`ROWS_PAGE`]，聊天里一行一行），同时还是一行
/// （`summary`，悬浮窗的气泡里显示的那句）。
fn card_push(
    from: &CardFrom,
    key: &str,
    card: &kotone_core::output::args::Card,
    lines: Option<Value>,
) -> Post {
    let (_, _, id, title) = from.shape();
    let rows = lines.is_some();
    let page = match lines {
        Some(data) => Some(Page {
            title: title.clone(),
            uri: ROWS_PAGE.to_string(),
            params: Value::Null,
            data,
        }),
        None => card.ui.as_ref().map(|ui| Page {
            title: title.clone(),
            uri: ui.uri.clone(),
            params: ui.params.clone(),
            data: ui.data.clone(),
        }),
    };
    // 带页面的（一行一行的那种除外）不另写一行：悬浮窗只显示摘要。好坏（`tone`，第 11b 期）：一行字的写在那一格里（和以前推送
    // 一格的颜色同一个存盘格式），带页面的卡片写在记录的 `tone`（摘要上色）；没带就都不写
    let line = (rows || page.is_none()).then(|| {
        let mut line = Line::sentence(card.summary.clone());
        line.cells[0].tone = card.tone;
        line
    });
    let tone = if line.is_some() { None } else { card.tone };
    Post {
        trigger: id,
        title,
        key: key.to_string(),
        page,
        line,
        summary: card.summary.clone(),
        tell_her: card.tell_her,
        alert: false,
        tone,
    }
    .shaped()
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

/// 给她的那句（带了 `tell_her` 才有，内容是 `summary`；不叫模型，她之后在对话里看得到）：说是哪个自动化 / 外部 Agent 放的
/// （[`records::card_note`]）。`in_text` 是正文里的称呼（外部 Agent 只写“外部 Agent”，[`CardFrom::in_text`]），`source` 是附件的
/// 标签（“自动化 · 名字”“外部 Agent · 名字”）。
fn note_for(from: &Sender, summary: &str, at_ms: u64) -> Message {
    match from {
        Sender::Card {
            source, in_text, ..
        } => records::card_note(in_text, source, summary, at_ms),
        Sender::Receipt { .. } => {
            records::card_note(CONFIG_RECEIPT_NAME, CONFIG_RECEIPT_NAME, summary, at_ms)
        }
    }
}

/// 记进对话、发界面事件、弹悬浮窗、记进最近的输出。`by`：放卡片的那一方（最近的输出里记它）。
#[allow(clippy::too_many_arguments)]
fn post_from(
    app: &AppHandle,
    from: Sender,
    plugin: &str,
    plugin_name: &str,
    post: Post,
    by: &kotone_core::catalog::Caller,
    floating: bool,
) -> Result<Outcome, String> {
    let _one = serial().lock().unwrap();
    let id = records::id(plugin, &post.key);
    let remembered = desk().lock().unwrap().record(&id).cloned();
    let store = store(app)?;
    let previous = resolve_previous(&store, remembered, &from, &id)?;
    let mut record = post.record(plugin, plugin_name);
    if let Sender::Receipt { receipt, .. } = &from {
        record["receipt"] = receipt.clone();
    }
    let hash = records::content_hash(&record);
    let posted = match records::decide(previous, hash, post.alert) {
        Decision::Unchanged => return Ok(Outcome::Unchanged),
        Decision::Post => post_new(app, &from, &post, record, &id)?,
        Decision::Update(previous) => {
            update(app, &from, plugin_name, &post, record, &id, previous)?
        }
        Decision::Move(previous) => {
            move_to_bottom(app, &from, plugin_name, &post, record, &id, previous)?
        }
    };
    desk().lock().unwrap().remember(
        id.clone(),
        Record {
            conversation: posted.conversation.clone(),
            at_ms: posted.at_ms,
            hash,
            legacy: false,
        },
    );
    let title = records::shown_title(push_record(&posted.notice)).to_string();
    // 悬浮窗（ADR 043 D6）：一行字显示在气泡里（显示几秒就收起）；新卡片、带 alert 的更新开着“来卡片时弹出小窗”时弹出小窗。
    // 卡片带了 floating = false 的（例如玩家选了弹幕，这一句已经用弹幕显示过了）不显示
    if floating {
        crate::foundation::overlay::floating::pushed(
            app,
            crate::foundation::overlay::floating::Pushed {
                plugin,
                plugin_name,
                conversation_id: &posted.conversation,
                key: post.key.trim(),
                line: post.line.as_ref(),
                until_done: false,
                card: post.page.is_some(),
                posted: posted.outcome == Outcome::Posted,
                alert: post.alert,
            },
        );
    }
    // 最近的输出（ADR 073 第 2 期）：一行字、卡片记下是谁发的、摘要。配置改动的回执不记：它是改设置的结果，不是谁在往外
    // 说话；记了她查“最近太吵”时会把自己的回执也算进去
    if record_in_recent(&from) {
        crate::foundation::output::remember(
            app,
            if post.page.is_some() {
                kotone_core::output::OutputKind::Card
            } else {
                kotone_core::output::OutputKind::Line
            },
            by.clone(),
            &output_summary(&post, &title),
            kotone_core::output::OutputStatus::Delivered,
        );
    }
    log::log(&format!(
        "card: {plugin} {}「{title}」（{}，对话 {}{}）",
        match posted.outcome {
            Outcome::Updated if posted.moved => "更新了（挪到最后）",
            Outcome::Updated => "更新了",
            _ => "放了",
        },
        post.key.trim(),
        posted.conversation,
        if posted.held {
            "，等她这一轮说完再记进对话"
        } else {
            ""
        }
    ));
    Ok(posted.outcome)
}

/// 这条要不要记进最近的输出（`output.recent`）：卡片记，配置改动的回执不记。
fn record_in_recent(from: &Sender) -> bool {
    !matches!(from, Sender::Receipt { .. })
}

/// 一行字、卡片在最近的输出里的摘要：卡片的 `summary`，没有就是那一行的几格，再没有就是名字。
fn output_summary(post: &Post, title: &str) -> String {
    let summary = post.summary.trim();
    if !summary.is_empty() {
        return summary.to_string();
    }
    let cells: Vec<&str> = post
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

/// 回执在聊天记录里的插件 id：界面按它画成回执（摘要、谁改的、「撤销」），不当插件的卡片。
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
) -> Result<Outcome, String> {
    let (post, extra) = config_receipt_push(receipt);
    post_from(
        app,
        Sender::Receipt {
            receipt: extra,
            fresh: receipt.undone.is_none(),
        },
        CONFIG_RECEIPT_PLUGIN,
        CONFIG_RECEIPT_NAME,
        post,
        receipt.by,
        true,
    )
}

/// 回执的样子：只有一行（摘要，撤销了前面写“已撤销”），记录里的 `receipt` 给界面画。
fn config_receipt_push(receipt: &ConfigReceipt<'_>) -> (Post, Value) {
    let line = match receipt.undone {
        Some(_) => format!("已撤销：{}", receipt.summary),
        None => receipt.summary.to_string(),
    };
    let post = Post {
        trigger: CONFIG_RECEIPT_PLUGIN.to_string(),
        title: CONFIG_RECEIPT_NAME.to_string(),
        key: receipt.change_id.to_string(),
        line: Some(Line::sentence(line)),
        ..Post::default()
    }
    .shaped();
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
    (post, extra)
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
    outcome: Outcome,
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
    records::record_of(notice).unwrap_or(&EMPTY)
}

/// 在指定对话里找上一次那条（卡片、旧的自动卡片都认得）。
fn find_in_conversation(
    store: &ConversationStore,
    conversation: &str,
    id: &str,
) -> Result<Option<Record>, String> {
    Ok(store
        .load(conversation)?
        .and_then(|c| records::find(&c.messages, id).and_then(|m| Record::of(conversation, m))))
}

/// 查这张卡片上一次的记录，供 [`records::decide`] 判断是新放、原地更新、挪到最后还是没变。
///
/// - `Sender::Card` 不跨会话回写：先看当前目标会话（[`target_conversation`]）。若 `desk` 记着的上一次
///   在别的会话里（玩家已经切到了新会话），不要回写旧会话，改为只在当前会话里查找（新会话里没有即返回
///   `None`，按新卡片落进当前会话，再由调用方把 `desk` 里的记录更新指向新会话）。
/// - `Sender::Receipt`（配置改动回执）撤销时必须照旧原地更新原回执卡，即使玩家已经切到新会话也保留
///   `desk` 里的跨会话记录。
fn resolve_previous(
    store: &ConversationStore,
    remembered: Option<Record>,
    from: &Sender,
    id: &str,
) -> Result<Option<Record>, String> {
    match from {
        Sender::Card { fresh: true, .. } => Ok(None),
        Sender::Card { fresh: false, .. } => {
            let current = target_conversation(store)?;
            match remembered {
                Some(r) if r.conversation == current => Ok(Some(r)),
                _ => find_in_conversation(store, &current, id),
            }
        }
        Sender::Receipt { fresh: true, .. } => Ok(remembered),
        Sender::Receipt { fresh: false, .. } => match remembered {
            Some(r) => Ok(Some(r)),
            None => {
                let current = target_conversation(store)?;
                find_in_conversation(store, &current, id)
            }
        },
    }
}

/// 新的一张记进对话的样子：卡片那条（`Notice`，不发给模型）+ 给她的那句（带了 `tell_her` 才有，ADR 061）。来源名
/// （`pluginName`）在记录里。
fn new_messages(from: &Sender, post: &Post, record: Value, at_ms: u64) -> Vec<Message> {
    let plugin_name = record["pluginName"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let mut messages = vec![records::notice(&plugin_name, record, at_ms)];
    if let Some(summary) = post.for_her() {
        messages.push(note_for(from, summary, at_ms));
    }
    messages
}

/// 新的一张：卡片那条 + 给她的那句（带了 `tell_her` 才有），追加在当前主会话末尾。
fn post_new(
    app: &AppHandle,
    from: &Sender,
    card: &Post,
    record: Value,
    id: &str,
) -> Result<Pushed, String> {
    let store = store(app)?;
    let conversation = target_conversation(&store)?;
    let at_ms = now_ms();
    let messages = new_messages(from, card, record, at_ms);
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
        outcome: Outcome::Posted,
        conversation,
        at_ms,
        notice,
        held,
        moved: false,
    })
}

/// 同一个 key、内容变了、不带 alert：原地改上一次那条（D5），位置不动。带了 `tell_her` 再追加一条给她的；那段对话没了就当
/// 新的发。
fn update(
    app: &AppHandle,
    from: &Sender,
    plugin_name: &str,
    card: &Post,
    mut record: Value,
    id: &str,
    previous: Record,
) -> Result<Pushed, String> {
    let now = now_ms();
    record["updatedAtMs"] = json!(now);
    let notice = records::notice(plugin_name, record.clone(), previous.at_ms);
    let conversation = previous.conversation;
    let held = match replace(app, &conversation, &notice)? {
        Posted::Saved | Posted::Steered => false,
        Posted::Held => true,
        Posted::Gone => {
            // 上一次那段对话被删了：当成新的一条发到当前对话
            desk().lock().unwrap().forget(id);
            record.as_object_mut().map(|r| r.remove("updatedAtMs"));
            return post_new(app, from, card, record, id);
        }
    };
    emit_push(app, "updated", &conversation, &notice, held, card.alert);
    if let Some(summary) = card.for_her() {
        let note = note_for(from, summary, now);
        if let Err(e) = post(app, &conversation, &[note], IfBusy::Wait) {
            log::log(&format!("card: 更新带的那句没记进对话：{e}"));
        }
    }
    Ok(Pushed {
        outcome: Outcome::Updated,
        conversation,
        at_ms: previous.at_ms,
        notice,
        held,
        moved: false,
    })
}

/// 同一个 key、内容变了、带 alert（要提醒玩家）：挪到上一次那段对话的最后（D5 修订）——拿掉原来那条和跟着它的那句，用新
/// 内容、新时间追加在末尾，同一个 `来源:key` 仍然只有一条；带了 `tell_her` 就是这次的那句跟在后面，没带就把原来那句挪过来
/// （`kotone_core::output::card::apply_move`）。于是聊天页、悬浮窗看到它都在最新的位置，不跳回原处。那段对话没了就当新的发。
fn move_to_bottom(
    app: &AppHandle,
    from: &Sender,
    plugin_name: &str,
    card: &Post,
    mut record: Value,
    id: &str,
    previous: Record,
) -> Result<Pushed, String> {
    let now = now_ms();
    record["updatedAtMs"] = json!(now);
    let notice = records::notice(plugin_name, record.clone(), now);
    let mut moved = vec![notice.clone()];
    if let Some(summary) = card.for_her() {
        moved.push(note_for(from, summary, now));
    }
    let conversation = previous.conversation;
    let held = match move_to_end(app, &conversation, &moved)? {
        Posted::Saved | Posted::Steered => false,
        Posted::Held => true,
        Posted::Gone => {
            // 上一次那段对话被删了：当成新的一条发到当前对话
            desk().lock().unwrap().forget(id);
            record.as_object_mut().map(|r| r.remove("updatedAtMs"));
            return post_new(app, from, card, record, id);
        }
    };
    emit_push(app, "moved", &conversation, &notice, held, true);
    Ok(Pushed {
        outcome: Outcome::Updated,
        conversation,
        at_ms: now,
        notice,
        held,
        moved: true,
    })
}

/// 卡片的界面事件 [`PUSH_EVENT`]（聊天页、悬浮窗都听）：
///
/// ```text
/// { kind: "posted" | "updated" | "moved", conversationId, plugin, trigger, key,
///   held,      // 还排着没记进对话（她在忙）；界面照样马上显示
///   alert,     // 带 alert 的更新（moved 总是 true）：悬浮窗把卡片再弹一次
///   message }  // 整条 Notice（role = notice，push 字段见 kotone_core::output::card::Post::record）
/// ```
///
/// `posted`：这个 key 第一次放（记进对话时还会照常来一条 `kotone://agent-event` 的 `appended`，同一条，界面按标识去重）。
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

/// 某段对话里排着、还没记进对话的卡片（新的、排着的更新；界面重新读对话时照样显示：同一个标识的原地换掉，没有的放在
/// 最后面）。命令名是只有自动卡片时起的，不改。
#[tauri::command]
pub fn agent_held_cards(id: String) -> Vec<Message> {
    held_cards(&id)
}

/// 玩家在悬浮窗里点了卡片上面那一行（或“打开 Kotone”）：打开 Kotone 的聊天页，定位到那张卡片。这是玩家自己的动作，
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
            tone: None,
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
        let (first, fresh, post) = card_parts(
            &from,
            &said("敌人在红房子后面", "Enemy behind the red house"),
            &mut rows,
            t,
        );
        assert!(!fresh);
        assert_eq!(first, format!("c-task-1:interpreter.match@{t}"));
        assert!(post.page.is_some() && post.line.is_some(), "卡片和一行都有");
        let (second, _, _) = card_parts(
            &from,
            &said("我需要医疗包", "I need a medkit"),
            &mut rows,
            t + 60_000,
        );
        let (third, _, post3) = card_parts(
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
        assert_eq!(post.page.as_ref().unwrap().uri, ROWS_PAGE);
        let page = post3.page.as_ref().unwrap();
        assert_eq!(page.title, "这局的同传");
        assert_eq!(page.data["total"], 3);
        let lines = page.data["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 3, "多行累积，不是只剩最新一句");
        assert_eq!(lines[0]["text"], "敌人在红房子后面");
        assert_eq!(lines[0]["detail"], "Enemy behind the red house");
        assert_eq!(lines[2]["text"], "他们从左边绕过来了");
        assert_eq!(lines[2]["atMs"], t + 120_000);
        assert_eq!(post3.summary, "他们从左边绕过来了", "摘要是最新一句");
        assert_eq!(
            post3.line.as_ref().unwrap().cells[0].text,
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
        let (_, _, many) = card_parts(&from, &said("最后一句", "last"), &mut rows, t + 200_000);
        let data = &many.page.as_ref().unwrap().data;
        assert_eq!(data["total"], 44);
        assert_eq!(data["lines"].as_array().unwrap().len(), CARD_LINES_KEPT);
        assert_eq!(data["lines"][CARD_LINES_KEPT - 1]["text"], "最后一句");
        // 下一局（隔了 10 分钟以上）：另起一张
        let later = t + 200_000 + ROWS_GAP_MS + 1;
        let (next, _, post) = card_parts(&from, &said("新的一局", "new game"), &mut rows, later);
        assert_eq!(next, format!("c-task-1:interpreter.match@{later}"));
        assert_eq!(post.page.as_ref().unwrap().data["total"], 1);
        // 下一次同传（别的事）：另起一张
        let other = CardFrom::Companion {
            task: "c-task-2".into(),
            label: "这局的同传".into(),
        };
        let (key, _, _) = card_parts(&other, &said("另一件", "other"), &mut rows, later);
        assert!(key.starts_with("c-task-2:interpreter.match@"), "{key}");
        // 没带 append：照旧只有一行
        let (key, _, post) = card_parts(&from, &card("一句", Some("k"), false), &mut rows, later);
        assert_eq!(key, "c-task-1:k");
        assert!(post.line.is_some(), "只有一行");
        assert!(post.page.is_none());
    }

    /// 玩家选了弹幕时同传只出弹幕、不出气泡——自带自动化 `listen.luau` 照 `prefs.display == "danmaku"` 给
    /// `card` 带 `floating = false`，这张卡片只记进聊天、不在悬浮窗显示（`post_card` 照 [`shows_in_floating`] 定）；缺省照旧显示。
    #[test]
    fn a_card_with_floating_off_stays_out_of_the_floating_window() {
        use kotone_core::output::args::parse_card;
        let listen_luau = kotone_plugin_interpreter::AUTOMATIONS
            .iter()
            .find(|(name, _)| *name == "listen.luau")
            .expect("同传带有 listen.luau")
            .1;
        assert!(
            listen_luau.contains("prefs.display == \"danmaku\"")
                && listen_luau.contains("floating = not is_danmaku"),
            "listen.luau 应根据 danmaku 设置关闭悬浮窗卡片"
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

    /// 测试清单 19 + ADR 061：自动化的卡片（程序里的 `card{}` / `line()`，以前的 `push()`）在聊天里的记录和以前插件推送同一个
    /// 形状（界面照 `PushRecord` 画、悬浮窗显示一行）：插件 `automation`、来源写“自动化 · 名字”（ADR 061 卡片上写哪条自动化发的）、
    /// trigger = 自动化 id（临时程序 `adhoc`）、title = 自动化名字、只有一行（summary）；没带 key 的每张都是新的
    /// （`<执行记录 id>-<第几张>`），带了 key 的按这条自动化分开、原地更新。
    #[test]
    fn an_automation_card_is_a_one_line_push_from_the_automation() {
        let from = automation(Some("a-1"), "提醒买眼", "run-7", 2);
        let (key, fresh) = from.key(None);
        assert_eq!((key.as_str(), fresh), ("run-7-2", true));
        let post = card_push(&from, &key, &card(" 记得买真眼 ", None, false), None);
        let (plugin, plugin_name, _, _) = from.shape();
        let record = post.record(&plugin, &plugin_name);
        assert_eq!(
            record,
            json!({
                "plugin": "automation", "pluginName": "自动化 · 提醒买眼", "trigger": "a-1", "title": "提醒买眼",
                "key": "run-7-2", "line": {"cells": [{"text": "记得买真眼"}]},
            })
        );
        assert!(post.page.is_none(), "没有页面");
        assert_eq!(post.for_her(), None, "没带 tell_her 她看不到");
        assert_eq!(
            records::id(AUTOMATION_PUSH_PLUGIN, &post.key),
            "automation:run-7-2"
        );
        // 带了 key：同一条自动化的同一个 key 原地更新（要去对话里找上一次）；临时程序按执行记录分
        assert_eq!(from.key(Some("jungle")), ("a-1:jungle".to_string(), false));
        assert_eq!(
            automation(None, "x", "run-9", 1).key(Some("jungle")),
            ("run-9:jungle".to_string(), false)
        );
        // tell_her：给她的那句就是摘要
        let post = card_push(&from, "k", &card("对面打野 6 级了", None, true), None);
        assert_eq!(post.for_her(), Some("对面打野 6 级了"));

        // 临时程序、没名字的
        let from = automation(None, " ", "run-8", 1);
        let post = card_push(&from, "run-8-1", &card("x", None, false), None);
        assert_eq!(post.trigger, "adhoc");
        assert_eq!(post.title, "自动化");
        assert_eq!(from.shape().1, "自动化");
        // 一行最多 40 字（脚本引擎、参数检查已经挡过，这里再截一次）
        let post = card_push(&from, "k", &card(&"长".repeat(60), None, false), None);
        let cell = &post.line.unwrap().cells[0].text;
        assert_eq!(
            cell.chars().count(),
            kotone_core::output::card::Cell::ONE_CELL_MAX_CHARS
        );
    }

    /// 第 11b 期（玩家 2026-12-05 定）：`line` / `card` 的 `tone` 记进对话的样子——一行字的写在那一格里（和以前推送一格的颜色
    /// 同一个存盘格式 `{"text", "tone"}`），带页面的卡片写在记录的 `tone`；没带的一个字节都不变。程序里的（自动化、插件带的
    /// 自动化）、外部 Agent 的、她的后台的四种来源同一条路（参数照地基 `parse_card` 认）。
    #[test]
    fn a_toned_line_is_recorded_like_a_toned_cell_of_an_old_push() {
        use kotone_core::output::args::parse_card;
        use kotone_core::output::card::Tone;
        let senders = [
            automation(Some("a-1"), "赛点", "run-7", 1),
            CardFrom::PluginAutomation {
                plugin: "cs2".into(),
                plugin_name: "CS2".into(),
                id: "cs2.match-point".into(),
                name: "赛点".into(),
                run: "run-8".into(),
                n: 1,
            },
            CardFrom::ExternalAgent {
                name: "Claude".into(),
                connection: Some("c-1".into()),
            },
            CardFrom::Companion {
                task: "c-task-1".into(),
                label: "盯着比分".into(),
            },
        ];
        for from in &senders {
            let (plugin, plugin_name, _, _) = from.shape();
            let plain = parse_card(&json!({"summary": "赛点 · 我们 12 : 10 对面"})).unwrap();
            let toned = parse_card(&json!({"summary": "赛点 · 我们 12 : 10 对面", "tone": "good"}))
                .unwrap();
            let record = |card| {
                serde_json::to_string(
                    &card_push(from, "k", card, None).record(&plugin, &plugin_name),
                )
                .unwrap()
            };
            let before = record(&plain);
            let after = record(&toned);
            assert!(
                before.ends_with(r#""line":{"cells":[{"text":"赛点 · 我们 12 : 10 对面"}]}}"#),
                "{before}"
            );
            assert_eq!(
                after,
                before.replace(
                    r#"{"text":"赛点 · 我们 12 : 10 对面"}"#,
                    r#"{"text":"赛点 · 我们 12 : 10 对面","tone":"good"}"#
                ),
                "只多了那一格的 tone"
            );
        }
        // 带页面的卡片（插件带的自动化）：摘要上色，记录里多一个 tone；没带的不写
        let from = &senders[1];
        let (plugin, plugin_name, _, _) = from.shape();
        let mut card = parse_card(&json!({"summary": "对面下包了", "tone": "bad"})).unwrap();
        card.ui = Some(
            kotone_core::output::args::card_ui("ui://cs2/cards/bomb", json!(null), json!({"a": 1}))
                .unwrap(),
        );
        let post = card_push(from, "k", &card, None);
        assert_eq!(post.tone, Some(Tone::Bad));
        let record = post.record(&plugin, &plugin_name);
        assert_eq!(record["tone"], "bad");
        assert!(record.get("line").is_none());
        card.tone = None;
        assert!(card_push(from, "k", &card, None)
            .record(&plugin, &plugin_name)
            .get("tone")
            .is_none());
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
            let post = card_push(
                &from,
                "run-3-1",
                &card("对面打野 6 级了", None, tell_her),
                None,
            );
            let record = post.record(&plugin, &plugin_name);
            assert_eq!(record["pluginName"], "自动化 · 打野提醒");
            let messages = new_messages(&sender, &post, record, 7);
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
                assert_eq!(source, records::SOURCE);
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
        } = note_for(&sender, "查好了", 1)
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
        } = note_for(&sender, "某人拿了龙", 1)
        else {
            panic!("要是给她的用户消息")
        };
        assert_eq!(source, records::SOURCE);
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
    }

    /// 一行字、卡片记进最近的输出（ADR 073 第 2 期）的摘要：卡片的摘要，没有就是那一行的几格，再没有就是名字。
    #[test]
    fn lines_and_cards_are_remembered_by_their_summary() {
        let line = |cells: &[&str]| Line {
            cells: cells
                .iter()
                .map(|t| kotone_core::output::card::Cell {
                    text: (*t).into(),
                    tone: None,
                })
                .collect(),
        };
        let with_summary = Post {
            summary: "对面打野 6 级了".into(),
            line: Some(line(&["别的"])),
            ..Post::default()
        };
        assert_eq!(output_summary(&with_summary, "名字"), "对面打野 6 级了");
        let cells = Post {
            line: Some(line(&["大龙 30 秒", " ", "小龙刷新"])),
            ..Post::default()
        };
        assert_eq!(output_summary(&cells, "名字"), "大龙 30 秒 · 小龙刷新");
        assert_eq!(output_summary(&Post::default(), "开局战绩"), "开局战绩");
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
            switch: false,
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
        let (post, extra) = config_receipt_push(&receipt);
        assert!(!post.tell_her && post.page.is_none());
        let mut record = post.record(CONFIG_RECEIPT_PLUGIN, CONFIG_RECEIPT_NAME);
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
        let (post, extra) = config_receipt_push(&undone);
        let mut again = post.record(CONFIG_RECEIPT_PLUGIN, CONFIG_RECEIPT_NAME);
        again["receipt"] = extra;
        assert_eq!(again["key"], "cfg-1");
        assert_eq!(
            again["line"]["cells"][0]["text"],
            format!("已撤销：{summary}")
        );
        assert_eq!(again["receipt"]["state"], "reverted");
        assert_eq!(again["receipt"]["undoneChangeId"], "cfg-2");
        assert_ne!(
            records::content_hash(&record),
            records::content_hash(&again)
        );
        assert!(matches!(
            records::decide(
                Some(Record {
                    conversation: "c".into(),
                    at_ms: 1,
                    hash: records::content_hash(&record),
                    legacy: false,
                }),
                records::content_hash(&again),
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
        let (_, extra) = config_receipt_push(&receipt);
        assert_eq!(extra["by"]["kind"], "automation");
        assert_eq!(extra["byName"], "a-1");
        assert!(extra.get("undoneByName").is_none());
    }

    /// 内存与对话存储这一层的发卡/更新/挪动流程（不含 `AppHandle` 的事件推送与悬浮窗），
    /// 与 [`post_from`] 共用 [`resolve_previous`]、[`records::decide`] 和 `when_free::*_locked`。
    #[allow(clippy::too_many_arguments)]
    fn post_in_store(
        inner: &Mutex<Inner>,
        store: &ConversationStore,
        desk: &mut records::Desk,
        from: &Sender,
        plugin: &str,
        plugin_name: &str,
        post: &Post,
        at_ms: u64,
    ) -> Result<(Outcome, String), String> {
        let id = records::id(plugin, &post.key);
        let mut record = post.record(plugin, plugin_name);
        if let Sender::Receipt { receipt, .. } = from {
            record["receipt"] = receipt.clone();
        }
        let hash = records::content_hash(&record);
        let previous = resolve_previous(store, desk.record(&id).cloned(), from, &id)?;
        let (outcome, conversation, saved_at_ms) = match records::decide(previous, hash, post.alert)
        {
            Decision::Unchanged => return Ok((Outcome::Unchanged, String::new())),
            Decision::Post => {
                let conversation = target_conversation(store)?;
                let messages = new_messages(from, post, record, at_ms);
                let posted = super::when_free::post_locked(
                    inner,
                    store,
                    desk,
                    &conversation,
                    &messages,
                    IfBusy::Wait,
                    true,
                );
                if posted == Posted::Gone {
                    desk.forget(&id);
                    return Err("那段对话刚被删了".into());
                }
                (Outcome::Posted, conversation, at_ms)
            }
            Decision::Update(previous) => {
                let mut updated = record.clone();
                updated["updatedAtMs"] = json!(at_ms);
                let notice = records::notice(plugin_name, updated, previous.at_ms);
                let conversation = previous.conversation;
                match super::when_free::replace_queued_locked(
                    inner,
                    store,
                    desk,
                    &conversation,
                    &notice,
                ) {
                    Posted::Gone => {
                        desk.forget(&id);
                        let conversation = target_conversation(store)?;
                        let messages = new_messages(from, post, record, at_ms);
                        super::when_free::post_locked(
                            inner,
                            store,
                            desk,
                            &conversation,
                            &messages,
                            IfBusy::Wait,
                            true,
                        );
                        (Outcome::Posted, conversation, at_ms)
                    }
                    _ => (Outcome::Updated, conversation, previous.at_ms),
                }
            }
            Decision::Move(previous) => {
                let mut moved_record = record.clone();
                moved_record["updatedAtMs"] = json!(at_ms);
                let notice = records::notice(plugin_name, moved_record, at_ms);
                let mut moved = vec![notice];
                if let Some(summary) = post.for_her() {
                    moved.push(note_for(from, summary, at_ms));
                }
                let conversation = previous.conversation;
                match super::when_free::move_queued_locked(
                    inner,
                    store,
                    desk,
                    &conversation,
                    &moved,
                ) {
                    Posted::Gone => {
                        desk.forget(&id);
                        let conversation = target_conversation(store)?;
                        let messages = new_messages(from, post, record, at_ms);
                        super::when_free::post_locked(
                            inner,
                            store,
                            desk,
                            &conversation,
                            &messages,
                            IfBusy::Wait,
                            true,
                        );
                        (Outcome::Posted, conversation, at_ms)
                    }
                    _ => (Outcome::Updated, conversation, at_ms),
                }
            }
        };
        desk.remember(
            id,
            Record {
                conversation: conversation.clone(),
                at_ms: saved_at_ms,
                hash,
                legacy: false,
            },
        );
        Ok((outcome, conversation))
    }

    fn new_main_conversation(store: &ConversationStore) -> String {
        let mut c = store.create();
        store.save(&mut c).unwrap();
        store.set_current(Some(&c.id)).unwrap();
        c.id
    }

    fn card_texts(store: &ConversationStore, conversation: &str) -> Vec<String> {
        store
            .load(conversation)
            .unwrap()
            .unwrap()
            .messages
            .iter()
            .filter_map(|m| records::record_of(m))
            .map(|r| {
                r["line"]["cells"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }

    /// 同一会话内同 key 的 `Sender::Card` 仍原地更新（不追加新条、内容更新），带 `alert` 的照旧挪到末尾。
    #[test]
    fn same_key_card_still_updates_in_place_within_the_same_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConversationStore::open(dir.path()).unwrap();
        let inner = Mutex::new(Inner::default());
        let mut desk = records::Desk::default();
        let c1 = new_main_conversation(&store);

        let from = automation(Some("a-1"), "状态", "run-1", 1);
        let (plugin, plugin_name, _, _) = from.shape();
        let (key, fresh) = from.key(Some("status"));
        assert!(!fresh);
        let sender = Sender::Card {
            source: plugin_name.clone(),
            in_text: from.in_text(),
            fresh,
        };

        let first = card_push(&from, &key, &card("第一版", Some("status"), false), None);
        assert_eq!(
            post_in_store(
                &inner,
                &store,
                &mut desk,
                &sender,
                &plugin,
                &plugin_name,
                &first,
                100
            )
            .unwrap(),
            (Outcome::Posted, c1.clone())
        );

        let second = card_push(&from, &key, &card("第二版", Some("status"), false), None);
        assert_eq!(
            post_in_store(
                &inner,
                &store,
                &mut desk,
                &sender,
                &plugin,
                &plugin_name,
                &second,
                200
            )
            .unwrap(),
            (Outcome::Updated, c1.clone())
        );
        assert_eq!(card_texts(&store, &c1), ["第二版"]);

        // 带 alert 的更新也在同一会话里挪到末尾
        let mut alert_post = card_push(&from, &key, &card("第三版", Some("status"), false), None);
        alert_post.alert = true;
        assert_eq!(
            post_in_store(
                &inner,
                &store,
                &mut desk,
                &sender,
                &plugin,
                &plugin_name,
                &alert_post,
                300,
            )
            .unwrap(),
            (Outcome::Updated, c1.clone())
        );
        assert_eq!(card_texts(&store, &c1), ["第三版"]);
        assert_eq!(
            desk.record(&records::id(&plugin, &key))
                .unwrap()
                .conversation,
            c1
        );
    }

    /// 切换到新会话后，同 key 的 `Sender::Card` 落进新会话成为新卡、不回写旧会话，并更新 `desk` 指向新会话；
    /// 即使内容相同或带 `alert` 也不会回写旧会话或静默丢弃。
    #[test]
    fn switching_conversation_posts_same_key_card_as_new_in_current_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let store = ConversationStore::open(dir.path()).unwrap();
        let inner = Mutex::new(Inner::default());
        let mut desk = records::Desk::default();
        let c1 = new_main_conversation(&store);

        let from = automation(Some("a-1"), "状态", "run-1", 1);
        let (plugin, plugin_name, _, _) = from.shape();
        let (key, fresh) = from.key(Some("status"));
        let id = records::id(&plugin, &key);
        let sender = Sender::Card {
            source: plugin_name.clone(),
            in_text: from.in_text(),
            fresh,
        };

        let first = card_push(
            &from,
            &key,
            &card("旧会话卡片", Some("status"), false),
            None,
        );
        assert_eq!(
            post_in_store(
                &inner,
                &store,
                &mut desk,
                &sender,
                &plugin,
                &plugin_name,
                &first,
                100
            )
            .unwrap(),
            (Outcome::Posted, c1.clone())
        );
        assert_eq!(desk.record(&id).unwrap().conversation, c1);

        // 切换到新会话 c2
        let c2 = new_main_conversation(&store);
        assert_ne!(c1, c2);

        // 同 key、不同内容（且即使带 alert）：应落进 c2 成新卡，绝不修改 c1
        let mut in_c2 = card_push(
            &from,
            &key,
            &card("新会话卡片", Some("status"), false),
            None,
        );
        in_c2.alert = true;
        assert_eq!(
            post_in_store(
                &inner,
                &store,
                &mut desk,
                &sender,
                &plugin,
                &plugin_name,
                &in_c2,
                200
            )
            .unwrap(),
            (Outcome::Posted, c2.clone())
        );
        assert_eq!(
            card_texts(&store, &c1),
            ["旧会话卡片"],
            "旧会话内容不被回写"
        );
        assert_eq!(card_texts(&store, &c2), ["新会话卡片"], "新卡片落进新会话");
        assert_eq!(
            desk.record(&id).unwrap().conversation,
            c2,
            "desk 记录已更新指向新会话"
        );

        // 随后在 c2 内继续用同 key 更新：原地更新 c2，仍不动 c1
        let in_c2_v2 = card_push(
            &from,
            &key,
            &card("新会话卡片 v2", Some("status"), false),
            None,
        );
        assert_eq!(
            post_in_store(
                &inner,
                &store,
                &mut desk,
                &sender,
                &plugin,
                &plugin_name,
                &in_c2_v2,
                300,
            )
            .unwrap(),
            (Outcome::Updated, c2.clone())
        );
        assert_eq!(card_texts(&store, &c1), ["旧会话卡片"]);
        assert_eq!(card_texts(&store, &c2), ["新会话卡片 v2"]);

        // 再切到 c3，发相同内容也应作为新卡落进 c3（不能被旧会话的 hash 当成 Unchanged 吞掉）
        let c3 = new_main_conversation(&store);
        assert_eq!(
            post_in_store(
                &inner,
                &store,
                &mut desk,
                &sender,
                &plugin,
                &plugin_name,
                &in_c2_v2,
                400,
            )
            .unwrap(),
            (Outcome::Posted, c3.clone())
        );
        assert_eq!(card_texts(&store, &c2), ["新会话卡片 v2"]);
        assert_eq!(card_texts(&store, &c3), ["新会话卡片 v2"]);
        assert_eq!(desk.record(&id).unwrap().conversation, c3);
    }

    /// 切换到新会话后，`Sender::Receipt` 配置回执的撤销仍能原地更新原来那段会话里的回执卡，不发到新会话。
    #[test]
    fn config_receipt_undo_still_updates_original_conversation_after_switch() {
        use kotone_core::catalog::Caller;
        use kotone_core::config::ops::Item;

        let dir = tempfile::tempdir().unwrap();
        let store = ConversationStore::open(dir.path()).unwrap();
        let inner = Mutex::new(Inner::default());
        let mut desk = records::Desk::default();
        let c1 = new_main_conversation(&store);

        let her = Caller::companion();
        let items = [Item {
            key: "kotone.output.speech.merge_window_ms".into(),
            label: "低紧急度提醒合并等待".into(),
            before: json!(300),
            after: json!(800),
            switch: false,
        }];
        let summary = "把低紧急度提醒合并等待 300 → 800 毫秒";
        let applied = ConfigReceipt {
            change_id: "cfg-9",
            by: &her,
            items: &items,
            summary,
            reason: "测试",
            reverts: None,
            undone: None,
        };
        let (post, extra) = config_receipt_push(&applied);
        let sender_applied = Sender::Receipt {
            receipt: extra,
            fresh: true,
        };
        assert_eq!(
            post_in_store(
                &inner,
                &store,
                &mut desk,
                &sender_applied,
                CONFIG_RECEIPT_PLUGIN,
                CONFIG_RECEIPT_NAME,
                &post,
                100,
            )
            .unwrap(),
            (Outcome::Posted, c1.clone())
        );

        // 切到新会话 c2 后撤销 cfg-9
        let c2 = new_main_conversation(&store);
        let player = Caller::Player;
        let undone = ConfigReceipt {
            undone: Some((&player, "cfg-10")),
            ..applied
        };
        let (post_undone, extra_undone) = config_receipt_push(&undone);
        let sender_undone = Sender::Receipt {
            receipt: extra_undone,
            fresh: false,
        };
        assert_eq!(
            post_in_store(
                &inner,
                &store,
                &mut desk,
                &sender_undone,
                CONFIG_RECEIPT_PLUGIN,
                CONFIG_RECEIPT_NAME,
                &post_undone,
                200,
            )
            .unwrap(),
            (Outcome::Updated, c1.clone())
        );
        assert_eq!(card_texts(&store, &c1), [format!("已撤销：{summary}")]);
        assert!(
            card_texts(&store, &c2).is_empty(),
            "撤销不应在新会话多出一张回执"
        );
        let rec = store
            .load(&c1)
            .unwrap()
            .unwrap()
            .messages
            .iter()
            .find_map(records::record_of)
            .cloned()
            .unwrap();
        assert_eq!(rec["receipt"]["state"], "reverted");
        assert_eq!(
            desk.record(&records::id(CONFIG_RECEIPT_PLUGIN, "cfg-9"))
                .unwrap()
                .conversation,
            c1
        );
    }

    /// 配置改动的回执不记进最近的输出（`output.recent`）：它是改设置的结果，不是谁在往外说话；卡片照记。
    #[test]
    fn config_receipts_stay_out_of_recent_outputs() {
        assert!(!record_in_recent(&Sender::Receipt {
            receipt: json!({}),
            fresh: true
        }));
        assert!(record_in_recent(&Sender::Card {
            source: "自动化 · 测试".into(),
            in_text: "自动化 · 测试".into(),
            fresh: true
        }));
    }
}
