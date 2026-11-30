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
//! “玩家开的”（`player_started`，音乐在放、同传在听）不停：ADR 062 第 2 期加。插件方法（第 5 件）、外部 Agent（第 6 件）
//! 第 3 期接上，这里先留好接口（默认什么都不停）。

use std::fmt;

/// 停下的七件事（ADR 062“设计”），[`ORDER`] 是做的先后。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 1. 说话队列清空、正在念的那句掐掉；覆盖层清掉临时内容（[`Stoppers::clear_transient`]：现在收起弹幕，ADR 074
    ///    往里加屏幕标注）。
    Speech,
    /// 2. 输入锁收回（ADR 060 的 `revoke()`）：按着的键全部松开，正在等锁的全部取消，没送出去的按键丢掉不补。
    InputLock,
    /// 3. 自动化：运行中的全停（这里只发起；程序结束时松开它按着的键——`key_down` 以后程序已经放了锁，收回锁松不到它——
    ///    等它们在 [`Stoppers::settle`]）；还没开始、要操作游戏窗口的取消；还没到点的提醒留着。
    Automations,
    /// 4. 伙伴：后台的事停下（第 2 期起标了“玩家开的”不停），这一轮停下。
    Companion,
    /// 5. 插件方法：正在执行的入口回调取消（桥给插件发 MCP 的取消通知）、插件的 `stop` 钩子都调一遍（ADR 065；第 3 期）。
    PluginMethods,
    /// 6. 外部 Agent：正在进行的工具调用返回 `STOPPED_BY_PLAYER`，总线发 `kotone.stopped`（第 3 期）。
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
    /// 第 1 件：覆盖层清掉临时内容（统一的钩子：现在收起弹幕；ADR 074 往里加屏幕标注等临时画面）。
    fn clear_transient(&self);
    /// 第 2 件：收回输入锁（和正在 `game.act` 的那一批）。返回刚才有没有人拿着、有没有一批在做。
    fn input_lock(&self) -> bool;
    /// 第 3 件：停自动化（只发起：运行中的置位取消、还没开始的要操作游戏窗口的取消）。返回停了几个。
    fn automations(&self) -> usize;
    /// 第 4 件：停后台的事。返回停了几件。
    fn background(&self) -> usize;
    /// 第 4 件：停伙伴这一轮。返回她是不是正在这一轮里。
    fn companion_turn(&self) -> bool;
    /// 第 5 件：插件方法（ADR 065 的桥做好以后接上）。返回停了几个。
    fn plugin_methods(&self) -> usize {
        0
    }
    /// 第 6 件：外部 Agent 正在进行的工具调用（第 3 期接上）。返回停了几个。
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
            "排着的话 {} 句，输入锁 {}，自动化 {} 个，后台 {} 件，这一轮 {}，插件方法 {} 个，外部 Agent {} 个，发话 {} 段",
            self.queued_lines,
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
                stoppers.clear_transient();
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

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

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
        fn clear_transient(&self) {
            self.note("clear_transient");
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

    /// 先关门，七件事照 ADR 的顺序做，一件不漏（第 5、6 件这一期只留接口，默认什么都不停），然后开说话的门，最后等收尾。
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
        // 只收起了弹幕不算（以前也不算）
        let recorder = Recorder {
            busy: vec!["clear_transient"],
            ..Recorder::default()
        };
        assert!(!stop(&recorder).any());
    }
}
