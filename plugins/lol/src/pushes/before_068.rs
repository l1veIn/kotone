//! 第 8a 期（ADR 068 英雄联盟第 1 小期）冻结的“之前”：每条推送现在产生的 Push（trigger、key、说法、一行字每格和颜色、
//! 卡片的页面和数据、给她的那句、清单里的多要紧），导出到 `tests/fixtures/068-pushes-before.json`。8b 把推送换成自带的
//! 自动化时照它逐字比（同样的话、同样的一行字、同样的卡片）。
//!
//! - 文件只在改之前生成过一次（`KOTONE_WRITE_068_PUSHES=1`，文件不存在时才写），**不重新生成**：8a 加事件时推送一个字都
//!   不能变，这条测试锁着。
//! - 用的是现成的回放夹具和测试样例：对局里的六条照 `testdata/mayhem-20261126.json`（录的一整把海斗）和 `alerts/tests.rs`
//!   拼的峡谷；开局战绩、这局总结、今天的状态照 `watcher/auto_cards.rs` 测试里的样例；选英雄照 `champ_select.rs` 的样例；
//!   海克斯三选一照 `augment_pick.rs` 的样例（夹具里没有的“用不了”“问要不要下载”照它的函数补上，每种原因一条）。
//! - ADR 068 表里的 11 条推送每条都至少一个样例（[`EVERY_PUSH`]）。
//! - 第 8b-1 期：对局中的六条推送删了（[`IN_GAME_PUSHES`]），同一批输入报的事件冻结在 `tests/fixtures/068-events-8b.json`
//!   （[`event_snapshot`]，`KOTONE_WRITE_068_EVENTS=1`、文件不存在时才写，同样不重新生成），外壳拿它喂自带的自动化。

use std::path::Path;

use kotone_plugin_api::Push;
use serde_json::{json, Value};

use super::alerts::tests as a;
use super::alerts::{Alerts, Out};
use super::augment_pick::{self, tests as ap, Reason};
use super::champ_select::{self, tests as cs};
use crate::client::live::{LiveGame, LiveItem};
use crate::client::spells::SpellUse;
use crate::watcher::auto_cards::{self, tests as ac};

const SNAPSHOT: &str = "tests/fixtures/068-pushes-before.json";
/// 第 8b-1 期冻结的对局中的事件（[`event_snapshot`]）：外壳的 `automation/lol_tests.rs` 拿它喂自带的六条自动化，和上面那份推送逐字比。
const EVENTS_SNAPSHOT: &str = "tests/fixtures/068-events-8b.json";

/// 对局中那六条推送换成的自带自动化要的事件（第 8b-1 期）。
pub(crate) const IN_GAME_EVENTS: [&str; 6] = [
    "lol.level",
    "lol.item",
    "lol.spell_ready",
    "lol.objective_soon",
    "lol.enemies_down",
    "lol.my_death",
];

/// 对局中的六条推送（第 8b-1 期删了，换成同名的自带自动化；冻结的样例由外壳的 `automation/lol_tests.rs` 照事件快照回放、逐字比）。
pub(crate) const IN_GAME_PUSHES: [&str; 6] = [
    "enemy-ult",
    "enemy-item",
    "spell-ready",
    "objective",
    "enemies-down",
    "my-death",
];

/// ADR 068 推送表里英雄联盟的 11 条（清单 `[[pushes]]` 的 id）。
pub(crate) const EVERY_PUSH: [&str; 11] = [
    "opening",
    "summary",
    "today",
    "champ-select",
    "augment-pick",
    "enemy-ult",
    "enemy-item",
    "spell-ready",
    "objective",
    "enemies-down",
    "my-death",
];

/// 一条推送在快照里的样子：哪个样例、游戏时间（对局里的才有）、推送本身（照 serde 的样子）、清单里这条多要紧。
fn entry(case: &str, at: Option<f64>, push: &Push) -> Value {
    let priority = crate::manifest()
        .push_spec(&push.trigger)
        .map(|s| json!(s.priority))
        .unwrap_or(Value::Null);
    json!({
        "case": case,
        "at": at,
        "push": serde_json::to_value(push).unwrap(),
        "priority": priority,
    })
}

/// 对局里一份一份地看（[`Alerts::step`]），报的事（自带的六条对局中的自动化要的那几种，[`IN_GAME_EVENTS`]）记进 `events`。
/// 8b-1 以前这里还记下每份推的（对局中的六条推送，冻结在推送那份快照里）；推送删了，只剩事件。
fn replay(
    events: &mut Vec<Value>,
    case: &str,
    game_id: i64,
    queue: Option<i64>,
    games: &[LiveGame],
    data: Option<&crate::client::GameData>,
    spells: &[SpellUse],
) {
    let mut alerts = Alerts::default();
    for g in games {
        let Out { events: facts } = alerts.step(game_id, queue, g, data, spells);
        for (kind, data, at) in facts {
            if IN_GAME_EVENTS.contains(&kind) {
                events.push(
                    json!({"case": case, "frame": g.time, "kind": kind, "at": at, "data": data}),
                );
            }
        }
    }
}

fn item(id: i64, name: &str) -> LiveItem {
    LiveItem {
        id,
        name: name.into(),
    }
}

fn at(mut g: LiveGame, time: f64) -> LiveGame {
    g.time = time;
    g
}

/// 对局中的六条（关键等级、出成装了、技能转好了、资源快刷了、对面阵亡、你阵亡时）。
fn in_game(events: &mut Vec<Value>) {
    // 录的一整把海斗（有装备资料 / 没有）
    let data = a::data();
    replay(
        events,
        "mayhem-replay",
        9100001,
        Some(2400),
        &a::frames(None),
        Some(&data),
        &[],
    );
    replay(
        events,
        "mayhem-replay-no-data",
        9100001,
        Some(2400),
        &a::frames(None),
        None,
        &[],
    );
    replay(
        events,
        "mayhem-replay-as-soraka",
        9100001,
        Some(2400),
        &a::frames(Some("Soraka")),
        Some(&data),
        &[],
    );
    // 峡谷资源：每 2 秒一份，我方拿了 4 条小龙、对面拿了大龙
    let kill = |id: i64, t: f64, kind: &str, dragon: &str, killer: &str| json!({"EventID": id, "EventName": kind, "EventTime": t, "DragonType": dragon, "Stolen": "False", "KillerName": killer});
    let all = [
        json!({"EventID": 0, "EventName": "GameStart", "EventTime": 0.0}),
        kill(1, 330.0, "DragonKill", "Fire", "玩家"),
        kill(2, 660.0, "DragonKill", "Water", "队友"),
        kill(3, 990.0, "DragonKill", "Earth", "玩家"),
        kill(4, 1260.0, "BaronKill", "", "敌人一"),
        kill(5, 1320.0, "DragonKill", "Air", "队友"),
    ];
    let mut games = Vec::new();
    let mut t = 2.0;
    while t <= 1800.0 {
        let events: Vec<Value> = all
            .iter()
            .filter(|e| e["EventTime"].as_f64().unwrap() <= t)
            .cloned()
            .collect();
        games.push(a::rift(t, 1, Value::Array(events)));
        t += 2.0;
    }
    replay(events, "rift-objectives", 7, Some(420), &games, None, &[]);
    replay(
        events,
        "rift-objective-inside-the-lead",
        7,
        None,
        &[
            a::rift(281.0, 1, json!([])),
            a::rift(283.0, 1, json!([])),
            a::rift(285.0, 1, json!([])),
        ],
        None,
        &[],
    );
    // 6 级：峡谷（慎、对线的亚索）和大乱斗
    replay(
        events,
        "rift-level-six",
        7,
        None,
        &[
            a::rift(400.0, 5, json!([])),
            a::rift(402.0, 6, json!([])),
            a::rift(404.0, 7, json!([])),
        ],
        None,
        &[],
    );
    let aram = |t: f64, level: i64| {
        let mut g = a::rift(t, level, json!([]));
        g.mode = "ARAM".into();
        for p in &mut g.players {
            p.position = "NONE".into();
        }
        g
    };
    replay(
        events,
        "aram-level-six",
        8,
        None,
        &[aram(400.0, 5), aram(402.0, 6)],
        None,
        &[],
    );
    // 同一轮：双方到 6 级、你和队友、对面出了关键装备
    let mut before = a::rift(400.0, 5, json!([]));
    before.players[0].level = 5;
    before.players[1].level = 5;
    let mut after = a::rift(402.0, 6, json!([]));
    after.players[0].items = vec![item(3140, "")];
    after.players[1].items = vec![item(3102, "")];
    after.players[2].items = vec![item(3157, "")];
    let later = at(after.clone(), 404.0);
    replay(
        events,
        "rift-simultaneous-milestones",
        7,
        None,
        &[before, after, later],
        None,
        &[],
    );
    // 关键等级：船长 13、卡萨丁 天使 蒙多 16；几个等级碰在同一轮
    replay(
        events,
        "rift-power-spikes",
        7,
        None,
        &[
            a::spikes(400.0, [5, 5, 5, 5]),
            a::spikes(402.0, [6, 6, 6, 6]),
            a::spikes(800.0, [12, 13, 12, 12]),
            a::spikes(1500.0, [16, 15, 16, 16]),
            a::spikes(1600.0, [17, 16, 17, 17]),
        ],
        None,
        &[],
    );
    replay(
        events,
        "rift-power-spikes-joined",
        7,
        None,
        &[
            a::spikes(400.0, [12, 12, 15, 12]),
            a::spikes(402.0, [12, 13, 16, 12]),
        ],
        None,
        &[],
    );
    // 出成装了：峡谷，双方、你自己、小件、没叫法的、卖了又买
    let data = a::rift_items();
    let g0 = a::rift(900.0, 11, json!([]));
    let mut g1 = at(g0.clone(), 902.0);
    g1.players[2].items = vec![item(3031, "无尽之刃")];
    g1.players[1].items = vec![item(3089, "灭世者的死亡之帽")];
    let mut g2 = at(g1.clone(), 904.0);
    g2.players[0].items = vec![item(3031, "无尽之刃"), item(1038, "暴风之剑")];
    let mut g3 = at(g2.clone(), 906.0);
    g3.players[2].items.push(item(3084, "心之钢"));
    let mut g3b = at(g3.clone(), 907.0);
    g3b.players[4].champion = "卢锡安".into();
    g3b.players[4].items = vec![item(223073, "")];
    let mut g4 = at(g3b.clone(), 908.0);
    g4.players[2].items.retain(|i| i.id != 3031);
    let mut g5 = at(g4.clone(), 910.0);
    g5.players[2].items.push(item(3031, "无尽之刃"));
    replay(
        events,
        "rift-completed-items",
        7,
        None,
        &[g0, g1, g2, g3, g3b, g4, g5],
        Some(&data),
        &[],
    );
    // 佛耶戈附身：附身时、变回来都不算出了装备
    let mut v0 = a::rift(900.0, 11, json!([]));
    v0.players[2].alias = "Viego".into();
    v0.players[2].champion = "佛耶戈".into();
    v0.players[2].items = vec![item(3089, "灭世者的死亡之帽")];
    let mut v1 = at(v0.clone(), 902.0);
    v1.players[2].alias = "Jinx".into();
    v1.players[2].items = vec![item(3031, "无尽之刃")];
    let v2 = at(v0.clone(), 904.0);
    let mut v3 = at(v2.clone(), 906.0);
    v3.players[2].items.push(item(3031, "无尽之刃"));
    replay(
        events,
        "rift-possessing",
        7,
        None,
        &[v0, v1, v2, v3],
        Some(&data),
        &[],
    );
    // 巨蛇之牙、刚连上就有棘刺背心（之后合成荆棘之甲、再出死刑宣告都不算第一次重伤）
    let mut s0 = a::rift(900.0, 11, json!([]));
    s0.players[3].items = vec![item(3076, "棘刺背心")];
    let mut s1 = at(s0.clone(), 902.0);
    s1.players[2].items = vec![item(226695, "巨蛇之牙")];
    s1.players[3].items = vec![item(3075, "荆棘之甲")];
    let mut s2 = at(s1.clone(), 904.0);
    s2.players[3].items.push(item(3123, "死刑宣告"));
    replay(
        events,
        "rift-serpents-fang",
        7,
        None,
        &[s0, s1, s2],
        None,
        &[],
    );
    // 记下的闪现转好了：峡谷按分路、大乱斗按英雄
    let flash = SpellUse {
        alias: "Yasuo".into(),
        champion: "亚索".into(),
        spell: "闪现".into(),
        used_at: 200.0,
        ready_at: 500.0,
        notes: Vec::new(),
    };
    let games: Vec<LiveGame> = [496.0, 498.0, 500.0, 502.0, 504.0]
        .iter()
        .map(|t| a::rift(*t, 6, json!([])))
        .collect();
    replay(
        events,
        "rift-spell-ready",
        7,
        None,
        &games,
        None,
        std::slice::from_ref(&flash),
    );
    let games: Vec<LiveGame> = [498.0, 500.0]
        .iter()
        .map(|t| {
            let mut g = a::rift(*t, 6, json!([]));
            g.mode = "ARAM".into();
            g
        })
        .collect();
    replay(
        events,
        "aram-spell-ready",
        7,
        None,
        &games,
        None,
        std::slice::from_ref(&flash),
    );
    // 一波团战：对面死了 3 个、两个人到 6 级、出了中娅
    let mut t0 = a::rift(600.0, 5, json!([]));
    for p in t0.players.iter_mut().filter(|p| p.team == "CHAOS") {
        p.level = 5;
    }
    let mut t1 = a::rift(602.0, 6, json!([]));
    for p in t1.players.iter_mut().filter(|p| p.team == "CHAOS") {
        p.dead = true;
        p.respawn = 40.0;
        p.items = vec![item(3157, "中娅沙漏")];
    }
    let t2 = at(t1.clone(), 604.0);
    replay(events, "rift-teamfight", 7, None, &[t0, t1, t2], None, &[]);
    // 对面阵亡：只数 30 秒以上才复活的，刚到 3 个才说，60 秒一次
    let down = [
        a::rift_down(1500.0, [None; 5]),
        a::rift_down(1502.0, [Some(40.0), Some(38.0), Some(25.0), None, None]),
        a::rift_down(
            1504.0,
            [Some(38.0), Some(36.0), Some(23.0), Some(45.0), None],
        ),
        a::rift_down(
            1506.0,
            [Some(36.0), Some(34.0), Some(21.0), Some(43.0), Some(50.0)],
        ),
        a::rift_down(1540.0, [None, None, None, Some(9.0), Some(16.0)]),
        a::rift_down(1550.0, [Some(40.0), Some(40.0), Some(40.0), None, None]),
        a::rift_down(1590.0, [None; 5]),
        a::rift_down(
            1602.0,
            [Some(31.0), Some(33.0), Some(35.0), Some(44.0), None],
        ),
    ];
    replay(events, "rift-enemies-down", 7, None, &down, None, &[]);
}

/// 开局战绩、这局总结、今天的状态（`watcher/auto_cards.rs` 测试里的样例）。
fn cards(out: &mut Vec<Value>) {
    use crate::client::text::Identity;
    // 开局战绩：十个人、开黑、隐藏了身份、还在查
    let mut players = vec![
        ac::player(
            "伊泽瑞尔",
            true,
            true,
            Some(7),
            &[true, true, false, true, true],
        ),
        ac::player(
            "锤石",
            true,
            false,
            Some(7),
            &[true, false, true, true, false],
        ),
        ac::player(
            "璐璐",
            true,
            false,
            Some(7),
            &[true, true, true, false, false],
        ),
        ac::player("盖伦", true, false, None, &[false, true, true, false, true]),
        ac::player(
            "拉克丝",
            true,
            false,
            None,
            &[true, false, true, true, true],
        ),
        ac::player(
            "寒冰",
            false,
            false,
            None,
            &[false, false, false, false, false, true],
        ),
        ac::player("亚索", false, false, None, &[true, true, false, true, true]),
        ac::player(
            "金克丝",
            false,
            false,
            None,
            &[true, true, true, false, true],
        ),
        ac::player(
            "莫甘娜",
            false,
            false,
            None,
            &[true, false, true, true, true],
        ),
        ac::player(
            "布兰德",
            false,
            false,
            None,
            &[false, true, true, true, true],
        ),
    ];
    players[9].history = None;
    players[8].history = None;
    players[8].identity = Identity::Hidden;
    out.push(entry(
        "opening-ten-players",
        None,
        &ac::opening_for(players),
    ));
    let streak = [false, false, false, false, false];
    let crowded: Vec<_> = (0..10)
        .map(|i| {
            let mut p = ac::player(
                &format!("名字很长的英雄{i}"),
                i < 5,
                i == 0,
                Some(i64::from(i < 5)),
                &streak,
            );
            if i == 9 {
                p.history = None;
            }
            p
        })
        .collect();
    out.push(entry("opening-crowded", None, &ac::opening_for(crowded)));
    // 这局总结：赢了伤害第一（C 麻了）、输了、录的详情里找不到自己；连着两局同一档不挑同一句
    let (won, line) = auto_cards::summary_push(42, ac::page(50_000, true), "me", None);
    out.push(entry("summary-carry", None, &won));
    let last = line.map(|l| (l.tier, l.index));
    let (again, _) = auto_cards::summary_push(43, ac::page(50_000, true), "me", last);
    out.push(entry("summary-carry-next-game", None, &again));
    let (lost, _) = auto_cards::summary_push(44, ac::page(10_000, false), "me", None);
    out.push(entry("summary-loss", None, &lost));
    let (unknown, _) = auto_cards::summary_push(45, ac::page(1, true), "someone", None);
    out.push(entry("summary-without-me", None, &unknown));
    // 今天的状态：两连败、又赢一局、20 局全是今天的
    let day = 86_400_000;
    let list = ac::match_list(&[
        (3, day + 7_200_000, 157, false),
        (2, day + 3_600_000, 157, false),
        (1, day - 3_600_000, 103, true),
    ]);
    let more = ac::match_list(&[
        (4, day + 9_000_000, 103, true),
        (3, day + 7_200_000, 157, false),
        (2, day + 3_600_000, 157, false),
    ]);
    let busy: Vec<(i64, i64, i64, bool)> = (0..20)
        .map(|i| (100 - i, day + 3_000_000 - i * 60_000, 22, i % 2 == 0))
        .collect();
    for (case, list) in [
        ("today-two-losses", list),
        ("today-one-more-win", more),
        ("today-capped", ac::match_list(&busy)),
    ] {
        let push = auto_cards::today_push(&list, "2026-11-26", ac::utc, None).unwrap();
        out.push(entry(case, None, &push));
    }
}

/// 选英雄（`champ_select.rs` 测试里的样例）：海斗出现、重随、结束（进了游戏给她一句）；峡谷；被秒退（不给她）。
fn champ_select(out: &mut Vec<Value>) {
    let table = cs::mayhem_table();
    let key = "champ-select:9100001".to_string();
    let (team, bench) = champ_select::seats(&cs::session(8, &[8, 2, 15, 19, 20], &[6, 12]));
    let first = champ_select::mayhem_panel(&team, &bench, &table, cs::name);
    out.push(entry(
        "champ-select-mayhem-started",
        None,
        &champ_select::card_push(key.clone(), first, String::new()),
    ));
    let (team, bench) = champ_select::seats(&cs::session(1, &[1, 2, 15, 19, 20], &[6, 12, 8]));
    let mut rerolled = champ_select::mayhem_panel(&team, &bench, &table, cs::name);
    out.push(entry(
        "champ-select-mayhem-rerolled",
        None,
        &champ_select::card_push(key.clone(), rerolled.clone(), String::new()),
    ));
    rerolled["ended"] = json!(true);
    let note = champ_select::ended_note(&rerolled);
    out.push(entry(
        "champ-select-mayhem-ended-into-game",
        None,
        &champ_select::card_push(key, rerolled.clone(), note),
    ));
    out.push(entry(
        "champ-select-ended-back-to-lobby",
        None,
        &champ_select::card_push("champ-select:t5".into(), rerolled, String::new()),
    ));
    let session = json!({
        "localPlayerCellId": 1,
        "myTeam": [
            {"cellId": 0, "championId": 157, "assignedPosition": "middle"},
            {"cellId": 1, "championId": 0, "championPickIntent": 39, "assignedPosition": "top"},
            {"cellId": 2, "championId": 64, "assignedPosition": "jungle"},
            {"cellId": 3, "championId": 0, "championPickIntent": 0, "assignedPosition": "bottom"}
        ],
    });
    let (team, _) = champ_select::seats(&session);
    let row = |id: i64, tier: &str, win: f64| crate::stats::qq101::TierRow {
        rank: None,
        champion_id: id,
        tier: tier.into(),
        lane: String::new(),
        win_rate: Some(win),
        pick_rate: None,
        ban_rate: None,
        counters: Vec::new(),
        rank_change: None,
    };
    let mut rift = champ_select::rift_panel(
        &team,
        &[Some(row(157, "T1", 0.51)), Some(row(39, "T0", 0.53)), None],
        cs::name,
    );
    out.push(entry(
        "champ-select-rift-started",
        None,
        &champ_select::card_push("champ-select:77".into(), rift.clone(), String::new()),
    ));
    rift["ended"] = json!(true);
    let note = champ_select::ended_note(&rift);
    out.push(entry(
        "champ-select-rift-ended-into-game",
        None,
        &champ_select::card_push("champ-select:77".into(), rift, note),
    ));
}

/// 海克斯三选一（`augment_pick.rs` 测试里的样例）：出现、刷新（首选没变 / 变了）、四选一、都不好、选好了；问要不要下载
/// （没装、正在下、下好了、没下成、不用了）；用不了的四种原因。
fn augments(out: &mut Vec<Value>) {
    let d = ap::dataset();
    let champion = json!({"id": 39, "short": "艾瑞莉娅"});
    let key = "augment:9100001:1000".to_string();
    let views = [
        (
            "augment-offered",
            ap::ocr("鼓声暴起 低音轰鸣", "弹跳蜜蜂", "终极九头蛇"),
        ),
        (
            "augment-refreshed-same-best",
            ap::ocr("鼓声暴起 低音轰鸣", "鼓声暴起", "终极九头蛇"),
        ),
        (
            "augment-refreshed-two-cells",
            ap::ocr("鼓声暴起 低音轰鸣", "鼓声暴起", "珠光护手"),
        ),
        (
            "augment-refreshed-new-best",
            ap::ocr("珠光护手", "鼓声暴起", "冰川之心"),
        ),
        (
            "augment-four",
            ap::ocr4(["珠光护手", "鼓声暴起", "冰川之心", "弹跳蜜蜂"]),
        ),
    ];
    let mut last = None;
    for (case, lines) in views {
        let view = augment_pick::view_of(&lines, &d, 39).unwrap();
        let card = view.card(&d, None, champion.clone(), false);
        let push = augment_pick::pick_push(key.clone(), card.clone(), view.voice());
        out.push(entry(case, None, &push));
        last = Some((card, view.voice()));
    }
    let (mut card, voice) = last.unwrap();
    card["ended"] = json!(true);
    out.push(entry(
        "augment-done",
        None,
        &augment_pick::pick_push(key, card, voice),
    ));
    let weak = vec![
        ap::line("冰川之心", 0.26, 0.395),
        ap::line("弹跳蜜蜂", 0.45, 0.395),
        ap::line("看不清的字", 0.65, 0.395),
    ];
    let view = augment_pick::view_of(&weak, &d, 39).unwrap();
    out.push(entry(
        "augment-all-weak",
        None,
        &augment_pick::pick_push(
            "augment:9100001:5000".into(),
            view.card(&d, None, champion.clone(), false),
            view.voice(),
        ),
    ));
    for (case, card) in [
        (
            "augment-ocr-ask",
            augment_pick::ocr_card("ask", "PP-OCRv5 移动版", 16_400_000, None),
        ),
        (
            "augment-ocr-downloading",
            augment_pick::ocr_card("downloading", "PP-OCRv5 移动版", 16_400_000, None),
        ),
        (
            "augment-ocr-ready",
            augment_pick::ocr_card("ready", "PP-OCRv5 移动版", 0, None),
        ),
        (
            "augment-ocr-failed",
            augment_pick::ocr_card("failed", "PP-OCRv5 移动版", 16_400_000, Some("网络断了")),
        ),
        ("augment-ocr-declined", json!({"state": "declined"})),
    ] {
        out.push(entry(case, None, &augment_pick::ocr_push(card)));
    }
    for (case, reason) in [
        ("augment-off-no-model", Reason::NoModel),
        ("augment-off-download-failed", Reason::DownloadFailed),
        ("augment-off-fullscreen", Reason::Fullscreen),
        ("augment-off-failed", Reason::Failed),
    ] {
        out.push(entry(
            case,
            None,
            &augment_pick::reason_push(9100001, reason),
        ));
    }
}

/// 现在的代码跑出来的全部样例（顺序固定）。
pub(crate) fn snapshot() -> Value {
    let mut out = Vec::new();
    cards(&mut out);
    champ_select(&mut out);
    augments(&mut out);
    json!({
        "note": "ADR 068 第 8a 期冻结的“之前”：每条英雄联盟推送现在产生的 Push（plugins/lol/src/pushes/before_068.rs 生成，只生成一次，不重新生成）。8b 换成自带的自动化时照它逐字比。",
        "pushes": out,
    })
}

/// 对局中的样例（和推送那份同一批输入、同样的顺序）每一份报的事件（[`IN_GAME_EVENTS`] 那几种）：`{case, frame, kind, at, data}`，
/// `frame` 是那一份局内数据的游戏时间（和推送快照的 `at` 一样），`at` 是事件的游戏时间。
pub(crate) fn event_snapshot() -> Value {
    let mut events = Vec::new();
    in_game(&mut events);
    json!({
        "note": "ADR 068 第 8b-1 期冻结的对局中的事件：和 068-pushes-before.json 对局中那几条推送同一批输入（plugins/lol/src/pushes/before_068.rs 的 in_game，只生成一次，不重新生成）。外壳 automation/lol_tests.rs 拿它喂自带的自动化，和推送的那份逐字比。",
        "events": events,
    })
}

/// 一行一条地写（比整份缩进的小得多，哪条变了一眼看得出）。
fn write_rows(path: &Path, note: &Value, key: &str, rows: &[Value]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let rows: Vec<String> = rows
        .iter()
        .map(|e| format!("    {}", serde_json::to_string(e).unwrap()))
        .collect();
    let text = format!(
        "{{
  \"note\": {},
  \"{key}\": [
{}
  ]
}}
",
        serde_json::to_string(note).unwrap(),
        rows.join(
            ",
"
        )
    );
    std::fs::write(path, text).unwrap();
}

/// 冻结的事件（文件不存在、又设了 `KOTONE_WRITE_068_EVENTS=1` 时先写一份）。
fn frozen_events() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(EVENTS_SNAPSHOT);
    if !path.exists() && std::env::var("KOTONE_WRITE_068_EVENTS").as_deref() == Ok("1") {
        let now = event_snapshot();
        write_rows(
            &path,
            &now["note"],
            "events",
            now["events"].as_array().unwrap(),
        );
    }
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读不到 {}：{e}", path.display()));
    serde_json::from_str(&text).unwrap()
}

/// 对局中的事件和第 8b-1 期冻结的一模一样（推送删了以后插件报的事一件都不能变：自带的自动化照它们说话）；六种都有。
#[test]
fn the_in_game_events_match_the_frozen_8b_snapshot() {
    let before = frozen_events();
    let now: Value =
        serde_json::from_str(&serde_json::to_string(&event_snapshot()).unwrap()).unwrap();
    let old = before["events"].as_array().unwrap();
    let new = now["events"].as_array().unwrap();
    for (i, (o, n)) in old.iter().zip(new).enumerate() {
        assert_eq!(
            n, o,
            "第 {i} 件（{} {} 秒）和冻结的不一样",
            o["case"], o["frame"]
        );
    }
    assert_eq!(new.len(), old.len(), "件数变了");
    for kind in IN_GAME_EVENTS {
        assert!(old.iter().any(|e| e["kind"] == kind), "{kind} 没有样例");
    }
}

/// 冻结的那一份（文件不存在、又设了 `KOTONE_WRITE_068_PUSHES=1` 时先写一份）。
fn frozen() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT);
    if !path.exists() && std::env::var("KOTONE_WRITE_068_PUSHES").as_deref() == Ok("1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // 一条推送一行（比整份缩进的小得多，哪条变了一眼看得出）
        let now = snapshot();
        let rows: Vec<String> = now["pushes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| format!("    {}", serde_json::to_string(e).unwrap()))
            .collect();
        let text = format!(
            "{{\n  \"note\": {},\n  \"pushes\": [\n{}\n  ]\n}}\n",
            serde_json::to_string(&now["note"]).unwrap(),
            rows.join(",\n")
        );
        std::fs::write(&path, text).unwrap();
    }
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读不到 {}：{e}", path.display()));
    serde_json::from_str(&text).unwrap()
}

/// 现在的代码推出来的和冻结的“之前”一模一样（一条一条比，差在哪一条说清楚）；ADR 068 表里 11 条推送都有样例。8b-1 起对局中
/// 的六条推送删了（[`IN_GAME_PUSHES`]，ADR 068“推送怎么拆”：说法归自带的自动化），这里只比剩下的五条；那六条冻结的样例由外壳的
/// `automation/lol_tests.rs` 照事件快照喂自带的自动化逐字比。
#[test]
fn the_pushes_match_the_frozen_068_snapshot() {
    let before = frozen();
    // 照写进文件再读回来的样子比（小数读回来可能差最后一位，两边走同一条路）
    let now: Value = serde_json::from_str(&serde_json::to_string(&snapshot()).unwrap()).unwrap();
    let all = before["pushes"].as_array().unwrap();
    let kept: Vec<Value> = all
        .iter()
        .filter(|e| !IN_GAME_PUSHES.contains(&e["push"]["trigger"].as_str().unwrap()))
        .cloned()
        .collect();
    let old = &kept;
    let new = now["pushes"].as_array().unwrap();
    for (i, (o, n)) in old.iter().zip(new).enumerate() {
        assert_eq!(n, o, "第 {i} 条（{}）和冻结的不一样", o["case"]);
    }
    assert_eq!(new.len(), old.len(), "条数变了");
    for trigger in EVERY_PUSH {
        assert!(
            all.iter().any(|e| e["push"]["trigger"] == trigger),
            "{trigger} 没有样例"
        );
    }
    let triggers: std::collections::BTreeSet<&str> = all
        .iter()
        .map(|e| e["push"]["trigger"].as_str().unwrap())
        .collect();
    assert_eq!(triggers.len(), EVERY_PUSH.len(), "{triggers:?}");
}
