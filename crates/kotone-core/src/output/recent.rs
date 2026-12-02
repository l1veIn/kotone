//! 最近的输出（ADR 073 `output.recent` 的底座）：内存里的环形缓冲，记经地基的输出（ADR 061）发出去的说一句（`say`）、
//! 弹幕（`danmaku`）、一行字（`line`）、卡片（`card`），以及被合并、打断、过期、排不下丢掉的，每条带来源 [`Caller`]、摘要、
//! 时间、结果。玩家说“刚才推送太吵了”，伙伴先查这里看最近几分钟是谁在说（登记成能力是第 2 期）。
//!
//! 只在内存里、不落盘；按条数（[`RecentOutputs::new`] 的上限）和时间（[`KEEP_FOR`]）一起丢旧的。查默认看最近 5 分钟
//! （[`DEFAULT_WINDOW`]）。时间由调用方给（测试不用真等）。
//!
//! 地基只有一份（[`SharedOutputs`]，桌面端地基的输出建好时建）：说话队列往里写；弹幕、一行字、卡片第 2 期接进来，也写这一份。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::catalog::Caller;

/// 查的时候默认看最近多久（ADR 073：`output.recent{minutes?}` 缺省 5 分钟）。
pub const DEFAULT_WINDOW: Duration = Duration::from_secs(5 * 60);
/// 最多留多久（再早的丢掉）。
pub const KEEP_FOR: Duration = Duration::from_secs(30 * 60);
/// 缺省最多留几条。
pub const DEFAULT_CAPACITY: usize = 300;
/// 摘要最多多少字。
pub const SUMMARY_CHARS: usize = 60;

/// 哪一种输出（ADR 061 的原子动作里会留下痕迹的那几种）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OutputKind {
    Say,
    Danmaku,
    Line,
    Card,
}

/// 这一条最后怎么样了。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OutputStatus {
    /// 发出去了（念完、弹出来、显示了）。
    Delivered,
    /// 和别的合并成一句念了（念的是领头的那条，它跟着）。
    Merged,
    /// 念到一半被更紧急的、或者她的应答打断。
    Interrupted,
    /// 过时了还没轮到。
    Expired,
    /// 排的太多，它最不要紧、最早来，丢掉了。
    Overflow,
    /// 同一个 key 的新一条来了，换掉了。
    Replaced,
    /// 玩家一直在说话，没说。
    PlayerKeptTalking,
    /// 玩家让她停下了（还没轮到、或者念到一半）。
    Stopped,
    /// 轮到了却没念出来：调用方不等了、语音合成或播放出错。
    Unspoken,
}

impl OutputStatus {
    /// 没发出去（被合并的算发出去了）。
    pub fn dropped(self) -> bool {
        !matches!(self, OutputStatus::Delivered | OutputStatus::Merged)
    }
}

/// 最近的一条输出。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentOutput {
    /// 记下的时刻（查时间窗用）。
    #[serde(skip)]
    pub at: Instant,
    /// Unix 毫秒（给人和伙伴看的时间）。
    pub at_ms: u64,
    pub kind: OutputKind,
    /// 谁发的。
    pub caller: Caller,
    /// 摘要（说的话、弹幕、那一行、卡片标题；最多 [`SUMMARY_CHARS`] 字）。
    pub summary: String,
    pub status: OutputStatus,
}

/// 环形缓冲。
#[derive(Debug, Clone)]
pub struct RecentOutputs {
    entries: VecDeque<RecentOutput>,
    capacity: usize,
}

impl Default for RecentOutputs {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl RecentOutputs {
    /// 最多留 `capacity` 条（0 = 不记）。
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity,
        }
    }

    /// 记一条：摘要截短；超过条数、早于 [`KEEP_FOR`] 的丢掉。
    pub fn record(
        &mut self,
        now: Instant,
        kind: OutputKind,
        caller: Caller,
        text: &str,
        status: OutputStatus,
    ) {
        if self.capacity == 0 {
            return;
        }
        while self
            .entries
            .front()
            .is_some_and(|e| now.saturating_duration_since(e.at) > KEEP_FOR)
        {
            self.entries.pop_front();
        }
        while self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(RecentOutput {
            at: now,
            at_ms: crate::clock::now_ms(),
            kind,
            caller,
            summary: summary(text),
            status,
        });
    }

    /// 最近 `within`（None = [`DEFAULT_WINDOW`]）里的，`caller` 给了就只要它发的（旧的在前）。
    pub fn query(
        &self,
        now: Instant,
        within: Option<Duration>,
        caller: Option<&Caller>,
    ) -> Vec<&RecentOutput> {
        let within = within.unwrap_or(DEFAULT_WINDOW);
        self.entries
            .iter()
            .filter(|e| now.saturating_duration_since(e.at) <= within)
            .filter(|e| caller.map_or(true, |c| &e.caller == c))
            .collect()
    }

    /// 同 [`RecentOutputs::query`]，按“几分钟”查（`output.recent{minutes?}` 的写法；0 或 None = 缺省 5 分钟）。
    pub fn last_minutes(
        &self,
        now: Instant,
        minutes: Option<u32>,
        caller: Option<&Caller>,
    ) -> Vec<&RecentOutput> {
        let within = minutes
            .filter(|m| *m > 0)
            .map(|m| Duration::from_secs(u64::from(m) * 60));
        self.query(now, within, caller)
    }

    /// 一共记着几条。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 地基共用的那一份最近输出（克隆的是同一份）：说话队列往里写，以后弹幕、一行字、卡片也写这里；`output.recent` 读它。
#[derive(Debug, Clone, Default)]
pub struct SharedOutputs(Arc<Mutex<RecentOutputs>>);

impl SharedOutputs {
    /// 记一条（见 [`RecentOutputs::record`]）。
    pub fn record(
        &self,
        now: Instant,
        kind: OutputKind,
        caller: Caller,
        text: &str,
        status: OutputStatus,
    ) {
        self.lock().record(now, kind, caller, text, status);
    }

    /// 查（见 [`RecentOutputs::query`]），拿回来的是拷贝。
    pub fn query(
        &self,
        now: Instant,
        within: Option<Duration>,
        caller: Option<&Caller>,
    ) -> Vec<RecentOutput> {
        self.lock()
            .query(now, within, caller)
            .into_iter()
            .cloned()
            .collect()
    }

    /// 按“几分钟”查（见 [`RecentOutputs::last_minutes`]）。
    pub fn last_minutes(
        &self,
        now: Instant,
        minutes: Option<u32>,
        caller: Option<&Caller>,
    ) -> Vec<RecentOutput> {
        self.lock()
            .last_minutes(now, minutes, caller)
            .into_iter()
            .cloned()
            .collect()
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RecentOutputs> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// `output.recent{caller}` 的过滤写法认不认这个调用方：和 [`Caller::label`] 一样（`companion`、`automation:<id>`、
/// `plugin:<id>`、`agent:<名字>`），或者只写前面一段（`automation` = 所有自动化，`agent` = 所有外部 Agent）；`plugin:<id>`
/// 也认这个插件带的自动化。不分大小写，空的认所有。
pub fn caller_matches(caller: &Caller, filter: &str) -> bool {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return true;
    }
    let label = caller.label().to_lowercase();
    if label == filter || label.starts_with(&format!("{filter}:")) {
        return true;
    }
    match caller {
        Caller::Automation {
            author: crate::catalog::Author::Plugin { id },
            ..
        } => filter == format!("plugin:{}", id.to_lowercase()),
        _ => false,
    }
}

/// `output.recent{minutes?, caller?}` 的结果（ADR 073 第 2 期）：最近几分钟（缺省 5，最多 [`KEEP_FOR`]）里的每一条（旧的在前：
/// 时间、哪一种、谁发的（[`Caller`] 和它的短名）、摘要、结果），加上按来源数的条数和其中没发出去的条数。
pub fn report(
    outputs: &SharedOutputs,
    now: Instant,
    minutes: Option<u32>,
    caller: Option<&str>,
) -> serde_json::Value {
    use serde_json::json;
    let keep = (KEEP_FOR.as_secs() / 60) as u32;
    let minutes = minutes.filter(|m| *m > 0).map(|m| m.min(keep));
    let entries: Vec<RecentOutput> = outputs
        .last_minutes(now, minutes, None)
        .into_iter()
        .filter(|e| caller.map_or(true, |f| caller_matches(&e.caller, f)))
        .collect();
    let mut by_source: Vec<(String, usize, usize)> = Vec::new();
    for e in &entries {
        let label = e.caller.label();
        match by_source.iter_mut().find(|(l, _, _)| *l == label) {
            Some(row) => {
                row.1 += 1;
                row.2 += usize::from(e.status.dropped());
            }
            None => by_source.push((label, 1, usize::from(e.status.dropped()))),
        }
    }
    json!({
        "minutes": minutes.unwrap_or((DEFAULT_WINDOW.as_secs() / 60) as u32),
        "outputs": entries.iter().map(|e| json!({
            "atMs": e.at_ms,
            "kind": e.kind,
            "caller": e.caller,
            "from": e.caller.label(),
            "summary": e.summary,
            "status": e.status,
        })).collect::<Vec<_>>(),
        "bySource": by_source.iter().map(|(from, count, dropped)| json!({
            "from": from, "count": count, "dropped": dropped,
        })).collect::<Vec<_>>(),
    })
}

/// 摘要：去掉首尾空白，换行换成空格，最多 [`SUMMARY_CHARS`] 字（截了加“…”）。
pub fn summary(text: &str) -> String {
    let flat: String = text
        .trim()
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    if flat.chars().count() <= SUMMARY_CHARS {
        return flat;
    }
    let mut cut: String = flat.chars().take(SUMMARY_CHARS).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Author;

    fn enemy_item() -> Caller {
        Caller::automation("lol.enemy-item", Author::Plugin { id: "lol".into() })
    }

    #[test]
    fn records_every_status_and_filters_by_window_and_caller() {
        let start = Instant::now();
        let mut recent = RecentOutputs::default();
        let at = |s: u64| start + Duration::from_secs(s);
        recent.record(
            at(0),
            OutputKind::Say,
            enemy_item(),
            "对面出了无尽",
            OutputStatus::Delivered,
        );
        recent.record(
            at(10),
            OutputKind::Say,
            enemy_item(),
            "对面出了帽子",
            OutputStatus::Merged,
        );
        recent.record(
            at(20),
            OutputKind::Say,
            Caller::plugin("lol"),
            "大龙还有 30 秒",
            OutputStatus::Interrupted,
        );
        recent.record(
            at(30),
            OutputKind::Say,
            enemy_item(),
            "对面出了中娅",
            OutputStatus::Expired,
        );
        recent.record(
            at(40),
            OutputKind::Danmaku,
            Caller::companion(),
            "我在",
            OutputStatus::Delivered,
        );
        recent.record(
            at(50),
            OutputKind::Line,
            Caller::plugin("cs2"),
            "包还有十秒",
            OutputStatus::Delivered,
        );
        recent.record(
            at(60),
            OutputKind::Card,
            Caller::plugin("lol"),
            "这局总结",
            OutputStatus::Delivered,
        );
        recent.record(
            at(70),
            OutputKind::Say,
            enemy_item(),
            "对面出了水银",
            OutputStatus::Overflow,
        );
        recent.record(
            at(80),
            OutputKind::Say,
            enemy_item(),
            "对面出了水银饰带",
            OutputStatus::Replaced,
        );
        recent.record(
            at(90),
            OutputKind::Say,
            enemy_item(),
            "对面出了狂徒",
            OutputStatus::PlayerKeptTalking,
        );
        recent.record(
            at(100),
            OutputKind::Say,
            enemy_item(),
            "对面出了反甲",
            OutputStatus::Stopped,
        );
        assert_eq!(recent.len(), 11);
        let now = at(100);
        // 缺省最近 5 分钟：全在
        assert_eq!(recent.query(now, None, None).len(), 11);
        // 只看成装提醒的
        let mine = recent.query(now, None, Some(&enemy_item()));
        assert_eq!(mine.len(), 7);
        assert!(mine
            .iter()
            .all(|e| e.caller == enemy_item() && e.kind == OutputKind::Say));
        let statuses: Vec<OutputStatus> = mine.iter().map(|e| e.status).collect();
        assert_eq!(
            statuses,
            [
                OutputStatus::Delivered,
                OutputStatus::Merged,
                OutputStatus::Expired,
                OutputStatus::Overflow,
                OutputStatus::Replaced,
                OutputStatus::PlayerKeptTalking,
                OutputStatus::Stopped,
            ]
        );
        assert!(!OutputStatus::Merged.dropped() && OutputStatus::Expired.dropped());
        // 时间窗：最近 30 秒只有最后四条（70、80、90、100 秒）
        assert_eq!(
            recent.query(now, Some(Duration::from_secs(30)), None).len(),
            4
        );
        // 六分钟以后，5 分钟的缺省窗只剩 60 秒以后记的（60 到 100 秒）
        let later = at(100 + 260);
        assert_eq!(recent.query(later, None, None).len(), 5);
        assert_eq!(recent.last_minutes(later, Some(10), None).len(), 11);
        assert_eq!(recent.last_minutes(later, Some(0), None).len(), 5);
        // 每条都带时间
        assert!(recent.query(now, None, None).iter().all(|e| e.at_ms > 0));
    }

    #[test]
    fn old_and_extra_entries_fall_off() {
        let start = Instant::now();
        let mut recent = RecentOutputs::new(3);
        for i in 0..5 {
            recent.record(
                start + Duration::from_secs(i),
                OutputKind::Say,
                Caller::Kotone,
                &format!("第 {i} 条"),
                OutputStatus::Delivered,
            );
        }
        let all = recent.query(start + Duration::from_secs(5), None, None);
        let texts: Vec<&str> = all.iter().map(|e| e.summary.as_str()).collect();
        assert_eq!(texts, ["第 2 条", "第 3 条", "第 4 条"]);
        // 超过 KEEP_FOR 的在下一次记的时候丢掉
        let much_later = start + KEEP_FOR + Duration::from_secs(10);
        recent.record(
            much_later,
            OutputKind::Line,
            Caller::Kotone,
            "新的",
            OutputStatus::Delivered,
        );
        assert_eq!(recent.len(), 1);
        let mut off = RecentOutputs::new(0);
        off.record(
            start,
            OutputKind::Say,
            Caller::Kotone,
            "x",
            OutputStatus::Delivered,
        );
        assert!(off.is_empty());
    }

    #[test]
    fn summaries_are_short_single_lines() {
        assert_eq!(summary("  一行\n两行 "), "一行 两行");
        let long = "字".repeat(SUMMARY_CHARS + 5);
        let cut = summary(&long);
        assert_eq!(cut.chars().count(), SUMMARY_CHARS + 1);
        assert!(cut.ends_with('…'));
        let json = serde_json::to_value(RecentOutput {
            at: Instant::now(),
            at_ms: 1,
            kind: OutputKind::Card,
            caller: Caller::plugin("lol"),
            summary: "这局总结".into(),
            status: OutputStatus::PlayerKeptTalking,
        })
        .unwrap();
        assert_eq!(json["kind"], "card");
        assert_eq!(json["status"], "playerKeptTalking");
        assert_eq!(json["caller"]["kind"], "plugin");
        assert!(json.get("at").is_none());
    }

    /// 地基只有一份：几处拿到的是同一份（说话队列写的，`output.recent` 读得到）；“没念出来”也算没发出去。
    #[test]
    fn the_shared_buffer_is_one_buffer() {
        let now = Instant::now();
        let shared = SharedOutputs::default();
        let writer = shared.clone();
        writer.record(
            now,
            OutputKind::Say,
            Caller::plugin("lol"),
            "大龙还有 30 秒",
            OutputStatus::Unspoken,
        );
        assert_eq!(shared.len(), 1);
        let got = shared.query(now, None, None);
        assert_eq!(got[0].status, OutputStatus::Unspoken);
        assert!(got[0].status.dropped());
        assert_eq!(shared.last_minutes(now, Some(1), None).len(), 1);
        assert_eq!(
            serde_json::to_value(OutputStatus::Unspoken).unwrap(),
            "unspoken"
        );
        assert!(SharedOutputs::default().is_empty());
    }

    /// `output.recent` 的结果（ADR 073 第 2 期）：每条带来源和结果、按来源数条数；`caller` 按短名过滤（只写前一段的认一类，
    /// `plugin:<id>` 也认它带的自动化）；分钟数缺省 5、最多留多久就查多久。
    #[test]
    fn the_report_carries_sources_and_filters_by_caller() {
        let now = Instant::now();
        let shared = SharedOutputs::default();
        for (n, status) in [
            OutputStatus::Delivered,
            OutputStatus::Merged,
            OutputStatus::Expired,
        ]
        .into_iter()
        .enumerate()
        {
            shared.record(
                now,
                OutputKind::Say,
                enemy_item(),
                &format!("对面出了第 {n} 件"),
                status,
            );
        }
        shared.record(
            now,
            OutputKind::Card,
            Caller::external_agent("Claude"),
            "改好了",
            OutputStatus::Delivered,
        );
        let all = report(&shared, now, None, None);
        assert_eq!(all["minutes"], 5);
        assert_eq!(all["outputs"].as_array().unwrap().len(), 4);
        assert_eq!(all["outputs"][0]["from"], "automation:lol.enemy-item");
        assert_eq!(all["outputs"][0]["caller"]["kind"], "automation");
        assert_eq!(all["outputs"][3]["kind"], "card");
        assert_eq!(
            all["bySource"][0],
            serde_json::json!({"from": "automation:lol.enemy-item", "count": 3, "dropped": 1})
        );
        for filter in [
            "automation",
            "automation:lol.enemy-item",
            "plugin:lol",
            "PLUGIN:LOL",
        ] {
            let got = report(&shared, now, Some(3), Some(filter));
            assert_eq!(got["outputs"].as_array().unwrap().len(), 3, "{filter}");
        }
        assert_eq!(
            report(&shared, now, None, Some("agent"))["outputs"][0]["summary"],
            "改好了"
        );
        assert_eq!(
            report(&shared, now, None, Some("agent:claude"))["outputs"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert!(report(&shared, now, None, Some("plugin:cs2"))["outputs"]
            .as_array()
            .unwrap()
            .is_empty());
        assert!(report(&shared, now, None, Some("auto"))["outputs"]
            .as_array()
            .unwrap()
            .is_empty());
        assert_eq!(report(&shared, now, Some(10_000), None)["minutes"], 30);
        assert!(caller_matches(&Caller::companion(), " "));
    }
}
