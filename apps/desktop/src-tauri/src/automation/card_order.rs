//! 同一条自动化、同一个 key 的卡片按触发的先后放（第 4 步 3b 审查 4）。
//!
//! 事件按先后派发（`on_event` 一个线程一件一件交给触发，触发出来的运行按先后排进调度器、执行编号 `run-<n>` 跟着变大），但不用
//! 游戏窗口的程序每次运行各开一个线程，同时跑：两句话前后脚说出来，两次运行谁先放卡片说不准。同一个 key 的卡片原地更新，先触发
//! 的那次晚到了就会把后触发的那次（多一行的）盖回去（以前游戏语音的推送一个一个发，`reports_go_out_in_order_off_the_speaking_path`）。
//! 所以带 key 的卡片记下每条自动化每个 key 最后一次是哪次运行放的：编号更小的那次晚到了不放（后触发的那次已经放了更新的）。
//! 同一次运行原地更新自己的卡片照常；没带 key 的卡片、不是自动化的程序不管。放卡片和记编号在同一把锁里，两次运行不会交错。

use std::collections::VecDeque;
use std::sync::Mutex;

/// 记最近多少个（自动化，key）。
const REMEMBER: usize = 256;

/// 每条自动化每个 key 最后一次是哪次运行放的。
#[derive(Debug, Default)]
pub(crate) struct CardOrder(Mutex<VecDeque<(String, String, u64)>>);

/// 外壳里放卡片的那一份（程序宿主的 `card`，`automation/program.rs`）。
pub(crate) static CARDS: CardOrder = CardOrder::new();

/// 执行编号里的数（`run-12` → 12）；认不出的是 None（不管先后）。
fn run_number(run_id: &str) -> Option<u64> {
    run_id.strip_prefix("run-")?.parse().ok()
}

impl CardOrder {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    /// 自动化 `automation` 的运行 `run_id` 放一张 key 是 `key` 的卡片：后触发的运行已经放过这个 key 的，这次不放、回 `Ok(false)`；
    /// 不然调 `post` 放（拿着锁），放上了记下编号、回 `Ok(true)`。
    pub(crate) fn post(
        &self,
        automation: &str,
        key: &str,
        run_id: &str,
        post: impl FnOnce() -> Result<(), String>,
    ) -> Result<bool, String> {
        let Some(n) = run_number(run_id) else {
            return post().map(|()| true);
        };
        let mut seen = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let at = seen
            .iter()
            .position(|(a, k, _)| a == automation && k == key);
        if at.is_some_and(|i| seen[i].2 > n) {
            return Ok(false);
        }
        post()?;
        match at {
            Some(i) => seen[i].2 = n,
            None => {
                if seen.len() >= REMEMBER {
                    seen.pop_front();
                }
                seen.push_back((automation.to_string(), key.to_string(), n));
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_earlier_run_arriving_late_does_not_cover_a_later_one() {
        let order = CardOrder::new();
        let shown = Mutex::new(Vec::new());
        let put = |run: &str, text: &str| {
            order
                .post("a", "k", run, || {
                    shown.lock().unwrap().push(text.to_string());
                    Ok(())
                })
                .unwrap()
        };
        assert!(put("run-8", "两句"));
        assert!(!put("run-7", "一句"), "先触发的晚到了不盖住");
        assert!(put("run-8", "两句（又更新）"), "同一次运行照常更新");
        assert!(put("run-9", "三句"));
        // 别的 key、别的自动化、认不出编号的不管
        assert!(order.post("a", "k2", "run-1", || Ok(())).unwrap());
        assert!(order.post("b", "k", "run-1", || Ok(())).unwrap());
        assert!(order.post("a", "k", "adhoc", || Ok(())).unwrap());
        assert_eq!(*shown.lock().unwrap(), ["两句", "两句（又更新）", "三句"]);
        // 没放上的不记编号
        assert!(order
            .post("c", "k", "run-5", || Err("放不了".into()))
            .is_err());
        assert!(order.post("c", "k", "run-4", || Ok(())).unwrap());
    }
}
