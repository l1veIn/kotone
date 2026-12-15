//! 第 8a 期（ADR 068 英雄联盟第 1 小期）冻结的“之前”：每条推送当时产生的 Push（trigger、key、说法、一行字每格和颜色、
//! 卡片的页面和数据、给她的那句、清单里的多要紧），在 `tests/fixtures/068-pushes-before.json`。8b 把推送换成自带的自动化时
//! 照它逐字比（同样的话、同样的一行字、同样的卡片）。
//!
//! - 那份文件只在改之前生成过一次，**不重新生成**。第 4 步 8b-2 推送全删了，生成它的代码（推送的构造）一起删了；文件留着作历史
//!   依据：外壳的 `automation/lol_tests.rs` 拿它当期望值（以前推了什么），这里拿它对照卡片的数据（[`the_card_data_matches_the_frozen_pushes`]）。
//! - 用的是现成的回放夹具和测试样例：对局里的六条照 `testdata/mayhem-20261126.json`（录的一整把海斗）和 `alerts/tests.rs`
//!   拼的峡谷；开局战绩、这局总结、今天的状态照 `watcher/auto_cards.rs` 测试里的样例；选英雄照 `champ_select.rs` 的样例；
//!   海克斯三选一照 `augment_pick.rs` 的样例（夹具里没有的“用不了”“问要不要下载”照它的函数补上，每种原因一条）。
//! - 第 8b-1 期：对局中的六条推送删了，同一批输入报的事件冻结在 `tests/fixtures/068-events-8b.json`（[`event_snapshot`]，
//!   `KOTONE_WRITE_068_EVENTS=1`、文件不存在时才写，同样不重新生成），外壳拿它喂自带的自动化。
//! - 第 8b-2 期：剩下的五条卡片推送删了，同一批输入（同样的样例名、同样的顺序）报的事件冻结在 `tests/fixtures/068-events-8b2.json`
//!   （[`card_event_snapshot`]，`KOTONE_WRITE_068_CARD_EVENTS=1`、文件不存在时才写，不重新生成，也不动 8b-1 那份）；卡片页面用
//!   `lol.card` 取到的数据和以前推送的卡片数据一样（[`the_card_data_matches_the_frozen_pushes`]）。

use std::path::Path;

use serde_json::{json, Map, Value};

use super::alerts::tests as a;
use super::alerts::{Alerts, Out};
use super::augment_pick::{self, tests as ap, Reason};
use super::champ_select::{self, tests as cs};
use super::MAYHEM_QUEUE;
use crate::client::live::{LiveGame, LiveItem};
use crate::client::spells::SpellUse;
use crate::watcher::auto_cards::{self, cheer, tests as ac};

/// 第 8a 期冻结的推送（以前推了什么；生成它的代码 8b-2 删了，文件不重新生成）。
const SNAPSHOT: &str = "tests/fixtures/068-pushes-before.json";
/// 第 8b-1 期冻结的对局中的事件（[`event_snapshot`]）：外壳的 `automation/lol_tests.rs` 拿它喂自带的六条自动化，和上面那份推送逐字比。
const EVENTS_SNAPSHOT: &str = "tests/fixtures/068-events-8b.json";
/// 第 8b-2 期冻结的卡片那五条的事件（[`card_event_snapshot`]）：外壳拿它喂自带的五条自动化，和推送那份逐字比。
const CARD_EVENTS_SNAPSHOT: &str = "tests/fixtures/068-events-8b2.json";

/// 对局中那六条推送换成的自带自动化要的事件（第 8b-1 期）。
pub(crate) const IN_GAME_EVENTS: [&str; 6] = [
    "lol.level",
    "lol.item",
    "lol.spell_ready",
    "lol.objective_soon",
    "lol.enemies_down",
    "lol.my_death",
];

/// 卡片那五条推送换成的自带自动化要的事件（第 8b-2 期）。
pub(crate) const CARD_EVENTS: [&str; 5] = [
    "lol.scouted",
    "lol.game_end",
    "lol.lobby",
    "lol.champ_select",
    "lol.augment_offer",
];

/// ADR 068 推送表里英雄联盟的 11 条（清单 `[[pushes]]` 以前的 id）：冻结的推送里每条都有样例。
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

/// 卡片那五条（第 8b-2 期删了，换成同名的自带自动化）。
pub(crate) const CARD_PUSHES: [&str; 5] = [
    "opening",
    "summary",
    "today",
    "champ-select",
    "augment-pick",
];

/// 一件客户端的事（不是局内的，没有游戏时间）在快照里的样子：样例（和推送那份的样例名一样）、事件、数据。
fn client_event(case: &str, kind: &str, data: Map<String, Value>) -> Value {
    json!({"case": case, "kind": kind, "data": data})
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

/// 开局战绩的两份样例（十个人、开黑、隐藏了身份、还在查；十个人都有事可说的）：`(样例, 这局)`。
fn openings() -> Vec<(&'static str, crate::watcher::MatchView)> {
    use crate::client::text::Identity;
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
    vec![
        ("opening-ten-players", ac::view(players)),
        ("opening-crowded", ac::view(crowded)),
    ]
}

/// 这局总结的一份样例：样例、这局的 gameId、单局详情的页面数据、我、上一局挑的那句。
type SummaryCase = (
    &'static str,
    i64,
    Value,
    &'static str,
    Option<(cheer::Tier, usize)>,
);

/// 这局总结的样例。以前推送的 key 是 `summary:<gameId>`、挑句子按这个 gameId，页面数据里的 `gameId` 都是 42（测试样例的详情）；
/// 8b-2 起 `lol.game_end` 的 `gameId` 就是页面数据的，所以报事件时页面数据里的 `gameId` 换成这局的。
fn summaries() -> Vec<SummaryCase> {
    let first =
        auto_cards::pick_cheer(&ac::page(50_000, true), "me", 42, None).map(|l| (l.tier, l.index));
    vec![
        ("summary-carry", 42, ac::page(50_000, true), "me", None),
        (
            "summary-carry-next-game",
            43,
            ac::page(50_000, true),
            "me",
            first,
        ),
        ("summary-loss", 44, ac::page(10_000, false), "me", None),
        ("summary-without-me", 45, ac::page(1, true), "someone", None),
    ]
}

/// 今天的状态的样例（两连败、又赢一局、20 局全是今天的）：`(样例, 我的战绩)`，日期都是 2026-11-26（UTC）。
fn todays() -> Vec<(&'static str, Value)> {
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
    vec![
        ("today-two-losses", list),
        ("today-one-more-win", more),
        ("today-capped", ac::match_list(&busy)),
    ]
}

/// 选英雄的一份样例：样例、key、到哪一步、事实、卡片数据、进没进游戏。
type ChampSelectCase = (
    &'static str,
    String,
    &'static str,
    Value,
    Value,
    Option<bool>,
);

/// 选英雄的样例（`champ_select.rs` 测试里的）：海斗出现、重随、结束（进了游戏）、被秒退回到房间；峡谷出现、结束。
fn champ_selects() -> Vec<ChampSelectCase> {
    let table = cs::mayhem_table();
    let key = "champ-select:9100001".to_string();
    let first_session = cs::session(8, &[8, 2, 15, 19, 20], &[6, 12]);
    let (team, bench) = champ_select::seats(&first_session);
    let first = champ_select::mayhem_panel(&team, &bench, &table, cs::name);
    let rerolled_session = cs::session(1, &[1, 2, 15, 19, 20], &[6, 12, 8]);
    let (team, bench) = champ_select::seats(&rerolled_session);
    let rerolled = champ_select::mayhem_panel(&team, &bench, &table, cs::name);
    let mut ended = rerolled.clone();
    ended["ended"] = json!(true);
    let mayhem =
        |session: &Value| champ_select::champ_select_facts(session, MAYHEM_QUEUE, cs::name);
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
    let rift = champ_select::rift_panel(
        &team,
        &[Some(row(157, "T1", 0.51)), Some(row(39, "T0", 0.53)), None],
        cs::name,
    );
    let mut rift_ended = rift.clone();
    rift_ended["ended"] = json!(true);
    let rift_facts = champ_select::champ_select_facts(&session, 420, cs::name);
    vec![
        (
            "champ-select-mayhem-started",
            key.clone(),
            "started",
            mayhem(&first_session),
            first,
            None,
        ),
        (
            "champ-select-mayhem-rerolled",
            key.clone(),
            "changed",
            mayhem(&rerolled_session),
            rerolled,
            None,
        ),
        (
            "champ-select-mayhem-ended-into-game",
            key,
            "ended",
            mayhem(&rerolled_session),
            ended.clone(),
            Some(true),
        ),
        (
            "champ-select-ended-back-to-lobby",
            "champ-select:t5".into(),
            "ended",
            mayhem(&rerolled_session),
            ended,
            Some(false),
        ),
        (
            "champ-select-rift-started",
            "champ-select:77".into(),
            "started",
            rift_facts.clone(),
            rift,
            None,
        ),
        (
            "champ-select-rift-ended-into-game",
            "champ-select:77".into(),
            "ended",
            rift_facts,
            rift_ended,
            Some(true),
        ),
    ]
}

/// 开局战绩、这局总结、今天的状态、选英雄、海克斯三选一（和推送那份同样的样例、同样的顺序）报的事件（[`CARD_EVENTS`]）。
/// 以前推了却没有事件的样例：这局总结找不到自己（不报 `lol.game_end`）；问要不要下载那张卡片点了按钮以后的四种样子（正在下、
/// 下好了、没下成、不用了：8b-2 起是页面拿按钮的结果自己画，不是事件）。
fn cards(out: &mut Vec<Value>) {
    for (case, view) in openings() {
        out.push(client_event(
            case,
            "lol.scouted",
            auto_cards::scouted_data(&view),
        ));
    }
    for (case, game_id, mut page, me, last) in summaries() {
        page["gameId"] = json!(game_id);
        if let Some(g) = cheer::MyGame::of(&page, me) {
            out.push(client_event(
                case,
                "lol.game_end",
                auto_cards::game_end_data(&page, &g, None, last),
            ));
        }
    }
    for (case, list) in todays() {
        out.push(client_event(
            case,
            "lol.lobby",
            auto_cards::lobby_data(&list, "2026-11-26", ac::utc),
        ));
    }
    // 同一次选英雄的第几件（8b-2 审查后加的 `seq`）
    let mut seqs: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for (case, key, state, facts, panel, into_game) in champ_selects() {
        let seq = seqs.entry(key.clone()).or_default();
        *seq += 1;
        out.push(client_event(
            case,
            "lol.champ_select",
            champ_select::champ_select_data(&key, state, &facts, Some(&panel), into_game, *seq),
        ));
    }
    augments(out);
}

/// 海克斯三选一（`augment_pick.rs` 测试里的样例）：出现、刷新（首选没变 / 变了）、四选一、选好了、都不好；没装识别模型（问要不要
/// 下载）；用不了的四种原因。
fn augments(out: &mut Vec<Value>) {
    let d = ap::dataset();
    let champion = json!({"id": 39, "short": "艾瑞莉娅"});
    let game = 9100001;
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
    let mut last: Option<Value> = None;
    let mut seq = 0;
    for (case, lines) in views {
        let view = augment_pick::view_of(&lines, &d, 39).unwrap();
        let card = view.card(&d, None, champion.clone(), false);
        seq += 1;
        let state = if last.is_some() { "changed" } else { "offered" };
        out.push(client_event(
            case,
            "lol.augment_offer",
            augment_pick::offer_data(&key, game, state, &card, last.as_ref(), Some(seq)),
        ));
        last = Some(card);
    }
    let mut card = last.unwrap();
    card["ended"] = json!(true);
    out.push(client_event(
        "augment-done",
        "lol.augment_offer",
        augment_pick::offer_data(&key, game, "done", &card, None, None),
    ));
    let weak = vec![
        ap::line("冰川之心", 0.26, 0.395),
        ap::line("弹跳蜜蜂", 0.45, 0.395),
        ap::line("看不清的字", 0.65, 0.395),
    ];
    let view = augment_pick::view_of(&weak, &d, 39).unwrap();
    seq += 1;
    out.push(client_event(
        "augment-all-weak",
        "lol.augment_offer",
        augment_pick::offer_data(
            "augment:9100001:5000",
            game,
            "offered",
            &view.card(&d, None, champion.clone(), false),
            None,
            Some(seq),
        ),
    ));
    let ask = augment_pick::ocr_card("ask", "PP-OCRv5 移动版", 16_400_000, None);
    let mut missing = Map::new();
    missing.insert("state".into(), json!("ocr_missing"));
    missing.insert("model".into(), ask["model"].clone());
    missing.insert("sizeMb".into(), ask["sizeMb"].clone());
    out.push(client_event(
        "augment-ocr-ask",
        "lol.augment_offer",
        missing,
    ));
    for (case, reason) in [
        ("augment-off-no-model", Reason::NoModel),
        ("augment-off-download-failed", Reason::DownloadFailed),
        ("augment-off-fullscreen", Reason::Fullscreen),
        ("augment-off-failed", Reason::Failed),
    ] {
        let mut data = Map::new();
        data.insert("gameId".into(), json!(game));
        data.insert("state".into(), json!("ocr_failed"));
        data.insert("reason".into(), json!(augment_pick::reason_code(reason)));
        out.push(client_event(case, "lol.augment_offer", data));
    }
}

/// 卡片那五条的样例报的事件（[`cards`]）：`{case, kind, data}`。
pub(crate) fn card_event_snapshot() -> Value {
    let mut events = Vec::new();
    cards(&mut events);
    json!({
        "note": "ADR 068 第 8b-2 期冻结的卡片那五条的事件：和 068-pushes-before.json 里开局战绩、这局总结、今天的状态、选英雄、海克斯三选一同样的样例（plugins/lol/src/pushes/before_068.rs 的 cards，只生成一次，不重新生成）。外壳 automation/lol_tests.rs 拿它喂自带的自动化，和推送的那份逐字比。",
        "events": events,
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

/// 对局中的事件和第 8b-1 期冻结的样例逐项比对。出装字段的变更在下面单列，不重写旧样例。
#[test]
fn the_in_game_events_match_the_frozen_8b_snapshot() {
    let before = frozen_events();
    let now: Value =
        serde_json::from_str(&serde_json::to_string(&event_snapshot()).unwrap()).unwrap();
    let old = before["events"].as_array().unwrap();
    let new = now["events"].as_array().unwrap();
    for (i, (o, n)) in old.iter().zip(new).enumerate() {
        let mut expected = o.clone();
        if o["kind"] == "lol.item" {
            let id = o["data"]["itemId"].as_i64().unwrap();
            let first = n["data"]["firstCompleted"].as_bool().unwrap();
            assert!(!first || n["data"]["completed"] == true);
            expected["data"]["firstCompleted"] = json!(first);
            expected["data"]["hasActive"] = json!(matches!(id, 3140 | 3143 | 3157));
            if id == 3140 {
                expected["data"]["completed"] = json!(false); // 水银饰带是关键装备，但仍是小件
            }
        }
        assert_eq!(
            n, &expected,
            "第 {i} 件（{} {} 秒）和冻结的不一样",
            o["case"], o["frame"]
        );
    }
    assert_eq!(new.len(), old.len(), "件数变了");
    for kind in IN_GAME_EVENTS {
        assert!(old.iter().any(|e| e["kind"] == kind), "{kind} 没有样例");
    }
}

/// 冻结的推送（以前推了什么）。
fn frozen_pushes() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(SNAPSHOT);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读不到 {}：{e}", path.display()));
    let all: Value = serde_json::from_str(&text).unwrap();
    all["pushes"].as_array().unwrap().clone()
}

/// 冻结的卡片那五条的事件（文件不存在、又设了 `KOTONE_WRITE_068_CARD_EVENTS=1` 时先写一份）。
fn frozen_card_events() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(CARD_EVENTS_SNAPSHOT);
    if !path.exists() && std::env::var("KOTONE_WRITE_068_CARD_EVENTS").as_deref() == Ok("1") {
        let now = card_event_snapshot();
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

/// 卡片那五条的事件和第 8b-2 期冻结的一模一样（自带的自动化照它们放卡片、说话）；五种都有；冻结的推送里那五条的样例，除了写明
/// 的几个（[`cards`]），都有事件。
#[test]
fn the_card_events_match_the_frozen_8b2_snapshot() {
    let before = frozen_card_events();
    let now: Value =
        serde_json::from_str(&serde_json::to_string(&card_event_snapshot()).unwrap()).unwrap();
    let old = before["events"].as_array().unwrap();
    let new = now["events"].as_array().unwrap();
    for (i, (o, n)) in old.iter().zip(new).enumerate() {
        assert_eq!(n, o, "第 {i} 件（{}）和冻结的不一样", o["case"]);
    }
    assert_eq!(new.len(), old.len(), "件数变了");
    for kind in CARD_EVENTS {
        assert!(old.iter().any(|e| e["kind"] == kind), "{kind} 没有样例");
    }
    let without_event = [
        "summary-without-me",
        "augment-ocr-downloading",
        "augment-ocr-ready",
        "augment-ocr-failed",
        "augment-ocr-declined",
    ];
    for push in frozen_pushes() {
        let case = push["case"].as_str().unwrap();
        if !CARD_PUSHES.contains(&push["push"]["trigger"].as_str().unwrap()) {
            continue;
        }
        assert_eq!(
            old.iter().any(|e| e["case"] == case),
            !without_event.contains(&case),
            "{case}"
        );
    }
}

/// 冻结的推送里 ADR 068 表的 11 条都有样例（8b-1、8b-2 拿它当期望值）。
#[test]
fn the_frozen_pushes_cover_every_old_push() {
    let all = frozen_pushes();
    let triggers: std::collections::BTreeSet<&str> = all
        .iter()
        .map(|e| e["push"]["trigger"].as_str().unwrap())
        .collect();
    assert_eq!(triggers, EVERY_PUSH.into_iter().collect());
}

/// 第 8b-2 期：卡片的页面按 `{kind, key}` 用 `lol.card` 取到的数据，和以前推送的卡片数据一模一样（旧页面照它画，所以新地址的卡片
/// 和以前看起来一样）：开局战绩（“这局”页面数据）、这局总结（单局详情 + 刚结束 + 插件挑的那句）、今天的状态、选英雄（插件算好
/// 留着的）。海克斯三选一的卡片数据由自动化照事件原样放（外壳的回放查）。
#[test]
fn the_card_data_matches_the_frozen_pushes() {
    let pushes = frozen_pushes();
    let old = |case: &str| -> Value {
        pushes
            .iter()
            .find(|p| p["case"] == case)
            .unwrap_or_else(|| panic!("{case}"))["push"]["card"]["data"]
            .clone()
    };
    let round = |v: Value| -> Value { serde_json::from_str(&v.to_string()).unwrap() };
    for (case, view) in openings() {
        assert_eq!(round(ac::opening_page(&view)), old(case), "{case}");
    }
    for (case, game_id, page, me, last) in summaries() {
        let cheer = auto_cards::pick_cheer(&page, me, game_id, last).map(|l| l.page());
        assert_eq!(
            round(auto_cards::summary_page(page, cheer)),
            old(case),
            "{case}"
        );
    }
    for (case, list) in todays() {
        let data = auto_cards::today_card_data(&list, "2026-11-26", ac::utc, None).unwrap();
        assert_eq!(round(data), old(case), "{case}");
    }
    for (case, _, _, _, panel, _) in champ_selects() {
        assert_eq!(round(panel), old(case), "{case}");
    }
}
