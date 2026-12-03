//! 地基的“停下”（ADR 062）：一个动作，停掉一切正在碰玩家的事。这里定七件事和它们的先后，[`stop`] 照这个顺序一件件
//! 做、全部做完才返回；每一件怎么停由宿主给（[`Stoppers`]，桌面那一半在 `foundation/stop.rs`）。
//!
//! 入口（停止热键、托盘「停下」、说“停下”）都走这一个动作。Esc 不是“停下”：它只停正在 `game.act` 的那一批（ADR 060）。
//!
//! 七件事前后还有三步（[`stop`]）：
//! - **关门**（[`Stoppers::close_doors`]）：说话队列、输入锁、要操作游戏的自动化启动各关一道门。不然第 1 件清空队列以后、
//!   第 4 件停下她这一轮以前，她新念的一句会接上；第 2 件收回锁以后、第 3、4 件停下程序和她以前，它们又能拿到锁按下一下。
//!   门由守卫开关（宿主丢掉守卫就开，panic 也开）。
//! - **开说话的门**（[`Stoppers::reopen_speech`]）：七件都发起了就开，说话的门只关几毫秒；关着时来的话照调用方的
//!   `fallback` 改弹幕。
//! - **收尾**（[`Stoppers::settle`]）：等被停的收完尾（程序结束、松开按着的键，有上限；到时还没结束的由停下这边直接松开），
//!   然后开输入锁和自动化启动的门。七件都先发起、最后一起等，不在中间等（等的时候后面几件还在做事）。
//!
//! **“玩家开的”不停**（ADR 062 第 2 期，[`PlayerStarted`]）：玩家亲手点了按钮、或者亲口让伙伴开的长时间的事（现在是音乐
//! 在放、同传在听），可以标一个“玩家开的”，停下不碰它们——要停，在它们自己的页面上停，或者跟伙伴说。标记由宿主核对来源
//! （[`may_mark_player_started`]），只认两种时机：玩家刚在这个插件自己的页面上点了的那一次页面调用（ADR 061 第 3 期的点击
//! 记录），和伙伴（前台的主会话）处理玩家亲口的话的那一轮。插件自己的后台、后台的事、自动化、外部 Agent、热键都标不上，
//! 第三方插件不能自己声明。
//!
//! 第 5 件（插件方法）现在只有内置插件：取消正在执行的入口回调、调 `stop` 钩子；插件桥（ADR 065）做好以后桥经同一个口子给
//! 插件进程发 MCP 的取消通知、调它声明的 stop 钩子。第 6 件（外部 Agent）：正在进行的工具调用以 `STOPPED_BY_PLAYER` 结束，
//! 总线发 `kotone.stopped`。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Mutex, PoisonError};

/// 停下的七件事（ADR 062“设计”），[`ORDER`] 是做的先后。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 1. 说话队列清空、正在念的那句掐掉；覆盖层清掉临时内容（[`Stoppers::clear_transient`]，ADR 074：弹幕、穿透层上的
    ///    标注，悬浮窗只收起临时的气泡）。
    Speech,
    /// 2. 输入锁收回（ADR 060 的 `revoke()`）：按着的键全部松开，正在等锁的全部取消，没送出去的按键丢掉不补。
    InputLock,
    /// 3. 自动化：运行中的全停（这里只发起；程序结束时松开它按着的键——`key_down` 以后程序已经放了锁，收回锁松不到它——
    ///    等它们在 [`Stoppers::settle`]）；还没开始、要操作游戏窗口的取消；还没到点的提醒留着。
    Automations,
    /// 4. 伙伴：后台的事停下（第 2 期起标了“玩家开的”不停），这一轮停下。
    Companion,
    /// 5. 插件方法：正在执行的入口回调取消（桥给插件发 MCP 的取消通知）、插件的 `stop` 钩子都调一遍（ADR 065 接上桥以后经桥发）。
    PluginMethods,
    /// 6. 外部 Agent：正在进行的工具调用返回 `STOPPED_BY_PLAYER`，总线发 `kotone.stopped`。
    ExternalAgents,
    /// 7. 游戏聊天正在发的全停（自动化 `chat()` 用的是程序自己的取消，第 3 件已经停了它）。
    GameChat,
}

/// 七件事做的先后（ADR 062 原文的顺序）。
pub const ORDER: [Step; 7] = [
    Step::Speech,
    Step::InputLock,
    Step::Automations,
    Step::Companion,
    Step::PluginMethods,
    Step::ExternalAgents,
    Step::GameChat,
];

/// 每一件怎么停（宿主给）。每个方法都同步做完才返回；第 3 件只发起，等收尾在 [`Stoppers::settle`]。
pub trait Stoppers {
    /// 停下开始：关上说话队列、输入锁、要操作游戏的自动化启动的门（守卫开关，panic 也开）。
    fn close_doors(&self) {}
    /// 第 1 件：说话队列清空（排着的都不说了），正在念的那句掐掉。返回清掉了几句排着的。
    fn speech(&self) -> usize;
    /// 第 1 件：覆盖层清掉临时内容（ADR 074 的 `overlay::clear_transient()`：收起弹幕、清掉穿透层上的标注；悬浮窗不强行收起
    /// 玩家正在拖、正在打字的，只收起临时的气泡）。返回清掉了几样（正在飘的弹幕、标注、收起的气泡）。
    fn clear_transient(&self) -> usize;
    /// 第 2 件：收回输入锁（和正在 `game.act` 的那一批）。返回刚才有没有人拿着、有没有一批在做。
    fn input_lock(&self) -> bool;
    /// 第 3 件：停自动化（只发起：运行中的置位取消、还没开始的要操作游戏窗口的取消）。返回停了几个。
    fn automations(&self) -> usize;
    /// 第 4 件：停后台的事。返回停了几件。
    fn background(&self) -> usize;
    /// 第 4 件：停伙伴这一轮。返回她是不是正在这一轮里。
    fn companion_turn(&self) -> bool;
    /// 第 5 件：插件方法（取消正在执行的入口回调、调 `stop` 钩子；宿主不给时什么都不停）。返回取消了几个入口回调。
    fn plugin_methods(&self) -> usize {
        0
    }
    /// 第 6 件：外部 Agent 正在进行的工具调用（宿主没有工具服务时什么都不停）。返回停了几个。
    fn external_agents(&self) -> usize {
        0
    }
    /// 第 7 件：游戏聊天正在发的。返回停了几段。
    fn game_chat(&self) -> usize;
    /// 七件都发起了：开说话的门。
    fn reopen_speech(&self) {}
    /// 等被停的收尾（程序松开按着的键，有上限；到时没结束的直接松开），然后开输入锁和自动化启动的门。
    fn settle(&self) {}
}

/// 这次停下停到了什么（写日志；说“停下”时什么都没停到就照普通的话交给她）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Stopped {
    /// 排着还没说的话，清掉了几句。
    pub queued_lines: usize,
    /// 屏上临时的东西（ADR 074 覆盖层：正在飘的弹幕、标注、收起的气泡），清掉了几样。
    pub transient: usize,
    /// 输入锁上有人拿着（或有一批 `game.act` 在做）。
    pub input_held: bool,
    pub automations: usize,
    pub background: usize,
    pub companion_turn: bool,
    pub plugin_methods: usize,
    pub external_calls: usize,
    pub chat_sends: usize,
}

impl Stopped {
    /// 停到了东西。
    pub fn any(&self) -> bool {
        self.queued_lines > 0
            || self.transient > 0
            || self.input_held
            || self.automations > 0
            || self.background > 0
            || self.companion_turn
            || self.plugin_methods > 0
            || self.external_calls > 0
            || self.chat_sends > 0
    }
}

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "排着的话 {} 句，屏上临时的 {} 样，输入锁 {}，自动化 {} 个，后台 {} 件，这一轮 {}，插件方法 {} 个，外部 Agent {} 个，发话 {} 段",
            self.queued_lines,
            self.transient,
            self.input_held,
            self.automations,
            self.background,
            self.companion_turn,
            self.plugin_methods,
            self.external_calls,
            self.chat_sends
        )
    }
}

/// 停下：关门，照 [`ORDER`] 一件件做，开说话的门，等收尾、开别的门，全部做完才返回。
pub fn stop(stoppers: &dyn Stoppers) -> Stopped {
    let mut stopped = Stopped::default();
    stoppers.close_doors();
    for step in ORDER {
        match step {
            Step::Speech => {
                stopped.queued_lines = stoppers.speech();
                stopped.transient = stoppers.clear_transient();
            }
            Step::InputLock => stopped.input_held = stoppers.input_lock(),
            Step::Automations => stopped.automations = stoppers.automations(),
            Step::Companion => {
                // 先停后台的事再停这一轮（以前的先后：这一轮停下时不再给后台的事派活）
                stopped.background = stoppers.background();
                stopped.companion_turn = stoppers.companion_turn();
            }
            Step::PluginMethods => stopped.plugin_methods = stoppers.plugin_methods(),
            Step::ExternalAgents => stopped.external_calls = stoppers.external_agents(),
            Step::GameChat => stopped.chat_sends = stoppers.game_chat(),
        }
    }
    stoppers.reopen_speech();
    stoppers.settle();
    stopped
}

// ---------- “玩家开的”（ADR 062 第 2 期） ----------

/// 一件长时间的事是怎么开起来的（宿主照这一次调用的来历认，不听插件 / 后台自己说）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartedBy {
    /// 玩家刚（3 秒内）在这个插件自己的页面上点了，页面调的那一次（ADR 061 第 3 期的点击记录）。
    PageClick,
    /// 伙伴（前台的主会话）处理玩家亲口的话（说的、打的、页面替他说的）的那一轮。
    PlayersOwnWords,
    /// 别的：插件自己的后台、后台的事、自动化、外部 Agent、热键、别的插件的页面、伙伴不是在处理玩家的话的那一轮（例如
    /// 自动化 `ask()` 交给她的、后台交回结果的）。
    Other,
}

/// 伙伴这一轮算不算“处理玩家亲口的话”（[`StartedBy::PlayersOwnWords`]）：前台的主会话（不是后台的事）、最近一条进对话的
/// 用户消息是玩家的（说的、打的、页面替他说的；插进来的听到的话、后台交回的结果、自动化 `ask()` 交给她的都不是）、这一轮
/// 没读过外面的东西（网页、游戏聊天、屏幕上的字、附带的截图：别人写的字可能在指使她）。三条都满足才算，别的都是
/// [`StartedBy::Other`]。
pub fn companion_turn(background: bool, latest_from_player: bool, read_outside: bool) -> StartedBy {
    if !background && latest_from_player && !read_outside {
        StartedBy::PlayersOwnWords
    } else {
        StartedBy::Other
    }
}

/// 能不能标“玩家开的”：只认 [`StartedBy::PageClick`] 和 [`StartedBy::PlayersOwnWords`]。
pub fn may_mark_player_started(by: StartedBy) -> Result<(), &'static str> {
    match by {
        StartedBy::PageClick | StartedBy::PlayersOwnWords => Ok(()),
        StartedBy::Other => Err(
            "只有玩家刚在页面上点了、或者她在处理玩家亲口的话时开的事，才能标成“玩家开的”（停下不停它）",
        ),
    }
}

/// 插件标的“玩家开的”：插件 id → 它标着的几件事（例如音乐的 `playing`）。停下不调标着事的插件的 `stop` 钩子（第 5 件
/// 做好以后按件取消）。后台的事的标记记在后台的事自己身上（桌面端 `Child::player_started`），规则同一条。
#[derive(Debug, Default)]
pub struct PlayerStarted {
    marks: Mutex<BTreeMap<String, BTreeSet<String>>>,
}

impl PlayerStarted {
    fn marks(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, BTreeSet<String>>> {
        self.marks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `owner` 给自己正在做的 `key` 标上“玩家开的”；`by` 是宿主认出的来历，不是那两种时机就拒绝。
    pub fn mark(&self, owner: &str, key: &str, by: StartedBy) -> Result<(), &'static str> {
        may_mark_player_started(by)?;
        self.marks()
            .entry(owner.to_string())
            .or_default()
            .insert(key.to_string());
        Ok(())
    }

    /// 这件事停了（玩家在页面上停的、跟她说停的、自己放完的）：去掉标记。谁都能去掉（去掉只会让停下多停一件）。
    pub fn clear(&self, owner: &str, key: &str) -> bool {
        let mut marks = self.marks();
        let Some(keys) = marks.get_mut(owner) else {
            return false;
        };
        let removed = keys.remove(key);
        if keys.is_empty() {
            marks.remove(owner);
        }
        removed
    }

    /// 去掉 `owner` 标着的全部（插件停了、崩了：它放的东西也停了）。
    pub fn clear_owner(&self, owner: &str) -> bool {
        self.marks().remove(owner).is_some()
    }

    /// `owner` 有没有标着的事（有就不调它的 `stop` 钩子）。
    pub fn any(&self, owner: &str) -> bool {
        self.marks().contains_key(owner)
    }

    pub fn marked(&self, owner: &str, key: &str) -> bool {
        self.marks()
            .get(owner)
            .is_some_and(|keys| keys.contains(key))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    /// 伙伴这一轮：前台、最近一条是玩家的、没读过外面的东西，三条都满足才算玩家亲口的话。
    #[test]
    fn a_companion_turn_counts_only_when_the_player_just_spoke_and_nothing_outside_was_read() {
        assert_eq!(
            companion_turn(false, true, false),
            StartedBy::PlayersOwnWords
        );
        assert_eq!(
            companion_turn(true, true, false),
            StartedBy::Other,
            "后台的事"
        );
        assert_eq!(
            companion_turn(false, false, false),
            StartedBy::Other,
            "最近一条不是玩家的"
        );
        assert_eq!(
            companion_turn(false, true, true),
            StartedBy::Other,
            "读过外面的东西"
        );
    }

    /// “玩家开的”只认两种时机：玩家刚在页面上点了、伙伴处理玩家亲口的话的那一轮；别的标不上。标了停下不碰，去掉了照停。
    #[test]
    fn only_the_player_can_start_what_the_stop_spares() {
        assert!(may_mark_player_started(StartedBy::PageClick).is_ok());
        assert!(may_mark_player_started(StartedBy::PlayersOwnWords).is_ok());
        assert!(may_mark_player_started(StartedBy::Other).is_err());
        let marks = PlayerStarted::default();
        assert!(marks.mark("music", "playing", StartedBy::Other).is_err());
        assert!(!marks.any("music"), "标不上就没有");
        marks
            .mark("music", "playing", StartedBy::PageClick)
            .unwrap();
        assert!(marks.any("music") && marks.marked("music", "playing"));
        assert!(!marks.any("game-voice"), "别的插件不沾光");
        assert!(marks.clear("music", "playing"));
        assert!(!marks.any("music"));
        assert!(!marks.clear("music", "playing"));
        marks
            .mark("music", "playing", StartedBy::PlayersOwnWords)
            .unwrap();
        assert!(marks.any("music"));
    }

    /// 插件停了、崩了（第 4 步 4a）：它标着的全部去掉，别的插件的不动。
    #[test]
    fn a_stopped_plugin_loses_all_its_marks() {
        let marks = PlayerStarted::default();
        for key in ["playing", "fm"] {
            marks.mark("music", key, StartedBy::PageClick).unwrap();
        }
        marks.mark("game-voice", "x", StartedBy::PageClick).unwrap();
        assert!(marks.clear_owner("music"));
        assert!(!marks.any("music"));
        assert!(marks.any("game-voice"));
        assert!(!marks.clear_owner("music"));
    }

    /// 记下调了哪一件；每一件返回什么由 `busy` 定（true = 这一件有东西在做）。
    #[derive(Default)]
    struct Recorder {
        calls: Mutex<Vec<&'static str>>,
        busy: Vec<&'static str>,
    }

    impl Recorder {
        fn note(&self, name: &'static str) -> bool {
            self.calls.lock().unwrap().push(name);
            self.busy.contains(&name)
        }
    }

    impl Stoppers for Recorder {
        fn close_doors(&self) {
            self.note("close_doors");
        }
        fn reopen_speech(&self) {
            self.note("reopen_speech");
        }
        fn settle(&self) {
            self.note("settle");
        }
        fn speech(&self) -> usize {
            usize::from(self.note("speech")) * 2
        }
        fn clear_transient(&self) -> usize {
            usize::from(self.note("clear_transient")) * 3
        }
        fn input_lock(&self) -> bool {
            self.note("input_lock")
        }
        fn automations(&self) -> usize {
            usize::from(self.note("automations"))
        }
        fn background(&self) -> usize {
            usize::from(self.note("background"))
        }
        fn companion_turn(&self) -> bool {
            self.note("companion_turn")
        }
        fn game_chat(&self) -> usize {
            usize::from(self.note("game_chat"))
        }
    }

    /// 先关门，七件事照 ADR 的顺序做，一件不漏（第 5、6 件宿主不给时默认什么都不停），然后开说话的门，最后等收尾。
    #[test]
    fn the_seven_things_are_stopped_in_order() {
        let recorder = Recorder::default();
        let stopped = stop(&recorder);
        assert_eq!(
            *recorder.calls.lock().unwrap(),
            [
                "close_doors",
                "speech",
                "clear_transient",
                "input_lock",
                "automations",
                "background",
                "companion_turn",
                "game_chat",
                "reopen_speech",
                "settle"
            ]
        );
        assert_eq!(stopped, Stopped::default());
        assert!(!stopped.any(), "什么都没在做：没停到东西");
        assert_eq!(ORDER.len(), 7);
        assert_eq!(ORDER[0], Step::Speech);
        assert_eq!(ORDER[1], Step::InputLock);
        assert_eq!(ORDER[6], Step::GameChat);
    }

    /// 任何一件停到了东西都算“停下了”（说“停下”时不再交给她当普通的话）。
    #[test]
    fn stopping_any_one_thing_counts() {
        for busy in [
            "speech",
            "input_lock",
            "automations",
            "background",
            "companion_turn",
            "game_chat",
        ] {
            let recorder = Recorder {
                busy: vec![busy],
                ..Recorder::default()
            };
            let stopped = stop(&recorder);
            assert!(stopped.any(), "{busy}：{stopped}");
        }
        // ADR 074 第 3 期审查后：屏上只有弹幕、标注（覆盖层清掉了临时的东西）也算停到了——说“停下”不再当普通的话交给她
        let recorder = Recorder {
            busy: vec!["clear_transient"],
            ..Recorder::default()
        };
        let stopped = stop(&recorder);
        assert!(stopped.any(), "只有标注：{stopped}");
        assert_eq!(stopped.transient, 3);
    }
}
