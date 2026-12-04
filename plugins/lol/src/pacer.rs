//! 报给总线的局内事件先过这一道（ADR 068 第 8a 期）：总线每个来源每秒最多收 [`RATE_LIMIT`] 件，多的直接丢掉
//! （Kotone 的总线；插件桥也是这个数，`kotone_plugin::bridge::EVENTS_PER_SECOND`）。局内的事是每 2 秒一份一起出来的，大团战那一份可能一下子几十件：十个人的阵亡、我阵亡了、
//! 首杀 / 多杀 / 团灭、双方升级、谁都在复活前买装备……（第 8a 期起 `lol.level` 对面每级都报、`lol.item` 双方都报，最坏一份
//! 约 50 件：阵亡 10 + 我阵亡 / 复活 2 + 对面又倒了人 1 + 局内接口的事 3 + 技能转好 10 + 资源快刷 3 + 等级 10 + 装备 10 上下）。
//!
//! 规矩：
//! - 一个窗口（[`WINDOW`]，比总线的 1 秒长一点，免得两边的窗口对不齐）里最多发 [`BUDGET`] 件（比上限少两件，留给同一秒里
//!   别处报的事：三选一、对局结束）。
//! - 排着的按要紧的程度（[`rank`]）排：我阵亡了、阵亡、对面又倒了人最先，等级、装备最后；同一档里照来的顺序。新来的要紧的
//!   排到还没发的不要紧的前面——团战里上一份没发完的等级、装备不会把这一份的“我阵亡了”挤到后面。
//! - 还有排着的：一个窗口以后（不等主循环的下一轮 2 秒）再发一次（插件里 `LolPlugin::emit_paced` 起的那一下）。
//! - 不合并、不丢：每件事都按原样发出去，只是可能晚一两个窗口；事件带着游戏时间，自动化看得出是哪一刻的事。不在对局里了
//!   （换局、客户端关了）排着的清掉（[`Pacer::clear`]）。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

/// 总线每个来源每秒最多收几件（Kotone 的总线和插件桥一样，第 4 步 8d-1 起插件自己记这个数，下面的测试和总线的对上）。
pub const RATE_LIMIT: usize = 20;

/// 一个窗口里最多发几件（总线的上限减二）。
pub const BUDGET: usize = RATE_LIMIT - 2;
const _: () = assert!(BUDGET < RATE_LIMIT && BUDGET > 0);
/// 一个窗口多长。
pub const WINDOW: Duration = Duration::from_millis(1200);
/// 排着的最多几件（正常一两个窗口就发完；万一一直发不出去，最不要紧的、最新的丢掉并记日志，不让它越积越多）。
pub const QUEUE_MAX: usize = 400;

/// 要紧的程度（小的先发）：0 我阵亡了、阵亡、复活、对面又倒了人；2 等级、装备；别的（局内接口的事、技能转好、资源快刷）1。
pub fn rank(kind: &str) -> u8 {
    match kind {
        "lol.my_death" | "lol.death" | "lol.my_respawn" | "lol.enemies_down" => 0,
        "lol.level" | "lol.item" => 2,
        _ => 1,
    }
}

/// 要报的一件事（照 `Host::game_event` 的参数）。
#[derive(Debug, Clone, PartialEq)]
pub struct Paced {
    pub kind: &'static str,
    pub source: &'static str,
    pub data: Map<String, Value>,
    pub time: Option<f64>,
}

impl Paced {
    /// 局内接口来的一件（游戏时间 `time`）。
    pub fn live(kind: &'static str, data: Map<String, Value>, time: f64) -> Self {
        Self {
            kind,
            source: "lol/live-client",
            data,
            time: Some(time),
        }
    }
}

#[derive(Debug, Default)]
pub struct Pacer {
    /// 这个窗口从什么时候起、发了几件。
    window: Option<(Instant, usize)>,
    /// 排着的，按 [`rank`] 排好（同一档照来的顺序）。
    queue: VecDeque<Paced>,
}

impl Pacer {
    /// 新来的按要紧的程度插进排着的里（同一档排在后面）；返回现在能发的（从最要紧的发）。`new` 是空的时只是把排着的再发一些。
    pub fn admit(&mut self, now: Instant, new: Vec<Paced>) -> Vec<Paced> {
        for event in new {
            let r = rank(event.kind);
            let at = self
                .queue
                .iter()
                .position(|q| rank(q.kind) > r)
                .unwrap_or(self.queue.len());
            self.queue.insert(at, event);
        }
        while self.queue.len() > QUEUE_MAX {
            if let Some(dropped) = self.queue.pop_back() {
                crate::log::log(&format!(
                    "lol: 排着要报的事太多（{QUEUE_MAX} 件以上），丢了最不要紧的一件 {}",
                    dropped.kind
                ));
            }
        }
        let window = match self.window {
            Some((start, sent)) if now.saturating_duration_since(start) < WINDOW => (start, sent),
            _ => (now, 0),
        };
        let take = BUDGET.saturating_sub(window.1).min(self.queue.len());
        if take == 0 {
            self.window = Some(window).filter(|w| w.1 > 0);
            return Vec::new();
        }
        self.window = Some((window.0, window.1 + take));
        self.queue.drain(..take).collect()
    }

    /// 还排着几件。
    pub fn waiting(&self) -> usize {
        self.queue.len()
    }

    /// 不在对局里了：排着的不发了。
    pub fn clear(&mut self) {
        self.queue.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 插件记的上限和 Kotone 总线的一样：和插件桥的 `kotone_plugin::bridge::EVENTS_PER_SECOND` 比（那个数 kotone-plugin 自己的
    /// 测试已经和总线的锁在一起；第 4 步 8d-2b 插件不再依赖 kotone-core）。
    #[test]
    fn rate_limit_matches_the_bus() {
        assert_eq!(RATE_LIMIT, kotone_plugin::bridge::EVENTS_PER_SECOND);
    }

    fn some(kind: &'static str, n: usize, from: f64) -> Vec<Paced> {
        (0..n)
            .map(|i| Paced::live(kind, Map::new(), from + i as f64))
            .collect()
    }

    fn times(sent: &[Paced]) -> Vec<f64> {
        sent.iter().map(|p| p.time.unwrap()).collect()
    }

    /// 一份 40 件同一档：这一个窗口发 18 件，一个窗口以后（插件补发的那一下）18 件，再一个窗口剩下的；同一档照来的顺序，一件
    /// 不丢。一个窗口之内再来的不超过上限。
    #[test]
    fn a_big_frame_is_spread_over_the_next_windows_in_order() {
        let t0 = Instant::now();
        let mut pacer = Pacer::default();
        let first = pacer.admit(t0, some("lol.level", 40, 0.0));
        assert_eq!(first.len(), BUDGET);
        assert_eq!(pacer.waiting(), 40 - BUDGET);
        assert!(
            pacer
                .admit(t0 + Duration::from_millis(500), Vec::new())
                .is_empty(),
            "同一个窗口里不再发"
        );
        let second = pacer.admit(t0 + WINDOW, Vec::new());
        let third = pacer.admit(t0 + WINDOW * 2, Vec::new());
        let all: Vec<f64> = times(&first)
            .into_iter()
            .chain(times(&second))
            .chain(times(&third))
            .collect();
        assert_eq!(all, (0..40).map(|i| i as f64).collect::<Vec<_>>());
        assert_eq!(pacer.waiting(), 0);
    }

    /// 平常一份几件：马上全发；一个窗口里加起来不超过 [`BUDGET`]。
    #[test]
    fn small_frames_go_out_at_once() {
        let t0 = Instant::now();
        let mut pacer = Pacer::default();
        assert_eq!(pacer.admit(t0, some("lol.level", 5, 0.0)).len(), 5);
        assert_eq!(
            pacer
                .admit(t0 + Duration::from_millis(10), some("lol.level", 5, 0.0))
                .len(),
            5
        );
        assert_eq!(
            pacer
                .admit(t0 + Duration::from_millis(20), some("lol.level", 20, 0.0))
                .len(),
            BUDGET - 10
        );
        assert_eq!(pacer.admit(t0 + WINDOW, Vec::new()).len(), 12);
    }

    /// 团战：上一份的 30 件等级、装备还没发完，这一份来了我阵亡了、对面又倒了人、技能转好——它们排在没发的等级、装备前面，
    /// 下一个窗口最先发；要紧的同一档照来的顺序。不在对局里了清掉。
    #[test]
    fn deaths_are_not_pushed_behind_levels_and_items() {
        let t0 = Instant::now();
        let mut pacer = Pacer::default();
        let mut big = some("lol.level", 15, 100.0);
        big.extend(some("lol.item", 15, 200.0));
        assert_eq!(pacer.admit(t0, big).len(), BUDGET);
        let mut fight = some("lol.item", 2, 300.0);
        fight.extend(some("lol.spell_ready", 1, 400.0));
        fight.extend(some("lol.death", 2, 500.0));
        fight.extend(some("lol.my_death", 1, 600.0));
        fight.extend(some("lol.enemies_down", 1, 700.0));
        let next = pacer.admit(t0 + WINDOW, fight);
        let kinds: Vec<&str> = next.iter().map(|p| p.kind).take(5).collect();
        assert_eq!(
            kinds,
            [
                "lol.death",
                "lol.death",
                "lol.my_death",
                "lol.enemies_down",
                "lol.spell_ready"
            ]
        );
        // 同一档的等级、装备照来的顺序（上一份没发的在前，这一份的在后）
        let rest: Vec<f64> = times(&next[5..]);
        assert!(rest.windows(2).all(|w| w[0] < w[1]), "{rest:?}");
        assert_eq!(pacer.waiting(), 30 - BUDGET + 7 - (BUDGET));
        pacer.clear();
        assert_eq!(pacer.waiting(), 0);
        assert!(pacer.admit(t0 + WINDOW * 3, Vec::new()).is_empty());
    }
}
