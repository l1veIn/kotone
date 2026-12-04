//! 测试用（`test-support` 特性，给外壳的总线回放，ADR 068 第 8a 期）：对局中的提醒一份一份地看——录的那一把海斗（带客户端的
//! 资料）和一局拼的峡谷（升 6 级、出中娅、交过的闪现转好、小龙快刷、对面倒了三个）——每一份推了哪几条（trigger）、报了哪些事；
//! 再照主循环每 2 秒一轮、排着的 1.2 秒以后补发（[`paced`]）过 [`crate::pacer::Pacer`]，看每一次真正发到总线上的是哪些。

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::client::live::{LiveGame, LiveItem};
use crate::client::spells::SpellUse;
use crate::pacer::{Paced, Pacer};
use crate::pushes::alerts::{testdata, Alerts};

/// 一份局内数据看出来的。
#[derive(Debug, Clone)]
pub struct Frame {
    /// 游戏时间。
    pub time: f64,
    /// 推了哪几条（清单 `[[pushes]]` 的 id）。
    pub pushes: Vec<String>,
    /// 报了哪些事（类型，数据，游戏时间），过 [`Pacer`] 之前。
    pub events: Vec<crate::client::events::Fact>,
}

fn run(
    game_id: i64,
    queue: Option<i64>,
    games: &[LiveGame],
    data: Option<&crate::client::GameData>,
    spells: &[SpellUse],
) -> Vec<Frame> {
    let mut alerts = Alerts::default();
    games
        .iter()
        .map(|g| {
            let out = alerts.step(game_id, queue, g, data, spells);
            Frame {
                time: g.time,
                pushes: out.pushes.into_iter().map(|p| p.trigger).collect(),
                events: out.events,
            }
        })
        .collect()
}

/// 录的那一把海斗（56 份，每 20 秒一份，带客户端的资料）。
pub fn recorded_mayhem() -> Vec<Frame> {
    let data = testdata::data();
    run(
        9100001,
        Some(2400),
        &testdata::frames(None),
        Some(&data),
        &[],
    )
}

/// 拼的一局峡谷（每 2 秒一份，0:02 到 11:00）：5:30 我方拿了小龙；对面 6:42 到 6 级、慎同时出了中娅；对面亚索 3:20 交的
/// 闪现 8:20 好；10:00 对面三个人一起倒了（40 秒复活）。
pub fn rift_story() -> Vec<Frame> {
    let all = [
        json!({"EventID": 0, "EventName": "GameStart", "EventTime": 0.0}),
        json!({"EventID": 1, "EventName": "DragonKill", "EventTime": 330.0, "DragonType": "Fire", "Stolen": "False", "KillerName": "玩家"}),
    ];
    let mut games = Vec::new();
    let mut t = 2.0;
    while t <= 660.0 {
        let events: Vec<Value> = all
            .iter()
            .filter(|e| e["EventTime"].as_f64().unwrap() <= t)
            .cloned()
            .collect();
        let mut g = testdata::rift(t, if t < 402.0 { 5 } else { 6 }, Value::Array(events));
        if t >= 402.0 {
            g.players[2].items = vec![LiveItem {
                id: 3157,
                name: "中娅沙漏".into(),
            }];
        }
        if (600.0..640.0).contains(&t) {
            for p in g.players.iter_mut().filter(|p| p.team == "CHAOS") {
                p.dead = true;
                p.respawn = 40.0 - (t - 600.0);
            }
        }
        games.push(g);
        t += 2.0;
    }
    let flash = SpellUse {
        alias: "Yasuo".into(),
        champion: "亚索".into(),
        spell: "闪现".into(),
        used_at: 200.0,
        ready_at: 500.0,
        notes: Vec::new(),
    };
    run(7, Some(420), &games, None, &[flash])
}

/// 主循环一轮一份（每 2 秒，[`MAIN_LOOP`]）过 [`Pacer`]，照插件的样子：一轮的事一次交给 `admit`（要紧的插到前面），还有排着
/// 的就一个窗口（[`crate::pacer::WINDOW`]）以后补发一次、直到发完（`LolPlugin::emit_paced`）。返回每一次真正发出去的：从第一轮
/// 起过了多久、发了哪些（没发东西的那几次不列）。最后几轮没有新的事，只发排着的，直到发完。
pub fn paced(frames: &[Frame]) -> Vec<(Duration, Vec<Paced>)> {
    let start = Instant::now();
    let mut pacer = Pacer::default();
    let mut out = Vec::new();
    let mut flush: Option<Duration> = None;
    let send = |pacer: &mut Pacer, at: Duration, new: Vec<Paced>, out: &mut Vec<_>| {
        let sent = pacer.admit(start + at, new);
        if !sent.is_empty() {
            out.push((at, sent));
        }
    };
    let mut n = 0u32;
    loop {
        let round = MAIN_LOOP * n;
        // 上一轮以后到这一轮之间补发的那几下
        while let Some(at) = flush.filter(|at| *at < round) {
            send(&mut pacer, at, Vec::new(), &mut out);
            flush = (pacer.waiting() > 0).then_some(at + crate::pacer::WINDOW);
        }
        let Some(frame) = frames.get(n as usize) else {
            if flush.is_none() && pacer.waiting() == 0 {
                break;
            }
            n += 1;
            continue;
        };
        let new = frame
            .events
            .iter()
            .cloned()
            .map(|(kind, data, time)| Paced::live(kind, data, time))
            .collect();
        send(&mut pacer, round, new, &mut out);
        if pacer.waiting() > 0 && flush.is_none() {
            flush = Some(round + crate::pacer::WINDOW);
        }
        n += 1;
    }
    out
}

/// 主循环多久一轮（局内接口每 2 秒读一次）。
pub const MAIN_LOOP: Duration = Duration::from_secs(2);
