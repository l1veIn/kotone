//! 插件写状态的频率保护：**尾沿合并**（ADR 075 “不丢最新态”，第 2 期审查）。真宿主（`host`）和假宿主（`testing`）共用
//! 这一份，规矩一样。
//!
//! - 每个插件一个窗口：从这一秒的第一次写起算 1 秒，最多 [`crate::bridge::STATE_WRITES_PER_SECOND`] 次直接写进去
//!   （`put` 和 `patch` 一起算）。
//! - 超了不拒绝：回 ok，把这一次放进这个插件的**待写槽**——`put` 直接替换槽里的；`patch` 合并进槽里的（槽是空的就合并进
//!   现在表里的那份）。槽里总是一整份快照，所以只留最新一帧，内存不会越攒越多。
//! - 窗口到点时把槽里的写一次（照样查连接还算不算数、Schema、大小；查不过的写进插件日志，插件已经拿到 ok 了）。到点之前又
//!   有一次能直接写的（新的一秒），槽里的跟着这一次一起写。
//! - 连接作废、插件停了、崩了、拿掉了、报数据源不可用时丢掉槽（[`Coalescer::drop_pending`]）：清空以后不会被槽里的写回来。
//!
//! **没有常驻线程**：只有槽里有东西时才有一个按需的定时任务（宿主在 tokio 上起，睡到窗口到点、写完就结束）；每个插件
//! 同一时刻最多一个（[`Offer::Later::schedule`]）。

use std::time::{Duration, Instant};

use serde_json::Value;

/// 一个插件写状态的窗口和待写槽。宿主拿一把锁护着它；写表时也拿着这把锁（同一个插件的写按先后进表）。
#[derive(Debug, Default)]
pub(crate) struct Coalescer {
    /// 这一秒从什么时候起算、直接写了几次。
    window: Option<(Instant, usize)>,
    /// 待写槽：哪一次启动的连接写的、合并好的整份。
    pending: Option<(u64, Value)>,
    /// 哪一次启动的连接起了定时任务（还没跑完）。
    scheduled: Option<u64>,
}

/// 插件这一次要写的。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Write {
    /// `state.put`：整份换掉。
    Put(Value),
    /// `state.patch`：照 RFC 7386 合并进去。
    Patch(Value),
}

/// 这一次写怎么办。
#[derive(Debug, PartialEq)]
pub(crate) enum Offer {
    /// 窗口有空：现在就写这一份（槽里的已经合进来了）。
    Now(Value),
    /// 超了：已经放进槽里，`at` 时写。`schedule` = 要起一个定时任务（这一次启动还没有在等的）。
    Later { at: Instant, schedule: bool },
}

/// 定时任务到点时怎么办。
#[derive(Debug, PartialEq)]
pub(crate) enum Due {
    /// 写这一份。
    Write(Value),
    /// 窗口还没空出来（钟走得不齐）：接着睡到 `at`。
    Wait(Instant),
    /// 槽已经空了（被一次直接写带走了、被丢掉了，或者是别的一次启动的）：定时任务结束。
    Nothing,
}

impl Coalescer {
    /// 插件写了一次。`put` 直接是那一份；`patch` 合并进槽里的那份，槽是空的（或者是别的一次启动留下的）合并进 `current()`
    /// 给的现在表里的那份（只有这时才读表）。
    pub(crate) fn offer(
        &mut self,
        generation: u64,
        now: Instant,
        limit: usize,
        current: impl FnOnce() -> Option<Value>,
        write: Write,
    ) -> Offer {
        let pending = match self.pending.take() {
            Some((g, value)) if g == generation => Some(value),
            _ => None,
        };
        let value = match write {
            Write::Put(value) => value,
            Write::Patch(patch) => {
                let mut value = pending
                    .or_else(current)
                    .unwrap_or_else(|| Value::Object(Default::default()));
                crate::json::merge_patch(&mut value, &patch);
                value
            }
        };
        if self.admit(now, limit) {
            return Offer::Now(value);
        }
        self.pending = Some((generation, value));
        let schedule = self.scheduled != Some(generation);
        self.scheduled = Some(generation);
        Offer::Later {
            at: self.window_end(now),
            schedule,
        }
    }

    /// `generation` 那一次启动起的定时任务到点了。
    pub(crate) fn due(&mut self, generation: u64, now: Instant, limit: usize) -> Due {
        if self.scheduled == Some(generation) {
            self.scheduled = None;
        }
        if !matches!(&self.pending, Some((g, _)) if *g == generation) {
            return Due::Nothing;
        }
        if !self.admit(now, limit) {
            self.scheduled = Some(generation);
            return Due::Wait(self.window_end(now));
        }
        match self.pending.take() {
            Some((_, value)) => Due::Write(value),
            None => Due::Nothing,
        }
    }

    /// 丢掉槽里的（连接作废、停、崩、拿掉、数据源不可用）。在等的定时任务到点时什么都不做。
    pub(crate) fn drop_pending(&mut self) {
        self.pending = None;
        self.scheduled = None;
    }

    /// 槽里有没有东西。
    #[cfg(test)]
    pub(crate) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// 这一次能不能直接写（能写就记一次）。
    fn admit(&mut self, now: Instant, limit: usize) -> bool {
        let window = self.window.get_or_insert((now, 0));
        if now.saturating_duration_since(window.0) >= Duration::from_secs(1) {
            *window = (now, 0);
        }
        if window.1 >= limit.max(1) {
            return false;
        }
        window.1 += 1;
        true
    }

    fn window_end(&self, now: Instant) -> Instant {
        self.window
            .map_or(now, |(start, _)| start + Duration::from_secs(1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn put(value: Value) -> Write {
        Write::Put(value)
    }

    fn patch(patch: Value) -> Write {
        Write::Patch(patch)
    }

    /// 一秒里前 `limit` 次直接写；超了的进槽（put 替换、patch 合并进槽里的那份），只起一个定时任务；到点写槽里的最新
    /// 一份；新的一秒里直接写的把槽里的一起带走。
    #[test]
    fn over_the_limit_coalesces_into_the_latest_frame() {
        let t0 = Instant::now();
        let mut c = Coalescer::default();
        let table = json!({"hp": 0, "mp": 0});
        for n in 1..=3 {
            assert_eq!(
                c.offer(1, t0, 3, || Some(table.clone()), put(json!({ "hp": n }))),
                Offer::Now(json!({ "hp": n }))
            );
        }
        // 第 4 次：进槽、要起定时任务
        assert_eq!(
            c.offer(1, t0, 3, || Some(table.clone()), patch(json!({"mp": 4}))),
            Offer::Later {
                at: t0 + Duration::from_secs(1),
                schedule: true
            }
        );
        // 槽不空时不看表；put 替换、patch 合并进槽
        let never = || -> Option<Value> { panic!("槽不空时不读表") };
        assert!(matches!(
            c.offer(1, t0, 3, never, put(json!({"hp": 5}))),
            Offer::Later {
                schedule: false,
                ..
            }
        ));
        assert!(matches!(
            c.offer(1, t0, 3, never, patch(json!({"mp": 6, "x": null}))),
            Offer::Later {
                schedule: false,
                ..
            }
        ));
        // 没到点：钟走得不齐时接着等
        assert_eq!(
            c.due(1, t0 + Duration::from_millis(500), 3),
            Due::Wait(t0 + Duration::from_secs(1))
        );
        assert_eq!(
            c.due(1, t0 + Duration::from_secs(1), 3),
            Due::Write(json!({"hp": 5, "mp": 6}))
        );
        assert!(!c.has_pending());
        assert_eq!(c.due(1, t0 + Duration::from_secs(1), 3), Due::Nothing);

        // 新的一秒里直接写的把槽里的带走，之后到点的定时任务什么都不做
        let t1 = t0 + Duration::from_secs(1);
        for _ in 0..2 {
            assert!(matches!(
                c.offer(1, t1, 3, || None, put(json!({}))),
                Offer::Now(_)
            ));
        }
        assert!(matches!(
            c.offer(1, t1, 3, || None, put(json!({"hp": 7}))),
            Offer::Later { schedule: true, .. }
        ));
        let t2 = t1 + Duration::from_secs(1);
        assert_eq!(
            c.offer(1, t2, 3, || None, patch(json!({"mp": 8}))),
            Offer::Now(json!({"hp": 7, "mp": 8}))
        );
        assert_eq!(c.due(1, t2, 3), Due::Nothing);
    }

    /// 每秒最多 `limit` 次直接写（从这一秒的第一次起算）；这一秒里超了的进槽；过了这一秒重新算（原来
    /// `host::state` 里 `the_write_window_admits_limit_per_second` 的那几个时刻，第 2 期审查后从“拒绝”改成“进槽”）。
    #[test]
    fn the_window_writes_limit_per_second_directly() {
        let mut c = Coalescer::default();
        let start = Instant::now();
        for i in 0..10 {
            assert!(
                matches!(
                    c.offer(
                        1,
                        start + Duration::from_millis(i * 10),
                        10,
                        || None,
                        put(json!({ "n": i }))
                    ),
                    Offer::Now(_)
                ),
                "{i}"
            );
        }
        for ms in [500, 999] {
            assert!(matches!(
                c.offer(
                    1,
                    start + Duration::from_millis(ms),
                    10,
                    || None,
                    put(json!({ "n": ms }))
                ),
                Offer::Later { .. }
            ));
        }
        assert_eq!(
            c.offer(
                1,
                start + Duration::from_millis(1000),
                10,
                || None,
                patch(json!({"m": 1}))
            ),
            Offer::Now(json!({"n": 999, "m": 1})),
            "新的一秒直接写，槽里的一起带走"
        );
    }

    /// 丢掉槽以后到点什么都不写；别的一次启动的槽、定时任务互不相干（上一次启动的定时任务到点不会动这一次的槽）。
    #[test]
    fn dropped_or_other_generation_slots_are_never_written() {
        let t0 = Instant::now();
        let mut c = Coalescer::default();
        assert!(matches!(
            c.offer(1, t0, 1, || None, put(json!({"a": 1}))),
            Offer::Now(_)
        ));
        assert!(matches!(
            c.offer(1, t0, 1, || None, put(json!({"a": 2}))),
            Offer::Later { schedule: true, .. }
        ));
        c.drop_pending();
        assert_eq!(c.due(1, t0 + Duration::from_secs(1), 1), Due::Nothing);

        // 第 2 次启动：上一次启动的槽不当底，起自己的定时任务
        let t1 = t0 + Duration::from_millis(1500);
        assert!(matches!(
            c.offer(1, t0, 1, || None, put(json!({"old": true}))),
            Offer::Later { .. }
        ));
        assert!(matches!(
            c.offer(
                2,
                t0,
                1,
                || Some(json!({"table": 1})),
                patch(json!({"b": 1}))
            ),
            Offer::Later { schedule: true, .. }
        ));
        assert_eq!(c.due(1, t1, 1), Due::Nothing, "上一次启动的定时任务");
        assert_eq!(c.due(2, t1, 1), Due::Write(json!({"table": 1, "b": 1})));
    }
}
