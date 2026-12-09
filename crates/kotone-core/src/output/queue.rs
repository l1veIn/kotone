//! 一个说话队列（ADR 061“一个说话队列”）：纯逻辑，时间都由调用方给（测试不用真等）。桌面端
//! （`apps/desktop/src-tauri/src/foundation/output/speech.rs`）照它排、用她的声音念。所有出声都进它：她的回答
//! （整段念、边生成边念）、填充话、唤醒应答和通话里的追问、插件的话、推送的语音、自动化的 `say()`、外部 Agent 的话、
//! Kotone 自己的提示。以前插件推送单独排的那一份（语音仲裁，20 秒冷却）并进来以后删掉了。
//!
//! 规则（ADR 061 六条；第 1、5 条玩家 2026-11-30 改过）：
//!
//! 1. **同一时刻只说一句，高紧急度可打断低紧急度**：排着的按顺序选——唤醒应答 / 通话追问 > 伙伴自己的话 > 别人的话
//!    （按 `urgency` 从高到低，同样要紧的先来先说）。别人新来一条，`urgency` 严格高于正在念的那条（也是别人的）、
//!    且达到门槛（[`SpeechQueueConfig::interrupt_min_urgency`]，默认 2）时，掐掉正在念的那条；被掐掉的不再重念，
//!    `fallback` 为真改弹幕。伙伴自己的话不会被这样掐掉。
//! 2. **伙伴在说话时先排着**：她自己的话排在最前面，但不掐掉正在念的那句。照现在保留两个例外——唤醒应答和通话里的追问
//!    （[`Who::HerCutIn`]）掐掉正在念的话（不管是谁的），被掐掉的不再念。
//! 3. **玩家在说话时不开口**：麦克风在收音时谁都不开口，排着等；一直在说、等了
//!    [`SpeechQueueConfig::player_wait_max`]（30 秒，现在的数）就不说了（`fallback` 改弹幕）。唤醒应答这时直接不收
//!    （现在的样子：正在录音不播应答）。只在空闲时要的（换模型目录、试听）照以前不看麦克风。
//! 4. **过时就不说**：过了 `expires` 还没轮到就丢掉（`fallback` 改弹幕）。
//! 5. **不做硬冷却丢弃**：不那么紧急的（`urgency` 低于门槛、调用方标了能合并的）先等一个短窗口
//!    （[`SpeechQueueConfig::merge_window`]，300 毫秒）；轮到时把排着的几条（最多 [`SpeechQueueConfig::merge_max_items`]）
//!    合并成一句（[`merge_texts`]：依次用“；”连起来；`fallback` 不一样的不合并）。别人的话最多排 [`SpeechQueueConfig::queue_max_len`] 条，再多就把
//!    最不要紧、最早来的那条丢掉（`fallback` 改弹幕）。同一个 `key` 的新一条换掉还排着的旧的（推送的更新）。
//! 6. **“停下”清空整个队列**（[`SpeechQueue::clear`]，ADR 062）。
//!
//! 另记一份最近的输出（念完的、被掐掉的、丢掉的，[`SpeechQueue::recent`]）；ADR 073 的 `output.recent` 用的那一份带来源
//! [`Caller`] 和结果（合并、打断、过期、停下、没念出来……）不在队列里：是地基共用的那一份
//! （[`crate::output::recent::SharedOutputs`]，[`SpeechQueue::with_outputs`] 交进来），队列只往里写。
//! 一句念完（或者没念完）时由桌面端说清楚怎么结束的（[`SpeechQueue::finished`] 的 [`Finish`]）。
//!
//! 门槛、合并窗口、合并上限、队列上限是配置（`kotone.output.speech.*`，ADR 073，`crate::output::settings::SpeechSettings`）：
//! 改了由宿主换进来（[`SpeechQueue::set_config`]），下一句起照新的排。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::catalog::caller::Caller;
use crate::output::recent::{OutputKind, OutputStatus, SharedOutputs};

/// 排上的一条的票号（同一个队列里不重复，越大越晚来）。
pub type Ticket = u64;

/// `urgency` 缺省 1（ADR 061“说一句”的参数）。
pub const DEFAULT_URGENCY: u8 = 1;
/// `urgency` 最大 3。
pub const MAX_URGENCY: u8 = 3;
/// `expires` 缺省 10 秒（ADR 061）：多少秒以后就不用说了。
pub const DEFAULT_EXPIRES: Duration = Duration::from_secs(10);

/// 说话队列的参数（前四项登记在配置目录 `kotone.output.speech.*`，ADR 073；`config.json` 的 `output.speech`）。不写死在规则里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechQueueConfig {
    /// 达到这个 `urgency`、且严格高于正在念的那条时，可以掐掉它（`interrupt_min_urgency`，默认 2）。
    pub interrupt_min_urgency: u8,
    /// 不那么紧急的先等这么久，凑一起合并（`merge_window_ms`，默认 300 毫秒）。
    pub merge_window: Duration,
    /// 一次最多合并几条（`merge_max_items`，默认 3）。
    pub merge_max_items: usize,
    /// 别人的话最多排几条（`queue_max_len`，默认 8）；再多丢最不要紧、最早的。
    pub queue_max_len: usize,
    /// 玩家一直在说话时最多等多久（30 秒，和以前提醒、插件的话、边生成边念等麦克风的时间一样）。
    pub player_wait_max: Duration,
    /// 合并以后最多多少字（一句播报的上限，[`crate::speech::MAX_TEXT_CHARS`]）。
    pub merge_max_chars: usize,
    /// 最近的输出记几条（内存里的环形缓冲）。
    pub recent_len: usize,
}

impl Default for SpeechQueueConfig {
    fn default() -> Self {
        Self {
            interrupt_min_urgency: 2,
            merge_window: Duration::from_millis(300),
            merge_max_items: 3,
            queue_max_len: 8,
            player_wait_max: Duration::from_secs(30),
            merge_max_chars: crate::speech::MAX_TEXT_CHARS,
            recent_len: 50,
        }
    }
}

/// 谁要说（决定排在哪、能不能被掐掉）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// 伙伴自己的话：回答（整段念、边生成边念）、填充话、“交给我”、“没听清”。排在别人前面，不被别人掐掉，不过期。
    Her,
    /// 唤醒应答（“嗯？/我在”）、通话里的追问：掐掉正在念的话马上说；玩家在说话时不收。
    HerCutIn,
    /// 别人：插件、推送、自动化、外部 Agent、Kotone 自己的提示。按 `urgency`（0–3）排。
    Others { urgency: u8 },
    /// 独占（换模型目录时不许出声）：只在空闲时拿得到，谁也掐不掉，期间唤醒应答也不收。
    Exclusive,
}

impl Who {
    /// 排队的先后档：越小越先。
    fn rank(self) -> u8 {
        match self {
            Who::HerCutIn | Who::Exclusive => 0,
            Who::Her => 1,
            Who::Others { .. } => 2,
        }
    }

    /// 别人的话有多要紧（她的话不按这个排）。
    fn urgency(self) -> u8 {
        match self {
            Who::Others { urgency } => urgency.min(MAX_URGENCY),
            _ => 0,
        }
    }
}

/// 要说的一句。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub who: Who,
    /// 要念的字（边生成边念的那一路是空的：字还没来）。
    pub text: String,
    /// 来源（“伙伴”“插件 · lol”“自动化 · 连败安慰”“外部 Agent”），记进最近的输出。
    pub source: String,
    /// 谁说的（ADR 057 的 [`Caller`]）：念这句的语音合成费用记给它（ADR 067“用量按来源记”）。
    pub caller: Caller,
    /// 从排上算，多久以后还没轮到就不说了。None = 不过期（她的话）。
    pub expires: Option<Duration>,
    /// 念不出来（过时、被掐掉、排不下、玩家一直在说话）时改弹幕。
    pub fallback: bool,
    /// 能和别的一起合并成一句（只对不那么紧急的有用；调用方只在“只出声、由队列念”时标）。
    pub mergeable: bool,
    /// 同一个 key 的新一条换掉还排着的旧的（推送的更新：`push:<插件>:<key>`）。
    pub key: Option<String>,
    /// 只在空闲时要（试听、换模型目录）：正忙就不收（[`Refused::Busy`]）。
    pub only_if_idle: bool,
}

impl Offer {
    /// 伙伴自己的话。
    pub fn her(text: impl Into<String>) -> Self {
        Self {
            who: Who::Her,
            text: text.into(),
            source: "伙伴".into(),
            caller: Caller::companion(),
            expires: None,
            fallback: true,
            mergeable: false,
            key: None,
            only_if_idle: false,
        }
    }

    /// 唤醒应答、通话里的追问。
    pub fn cut_in(text: impl Into<String>) -> Self {
        Self {
            who: Who::HerCutIn,
            fallback: false,
            ..Self::her(text)
        }
    }

    /// 别人的话（`urgency` 0–3，超过按 3 算；`expires` 缺省 10 秒；`fallback` 缺省是）。`caller` 是谁说的（合成费用记给它），
    /// `source` 是写进最近的输出的来源。
    pub fn others(
        caller: Caller,
        source: impl Into<String>,
        text: impl Into<String>,
        urgency: u8,
    ) -> Self {
        Self {
            who: Who::Others {
                urgency: urgency.min(MAX_URGENCY),
            },
            text: text.into(),
            source: source.into(),
            caller,
            expires: Some(DEFAULT_EXPIRES),
            fallback: true,
            mergeable: false,
            key: None,
            only_if_idle: false,
        }
    }

    /// 独占（换模型目录）。
    pub fn exclusive(source: impl Into<String>) -> Self {
        Self {
            who: Who::Exclusive,
            text: String::new(),
            source: source.into(),
            caller: Caller::Kotone,
            expires: None,
            fallback: false,
            mergeable: false,
            key: None,
            only_if_idle: true,
        }
    }

    pub fn expires(mut self, expires: Option<Duration>) -> Self {
        self.expires = expires;
        self
    }

    pub fn fallback(mut self, fallback: bool) -> Self {
        self.fallback = fallback;
        self
    }

    pub fn mergeable(mut self, mergeable: bool) -> Self {
        self.mergeable = mergeable;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn only_if_idle(mut self) -> Self {
        self.only_if_idle = true;
        self
    }

    /// 换成另一方说的（玩家点的试听：用她的声音、记成玩家的）。
    pub fn by(mut self, caller: Caller) -> Self {
        self.caller = caller;
        self
    }
}

/// 排着的一条为什么不说了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// 过了 `expires` 还没轮到。
    Expired,
    /// 玩家一直在说话。
    PlayerKeptTalking,
    /// 排的话太多，它最不要紧、最早来。
    Overflow,
    /// 同一个 key 的新一条来了。
    Replaced,
    /// 停下（清空队列，或停掉轮到的那一句）。
    Stopped,
}

impl Dropped {
    pub fn reason(self) -> &'static str {
        match self {
            Dropped::Expired => "过时了，这句没有放",
            Dropped::PlayerKeptTalking => "麦克风一直开着，这句没有放",
            Dropped::Overflow => "要说的话排得太多，这句没有放",
            Dropped::Replaced => "被同一条的更新换掉了",
            Dropped::Stopped => "玩家让她停下了，这句没有放",
        }
    }
}

/// 不收这一句（[`SpeechQueue::offer`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// 玩家正在说话（唤醒应答、追问不收）。
    PlayerTalking,
    /// 正忙（只在空闲时要的；独占期间的唤醒应答）。
    Busy,
    /// 与正在播报的同一句完全重复（避免连按热键 / 轮盘把同一句报错念很多遍）。
    Duplicate,
}

impl Refused {
    pub fn reason(self) -> &'static str {
        match self {
            Refused::PlayerTalking => "正在录音，不播应答",
            Refused::Busy => "正在播报，请稍后再试",
            Refused::Duplicate => "相同内容正在播报中",
        }
    }
}

/// 队列要桌面端做的事。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// 轮到了：`ticket` 念 `text`（合并了的话 `followers` 的几条跟着它一起，它们的字已经在 `text` 里）。
    Start {
        ticket: Ticket,
        followers: Vec<Ticket>,
        text: String,
    },
    /// 正在念的这一条被掐掉了（被更紧急的、或者她的应答）：停下它，`fallback` 为真改弹幕。下一条要等桌面端停好以后
    /// 调 [`SpeechQueue::finished`] 才开始。
    Cut {
        ticket: Ticket,
        followers: Vec<Ticket>,
        fallback: bool,
    },
    /// 排着的这一条不说了。
    Drop {
        ticket: Ticket,
        why: Dropped,
        fallback: bool,
    },
}

/// 轮到的那一句是怎么结束的（桌面端念完、停下、没念出来时告诉队列，[`SpeechQueue::finished`]）。被掐掉的队列自己知道
/// （记“打断”），这里给什么都一样。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finish {
    /// 念完了：领头的那条算发出去了，合并进来的几条算合并。
    Spoke,
    /// 念到一半（或者开口前）玩家让她停下了。
    Stopped,
    /// 没念出来：调用方不等了、语音合成或播放出错、轮到时调用方不说了。
    Unspoken,
}

/// 最近的一条输出怎么样了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecentWhat {
    /// 念完了。
    Spoken,
    /// 念到一半被掐掉。
    Cut,
    /// 没念（为什么）。
    Dropped(Dropped),
}

/// 最近的一条输出（给 ADR 073 的 `output.recent`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recent {
    pub at: Instant,
    pub source: String,
    pub text: String,
    pub what: RecentWhat,
}

#[derive(Debug, Clone)]
struct Waiting {
    ticket: Ticket,
    offer: Offer,
    arrived: Instant,
}

#[derive(Debug, Clone)]
struct Speaking {
    ticket: Ticket,
    who: Who,
    fallback: bool,
    /// 这一句里有哪几条（第一条是领头念的那条）：记最近的输出用。
    members: Vec<Waiting>,
    /// 已经被掐掉，等桌面端停好。
    cut: bool,
}

/// 全 Kotone 一个的说话队列。
#[derive(Debug)]
pub struct SpeechQueue {
    config: SpeechQueueConfig,
    next: Ticket,
    waiting: Vec<Waiting>,
    speaking: Option<Speaking>,
    /// 玩家从什么时候开始一直在说话。
    player_since: Option<Instant>,
    recent: VecDeque<Recent>,
    /// 最近的输出写到哪（地基共用的那一份，给 ADR 073 的 `output.recent`）。
    outputs: SharedOutputs,
}

impl Default for SpeechQueue {
    fn default() -> Self {
        Self::new(SpeechQueueConfig::default())
    }
}

impl SpeechQueue {
    pub fn new(config: SpeechQueueConfig) -> Self {
        Self {
            config,
            next: 0,
            waiting: Vec::new(),
            speaking: None,
            player_since: None,
            recent: VecDeque::new(),
            outputs: SharedOutputs::default(),
        }
    }

    /// 最近的输出写进地基共用的那一份（[`SharedOutputs`]）。不给就写自己的一份（测试）。
    pub fn with_outputs(mut self, outputs: SharedOutputs) -> Self {
        self.outputs = outputs;
        self
    }

    pub fn config(&self) -> &SpeechQueueConfig {
        &self.config
    }

    /// 换参数（玩家或伙伴改了 `kotone.output.speech.*`）：排着的、正在念的不动，之后的排法、掐不掐、合不合并照新的。
    /// 队列上限调小了，多出来的下一次有人排进来时按老规矩丢最不要紧、最早的。
    pub fn set_config(&mut self, config: SpeechQueueConfig) {
        self.config = config;
    }

    /// 最近的输出写到的那一份（带来源 [`Caller`]、摘要、时间、结果：念了、合并、打断、过时、排不下、停下、没念出来……）。
    pub fn outputs(&self) -> &SharedOutputs {
        &self.outputs
    }

    /// 有一句在念，或者有排着的。
    pub fn busy(&self) -> bool {
        self.speaking.is_some() || !self.waiting.is_empty()
    }

    /// 正在念的是谁的话。
    pub fn speaking(&self) -> Option<Who> {
        self.speaking.as_ref().map(|s| s.who)
    }

    /// 正在念的这一句里有谁、各说了哪句（领头的在前；合并念的几条各一项）：念的时候按这个认领合成费用（ADR 067）。
    pub fn speaking_by(&self) -> Vec<(Caller, String)> {
        self.speaking
            .as_ref()
            .map(|s| {
                s.members
                    .iter()
                    .map(|m| (m.offer.caller.clone(), m.offer.text.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 这张票正在念（还没念完、没被掐掉）。
    pub fn is_speaking(&self, ticket: Ticket) -> bool {
        self.speaking
            .as_ref()
            .is_some_and(|s| s.ticket == ticket && !s.cut)
    }

    /// 排着的有几条。
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// 最近的输出（旧的在前）。
    pub fn recent(&self) -> impl Iterator<Item = &Recent> {
        self.recent.iter()
    }

    /// 来了一句：排上（票号），附带这一下引起的事（掐掉正在念的、换掉同一个 key 的旧的、排不下丢掉的）。
    /// 不收时返回原因。排上以后要 [`SpeechQueue::poll`] 才会轮到。
    pub fn offer(
        &mut self,
        offer: Offer,
        now: Instant,
        player_talking: bool,
    ) -> Result<(Ticket, Vec<Event>), Refused> {
        if (offer.only_if_idle || offer.who == Who::Exclusive) && self.busy() {
            return Err(Refused::Busy);
        }
        if offer.who == Who::HerCutIn {
            if player_talking {
                return Err(Refused::PlayerTalking);
            }
            if self.speaking() == Some(Who::Exclusive) {
                return Err(Refused::Busy);
            }
        }
        // 别人的话（自动化 / 插件 / 系统提示）同文防复读：正在念的已经是完全相同的一句，不重复排；
        // 队列里已有完全相同的待念条目，直接替换掉旧条目，绝不连按几下就堆出满队列复读机。
        let dedup_text = matches!(offer.who, Who::Others { .. })
            .then(|| offer.text.trim())
            .filter(|t| !t.is_empty());
        if let Some(trimmed) = dedup_text {
            let speaking_same = self.speaking.as_ref().is_some_and(|s| {
                !s.cut
                    && matches!(s.who, Who::Others { .. })
                    && s.members.iter().any(|m| m.offer.text.trim() == trimmed)
            });
            if speaking_same {
                return Err(Refused::Duplicate);
            }
        }
        self.next += 1;
        let ticket = self.next;
        let mut events = Vec::new();
        if let Some(key) = offer.key.clone() {
            let mut i = 0;
            while i < self.waiting.len() {
                if self.waiting[i].offer.key.as_deref() == Some(key.as_str()) {
                    let old = self.waiting.remove(i);
                    self.remember(now, &old, RecentWhat::Dropped(Dropped::Replaced));
                    events.push(Event::Drop {
                        ticket: old.ticket,
                        why: Dropped::Replaced,
                        fallback: false,
                    });
                } else {
                    i += 1;
                }
            }
        }
        if let Some(trimmed) = dedup_text {
            let mut i = 0;
            while i < self.waiting.len() {
                if matches!(self.waiting[i].offer.who, Who::Others { .. })
                    && self.waiting[i].offer.text.trim() == trimmed
                {
                    let old = self.waiting.remove(i);
                    self.remember(now, &old, RecentWhat::Dropped(Dropped::Replaced));
                    events.push(Event::Drop {
                        ticket: old.ticket,
                        why: Dropped::Replaced,
                        fallback: false,
                    });
                } else {
                    i += 1;
                }
            }
        }
        let min = self.config.interrupt_min_urgency;
        let cut = self.speaking.as_ref().is_some_and(|s| {
            !s.cut
                && match (offer.who, s.who) {
                    (Who::HerCutIn, Who::Exclusive) => false,
                    (Who::HerCutIn, _) => true,
                    (Who::Others { .. }, Who::Others { .. }) => {
                        offer.who.urgency() >= min && offer.who.urgency() > s.who.urgency()
                    }
                    _ => false,
                }
        });
        if cut {
            let speaking = self.speaking.as_mut().expect("checked above");
            speaking.cut = true;
            let (leader, followers, fallback) = (
                speaking.ticket,
                speaking.members[1..].iter().map(|m| m.ticket).collect(),
                speaking.fallback,
            );
            let members = speaking.members.clone();
            for member in &members {
                self.remember(now, member, RecentWhat::Cut);
            }
            events.push(Event::Cut {
                ticket: leader,
                followers,
                fallback,
            });
        }
        self.waiting.push(Waiting {
            ticket,
            offer,
            arrived: now,
        });
        while self.others_waiting() > self.config.queue_max_len {
            let victim = self
                .waiting
                .iter()
                .enumerate()
                .filter(|(_, w)| matches!(w.offer.who, Who::Others { .. }))
                .min_by_key(|(_, w)| (w.offer.who.urgency(), w.ticket))
                .map(|(i, _)| i)
                .expect("more than the limit");
            let dropped = self.waiting.remove(victim);
            self.remember(now, &dropped, RecentWhat::Dropped(Dropped::Overflow));
            events.push(Event::Drop {
                ticket: dropped.ticket,
                why: Dropped::Overflow,
                fallback: dropped.offer.fallback,
            });
        }
        Ok((ticket, events))
    }

    /// 现在该做什么：丢掉过时的、玩家一直在说话等太久的；没人在念、玩家没在说话时让下一句开始（不那么紧急的先凑一下，
    /// 再合并）。
    pub fn poll(&mut self, now: Instant, player_talking: bool) -> Vec<Event> {
        let mut events = Vec::new();
        if player_talking {
            self.player_since.get_or_insert(now);
        } else {
            self.player_since = None;
        }
        let mut i = 0;
        while i < self.waiting.len() {
            let w = &self.waiting[i];
            let expired = w
                .offer
                .expires
                .is_some_and(|e| now.saturating_duration_since(w.arrived) >= e);
            let kept_talking = self.player_since.is_some_and(|since| {
                now.saturating_duration_since(since.max(w.arrived)) >= self.config.player_wait_max
            });
            if !(expired || kept_talking) {
                i += 1;
                continue;
            }
            let why = if expired {
                Dropped::Expired
            } else {
                Dropped::PlayerKeptTalking
            };
            let dropped = self.waiting.remove(i);
            self.remember(now, &dropped, RecentWhat::Dropped(why));
            events.push(Event::Drop {
                ticket: dropped.ticket,
                why,
                fallback: dropped.offer.fallback,
            });
        }
        if self.speaking.is_some() {
            return events;
        }
        let Some(head) = self.head() else {
            return events;
        };
        // 玩家在说话时谁都不开口；只在空闲时要的（换模型目录、试听）照以前不看麦克风
        if player_talking && !ignores_player(&self.waiting[head].offer) {
            return events;
        }
        let low = self.low(&self.waiting[head].offer);
        if low
            && now.saturating_duration_since(self.waiting[head].arrived) < self.config.merge_window
        {
            return events;
        }
        let leader = self.waiting.remove(head);
        let mut members = vec![leader];
        if low {
            let mut i = 0;
            while i < self.waiting.len() && members.len() < self.config.merge_max_items {
                // 念不出来时要不要改弹幕不一样的不合并（合并句由领头的那条改弹幕）
                let fits = self.low(&self.waiting[i].offer)
                    && self.waiting[i].offer.fallback == members[0].offer.fallback
                    && {
                        let mut texts: Vec<&str> =
                            members.iter().map(|m| m.offer.text.as_str()).collect();
                        texts.push(&self.waiting[i].offer.text);
                        merge_texts(&texts).chars().count() <= self.config.merge_max_chars
                    };
                if fits {
                    members.push(self.waiting.remove(i));
                } else {
                    i += 1;
                }
            }
        }
        let leader = &members[0];
        let text = if members.len() == 1 {
            leader.offer.text.clone()
        } else {
            let mut by_arrival: Vec<&Waiting> = members.iter().collect();
            by_arrival.sort_by_key(|m| m.ticket);
            merge_texts(
                &by_arrival
                    .iter()
                    .map(|m| m.offer.text.as_str())
                    .collect::<Vec<_>>(),
            )
        };
        events.push(Event::Start {
            ticket: leader.ticket,
            followers: members[1..].iter().map(|m| m.ticket).collect(),
            text,
        });
        self.speaking = Some(Speaking {
            ticket: leader.ticket,
            who: leader.offer.who,
            fallback: leader.offer.fallback,
            members,
            cut: false,
        });
        events
    }

    /// 边生成边念的那一路（排的时候字还没来，[`Offer`] 的 `text` 是空的）：把真念出来的字记到正在念的这一句上，结束时
    /// 记进最近的输出的是它（ADR 073 第 2 期）。不是正在念的那句什么都不动；返回是不是。
    pub fn set_spoken_text(&mut self, ticket: Ticket, text: &str) -> bool {
        match self.speaking.as_mut() {
            Some(speaking) if speaking.ticket == ticket => {
                if let Some(leader) = speaking.members.first_mut() {
                    leader.offer.text = text.to_string();
                }
                true
            }
            _ => false,
        }
    }

    /// 这一句结束了（念完、停下、没念出来，或者被掐掉以后桌面端停好了）：让出来，按 `how` 记进最近的输出（被掐掉的已经
    /// 记成“打断”，不再记）。别的票号什么都不动。返回是不是正在念的那句。
    pub fn finished(&mut self, ticket: Ticket, now: Instant, how: Finish) -> bool {
        if self.speaking.as_ref().map(|s| s.ticket) != Some(ticket) {
            return false;
        }
        let Some(speaking) = self.speaking.take() else {
            return false;
        };
        if !speaking.cut {
            for (i, member) in speaking.members.iter().enumerate() {
                let status = match how {
                    // 领头的那条念了；跟着的几条是合并进这一句念的
                    Finish::Spoke if i == 0 => OutputStatus::Delivered,
                    Finish::Spoke => OutputStatus::Merged,
                    Finish::Stopped => OutputStatus::Stopped,
                    Finish::Unspoken => OutputStatus::Unspoken,
                };
                match how {
                    Finish::Spoke => self.remember_only(now, member, RecentWhat::Spoken),
                    Finish::Stopped => {
                        self.remember_only(now, member, RecentWhat::Dropped(Dropped::Stopped))
                    }
                    // 旧的那份没有“没念出来”：不记
                    Finish::Unspoken => {}
                }
                self.note(now, member, status);
            }
        }
        true
    }

    /// 排着的这一条不要了（调用方不等了）：拿掉，不算输出。
    pub fn withdraw(&mut self, ticket: Ticket) {
        self.waiting.retain(|w| w.ticket != ticket);
    }

    /// 停掉轮到的那一句：没人在念时（玩家在说话、或者还在凑），排在最前面的那条不说了。以前“停下”取消拿着播报锁的那一条
    /// ——锁没人拿着时，等麦克风的那条就是拿着锁的。有人在念时什么都不动（由桌面端停掉正在念的）。
    pub fn drop_next(&mut self, now: Instant) -> Option<Event> {
        if self.speaking.is_some() {
            return None;
        }
        let head = self.head()?;
        let dropped = self.waiting.remove(head);
        self.remember(now, &dropped, RecentWhat::Dropped(Dropped::Stopped));
        Some(Event::Drop {
            ticket: dropped.ticket,
            why: Dropped::Stopped,
            fallback: false,
        })
    }

    /// “停下”：排着的全不说了（不改弹幕）。正在念的由桌面端停。
    pub fn clear(&mut self, now: Instant) -> Vec<Event> {
        let waiting = std::mem::take(&mut self.waiting);
        waiting
            .into_iter()
            .map(|w| {
                self.remember(now, &w, RecentWhat::Dropped(Dropped::Stopped));
                Event::Drop {
                    ticket: w.ticket,
                    why: Dropped::Stopped,
                    fallback: false,
                }
            })
            .collect()
    }

    /// 排在最前面的那条（唤醒应答 / 独占 > 她的话 > 别人的话按 urgency 从高到低；同档先来的先）。
    fn head(&self) -> Option<usize> {
        self.waiting
            .iter()
            .enumerate()
            .min_by_key(|(_, w)| {
                (
                    w.offer.who.rank(),
                    MAX_URGENCY - w.offer.who.urgency(),
                    w.ticket,
                )
            })
            .map(|(i, _)| i)
    }

    /// 不那么紧急、能合并的（别人的话，urgency 低于可打断的门槛）。
    fn low(&self, offer: &Offer) -> bool {
        offer.mergeable
            && matches!(offer.who, Who::Others { .. })
            && offer.who.urgency() < self.config.interrupt_min_urgency
    }

    fn others_waiting(&self) -> usize {
        self.waiting
            .iter()
            .filter(|w| matches!(w.offer.who, Who::Others { .. }))
            .count()
    }

    fn remember(&mut self, now: Instant, w: &Waiting, what: RecentWhat) {
        let status = match what {
            RecentWhat::Spoken => OutputStatus::Delivered,
            RecentWhat::Cut => OutputStatus::Interrupted,
            RecentWhat::Dropped(why) => match why {
                Dropped::Expired => OutputStatus::Expired,
                Dropped::PlayerKeptTalking => OutputStatus::PlayerKeptTalking,
                Dropped::Overflow => OutputStatus::Overflow,
                Dropped::Replaced => OutputStatus::Replaced,
                Dropped::Stopped => OutputStatus::Stopped,
            },
        };
        self.note(now, w, status);
        self.remember_only(now, w, what);
    }

    /// 只记进旧的那份最近输出（[`SpeechQueue::recent`]）。
    fn remember_only(&mut self, now: Instant, w: &Waiting, what: RecentWhat) {
        if self.config.recent_len == 0 {
            return;
        }
        while self.recent.len() >= self.config.recent_len {
            self.recent.pop_front();
        }
        self.recent.push_back(Recent {
            at: now,
            source: w.offer.source.clone(),
            text: w.offer.text.clone(),
            what,
        });
    }
}

impl SpeechQueue {
    /// 记进带来源的最近输出（[`SpeechQueue::outputs`]）。独占（换模型目录）不是输出，不记。
    fn note(&mut self, now: Instant, w: &Waiting, status: OutputStatus) {
        if w.offer.who == Who::Exclusive {
            return;
        }
        self.outputs.record(
            now,
            OutputKind::Say,
            w.offer.caller.clone(),
            &w.offer.text,
            status,
        );
    }
}

/// 只在空闲时要的（换模型目录、试听）：以前它们只看播报锁空不空，不看麦克风。
fn ignores_player(offer: &Offer) -> bool {
    offer.who == Who::Exclusive || offer.only_if_idle
}

/// 几条合并成一句：去掉各自结尾的标点，依次用“；”连起来，最后加“。”；一样的只留一次。只有一条时原样返回。
pub fn merge_texts(texts: &[&str]) -> String {
    const ENDS: &[char] = &[
        '。', '！', '？', '；', '，', '、', '…', '.', '!', '?', ';', ',', ' ',
    ];
    let mut parts: Vec<&str> = Vec::new();
    for text in texts {
        let part = text.trim().trim_end_matches(ENDS).trim();
        if !part.is_empty() && !parts.contains(&part) {
            parts.push(part);
        }
    }
    match parts.len() {
        0 => String::new(),
        1 if texts.len() == 1 => texts[0].trim().to_string(),
        _ => format!("{}。", parts.join("；")),
    }
}

#[cfg(test)]
mod tests;
