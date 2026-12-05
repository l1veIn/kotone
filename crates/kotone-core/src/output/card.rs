//! 卡片落进会话的纯逻辑（ADR 061 输出 `card`；以前在 `kotone-agent/src/push.rs`）。ADR 068 收尾（第 9b 期）删了“推送”这个概念，
//! 卡片的样子（[`Post`]：页面 [`Page`]、一行字 [`Line`]）、记录（[`Post::record`]）也搬到这里；存进对话的形状一个字节都没变
//! （Notice 的 `push` 键和里面的字段照旧，旧对话靠它读回来）。
//!
//! 一张卡片在对话里是一或两条消息，都追加在末尾（历史只追加，前缀缓存照常命中）：卡片那条（界面画、不发给模型），
//! 加上调用方标了 `tell_her` 才有的“给她的那句”（来源 [`SOURCE`] 的用户消息，时间和卡片那条一样）。
//!
//! **同一个 `key` 再发一次就是更新**（[`decide`]）：内容一样什么都不做；变了就原地改那条（位置不动）；带 `alert` 的挪到对话
//! 最后（[`apply_move`]：从原处拿掉那条和跟着它的那句，接在末尾，给她的那句一组只留一句、最新的）。
//!
//! 时机（[`Desk`]）：她空着时马上记进对话；不空时排着，这一轮结束再记（原地更新、挪到最后也照这条）。排着的存一份在盘上，
//! 记进对话连着失败 [`MAX_FAILURES`] 次就放弃。
//!
//! 对话里的消息是伙伴的类型（`kotone_ai::agent::Message`），这里只经 [`Entry`] 认卡片那条和给她的那句；实现在
//! `kotone-ai`，卡片那条和给她的那句怎么说在 `kotone-agent/src/card_record.rs`，桌面端管存盘、界面事件。

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// 给她的那条用户消息的来源（界面不显示它；对话标题也不拿它）。存盘的值，名字是只有自动卡片时起的，不改。
pub const SOURCE: &str = "auto-card";
/// 记住最近多少张卡片的内容和对话。
pub const REMEMBER: usize = 256;
/// 排着的一组记进对话连着失败（读写对话出错，不算“她在忙”）几次就放弃。
pub const MAX_FAILURES: u32 = 5;

/// 对话里的一条消息：认得出卡片那条和给她的那句就行。
pub trait Entry: Clone {
    /// 这条是一张卡片（Notice 的 `push` 记录，或旧的自动卡片）时：它在对话里那个位置的时间、记录（有 `plugin`、`key`）、是不是旧的
    /// 自动卡片（rc.9 写的，当作发过、不再改它）。
    fn card(&self) -> Option<CardRef<'_>>;
    /// 这条是给她的那句（来源 [`SOURCE`] 的用户消息）时：它的时间。
    fn note_at(&self) -> Option<u64>;
    /// 给她的那句换个时间（跟着卡片挪到最后时，换成卡片那条的）。不是那句时什么都不做。
    fn set_note_at(&mut self, at_ms: u64);
}

/// 卡片那条（[`Entry::card`]）。
#[derive(Debug, Clone, Copy)]
pub struct CardRef<'a> {
    pub at_ms: u64,
    pub record: &'a Value,
    pub legacy: bool,
}

/// 一张卡片的标识：来源 + key（key 前后的空白不算）。
pub fn id(plugin: &str, key: &str) -> String {
    format!("{plugin}:{}", key.trim())
}

/// 一条消息（卡片那条）的标识（[`id`]）；不是卡片时 None。
pub fn card_id<M: Entry>(message: &M) -> Option<String> {
    let card = message.card()?;
    Some(id(
        card.record["plugin"].as_str()?,
        card.record["key"].as_str()?,
    ))
}

/// 这些消息里最后一条标识是 `id` 的卡片（Kotone 重启以后去对话里找）。
pub fn find<'a, M: Entry>(messages: &'a [M], id: &str) -> Option<&'a M> {
    messages
        .iter()
        .rev()
        .find(|m| card_id(*m).as_deref() == Some(id))
}

/// 内容的指纹：比“同一个 key 这次和上次一样不一样”（[`decide`]）。算的是 `trigger`、卡片、一行、语音的说法（只有旧对话里以前
/// 推送的记录有）、卡片的摘要（`summary`，ADR 066：悬浮窗和游戏里只显示它，只改了摘要也要更新）、配置改动的回执（`receipt`，
/// ADR 073），不算来源名、这次说的哪句、更新时间。
/// 没有摘要的记录不往里放这一项：以前存进对话的（没有摘要的）算出来和以前一样。FNV-1a
/// （照 <http://www.isthe.com/chongo/tech/comp/fnv/>，公有领域）：换 Rust 版本也不变，存进对话的内容重启后算出来的还是同一个。
pub fn content_hash(record: &Value) -> u64 {
    let mut content = json!({
        "trigger": record["trigger"],
        "card": record["card"],
        "line": record["line"],
        "voice": record["voice"],
    });
    if let Some(summary) = record.get("summary").filter(|s| !s.is_null()) {
        content["summary"] = summary.clone();
    }
    // 配置改动的回执（ADR 073 第 2 期）：撤销以后原地更新成“已撤销”。只有回执带它，别的卡片算出来和以前一样
    if let Some(receipt) = record.get("receipt").filter(|r| !r.is_null()) {
        content["receipt"] = receipt.clone();
    }
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in serde_json::to_string(&content).unwrap_or_default().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// 宿主记住的一张卡片：最后一次的内容、在哪段对话。
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub conversation: String,
    /// 卡片那条的时间（第一次发的时间，原地更新时不变；挪到最后以后是挪的那一刻）。
    pub at_ms: u64,
    /// [`content_hash`]。
    pub hash: u64,
    /// 旧的自动卡片（rc.9 写的）：当作发过，不再改它。
    pub legacy: bool,
}

impl Record {
    /// 从对话里的一条卡片消息认出来（Kotone 重启以后）。
    pub fn of<M: Entry>(conversation: &str, message: &M) -> Option<Self> {
        let card = message.card()?;
        if card.legacy {
            return Some(Self {
                conversation: conversation.to_string(),
                at_ms: card.at_ms,
                hash: 0,
                legacy: true,
            });
        }
        Some(Self {
            conversation: conversation.to_string(),
            at_ms: card.at_ms,
            hash: content_hash(card.record),
            legacy: false,
        })
    }
}

/// 来一张卡片时怎么办。
#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    /// 这个 key 第一次发：追加一条新的。
    Post,
    /// 同一个 key、内容变了、不带 `alert`：原地改上一次那条（`Record` 是上一次的），位置不动、哪里都不滚过去。
    Update(Record),
    /// 同一个 key、内容变了、带 `alert`（要提醒玩家）：挪到那段对话的最后（[`apply_move`]）。
    Move(Record),
    /// 同一个 key、内容一样（或者是旧的自动卡片）：什么都不做。
    Unchanged,
}

/// 照上一次的记录（内存里的，或重启后从对话里认出来的）、这次内容的指纹和带没带 `alert` 决定。
pub fn decide(previous: Option<Record>, hash: u64, alert: bool) -> Decision {
    match previous {
        None => Decision::Post,
        Some(r) if r.legacy || r.hash == hash => Decision::Unchanged,
        Some(r) if alert => Decision::Move(r),
        Some(r) => Decision::Update(r),
    }
}

/// 等这一轮结束再记进对话的一组消息。会存到盘上（桌面端 `agent/auto-cards-held.json`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Held<M> {
    pub conversation: String,
    pub messages: Vec<M>,
    /// 记进对话已经连着失败了几次（[`Desk::failed`]）。
    #[serde(default)]
    pub failures: u32,
    /// 原地更新：`messages` 里那张卡片换掉对话里同一个标识的那条（找不到就追加），不是追加在末尾。
    /// 旧版本读到会当成追加（多出一张，不丢）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
    /// 挪到最后（[`apply_move`]）：从对话里拿掉同一个标识的那条和跟着它的那句，`messages`（卡片那条 + 最多一句）
    /// 接在末尾。旧版本读到会当成追加（多出一张，不丢）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
}

/// 记住的卡片和“排着”的消息。桌面端全进程一份。
#[derive(Debug)]
pub struct Desk<M> {
    records: VecDeque<(String, Record)>,
    held: Vec<Held<M>>,
}

impl<M> Default for Desk<M> {
    fn default() -> Self {
        Self {
            records: VecDeque::new(),
            held: Vec::new(),
        }
    }
}

impl<M: Entry> Desk<M> {
    /// 内存里记着的这张卡片（Kotone 重启以后是空的，要去对话里找）。
    pub fn record(&self, id: &str) -> Option<&Record> {
        self.records.iter().find(|(i, _)| i == id).map(|(_, r)| r)
    }

    /// 记下这张卡片最后一次的内容和对话（最近的放最后；满了先忘最早的）。
    pub fn remember(&mut self, id: String, record: Record) {
        self.records.retain(|(i, _)| *i != id);
        if self.records.len() >= REMEMBER {
            self.records.pop_front();
        }
        self.records.push_back((id, record));
    }

    /// 记着几张（最多 [`REMEMBER`]）。
    pub fn remembered(&self) -> usize {
        self.records.len()
    }

    /// 忘掉这张（记进对话失败、那段对话没了）：下次同一个 key 当成新的。
    pub fn forget(&mut self, id: &str) {
        self.records.retain(|(i, _)| i != id);
    }

    /// 启动时接上盘上存着的（上次 Kotone 退出时还没记进对话的），里面的卡片也记上。
    pub fn restore(&mut self, held: Vec<Held<M>>) {
        for h in &held {
            for m in &h.messages {
                if let (Some(id), Some(record)) = (card_id(m), Record::of(&h.conversation, m)) {
                    self.remember(id, record);
                }
            }
        }
        let newer = std::mem::replace(&mut self.held, held);
        self.held.extend(newer);
    }

    /// 她不空：先排着，这一轮结束再记进对话。
    pub fn hold(&mut self, conversation: &str, messages: Vec<M>) {
        self.held.push(Held {
            conversation: conversation.to_string(),
            messages,
            failures: 0,
            replace: false,
            moved: false,
        });
    }

    /// 已经记进对话的那张卡片要原地更新，但那段对话正在跑一轮：排着，这一轮结束再改。同一张排着的更新只留最新的。
    pub fn hold_replace(&mut self, conversation: &str, notice: M) {
        if self.update_held(&notice) {
            return;
        }
        self.held.push(Held {
            conversation: conversation.to_string(),
            messages: vec![notice],
            failures: 0,
            replace: true,
            moved: false,
        });
    }

    /// 带提醒的更新要挪到对话最后，但现在记不了（那段对话在跑一轮，或者前面还排着别的）：排着，照先后再挪。
    /// `moved` 是卡片那条（新内容、新时间）+ 这次带的那句（有才有）。这一张已经排着的被这次的换掉，排到最后：
    /// 还没记进对话的新卡片从它那一组里拿掉，这一组照旧是追加（记进去就在最后，跟着它的那句一起换过来）；排着的原地更新、
    /// 排着的挪动直接作废，换成一个“挪到最后”（这一轮结束时从对话里拿掉原来那条再接上）。
    pub fn hold_move(&mut self, conversation: &str, moved: Vec<M>) {
        let id = moved.first().and_then(card_id);
        let mut in_conversation = true;
        let mut removed = Vec::new();
        if let Some(id) = &id {
            let found = self.held.iter().position(|h| {
                h.messages
                    .iter()
                    .any(|m| card_id(m).as_deref() == Some(id.as_str()))
            });
            if let Some(i) = found {
                let h = &mut self.held[i];
                if h.replace || h.moved {
                    removed = std::mem::take(&mut h.messages);
                } else {
                    removed = take_card(&mut h.messages, id).unwrap_or_default();
                    in_conversation = false;
                }
                if h.messages.is_empty() {
                    self.held.remove(i);
                }
            }
        }
        self.held.push(Held {
            conversation: conversation.to_string(),
            messages: regroup(&moved, &removed),
            failures: 0,
            replace: false,
            moved: in_conversation,
        });
    }

    /// 这张卡片（标识 `id`）还排着（没记进对话的新卡片、排着的原地更新或挪动）。
    pub fn is_held(&self, id: &str) -> bool {
        self.held
            .iter()
            .any(|h| h.messages.iter().any(|m| card_id(m).as_deref() == Some(id)))
    }

    /// 这张卡片还排着（没记进对话，或者排着一个更新）：直接换掉排着的那条，返回 true。
    pub fn update_held(&mut self, notice: &M) -> bool {
        let Some(id) = card_id(notice) else {
            return false;
        };
        for h in &mut self.held {
            if let Some(m) = h
                .messages
                .iter_mut()
                .find(|m| card_id(*m).as_deref() == Some(id.as_str()))
            {
                *m = notice.clone();
                return true;
            }
        }
        false
    }

    /// 取出来还没记成的放回去，排在取出以后新压进来的前面（保持来的先后）。
    pub fn put_back(&mut self, held: Vec<Held<M>>) {
        let newer = std::mem::replace(&mut self.held, held);
        self.held.extend(newer);
    }

    /// 记进对话失败了一次（读写对话出错）：没到 [`MAX_FAILURES`] 次就返回它（放回去下次再试），到了就放弃，
    /// 返回 None（调用方记一次日志）。
    pub fn failed(mut held: Held<M>) -> Option<Held<M>> {
        held.failures += 1;
        (held.failures < MAX_FAILURES).then_some(held)
    }

    /// 现在排着的（存盘用）。
    pub fn held(&self) -> &[Held<M>] {
        &self.held
    }

    pub fn has_held(&self) -> bool {
        !self.held.is_empty()
    }

    /// 某段对话里排着、还没记进对话的卡片（还没记的新卡片，和排着的更新、挪动）：给界面，重新读对话时照样显示——
    /// 对话里已经有同一个标识、同一个时间的就原地换成这条；时间不一样（排着的挪动）就从原处拿掉，和没有的一样放在最后面。
    pub fn held_cards(&self, conversation: &str) -> Vec<M> {
        self.held
            .iter()
            .filter(|h| h.conversation == conversation)
            .flat_map(|h| h.messages.iter().filter(|m| card_id(*m).is_some()).cloned())
            .collect()
    }

    /// 她空下来了：取走全部排着的（按来的先后）。
    pub fn take(&mut self) -> Vec<Held<M>> {
        std::mem::take(&mut self.held)
    }
}

/// 把一组排着的更新放进对话的消息里：换掉同一个标识的最后一张卡片，找不到就追加（那一张不在了，也别丢掉更新）。
pub fn apply_replace<M: Entry>(messages: &mut Vec<M>, notice: &M) {
    let id = card_id(notice);
    match messages
        .iter_mut()
        .rev()
        .find(|m| id.is_some() && card_id(*m) == id)
    {
        Some(m) => *m = notice.clone(),
        None => messages.push(notice.clone()),
    }
}

/// 带提醒的更新挪到对话最后：从 `messages` 里拿掉同一个标识的最后一张卡片和跟着它的那句（[`take_card`]），
/// 把 `moved`（卡片那条 + 这次带的那句，有才有）接在末尾；这次没带那句、原来跟着一句的，那句跟着挪过来（[`regroup`]）。
/// 找不到原来那条也照样接上（那一张不在了，也别丢掉更新）。返回找没找到。
pub fn apply_move<M: Entry>(messages: &mut Vec<M>, moved: &[M]) -> bool {
    let removed = moved
        .first()
        .and_then(card_id)
        .and_then(|id| take_card(messages, &id));
    messages.extend(regroup(moved, removed.as_deref().unwrap_or_default()));
    removed.is_some()
}

/// 从 `messages` 里拿掉标识是 `id` 的最后一张卡片和紧跟着它的那句（时间和卡片那条一样的给她的那句；更新时单独追加的
/// 那句时间不一样，不算跟着它），返回拿掉的（卡片那条在前）；没有这张卡片时什么都不动，返回 None。
fn take_card<M: Entry>(messages: &mut Vec<M>, id: &str) -> Option<Vec<M>> {
    let at = messages
        .iter()
        .rposition(|m| card_id(m).as_deref() == Some(id))?;
    let at_ms = messages[at].card()?.at_ms;
    let mut end = at + 1;
    while end < messages.len() && messages[end].note_at() == Some(at_ms) {
        end += 1;
    }
    Some(messages.drain(at..end).collect())
}

/// 挪到最后的那一组：这次的卡片那条和这次带的那句；这次没带、原来跟着一句的（`removed` 里卡片那条后面的），把那句挪过来，
/// 时间换成卡片那条的（下次还认得是跟着它的）。一组只留一句：这次带了就是这次的（更新了的要点），原来的不要了。
fn regroup<M: Entry>(moved: &[M], removed: &[M]) -> Vec<M> {
    let mut out = moved.to_vec();
    if let ([card], [_, .., carried]) = (moved, removed) {
        if let (Some(card), Some(_)) = (card.card(), carried.note_at()) {
            let mut carried = carried.clone();
            carried.set_note_at(card.at_ms);
            out.push(carried);
        }
    }
    out
}

// ---------- 卡片的样子（以前老插件契约的 `PushCard` / `PushLine` / `PushCell` / `PushTone` / `PushOutcome`） ----------

/// 一行字：几格（最多 [`Line::MAX_CELLS`] 格）。存进对话记录的 `line`（`{cells: [{text, tone?}]}`），悬浮窗的气泡里显示它。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub cells: Vec<Cell>,
}

/// 一行字里的一格。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cell {
    /// 最多 [`Cell::MAX_CHARS`] 个字（只有一格时 [`Cell::ONE_CELL_MAX_CHARS`]）。
    pub text: String,
    /// 好坏（界面上的颜色）；没有 = 普通。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
}

/// 一格的好坏：好 / 可以 / 不好（存盘的值，旧对话里有）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Good,
    Ok,
    Bad,
}

impl Line {
    /// 一行最多几格。
    pub const MAX_CELLS: usize = 3;

    /// 只有一格的一行（一整句）。
    pub fn sentence(text: impl Into<String>) -> Self {
        Self {
            cells: vec![Cell {
                text: text.into(),
                tone: None,
            }],
        }
    }
}

impl Cell {
    /// 分了几格的一行，一格最多几个字。
    pub const MAX_CHARS: usize = 12;
    /// 只有一格的一行最多几个字：一整句话（卡片的摘要、同传翻好的一句），气泡里显示得下两行左右。
    pub const ONE_CELL_MAX_CHARS: usize = 40;
}

/// 截到 `max` 个字，多了在末尾加“…”。
pub fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 放一张卡片的结果（给外部 Agent 的 `card` 回 `{"outcome": …}`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// 新的一张（这个 key 第一次放）。
    Posted,
    /// 同一个 key、内容变了：更新了（原地；带 `alert` 的挪到了聊天最下面）。
    Updated,
    /// 同一个 key、内容一样：什么都没做。
    Unchanged,
}

/// 卡片带的页面（插件的 MCP App 页面，或 Kotone 自己画的一行一行的卡片）：名字 + 页面地址、参数、数据。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    /// 卡片的名字，聊天里卡片上面那一行用它。
    pub title: String,
    pub uri: String,
    /// 页面参数（没有为 null）。
    pub params: Value,
    /// 给页面的数据（存进对话记录，**不发给模型**）。
    pub data: Value,
}

/// 一张卡片记进聊天前的样子（宿主照调用方给的合成，[`Post::shaped`] 截过）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Post {
    /// 记录里的 `trigger`：哪条自动化（插件带的是实例 id，临时程序 `adhoc`）、`external-agent`、`companion`、`config`。
    pub trigger: String,
    /// 记录里的 `title`：卡片的名字（自动化的名字、外部 Agent 的名字……）。
    pub title: String,
    /// 同一个来源同一个 key 再放一次就是更新。
    pub key: String,
    pub page: Option<Page>,
    /// 悬浮窗气泡里的一行（带页面的卡片没有，悬浮窗只显示摘要）。
    pub line: Option<Line>,
    /// 一句摘要（ADR 061 卡片的 `summary`）。里面可能有别人起的名字，宿主按不可信数据交给模型。
    pub summary: String,
    /// 摘要也作为一条消息进她的上下文（ADR 061 的 `tell_her`）。
    pub tell_her: bool,
    /// 更新时要提醒玩家：挪到聊天最下面，悬浮窗再弹一次。不带就原地改、位置不动。
    pub alert: bool,
    /// 带页面的卡片的好坏（第 11b 期，ADR 061 施工后修订）：摘要按它上色，记录里写 `tone`（没有就不写，和加它以前一个字节都不差）。
    /// 一行字的好坏在 [`Line`] 的格里（[`Cell::tone`]），不在这里。
    pub tone: Option<Tone>,
}

impl Post {
    /// 摘要最多几个字（给她的那句约 120 字；多出的截掉）。
    pub const SUMMARY_MAX: usize = 160;

    /// 记进聊天前先做的：一行最多 3 格、每格最多 12 个字（空的格去掉；只有一格时是一整句，最多 40 个字），摘要最多 160 字，
    /// 名字、key 去掉前后的空白。
    pub fn shaped(mut self) -> Self {
        self.line = self.line.and_then(|line| {
            let cells: Vec<Cell> = line
                .cells
                .into_iter()
                .filter(|c| !c.text.trim().is_empty())
                .take(Line::MAX_CELLS)
                .collect();
            let max = if cells.len() == 1 {
                Cell::ONE_CELL_MAX_CHARS
            } else {
                Cell::MAX_CHARS
            };
            let cells: Vec<Cell> = cells
                .into_iter()
                .map(|c| Cell {
                    text: clip(&c.text, max),
                    tone: c.tone,
                })
                .collect();
            (!cells.is_empty()).then_some(Line { cells })
        });
        self.summary = clip(&self.summary, Self::SUMMARY_MAX);
        if let Some(page) = &mut self.page {
            page.title = page.title.trim().to_string();
        }
        self.key = self.key.trim().to_string();
        self
    }

    /// 给她的那句：带了 `tell_her`、摘要不空才有。
    pub fn for_her(&self) -> Option<&str> {
        let summary = self.summary.trim();
        (self.tell_her && !summary.is_empty()).then_some(summary)
    }

    /// 存进对话的记录（Notice 的 `push`，界面 `agent.ts` 的 `PushRecord`，悬浮窗也用它）。形状和推送时一样，一个字节都不变：
    ///
    /// ```text
    /// { plugin, pluginName, trigger, title, key,
    ///   card?: { title, ui: { uri, params? }, structuredContent },
    ///   line?: { cells: [{ text, tone? }] },        // tone = good / ok / bad
    ///   voice?: [说法…], said?: 这次说的那句,        // 只有旧对话里有（以前推送的语音）
    ///   summary?: 一句摘要,                          // 带页面、有摘要才写（ADR 066：悬浮窗、游戏里显示它）
    ///   tone?: good / ok / bad,                      // 带页面、带了好坏才写（第 11b 期：摘要上色）
    ///   receipt?: …,                                 // 配置改动的回执（宿主写）
    ///   updatedAtMs? }                               // 更新过才有（宿主写）
    /// ```
    pub fn record(&self, plugin: &str, plugin_name: &str) -> Value {
        let mut out = json!({
            "plugin": plugin,
            "pluginName": plugin_name,
            "trigger": self.trigger,
            "title": self.title,
            "key": self.key.trim(),
        });
        if let Some(page) = &self.page {
            let mut ui = json!({"uri": page.uri});
            if !page.params.is_null() {
                ui["params"] = page.params.clone();
            }
            out["card"] = json!({"title": page.title, "ui": ui, "structuredContent": page.data});
        }
        if let Some(line) = &self.line {
            out["line"] = serde_json::to_value(line).unwrap_or(Value::Null);
        }
        // 卡片的一句摘要（ADR 061 / 066）：只给界面（悬浮窗、游戏里不放卡片页面，显示它）；进不进她的上下文另看 `tell_her`。
        // 只有带页面的才写（只有一行的照旧，悬浮窗显示那一行）。算进内容的指纹（[`content_hash`]）。
        let summary = self.summary.trim();
        if self.page.is_some() && !summary.is_empty() {
            out["summary"] = json!(summary);
        }
        // 带页面的卡片的好坏（第 11b 期）：只加不改，没带就不写
        if let (Some(_), Some(tone)) = (&self.page, self.tone) {
            out["tone"] = serde_json::to_value(tone).unwrap_or(Value::Null);
        }
        out
    }
}

/// 界面上这张卡片叫什么：有页面用页面的名字，否则用记录的 `title`。
pub fn shown_title(record: &Value) -> &str {
    record["card"]["title"]
        .as_str()
        .or_else(|| record["title"].as_str())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用的消息：卡片那条、给她的那句、别的。
    #[derive(Debug, Clone, PartialEq)]
    enum M {
        Card { at: u64, record: Value },
        Note { at: u64, text: &'static str },
        Other(&'static str),
    }

    impl Entry for M {
        fn card(&self) -> Option<CardRef<'_>> {
            match self {
                M::Card { at, record } => Some(CardRef {
                    at_ms: *at,
                    record,
                    legacy: false,
                }),
                _ => None,
            }
        }
        fn note_at(&self) -> Option<u64> {
            match self {
                M::Note { at, .. } => Some(*at),
                _ => None,
            }
        }
        fn set_note_at(&mut self, at_ms: u64) {
            if let M::Note { at, .. } = self {
                *at = at_ms;
            }
        }
    }

    fn card(key: &str, at: u64, line: &str) -> M {
        M::Card {
            at,
            record: json!({"plugin": "auto", "key": key, "line": line}),
        }
    }

    /// 同一个 key：内容一样不动，变了原地改，带提醒的挪到最后（跟着的那句一起挪、换成卡片的时间）。
    /// 摘要算进指纹（ADR 066：只改了摘要也要更新悬浮窗里那句）；没有摘要的旧记录算出来和以前一样（不往里放这一项）。
    #[test]
    fn the_summary_is_part_of_the_content_but_old_records_hash_the_same() {
        let old = json!({"plugin": "lol", "key": "k", "trigger": "t", "card": {"title": "卡"}});
        // 以前的算法（只有这四项）
        let before = {
            let content = json!({"trigger": old["trigger"], "card": old["card"], "line": old["line"], "voice": old["voice"]});
            let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
            for byte in serde_json::to_string(&content).unwrap().bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
            hash
        };
        assert_eq!(content_hash(&old), before);
        let mut with = old.clone();
        with["summary"] = json!("对面打野 6 级了");
        let mut other = old.clone();
        other["summary"] = json!("对面打野 11 级了");
        assert_ne!(content_hash(&with), content_hash(&old));
        assert_ne!(content_hash(&with), content_hash(&other));
    }

    #[test]
    fn the_same_key_updates_in_place_or_moves_to_the_end() {
        let first = card("k", 1, "a");
        let hash = |m: &M| content_hash(m.card().unwrap().record);
        let record = Record::of("c", &first).unwrap();
        assert_eq!(decide(None, hash(&first), false), Decision::Post);
        assert_eq!(
            decide(Some(record.clone()), hash(&first), false),
            Decision::Unchanged
        );
        let changed = card("k", 1, "b");
        assert_eq!(
            decide(Some(record.clone()), hash(&changed), false),
            Decision::Update(record.clone())
        );
        assert_eq!(
            decide(Some(record.clone()), hash(&changed), true),
            Decision::Move(record)
        );

        let mut messages = vec![
            first,
            M::Note {
                at: 1,
                text: "要点",
            },
            M::Other("玩家说话"),
        ];
        apply_replace(&mut messages, &changed);
        assert_eq!(messages[0], changed, "原地改，位置不动");

        let moved = card("k", 9, "c");
        assert!(apply_move(&mut messages, std::slice::from_ref(&moved)));
        assert_eq!(
            messages,
            vec![
                M::Other("玩家说话"),
                moved,
                M::Note {
                    at: 9,
                    text: "要点"
                }
            ]
        );
    }

    /// 她忙时排着：同一张排着的更新只留最新的；挪动换掉排着的那张。
    #[test]
    fn held_cards_are_replaced_by_newer_ones() {
        let mut desk = Desk::<M>::default();
        desk.hold(
            "c",
            vec![
                card("k", 1, "a"),
                M::Note {
                    at: 1,
                    text: "要点",
                },
            ],
        );
        assert!(desk.is_held("auto:k"));
        assert!(desk.update_held(&card("k", 1, "b")));
        assert_eq!(desk.held_cards("c"), vec![card("k", 1, "b")]);
        desk.hold_move("c", vec![card("k", 5, "c")]);
        let held = desk.take();
        assert_eq!(held.len(), 1);
        assert!(!held[0].moved, "还没记进对话的新卡片：照旧是追加");
        assert_eq!(
            held[0].messages,
            vec![
                card("k", 5, "c"),
                M::Note {
                    at: 5,
                    text: "要点"
                }
            ]
        );
        assert!(Desk::<M>::failed(Held {
            failures: MAX_FAILURES - 1,
            ..held[0].clone()
        })
        .is_none());
    }

    /// 卡片记进聊天前截字（以前老插件契约的 `Push::shaped` 里不看清单的那一半，第 9b 期搬来）：一行最多 3 格、空的格
    /// 去掉、每格最多 12 个字；只有一格的一行是一整句（同传翻好的一句），最多 40 个字；摘要最多 160 字；key、页面名字去掉空白。
    #[test]
    fn posts_are_shaped_before_they_are_recorded() {
        let cell = |text: &str, tone| Cell {
            text: text.into(),
            tone,
        };
        let post = Post {
            trigger: "a-1".into(),
            title: "三选一".into(),
            key: " pick:1 ".into(),
            page: Some(Page {
                title: " 海克斯三选一 ".into(),
                uri: "ui://lol/augment-pick".into(),
                ..Page::default()
            }),
            line: Some(Line {
                cells: vec![
                    cell("首选", Some(Tone::Good)),
                    cell(" ", None),
                    cell("可选可选可选可选可选可选可选可选", Some(Tone::Ok)),
                    cell("可刷新", Some(Tone::Bad)),
                    cell("第四格", None),
                ],
            }),
            summary: "长".repeat(400),
            tell_her: true,
            alert: false,
            tone: None,
        }
        .shaped();
        assert_eq!(post.key, "pick:1");
        assert_eq!(post.page.as_ref().unwrap().title, "海克斯三选一");
        let cells = &post.line.as_ref().unwrap().cells;
        assert_eq!(cells.len(), Line::MAX_CELLS, "空的格去掉，最多 3 格");
        assert_eq!(cells[0].tone, Some(Tone::Good));
        assert_eq!(cells[1].text.chars().count(), Cell::MAX_CHARS);
        assert!(cells[1].text.ends_with('…'));
        assert_eq!(cells[2].text, "可刷新");
        assert_eq!(post.summary.chars().count(), Post::SUMMARY_MAX);
        assert_eq!(
            post.for_her().map(|s| s.chars().count()),
            Some(Post::SUMMARY_MAX)
        );

        // 只有一格的一行是一整句：最多 40 个字，不按一格 12 个字截
        let sentence = |text: &str| {
            Post {
                line: Some(Line {
                    cells: vec![cell(text, None), cell(" ", None)],
                }),
                ..Post::default()
            }
            .shaped()
            .line
            .unwrap()
            .cells
        };
        let long = "小心，他们三个人从左边的房子后面绕过来了";
        assert_eq!(sentence(long)[0].text, long, "一句 20 个字照样显示全");
        let cells = sentence(&"长".repeat(60));
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0].text.chars().count(), Cell::ONE_CELL_MAX_CHARS);
        assert!(cells[0].text.ends_with('…'));
        // 一格都不剩：没有这一行
        let empty = Post {
            line: Some(Line::sentence("  ")),
            ..Post::default()
        }
        .shaped();
        assert!(empty.line.is_none());
        // 给她的那句：要带 tell_her、摘要不空
        let quiet = Post {
            summary: "x".into(),
            ..Post::default()
        };
        assert_eq!(quiet.for_her(), None);
        let blank = Post {
            summary: " ".into(),
            tell_her: true,
            ..Post::default()
        };
        assert_eq!(blank.for_her(), None);
    }

    /// 一行字、结果给界面和外部 Agent 的形状（存盘的值，旧对话里有）：camelCase、tone 小写、没有的部分不写。
    #[test]
    fn lines_and_outcomes_keep_their_stored_shape() {
        let line = Line {
            cells: vec![
                Cell {
                    text: "首选".into(),
                    tone: Some(Tone::Good),
                },
                Cell {
                    text: "x".into(),
                    tone: None,
                },
            ],
        };
        let v = serde_json::to_value(&line).unwrap();
        assert_eq!(
            v,
            json!({"cells": [{"text": "首选", "tone": "good"}, {"text": "x"}]})
        );
        let back: Line = serde_json::from_value(v).unwrap();
        assert_eq!(back, line);
        assert_eq!(
            serde_json::to_value(Outcome::Unchanged).unwrap(),
            "unchanged"
        );
        assert_eq!(serde_json::to_value(Outcome::Posted).unwrap(), "posted");
        assert_eq!(serde_json::to_value(Outcome::Updated).unwrap(), "updated");
        assert_eq!(clip("  一二三  ", 3), "一二三");
        assert_eq!(clip("一二三四", 3), "一二…");
        // 记录：只有带页面的写摘要；页面参数是 null 时不写
        let post = Post {
            trigger: "a-1".into(),
            title: "提醒买眼".into(),
            key: "run-7-2".into(),
            line: Some(Line::sentence("记得买真眼")),
            summary: "记得买真眼".into(),
            ..Post::default()
        };
        assert_eq!(
            serde_json::to_string(&post.record("automation", "自动化 · 提醒买眼")).unwrap(),
            r#"{"plugin":"automation","pluginName":"自动化 · 提醒买眼","trigger":"a-1","title":"提醒买眼","key":"run-7-2","line":{"cells":[{"text":"记得买真眼"}]}}"#
        );
        let page = Post {
            page: Some(Page {
                title: "卡".into(),
                uri: "ui://lol/match".into(),
                params: Value::Null,
                data: json!({"a": 1}),
            }),
            line: None,
            ..post
        };
        let record = page.record("lol", "英雄联盟 · 卡");
        assert_eq!(
            record["card"],
            json!({"title": "卡", "ui": {"uri": "ui://lol/match"}, "structuredContent": {"a": 1}})
        );
        assert_eq!(record["summary"], "记得买真眼");
        assert!(record.get("tone").is_none(), "没带好坏就不写");
        // 第 11b 期：带页面的卡片带了好坏，记录里多一个 tone；一行字的卡片不写（好坏在格里）
        let toned = Post {
            tone: Some(Tone::Bad),
            ..page.clone()
        };
        assert_eq!(toned.record("lol", "英雄联盟 · 卡")["tone"], "bad");
        let toned_line = Post {
            tone: Some(Tone::Good),
            line: Some(Line {
                cells: vec![Cell {
                    text: "我们赛点了".into(),
                    tone: Some(Tone::Good),
                }],
            }),
            page: None,
            ..page.clone()
        };
        assert_eq!(
            serde_json::to_string(&toned_line.record("cs2", "CS2 · 赛点")["line"]).unwrap(),
            r#"{"cells":[{"text":"我们赛点了","tone":"good"}]}"#
        );
        assert!(toned_line.record("cs2", "CS2 · 赛点").get("tone").is_none());
        assert_eq!(shown_title(&record), "卡");
        assert_eq!(shown_title(&json!({"title": "提醒买眼"})), "提醒买眼");
    }
}
