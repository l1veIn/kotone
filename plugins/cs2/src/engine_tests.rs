//! 引擎的判定：按时间线喂合成的 POST（照 Valve GSI 文档的字段），看阶段、事件、状态表。
//!
//! 第 4 步 7a（ADR 068）：以前这里还看推送（下包倒数的卡片、还剩 10 秒、赛点、半场、比赛结束）和游戏中心的认领 / 阶段。推送
//! 拆成了事件 + 自带的自动化：卡片的数据现在在事件（`bomb`、`match`）和状态表（`bomb`）里，这里照旧逐条查；卡片、一行字、她说的
//! 话由外壳的回放测试（`apps/desktop/src-tauri/src/automation/cs2_tests.rs`）拿同样的时间线跑自带的自动化逐字比。游戏中心
//! （ADR 069 第 4 期删了）的阶段改成查状态表的 `phase` / `connected`。

use super::*;
use crate::gsi::parse;
use serde_json::json;

const ALL_EVENTS: [&str; 10] = [
    EV_ROUND_STARTED,
    EV_ROUND_ENDED,
    EV_BOMB_PLANTED,
    EV_BOMB_DEFUSED,
    EV_BOMB_EXPLODED,
    EV_HALFTIME,
    EV_MATCH_POINT,
    EV_MATCH_ENDED,
    EV_MY_DEATH,
    EV_MATCH_STARTED,
];

const ME: &str = "76561190000000001";
const MATE: &str = "76561190000000002";

/// 一份合成的 POST。
#[derive(Clone)]
struct P {
    map: Option<&'static str>,
    mode: &'static str,
    phase: &'static str,
    round: &'static str,
    bomb: &'static str,
    win: &'static str,
    ct: i64,
    t: i64,
    team: &'static str,
    player: &'static str,
    health: i64,
    stats: (i64, i64, i64, i64),
    wins: Vec<(u32, &'static str)>,
    countdown: Option<(&'static str, f64)>,
}

impl Default for P {
    fn default() -> Self {
        Self {
            map: Some("de_mirage"),
            mode: "competitive",
            phase: "live",
            round: "freezetime",
            bomb: "",
            win: "",
            ct: 0,
            t: 0,
            team: "T",
            player: ME,
            health: 100,
            stats: (0, 0, 0, 0),
            wins: Vec::new(),
            countdown: None,
        }
    }
}

impl P {
    fn json(&self) -> Value {
        let mut v = json!({
            "provider": {"name": "Counter-Strike 2", "appid": 730, "steamid": ME, "timestamp": 1},
            "player": {
                "steamid": self.player, "team": self.team, "activity": "playing",
                "state": {"health": self.health, "armor": 100, "helmet": true, "money": 4000, "round_kills": 0, "round_killhs": 0, "equip_value": 4000},
                "match_stats": {"kills": self.stats.0, "deaths": self.stats.1, "assists": self.stats.2, "mvps": self.stats.3, "score": 10},
            },
            "auth": {"token": "x"},
        });
        if let Some(name) = self.map {
            let wins: Map<String, Value> = self
                .wins
                .iter()
                .map(|(n, r)| (n.to_string(), json!(r)))
                .collect();
            v["map"] = json!({"name": name, "mode": self.mode, "phase": self.phase,
                "team_ct": {"score": self.ct}, "team_t": {"score": self.t}, "round_wins": wins});
            let mut round = json!({"phase": self.round});
            if !self.bomb.is_empty() {
                round["bomb"] = json!(self.bomb);
            }
            if !self.win.is_empty() {
                round["win_team"] = json!(self.win);
            }
            v["round"] = round;
        }
        if let Some((phase, left)) = self.countdown {
            v["phase_countdowns"] = json!({"phase": phase, "phase_ends_in": format!("{left}")});
        }
        v
    }
}

fn feed(e: &mut Engine, p: &P, at: u64) -> Vec<Event> {
    e.feed(parse(&p.json()), at)
}

fn events(actions: &[Event]) -> Vec<(&'static str, Map<String, Value>)> {
    actions.iter().map(|e| (e.kind, e.data.clone())).collect()
}

fn kinds(actions: &[Event]) -> Vec<&'static str> {
    events(actions).into_iter().map(|(k, _)| k).collect()
}

/// 状态表里的这颗包（下包倒数卡片的数据）。
fn bomb(e: &Engine) -> Value {
    e.state().get("bomb").cloned().unwrap_or(Value::Null)
}

fn phase(e: &Engine) -> Value {
    e.state().get("phase").cloned().unwrap_or(Value::Null)
}

/// 以前查游戏中心的认领和阶段（菜单 / 选英雄 / 对局中 / 结算）和 attrs（`cs2.map`……）；游戏中心 ADR 069 第 4 期删了，第 4 步
/// 7a 起查状态表：第一份就算连上了，阶段照游戏报的 `map.phase`（主菜单是 `menu`），给她的名字是 CS2 的说法；地图、比分在表里。
#[test]
fn phases_follow_the_map_phase_and_the_first_post_connects() {
    let mut e = Engine::default();
    assert_eq!(
        e.state(),
        obj(json!({"connected": false})),
        "没连上时只有这一项"
    );
    let menu = P {
        map: None,
        ..P::default()
    };
    feed(&mut e, &menu, 1_000);
    assert_eq!(e.state()["connected"], true);
    assert_eq!(phase(&e), "menu");
    assert!(e.live());
    assert!(e.state().get("map").is_none(), "主菜单里没有这一局");
    feed(
        &mut e,
        &P {
            phase: "warmup",
            round: "warmup",
            ..P::default()
        },
        2_000,
    );
    assert_eq!(phase(&e), "warmup");
    assert_eq!(phase_label("warmup"), "热身");
    feed(&mut e, &P::default(), 3_000);
    assert_eq!(phase(&e), "live");
    feed(
        &mut e,
        &P {
            phase: "intermission",
            ..P::default()
        },
        4_000,
    );
    assert_eq!(phase(&e), "intermission", "半场换边");
    assert_eq!(phase_label("intermission"), "半场换边");
    feed(
        &mut e,
        &P {
            phase: "gameover",
            ..P::default()
        },
        5_000,
    );
    assert_eq!(phase(&e), "gameover");
    assert_eq!(phase_label("gameover"), "结算");
    let state = e.state();
    assert_eq!(state["map"], "de_mirage");
    assert_eq!(state["mapName"], "荒漠迷城");
    assert_eq!(state["mode"], "competitive");
    assert_eq!(state["roundPhase"], "freezetime");
}

#[test]
fn the_first_post_only_records_what_is_there() {
    // 连上时包已经下了、回合已经结束：不补发
    let mut e = Engine::default();
    let a = feed(
        &mut e,
        &P {
            round: "over",
            bomb: "planted",
            win: "T",
            ct: 3,
            t: 4,
            ..P::default()
        },
        1_000,
    );
    // 以前的事不补发；7a 审查加的“新的一张图”照样报一件（Kotone 这边从这里开始算这一张）
    assert_eq!(kinds(&a), [EV_MATCH_STARTED]);
    // 以前查“不推送”：现在下包倒数的卡片照 cs2.bomb_planted 放，没报这件事就没有卡片；状态表里也没有这颗包
    assert!(bomb(&e).is_null());
}

#[test]
fn plant_countdown_ten_seconds_then_explode() {
    let mut e = Engine::default();
    feed(&mut e, &P::default(), 0);
    let a = feed(
        &mut e,
        &P {
            round: "live",
            ..P::default()
        },
        15_000,
    );
    assert_eq!(kinds(&a), [EV_ROUND_STARTED]);
    assert_eq!(events(&a)[0].1["round"], 1);
    let planted = P {
        round: "live",
        bomb: "planted",
        ..P::default()
    };
    let a = feed(&mut e, &planted, 60_000);
    assert_eq!(kinds(&a), [EV_BOMB_PLANTED]);
    assert_eq!(events(&a)[0].1["seconds"], 40);
    // 以前的推送卡片（下包倒数）：数据在事件的 `bomb` 里，和状态表里的一样（卡片的地址、不给她留话、还剩 10 秒那一句在
    // 自带的自动化里，外壳的回放测试查）
    let card = events(&a)[0].1["bomb"].clone();
    assert_eq!(card["state"], "planted");
    assert_eq!(card["explodesAtMs"], 100_000);
    assert_eq!(card["plantedAtMs"], 60_000);
    assert_eq!(card["round"], 1);
    assert_eq!(card, bomb(&e));
    let key = card["matchId"].clone();

    // 同一份再来：什么都没有
    assert!(kinds(&feed(&mut e, &planted, 61_000)).is_empty());
    // 以前到点（还剩 10 秒）由引擎推一句：现在引擎到点什么都不做（自带的自动化照状态表自己到点说），没断就不算断
    assert!(!e.tick(90_000));
    assert_eq!(bomb(&e)["state"], "planted");

    // 炸了：事件 + 状态表里同一颗包原地更新（同一张图、同一回合：卡片原地更新）
    let a = feed(
        &mut e,
        &P {
            round: "live",
            bomb: "exploded",
            ..P::default()
        },
        100_100,
    );
    assert_eq!(kinds(&a), [EV_BOMB_EXPLODED]);
    assert_eq!(bomb(&e)["matchId"], key);
    assert_eq!(bomb(&e)["round"], 1);
    assert_eq!(bomb(&e)["state"], "exploded");
    assert_eq!(bomb(&e)["endedAtMs"], 100_100);
    // 回合结束：T 赢、怎么赢的是炸了
    let a = feed(
        &mut e,
        &P {
            round: "over",
            bomb: "exploded",
            win: "T",
            t: 1,
            ..P::default()
        },
        101_000,
    );
    let ev = events(&a);
    assert_eq!(ev[0].0, EV_ROUND_ENDED);
    assert_eq!(ev[0].1["winner"], "T");
    assert_eq!(ev[0].1["won"], true);
    assert_eq!(ev[0].1["reason"], "bomb");
    assert_eq!(
        (ev[0].1["myScore"].clone(), ev[0].1["enemyScore"].clone()),
        (json!(1), json!(0))
    );
    assert_eq!(bomb(&e)["state"], "exploded", "已经写了炸了，不再改");
    assert_eq!(bomb(&e)["endedAtMs"], 100_100);
}

#[test]
fn defused_updates_the_card_and_no_ten_seconds_after() {
    let mut e = Engine::default();
    feed(&mut e, &P::default(), 0);
    feed(
        &mut e,
        &P {
            round: "live",
            ..P::default()
        },
        1_000,
    );
    let planted = feed(
        &mut e,
        &P {
            round: "live",
            bomb: "planted",
            ..P::default()
        },
        10_000,
    );
    let key = events(&planted)[0].1["bomb"]["matchId"].clone();
    let a = feed(
        &mut e,
        &P {
            round: "over",
            bomb: "defused",
            win: "CT",
            ct: 1,
            wins: vec![(1, "ct_win_defuse")],
            ..P::default()
        },
        30_000,
    );
    assert_eq!(kinds(&a), [EV_BOMB_DEFUSED, EV_ROUND_ENDED]);
    assert_eq!(bomb(&e)["matchId"], key);
    assert_eq!(bomb(&e)["state"], "defused");
    let ended = &events(&a)[1].1;
    assert_eq!(ended["won"], false);
    assert_eq!(ended["reason"], "defuse");
    // 拆了就不说还剩十秒：自带的自动化看状态表里的包不是 planted 就不说（回放测试查）
    assert!(!e.tick(41_000));
    assert_eq!(bomb(&e)["state"], "defused");
}

#[test]
fn round_over_with_the_bomb_still_ticking_closes_the_card() {
    let mut e = Engine::default();
    feed(&mut e, &P::default(), 0);
    feed(
        &mut e,
        &P {
            round: "live",
            ..P::default()
        },
        1_000,
    );
    feed(
        &mut e,
        &P {
            round: "live",
            bomb: "planted",
            ..P::default()
        },
        10_000,
    );
    let a = feed(
        &mut e,
        &P {
            round: "over",
            bomb: "planted",
            win: "T",
            t: 1,
            ..P::default()
        },
        20_000,
    );
    assert_eq!(kinds(&a), [EV_ROUND_ENDED]);
    assert_eq!(bomb(&e)["state"], "over");
    assert_eq!(bomb(&e)["endedAtMs"], 20_000);
    assert!(!e.tick(41_000));
    assert_eq!(bomb(&e)["state"], "over");
}

#[test]
fn spectating_uses_the_games_countdown() {
    let mut e = Engine::default();
    feed(
        &mut e,
        &P {
            player: MATE,
            ..P::default()
        },
        0,
    );
    feed(
        &mut e,
        &P {
            player: MATE,
            round: "live",
            ..P::default()
        },
        1_000,
    );
    let a = feed(
        &mut e,
        &P {
            player: MATE,
            round: "live",
            bomb: "planted",
            countdown: Some(("bomb", 38.0)),
            ..P::default()
        },
        10_000,
    );
    assert_eq!(events(&a)[0].1["seconds"], 38);
    assert_eq!(events(&a)[0].1["bomb"]["explodesAtMs"], 48_000);
    assert_eq!(bomb(&e)["explodesAtMs"], 48_000);
}

/// 活着时下的包按 40 秒算；死了在观战、游戏给了倒数、差得多（超过 2 秒）：照游戏的改（以前再推一次同一张卡片，第 4 步 7a 起
/// 状态表里的 `explodesAtMs` 跟着改，自带的自动化照它改卡片、照它到点说）。差得不多不改。
#[test]
fn spectating_later_corrects_the_bomb_timer() {
    let mut e = Engine::default();
    feed(&mut e, &P::default(), 0);
    feed(
        &mut e,
        &P {
            round: "live",
            ..P::default()
        },
        1_000,
    );
    feed(
        &mut e,
        &P {
            round: "live",
            bomb: "planted",
            ..P::default()
        },
        10_000,
    );
    assert_eq!(bomb(&e)["explodesAtMs"], 50_000);
    // 差 1 秒：不改
    let a = feed(
        &mut e,
        &P {
            player: MATE,
            round: "live",
            bomb: "planted",
            countdown: Some(("bomb", 31.0)),
            ..P::default()
        },
        20_000,
    );
    assert_eq!(kinds(&a), [EV_MY_DEATH]);
    assert_eq!(bomb(&e)["explodesAtMs"], 50_000);
    // 差 5 秒：照游戏的
    let a = feed(
        &mut e,
        &P {
            player: MATE,
            round: "live",
            bomb: "planted",
            countdown: Some(("bomb", 20.0)),
            ..P::default()
        },
        25_000,
    );
    assert!(kinds(&a).is_empty(), "不是又下了一次包");
    assert_eq!(bomb(&e)["explodesAtMs"], 45_000);
    assert_eq!(bomb(&e)["plantedAtMs"], 10_000);
    assert_eq!(bomb(&e)["state"], "planted");
}

/// 一张竞技图：上半场 7 : 5，半场换边，下半场 12 : 5 我们赛点，对面追到 11 : 12，打完 13 : 11。
#[test]
fn halftime_match_point_and_match_end() {
    let mut e = Engine::default();
    let base = P {
        team: "CT",
        ..P::default()
    };
    feed(
        &mut e,
        &P {
            phase: "warmup",
            round: "warmup",
            ..base.clone()
        },
        0,
    );
    let mut at = 1_000;
    let mut ct = 0;
    let mut t = 0;
    let mut all = Vec::new();
    // 打一回合：冻结 → 开打 → 结束（winner 赢）
    let mut play = |e: &mut Engine,
                    winner: &'static str,
                    ct: &mut i64,
                    t: &mut i64,
                    team: &'static str,
                    phase: &'static str| {
        let mut out = Vec::new();
        let p = P {
            ct: *ct,
            t: *t,
            team,
            phase: "live",
            ..base.clone()
        };
        out.extend(feed(e, &p, at));
        at += 15_000;
        out.extend(feed(
            e,
            &P {
                round: "live",
                ..p.clone()
            },
            at,
        ));
        at += 60_000;
        if winner == "CT" {
            *ct += 1;
        } else {
            *t += 1;
        }
        out.extend(feed(
            e,
            &P {
                round: "over",
                win: winner,
                ct: *ct,
                t: *t,
                phase,
                ..p
            },
            at,
        ));
        at += 7_000;
        out
    };
    // 上半场：CT 7 : 5（我在 CT）
    for i in 0..12 {
        let w = if i < 7 { "CT" } else { "T" };
        all.extend(play(&mut e, w, &mut ct, &mut t, "CT", "live"));
    }
    assert_eq!((ct, t), (7, 5));
    // 半场：换边，我到 T，比分跟着队走（我这边是 T 的 7）
    let a = feed(
        &mut e,
        &P {
            phase: "intermission",
            round: "over",
            win: "T",
            ct: 7,
            t: 5,
            team: "CT",
            ..base.clone()
        },
        900_000,
    );
    let ev = events(&a);
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].0, EV_HALFTIME);
    assert_eq!(ev[0].1["myScore"], 7);
    // 以前的推送一行“半场 · 我们 7 : 5 对面”、她说“半场了，7 比 5”：自带的自动化“半场”照这几个数拼（回放测试逐字比）
    assert_eq!(ev[0].1["enemyScore"], 5);
    assert_eq!(
        (ev[0].1["ctScore"].clone(), ev[0].1["tScore"].clone()),
        (json!(7), json!(5))
    );
    // 换边以后：我在 T，T 是 7
    let (mut ct2, mut t2) = (5, 7);
    for i in 0..10 {
        let w = if i < 5 { "T" } else { "CT" };
        all.extend(play(&mut e, w, &mut ct2, &mut t2, "T", "live"));
    }
    assert_eq!((ct2, t2), (10, 12));
    let mp: Vec<_> = events(&all)
        .into_iter()
        .filter(|(k, _)| *k == EV_MATCH_POINT)
        .collect();
    assert_eq!(
        mp.len(),
        1,
        "12 : 5 我们到了赛点，之后连着几回合都是我们的赛点，只说一次"
    );
    assert_eq!(mp[0].1["team"], "T");
    assert_eq!(mp[0].1["ours"], true);
    // 以前的推送：她说“我们赛点了”、一行是好的颜色：自带的自动化“赛点”照 ours 和比分拼（回放测试逐字比）
    assert_eq!(mp[0].1["myScore"], 12);
    assert_eq!(mp[0].1["enemyScore"], 5);
    assert_eq!(mp[0].1["tScore"], 12);
    assert_eq!(mp[0].1["ctScore"], 5);
    // 对面追到 11 : 12：还是我们的赛点，不再说
    let a = play(&mut e, "CT", &mut ct2, &mut t2, "T", "live");
    assert!(!kinds(&a).contains(&EV_MATCH_POINT));
    // 最后一回合我们赢：13 : 11，结束
    let a = play(&mut e, "T", &mut ct2, &mut t2, "T", "gameover");
    let ev = events(&a);
    let ended = ev.iter().find(|(k, _)| *k == EV_MATCH_ENDED).unwrap();
    assert_eq!(ended.1["result"], "win");
    assert_eq!(ended.1["myScore"], 13);
    assert_eq!(ended.1["enemyScore"], 11);
    assert_eq!(ended.1["map"], "de_mirage");
    assert!(!kinds(&a).contains(&EV_MATCH_POINT), "结束那回合不说赛点");
    // 以前的推送卡片（比赛结束）：数据在事件的 `match` 里；给她的一句（“CS2 这张图打完了：荒漠迷城（竞技）我们 13 : 11 对面，
    // 赢了……”）由自带的自动化“比赛结束”照这些拼（回放测试逐字比）
    let data = &ended.1["match"];
    assert_eq!(data["over"], true);
    assert_eq!(data["rounds"].as_array().unwrap().len(), 24);
    assert_eq!(data["mapName"], "荒漠迷城");
    assert_eq!(data["modeName"], "竞技");
    assert_eq!(data["scoreText"], "我们 13 : 11 对面");
    assert_eq!(data["result"], "win");
    assert_eq!(data["matchId"], e.state()["matchId"]);
    // 结束以后再来一份 gameover：不重复
    let again = feed(
        &mut e,
        &P {
            phase: "gameover",
            round: "over",
            win: "T",
            ct: ct2,
            t: t2,
            team: "T",
            ..base.clone()
        },
        at + 1_000,
    );
    assert!(kinds(&again).is_empty());
    // 页面：没在打以后还能看到上一张
    let view = e.match_view(at + 2_000);
    assert_eq!(view["over"], true);
}

#[test]
fn the_same_input_gives_the_same_output() {
    let run = || {
        let mut e = Engine::default();
        let mut out = Vec::new();
        out.extend(feed(&mut e, &P::default(), 0));
        out.extend(feed(
            &mut e,
            &P {
                round: "live",
                ..P::default()
            },
            1_000,
        ));
        out.extend(feed(
            &mut e,
            &P {
                round: "live",
                bomb: "planted",
                ..P::default()
            },
            2_000,
        ));
        e.tick(32_000);
        (out, e.state())
    };
    assert_eq!(run(), run());
}

#[test]
fn my_death_is_reported_once_per_round() {
    let mut e = Engine::default();
    feed(&mut e, &P::default(), 0);
    feed(
        &mut e,
        &P {
            round: "live",
            ..P::default()
        },
        1_000,
    );
    // 死了马上换成在看队友（队友的数据不一样）
    let a = feed(
        &mut e,
        &P {
            round: "live",
            player: MATE,
            stats: (9, 1, 0, 2),
            ..P::default()
        },
        5_000,
    );
    assert_eq!(kinds(&a), [EV_MY_DEATH]);
    assert_eq!(events(&a)[0].1["round"], 1);
    // 队友的数据不算你的
    let view = e.match_view(6_000);
    assert_eq!(view["stats"]["kills"], 0);
    assert!(kinds(&feed(
        &mut e,
        &P {
            round: "live",
            player: MATE,
            ..P::default()
        },
        6_000
    ))
    .is_empty());
}

#[test]
fn no_match_point_in_modes_without_known_rules() {
    let mut e = Engine::default();
    let casual = P {
        mode: "casual",
        ct: 12,
        t: 10,
        ..P::default()
    };
    feed(&mut e, &casual, 0);
    feed(
        &mut e,
        &P {
            round: "live",
            ..casual.clone()
        },
        1_000,
    );
    let a = feed(
        &mut e,
        &P {
            round: "over",
            win: "CT",
            ct: 13,
            ..casual
        },
        2_000,
    );
    assert!(!kinds(&a).contains(&EV_MATCH_POINT));
}

/// 以前查交回游戏中心（阶段“没在跑 / 在跑”、交回过就不再交）；游戏中心删了，第 4 步 7a 起查断了以后状态表只剩“没连上”、
/// 这一局清掉，断过就不再算断。
#[test]
fn stale_data_disconnects() {
    let mut e = Engine::default();
    feed(&mut e, &P::default(), 0);
    assert!(!e.tick(STALE_MS));
    assert!(e.tick(STALE_MS + 1));
    assert!(!e.live());
    assert_eq!(e.state(), obj(json!({"connected": false})));
    assert!(!e.tick(STALE_MS + 2), "断过就不再算断");
    // 又收到了：连上
    feed(&mut e, &P::default(), 100_000);
    assert!(e.live());
    e.release();
    assert_eq!(e.state(), obj(json!({"connected": false})));
}

#[test]
fn a_new_map_starts_a_new_match() {
    let mut e = Engine::default();
    feed(&mut e, &P::default(), 0);
    feed(
        &mut e,
        &P {
            round: "live",
            ..P::default()
        },
        1_000,
    );
    let first = events(&feed(
        &mut e,
        &P {
            round: "live",
            bomb: "planted",
            ..P::default()
        },
        2_000,
    ))[0]
        .1["bomb"]["matchId"]
        .clone();
    feed(
        &mut e,
        &P {
            map: Some("de_inferno"),
            ..P::default()
        },
        3_000,
    );
    feed(
        &mut e,
        &P {
            map: Some("de_inferno"),
            round: "live",
            ..P::default()
        },
        4_000,
    );
    let second = events(&feed(
        &mut e,
        &P {
            map: Some("de_inferno"),
            round: "live",
            bomb: "planted",
            ..P::default()
        },
        5_000,
    ))[0]
        .1["bomb"]["matchId"]
        .clone();
    assert_ne!(first, second, "换了一张图，同样是第 1 回合，卡片也不一样");
}

/// 插件报的每种事都在清单里登记了，登记的每种都会报（照英雄联盟的 event_catalog_tests）。第 4 步 7a：清单换成插件标准的
/// `[[events]]`（`name`、`schema`），以前查 `data` 不空，现在查 Schema 里每个字段都有说明。
#[test]
fn every_event_is_registered_and_every_registered_event_happens() {
    let manifest = kotone_plugin::Manifest::from_toml(crate::MANIFEST).unwrap();
    let registered: HashSet<String> = manifest.events.iter().map(|e| e.name.clone()).collect();
    let ours: HashSet<String> = ALL_EVENTS.iter().map(|s| s.to_string()).collect();
    assert_eq!(registered, ours);
    // 每种事的字段都登记过、写了说明
    for spec in &manifest.events {
        assert!(spec.name.starts_with("cs2."));
        let props = spec.schema["properties"].as_object().unwrap();
        assert!(!props.is_empty(), "{}", spec.name);
        for (field, schema) in props {
            assert!(
                schema["description"]
                    .as_str()
                    .is_some_and(|d| !d.is_empty()),
                "{} 的 {field} 没写说明",
                spec.name
            );
        }
    }
}

/// 以前查每条推送都在清单里、样子是清单声明过的（推送第 4 步 7a 删了）：现在查一局里报的每件事都合清单里的 Schema、每一刻的
/// 状态都合 `[state]` 的 Schema（宿主照它们查，不合的丢掉）。
#[test]
fn events_and_state_match_the_manifest_schemas() {
    let manifest = kotone_plugin::Manifest::from_toml(crate::MANIFEST).unwrap();
    let state_schema = manifest.state.as_ref().unwrap().schema.clone();
    let mut e = Engine::default();
    let mut seen: HashSet<&'static str> = HashSet::new();
    let mut check = |e: &Engine, events: Vec<Event>| {
        for ev in events {
            let spec = manifest.event(ev.kind).expect("清单里有");
            kotone_plugin::json_schema::validate(&spec.schema, &Value::Object(ev.data.clone()))
                .unwrap_or_else(|why| panic!("{}：{why}（{:?}）", ev.kind, ev.data));
            seen.insert(ev.kind);
        }
        kotone_plugin::json_schema::validate(&state_schema, &Value::Object(e.state()))
            .unwrap_or_else(|why| panic!("状态：{why}（{:?}）", e.state()));
    };
    let a = feed(
        &mut e,
        &P {
            team: "CT",
            ..P::default()
        },
        0,
    );
    check(&e, a);
    let mut at = 1_000;
    let (mut ct, mut t) = (0, 0);
    for i in 0..24 {
        let w = if i % 2 == 0 { "CT" } else { "T" };
        let phase = if i == 23 { "gameover" } else { "live" };
        let base = P {
            team: "CT",
            ct,
            t,
            ..P::default()
        };
        let a = feed(
            &mut e,
            &P {
                round: "live",
                ..base.clone()
            },
            at,
        );
        check(&e, a);
        at += 1_000;
        if i == 3 {
            let a = feed(
                &mut e,
                &P {
                    round: "live",
                    bomb: "planted",
                    ..base.clone()
                },
                at,
            );
            check(&e, a);
            at += 1_000;
            let a = feed(
                &mut e,
                &P {
                    round: "live",
                    bomb: "defused",
                    ..base.clone()
                },
                at,
            );
            check(&e, a);
            at += 1_000;
        }
        if i == 5 {
            let a = feed(
                &mut e,
                &P {
                    round: "live",
                    health: 0,
                    ..base.clone()
                },
                at,
            );
            check(&e, a);
            at += 1_000;
        }
        if w == "CT" {
            ct += 1
        } else {
            t += 1
        }
        let a = feed(
            &mut e,
            &P {
                round: "over",
                win: w,
                ct,
                t,
                phase,
                ..base.clone()
            },
            at,
        );
        check(&e, a);
        at += 1_000;
        if i == 11 {
            let a = feed(
                &mut e,
                &P {
                    phase: "intermission",
                    round: "over",
                    ct,
                    t,
                    team: "CT",
                    ..P::default()
                },
                at,
            );
            check(&e, a);
            at += 1_000;
        }
    }
    // 炸了的一回合（另一张图）
    let mut e2 = Engine::default();
    feed(&mut e2, &P::default(), 0);
    feed(
        &mut e2,
        &P {
            round: "live",
            ..P::default()
        },
        1_000,
    );
    feed(
        &mut e2,
        &P {
            round: "live",
            bomb: "planted",
            ..P::default()
        },
        2_000,
    );
    let a = feed(
        &mut e2,
        &P {
            round: "live",
            bomb: "exploded",
            ..P::default()
        },
        42_000,
    );
    check(&e2, a);
    // 赛点：竞技 12 : x
    let mut e3 = Engine::default();
    let base = P {
        ct: 11,
        t: 3,
        ..P::default()
    };
    feed(&mut e3, &base, 0);
    feed(
        &mut e3,
        &P {
            round: "live",
            ..base.clone()
        },
        1_000,
    );
    let a = feed(
        &mut e3,
        &P {
            round: "over",
            win: "CT",
            ct: 12,
            ..base
        },
        2_000,
    );
    check(&e3, a);
    let all: HashSet<&'static str> = ALL_EVENTS.iter().copied().collect();
    assert_eq!(seen, all, "一局里每种事都报到了");
}

/// 7a 审查：新的一张图报 `cs2.match_started`（清单里声明 `starts_match`，“每局一次”、每局叫她的次数照它清零）：带这张图的编号
/// 和插件这次运行收到的第几张图；同一张图里不再报；换了地图、打完又开始都是新的一张（第几张加一）。半场、赛点也带上编号和第几张
/// （自带的自动化照它在每张图之间轮着换说法）。
#[test]
fn a_new_map_starts_a_match() {
    let mut e = Engine::default();
    let a = feed(
        &mut e,
        &P {
            team: "CT",
            ..P::default()
        },
        1_000,
    );
    let first = events(&a);
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, EV_MATCH_STARTED);
    let first_id = first[0].1["matchId"].clone();
    assert_eq!(first_id, e.state()["matchId"]);
    assert_eq!(first[0].1["matchNumber"], 1);
    assert_eq!(first[0].1["ctScore"], 0);
    // 同一张图：不再报
    let a = feed(
        &mut e,
        &P {
            team: "CT",
            round: "live",
            ..P::default()
        },
        2_000,
    );
    assert!(!kinds(&a).contains(&EV_MATCH_STARTED));
    // 半场：带编号和第几张
    let a = feed(
        &mut e,
        &P {
            team: "CT",
            phase: "intermission",
            ct: 7,
            t: 5,
            ..P::default()
        },
        3_000,
    );
    let half = events(&a);
    let (_, data) = half.iter().find(|(k, _)| *k == EV_HALFTIME).unwrap();
    assert_eq!(data["matchId"], first_id);
    assert_eq!(data["matchNumber"], 1);
    // 换了一张图：新的一张，第 2 张
    let a = feed(
        &mut e,
        &P {
            map: Some("de_inferno"),
            team: "CT",
            ..P::default()
        },
        4_000,
    );
    let next = events(&a);
    assert_eq!(next[0].0, EV_MATCH_STARTED);
    assert_eq!(next[0].1["matchNumber"], 2);
    assert_eq!(next[0].1["map"], "de_inferno");
    assert_ne!(next[0].1["matchId"], first_id);
}
