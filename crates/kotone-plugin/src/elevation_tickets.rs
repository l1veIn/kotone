//! 提权票据（`kotone/elevated.ticket`，第 4 步 3b 审查 2）：真宿主（`host`）和假宿主（`testing`）共用这一份，规矩一样。
//!
//! 以管理员身份运行程序（`kotone/elevated.run`）只在工具调用里放行；装 VB-CABLE 这种要先下载、解压的，下得慢时工具已经先回了
//! （游戏语音 `INSTALL_WAIT`），后台任务再请宿主提权就不在工具调用里了。所以插件在工具调用里先拿一张票据，交给这一次的后台任务：
//! - 只在工具调用里发（和直接提权一样：是她、自动化、外部 Agent、页面叫它做的，询问规则已经照工具的副作用标记问过）；
//! - **一次性**：`elevated.run` 带着它，用一次就作废（玩家在 UAC 里拒绝了也算用过）；
//! - **有时限**：[`crate::bridge::ELEVATED_TICKET_TTL`] 以后作废；
//! - **只认发给这个插件的**：每个插件一份；一个插件同时最多 [`crate::bridge::ELEVATED_TICKETS_MAX`] 张，多了丢最早的。

use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use crate::bridge::{ELEVATED_TICKETS_MAX, ELEVATED_TICKET_TTL};

/// 一个插件手里还没用的提权票据。
#[derive(Debug, Default)]
pub(crate) struct Tickets(std::sync::Mutex<Vec<(String, Instant)>>);

impl Tickets {
    /// 发一张新的（调用方先查过：内置插件、在工具调用里）。
    pub(crate) fn issue(&self) -> String {
        let ticket = new_ticket();
        let mut live = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        live.retain(|(_, at)| at.elapsed() < ELEVATED_TICKET_TTL);
        while live.len() >= ELEVATED_TICKETS_MAX {
            live.remove(0);
        }
        live.push((ticket.clone(), Instant::now()));
        ticket
    }

    /// 用掉一张：是这个插件还没过期、没用过的票据就作废它、回 true；别的回 false。
    pub(crate) fn take(&self, ticket: &str) -> bool {
        let mut live = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        live.retain(|(_, at)| at.elapsed() < ELEVATED_TICKET_TTL);
        match live.iter().position(|(t, _)| t == ticket) {
            Some(i) => {
                live.remove(i);
                true
            }
            None => false,
        }
    }
}

// 别人猜不到（和入口回调的令牌一样的做法）。
fn new_ticket() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(n);
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    format!("{:016x}{n:x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ticket_works_once_and_only_for_its_plugin() {
        let mine = Tickets::default();
        let theirs = Tickets::default();
        let ticket = mine.issue();
        assert!(!theirs.take(&ticket), "别的插件的票据不认");
        assert!(!mine.take("made-up"), "猜的不认");
        assert!(mine.take(&ticket));
        assert!(!mine.take(&ticket), "一次性");
        let tickets: Vec<String> = (0..=ELEVATED_TICKETS_MAX).map(|_| mine.issue()).collect();
        assert!(!mine.take(&tickets[0]), "多了丢最早的");
        assert!(mine.take(&tickets[ELEVATED_TICKETS_MAX]));
    }
}
