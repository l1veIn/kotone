//! 对局中的事（等级、装备、技能转好、资源快刷、对面阵亡、阵亡）：每条都当成“前后两份局内数据 → 报什么事”的纯函数测。
//!
//! - 海斗：2026-11-26 录的一整把（`target/lol-probe/20261126-mayhem-midgame`，56 份，每 20 秒一份，1 级到 18 级），
//!   压成 `testdata/mayhem-20261126.json`（名字换成编的，装备的总价从客户端的 `items.json` 抄的）。
//! - 峡谷：拼的（录的那把是海斗，没有分路和峡谷资源）。
//!
//! ADR 068 第 8b-1 期：对局中的六条推送删了（说法归插件自带的自动化 `automations/*.luau`）。这里以前断言推送的说法、一行字、
//! 颜色、合并、多要紧的地方，换成断言同一份输入报的事件（谁、什么、几级、几点、几个）；说法本身由外壳的
//! `automation/lol_tests.rs` 照冻结的事件（`tests/fixtures/068-events-8b.json`，这些样例同一批输入）喂自带的自动化，和
//! 8a 冻结的推送（`068-pushes-before.json`）逐字比。

use std::collections::HashMap;

use serde_json::{json, Map, Value};

pub(crate) use super::testdata::{data, frames, rift, rift_player};
use super::*;
use crate::client::events::{base_item, GRIEVOUS, KEY_ITEMS, LEVEL_MARKS, LONG_ULTS, SHORT_ITEMS};
use crate::client::live::parse_all_game_data;

/// 一整局一份一份地看：每一份报了什么（游戏时间）。
fn run(games: &[LiveGame], data: Option<&GameData>, spells: &[SpellUse]) -> Vec<(f64, Out)> {
    let mut alerts = Alerts::default();
    games
        .iter()
        .map(|g| (g.time, alerts.step(9100001, None, g, data, spells)))
        .collect()
}

/// 某一种事件：（那一份的游戏时间，数据）。
fn events_of<'a>(outs: &'a [(f64, Out)], kind: &str) -> Vec<(f64, &'a Map<String, Value>)> {
    outs.iter()
        .flat_map(|(t, o)| o.events.iter().map(move |e| (*t, e)))
        .filter(|(_, e)| e.0 == kind)
        .map(|(t, e)| (t, &e.1))
        .collect()
}

fn kinds_in<'a>(out: &'a Out, kind: &str) -> Vec<&'a Map<String, Value>> {
    out.events
        .iter()
        .filter(|e| e.0 == kind)
        .map(|e| &e.1)
        .collect()
}

/// 说的时候怎么叫这个人（和自带的自动化一样）：有外号的用外号，否则用英雄。
fn who(e: &Map<String, Value>) -> String {
    match e["championNickname"].as_str().unwrap_or("") {
        "" => e["champion"].as_str().unwrap().to_string(),
        nick => nick.to_string(),
    }
}

/// 一件装备事件说的是什么（和自带的自动化“出成装了”一样）：重伤说“重伤”；有玩家的叫法用叫法，没有用装备的名字。
fn what(e: &Map<String, Value>) -> String {
    if e["kind"] == "grievous" {
        return "重伤".into();
    }
    match (
        e["itemShort"].as_str().unwrap_or(""),
        e["item"].as_str().unwrap_or("").trim(),
    ) {
        ("", "") => "成装".into(),
        ("", item) => item.to_string(),
        (short, _) => short.to_string(),
    }
}

/// 说出来的那几件（自带的自动化照这个规矩）：对面的、关键装备、重伤；队友和你自己别的成装只显示一行。
fn voiced(e: &Map<String, Value>) -> bool {
    e["team"] == "enemy" || e["kind"] != "completed"
}

/// 一件关键等级：（英文 id，几级，ult / power）。
type Spike = (String, i64, String);

/// 关键等级的那几件（`spike` 不空）：（英文 id，几级，ult / power）。
fn spikes_in(out: &Out) -> Vec<Spike> {
    kinds_in(out, "lol.level")
        .into_iter()
        .filter(|e| e["spike"] != "")
        .map(|e| {
            (
                e["alias"].as_str().unwrap().to_string(),
                e["level"].as_i64().unwrap(),
                e["spike"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

/// 等级、装备事件（`lol.level`、`lol.item`）：照录的一整把海斗。自己、对面每升一级都报（佛耶戈附身换了英雄也还是“我”；
/// ADR 068 第 8a 期审查后对面每级都报，`levelMark` 标出 6、11、16 级——第 8a 期以前的范围）；队友只报到了关键等级的（`spike`）；
/// 装备是以前推送“出成装了”的那个判断（第 8a 期：双方的成装、关键装备、第一次有重伤，`kind`；`completed` 标出成装——旧的范围是
/// 成装且对面或自己），同一个人同一件只报一次；第一份只记下样子。同一份的事件 `frame` 一样。
#[test]
fn level_and_item_events_over_a_whole_mayhem_game() {
    let data = data();
    let games = frames(None);
    assert_eq!(games.len(), 56);
    let outs = run(&games, Some(&data), &[]);
    assert!(outs[0].1.events.is_empty(), "第一份只记下样子");
    let events: Vec<&(&str, Map<String, Value>, f64)> =
        outs.iter().flat_map(|(_, o)| o.events.iter()).collect();
    let levels: Vec<_> = events.iter().filter(|e| e.0 == "lol.level").collect();
    let items: Vec<_> = events.iter().filter(|e| e.0 == "lol.item").collect();
    // 我：1 级 → 18 级，每次升级一条（20 秒一份，一次可能升好几级：每次一条，带现在的等级）
    let mine: Vec<i64> = levels
        .iter()
        .filter(|e| e.1["me"] == true)
        .map(|e| e.1["level"].as_i64().unwrap())
        .collect();
    assert!(mine.windows(2).all(|w| w[0] < w[1]), "{mine:?}");
    assert_eq!(*mine.last().unwrap(), 18);
    assert!(levels
        .iter()
        .filter(|e| e.1["me"] == true)
        .all(|e| e.1["team"] == "ally"));
    // 对面：每次升级一条（审查后），和录的数据里对面升级的次数一样；旧的范围（levelMark）是 5 个人 × 3 次
    let all_theirs: Vec<_> = levels.iter().filter(|e| e.1["team"] == "enemy").collect();
    let ups = games
        .windows(2)
        .flat_map(|w| {
            let enemy = w[1].my_team() != "";
            w[1].players.iter().filter(move |p| {
                enemy
                    && p.team != w[1].my_team()
                    && w[0]
                        .players
                        .iter()
                        .find(|q| q.key() == p.key())
                        .is_some_and(|q| p.level > q.level)
            })
        })
        .count();
    assert_eq!(all_theirs.len(), ups);
    assert!(ups > 15, "{ups}");
    let theirs: Vec<_> = all_theirs
        .iter()
        .filter(|e| e.1["levelMark"] == true)
        .collect();
    assert_eq!(theirs.len(), 15, "{theirs:?}");
    assert!(all_theirs
        .iter()
        .filter(|e| e.1["levelMark"] == false)
        .all(|e| !LEVEL_MARKS.contains(&e.1["level"].as_i64().unwrap())));
    // 队友（第 8a 期）：只报到了关键等级的（寒冰、卡牌 6 级，远距离大招），一人一次
    let allies: Vec<_> = levels
        .iter()
        .filter(|e| e.1["team"] == "ally" && e.1["me"] == false)
        .collect();
    assert!(allies.iter().all(|e| e.1["spike"] == "ult"), "{allies:?}");
    let mut ally_names: Vec<&str> = allies
        .iter()
        .map(|e| e.1["alias"].as_str().unwrap())
        .collect();
    ally_names.sort();
    assert_eq!(ally_names, ["Ashe", "TwistedFate"]);
    let taliyah: Vec<i64> = theirs
        .iter()
        .filter(|e| e.1["champion"] == "塔莉垭")
        .map(|e| e.1["level"].as_i64().unwrap())
        .collect();
    assert_eq!(taliyah.len(), 3);
    assert!(taliyah[0] >= 6 && taliyah[0] < 11, "{taliyah:?}");
    // 装备（第 8a 期）：成装（总价 2000 以上、不再合成别的）、关键装备、第一次有重伤，双方都报；维克托的中娅沙漏在里面；
    // 同一个人同一件只一次
    assert!(!items.is_empty());
    for e in &items {
        let id = e.1["itemId"].as_i64().unwrap();
        match e.1["kind"].as_str().unwrap() {
            "completed" => assert!(crate::client::events::completed(id, Some(&data)), "{e:?}"),
            "key" => assert!(KEY_ITEMS.iter().any(|(k, _)| *k == base_item(id)), "{e:?}"),
            "grievous" => assert!(GRIEVOUS.contains(&base_item(id)), "{e:?}"),
            other => panic!("{other}"),
        }
        assert!(!e.1["item"].as_str().unwrap().is_empty());
    }
    assert!(
        items
            .iter()
            .any(|e| e.1["team"] == "ally" && e.1["me"] == false),
        "队友的也报"
    );
    assert_eq!(
        items.iter().filter(|e| e.1["kind"] == "grievous").count(),
        2,
        "岩雀、蕾欧娜第一次有重伤（和推送一样）"
    );
    // 旧的范围（第 8a 期以前的 lol.item：对面和自己的成装，同一个人同一件一次）照 `completed` 筛出来一样——只差一处：佛耶戈
    // 附身时身上是被附身那个人的装备，以前当成他新出的报（录的这把里有），第 8a 期起和推送一样不算（下面照这一条比）
    let old_items: Vec<(String, i64)> = {
        let mut said = std::collections::HashSet::new();
        let mut out = Vec::new();
        let first: HashMap<String, String> = games
            .iter()
            .rev()
            .flat_map(|g| g.players.iter().map(|p| (p.key(), p.alias.clone())))
            .collect();
        for w in games.windows(2) {
            let roster = Roster::of(&w[0]);
            let changes = crate::client::events::changes(&roster, &w[1]);
            let me = w[1].me().map(|p| p.key());
            for b in &changes.items {
                let p = b.player;
                let mine = me.as_deref() == Some(p.key().as_str());
                let enemy = p.team != w[1].my_team();
                let possessing = first.get(&p.key()) != Some(&p.alias);
                if (mine || enemy)
                    && !possessing
                    && crate::client::events::completed(b.item.id, Some(&data))
                    && said.insert(format!("{}:{}", p.key(), b.item.id))
                {
                    out.push((p.alias.clone(), b.item.id));
                }
            }
        }
        out
    };
    let new_old_range: Vec<(String, i64)> = items
        .iter()
        .filter(|e| e.1["completed"] == true && (e.1["me"] == true || e.1["team"] == "enemy"))
        .map(|e| {
            (
                e.1["alias"].as_str().unwrap().to_string(),
                e.1["itemId"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(new_old_range, old_items, "旧的范围照 completed 筛得出来");
    // 同一份的事件 frame 一样（游戏时间取整）。8a 这里还查“有装备事件的那一份正好有一条‘出成装了’推送、有关键等级的那一份正好
    // 有一条‘关键等级’推送”：8b-1 推送删了，同一帧的对照换到外壳的 `automation/lol_tests.rs`（事件喂自带的自动化，和冻结的推送比）
    for (t, o) in &outs {
        for e in o.events.iter().filter(|e| e.1.contains_key("frame")) {
            assert_eq!(e.1["frame"], (*t).round() as i64, "{e:?}");
        }
    }
    assert!(items
        .iter()
        .any(|e| e.1["champion"] == "维克托" && e.1["itemId"] == 3157));
    let mut seen = std::collections::HashSet::new();
    for e in &items {
        assert!(
            seen.insert((
                e.1["champion"].to_string(),
                e.1["me"].clone(),
                e.1["itemId"].clone()
            )),
            "重复：{e:?}"
        );
    }
    // 别人的名字不进事件的数据
    let text = format!("{events:?}");
    assert!(!text.contains("玩家") && !text.contains("对手"), "{text}");
    // 数据的字段都在清单里登记过
    for (kind, data, _) in events.iter().map(|e| (e.0, &e.1, e.2)) {
        let spec = crate::event_spec(kind).unwrap();
        for field in data.keys() {
            assert!(spec.data.contains_key(field), "{kind}.{field}");
        }
    }
    // 没读到客户端的装备资料：只报关键装备和重伤，不因换格提醒扩大事件范围。
    let bare = run(&games, None, &[]);
    let bare_items: Vec<(i64, String)> = bare
        .iter()
        .flat_map(|(_, o)| o.events.iter())
        .filter(|e| e.0 == "lol.item")
        .map(|e| {
            (
                e.1["itemId"].as_i64().unwrap(),
                e.1["kind"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(!bare_items.is_empty());
    assert!(bare_items.iter().all(|(id, kind)| kind == "grievous"
        || crate::client::events::KEY_ITEM_IDS.contains(&base_item(*id))));
}

/// 那一把海斗里报的事（以前的推送“关键等级”“出成装了”“对面阵亡”“你阵亡时”照它们说，说法由外壳的 `lol_tests.rs` 逐字比）：
/// 双方到 6 级的关键英雄和你自己——岩雀、我和卡牌同一份到 6 级，寒冰下一份；出成装了（2026-11-28 改）：对面每件成装都说
/// （用事件的简称：帽子、大米、血手……，没有叫法的用客户端里的名字），维克托的中娅、岩雀（湮灭宝珠）和蕾欧娜（棘刺背心）
/// 第一次有了重伤也说；队友和你自己的成装只显示一行；佛耶戈（我）附身时身上的是别人的装备，不算你出的；没有峡谷资源；对面同时
/// 死 3 个的时候很多，但还要 30 秒以上才复活的刚到 3 个只有 17 分钟那一次（以前的规矩“同时死了 3 个、45 秒一次”在这把里说了
/// 9 次）；我每次阵亡报一件 `lol.my_death`：这局的编号、第几次，对面每个人按装备总价排、上次以后新出的标出来。
#[test]
fn alerts_over_a_whole_mayhem_game() {
    let data = data();
    let games = frames(None);
    let outs = run(&games, Some(&data), &[]);
    // 关键等级：两份（同一份里的几个人以前并成一条推送，现在一人一件）
    let ups: Vec<(f64, Vec<Spike>)> = outs
        .iter()
        .map(|(t, o)| (*t, spikes_in(o)))
        .filter(|(_, s)| !s.is_empty())
        .collect();
    assert_eq!(
        ups.len(),
        2,
        "岩雀、我和卡牌同一份到 6 级，寒冰下一份到 6 级：{ups:?}"
    );
    assert!((200.0..=210.0).contains(&ups[0].0));
    let (_, first) = &outs.iter().find(|(t, _)| *t == ups[0].0).unwrap();
    let firsts: Vec<(String, bool, String)> = kinds_in(first, "lol.level")
        .into_iter()
        .filter(|e| e["spike"] != "")
        .map(|e| {
            (
                who(e),
                e["me"] == true,
                e["team"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(
        firsts.contains(&("岩雀".into(), false, "enemy".into())),
        "{firsts:?}"
    );
    assert!(firsts.iter().any(|f| f.1), "{firsts:?}");
    assert!(
        firsts.contains(&("卡牌".into(), false, "ally".into())),
        "{firsts:?}"
    );
    assert_eq!(firsts.len(), 3);
    assert_eq!(ups[1].1, [("Ashe".to_string(), 6, "ult".to_string())]);
    // 出成装了：每一份里对面说出来的那几件，第一件和还有几件。
    let mut said = Vec::new();
    for (_, o) in &outs {
        let heard: Vec<&Map<String, Value>> = kinds_in(o, "lol.item")
            .into_iter()
            .filter(|e| voiced(e) && e["team"] == "enemy")
            .collect();
        if let Some(e) = heard.first() {
            let more = match heard.len() {
                1 => String::new(),
                n => format!("，还有 {} 件", n - 1),
            };
            said.push(format!("对面{}出了{}{more}", who(e), what(e)));
        }
    }
    assert_eq!(
        said,
        [
            "对面洛克出了风暴狂涌",
            "对面蕾欧娜出了心之钢",
            "对面安蓓萨出了无穷饥渴，还有 1 件",
            "对面维克托出了黯炎火炬",
            "对面洛克出了影焰，还有 1 件",
            "对面安蓓萨出了死亡之舞",
            "对面岩雀出了炽天使之拥",
            "对面维克托出了中娅",
            "对面岩雀出了重伤",
            "对面蕾欧娜出了贾修",
            "对面安蓓萨出了狂妄",
            "对面洛克出了虚空",
            "对面蕾欧娜出了重伤",
            "对面安蓓萨出了大米",
            "对面蕾欧娜出了兰顿，还有 1 件",
            "对面岩雀出了影焰",
            "对面洛克出了帽子",
            "对面维克托出了帽子",
            "对面安蓓萨出了血手，还有 2 件",
        ],
        "只说对面的（这把我方没出关键装备）"
    );
    let items = events_of(&outs, "lol.item");
    assert!(
        items
            .iter()
            .filter(|(_, e)| e["team"] == "ally")
            .all(|(_, e)| !voiced(e)),
        "这把我方没出关键装备"
    );
    // 队友和你自己的成装：只显示一行，不出声
    let quiet: Vec<String> = items
        .iter()
        .filter(|(_, e)| !voiced(e))
        .map(|(_, e)| {
            let name = if e["me"] == true {
                "你".to_string()
            } else {
                format!("我方{}", who(e))
            };
            format!("{name}出了{}", what(e))
        })
        .collect();
    for line in [
        "我方易出了破败",
        "你出了收集者",
        "你出了大米",
        "我方卡牌出了帽子",
    ] {
        assert!(quiet.iter().any(|l| l == line), "{line}：{quiet:?}");
    }
    // 同一份里两边都有：对面洛克的帽子、我方卡牌的兰德里（以前一行“对面洛克 帽子 / 我方卡牌 兰德里”，只说对面那件）
    assert!(outs.iter().any(|(_, o)| {
        let got: Vec<(String, String, bool)> = kinds_in(o, "lol.item")
            .into_iter()
            .map(|e| (who(e), what(e), voiced(e)))
            .collect();
        got.contains(&("洛克".into(), "帽子".into(), true))
            && got.contains(&("卡牌".into(), "兰德里".into(), false))
    }));
    // 佛耶戈（我）附身成蕾欧娜、安蓓萨时身上是她们的装备：不算你出的（蕾欧娜的心之钢；安蓓萨的死亡之舞、无穷饥渴不在同一份
    // 里算成你出的——以前一行“你 死亡之舞 / 你 无穷饥渴”）
    let mine: Vec<String> = items
        .iter()
        .filter(|(_, e)| e["me"] == true)
        .map(|(_, e)| what(e))
        .collect();
    assert!(!mine.iter().any(|m| m == "心之钢"), "{mine:?}");
    assert!(outs.iter().all(|(_, o)| {
        let mine: Vec<String> = kinds_in(o, "lol.item")
            .into_iter()
            .filter(|e| e["me"] == true)
            .map(what)
            .collect();
        mine != ["死亡之舞", "无穷饥渴"]
    }));
    assert!(
        events_of(&outs, "lol.objective_soon").is_empty(),
        "海斗没有峡谷资源"
    );
    assert!(events_of(&outs, "lol.spell_ready").is_empty());
    // 对面阵亡：还要 30 秒以上才复活的刚到 3 个（上一份不到）只有一次
    let crossed: Vec<(f64, &Map<String, Value>)> = events_of(&outs, "lol.enemies_down")
        .into_iter()
        .filter(|(_, e)| {
            e["longCount"].as_i64().unwrap() >= 3 && e["previousLongCount"].as_i64().unwrap() < 3
        })
        .collect();
    assert_eq!(crossed.len(), 1, "{crossed:?}");
    assert!((1020.0..1040.0).contains(&crossed[0].0), "{}", crossed[0].0);
    assert_eq!(
        (
            crossed[0].1["longCount"].clone(),
            crossed[0].1["soonestLongRespawnSeconds"].clone()
        ),
        (json!(3), json!(32)),
        "对面死了 3 个，最快 32 秒复活"
    );
    // 照以前的规矩（死着的都算），这把里同时死 3 个以上的有 25 份
    let crowded = games
        .iter()
        .filter(|g| g.enemies().filter(|p| p.dead).count() >= 3)
        .count();
    assert_eq!(crowded, 25);
    // 阵亡：一局一张卡片（自带的自动化照这局的编号放），第几次一次一次加。以前第二次起推送带 `alert`（悬浮窗再弹一次）：
    // 程序放的卡片没有这一项（8b-1 报告“和以前不一样”）
    let deaths = events_of(&outs, "lol.my_death");
    assert!(deaths.len() >= 10, "{}", deaths.len());
    assert!(deaths.iter().all(|(_, e)| e["gameId"] == 9100001));
    let counts: Vec<i64> = deaths
        .iter()
        .map(|(_, e)| e["deathCount"].as_i64().unwrap())
        .collect();
    assert_eq!(counts, (1..=deaths.len() as i64).collect::<Vec<_>>());
    let card = deaths[0].1;
    assert_eq!(card["goldKnown"], true);
    let enemies = card["enemies"].as_array().unwrap();
    assert_eq!(enemies.len(), 5);
    let gold: Vec<i64> = enemies
        .iter()
        .map(|e| e["gold"].as_i64().unwrap())
        .collect();
    assert!(
        gold.windows(2).all(|w| w[0] >= w[1]),
        "按装备总价排：{gold:?}"
    );
    assert!(
        enemies.iter().all(|e| e["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["new"] == false)),
        "第一次阵亡不标新出的"
    );
    assert!(card["myStats"]["champion"]["short"].is_string());
    // 第二次阵亡：上次以后新出的标出来
    let second = deaths[1].1;
    assert!(second["enemies"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["new"] == true)));
    let text = Value::Object(card.clone()).to_string();
    assert!(
        !text.contains("玩家") && !text.contains("对手"),
        "不放名字：{text}"
    );
}

/// 阵亡事件（ADR 046 D6、D7）照录的一整把海斗：我每阵亡一次，同一轮里一件 `lol.death`（`me = true`）、紧跟着一件
/// `lol.my_death`（带这局第几次：自带的“你阵亡时”照它放卡片，8a 时和推送的卡片同一个判断），只报一次（下一份还死着不再报）；
/// 复活一次一件 `lol.my_respawn`；第一份不报；两边的阵亡都报，同一轮里死了几个时人数逐个递减；换一局从头来。
#[test]
fn death_events_over_a_whole_mayhem_game() {
    let data = data();
    let games = frames(None);
    let outs = run(&games, Some(&data), &[]);
    assert!(outs[0].1.events.is_empty(), "第一份只记下样子");
    let me = |g: &LiveGame| g.me().unwrap().dead;
    let mut cards = 0;
    let mut respawns = 0;
    for (i, (_, out)) in outs.iter().enumerate() {
        let kinds: Vec<&str> = out.events.iter().map(|e| e.0).collect();
        let my_deaths: Vec<usize> = (0..kinds.len())
            .filter(|j| kinds[*j] == "lol.my_death")
            .collect();
        assert!(my_deaths.len() <= 1);
        if !my_deaths.is_empty() {
            cards += 1;
            let j = my_deaths[0];
            let death = &out.events[j - 1];
            assert_eq!(death.0, "lol.death");
            assert_eq!(death.1["me"], true);
            assert_eq!(death.1["meAlive"], false);
            assert_eq!(death.1["champion"], "佛耶戈", "附身的时候死也是佛耶戈");
            assert_eq!(out.events[j].1["respawnSeconds"], death.1["respawnSeconds"]);
            assert_eq!(out.events[j].1["deathCount"], cards, "这局第几次");
            assert!(me(&games[i]) && !me(&games[i - 1]));
        }
        if kinds.contains(&"lol.my_respawn") {
            respawns += 1;
            assert!(!me(&games[i]) && me(&games[i - 1]));
        }
        // 同一轮里的阵亡：每边的人数逐个递减，最后一件是这一份的样子
        let deaths: Vec<&Map<String, Value>> = out
            .events
            .iter()
            .filter(|e| e.0 == "lol.death")
            .map(|e| &e.1)
            .collect();
        for side in ["ally", "enemy"] {
            let key = if side == "ally" {
                "alliesAlive"
            } else {
                "enemiesAlive"
            };
            let counts: Vec<i64> = deaths
                .iter()
                .filter(|d| d["team"] == side)
                .map(|d| d[key].as_i64().unwrap())
                .collect();
            assert!(counts.windows(2).all(|w| w[0] == w[1] + 1), "{counts:?}");
        }
        if let Some(last) = deaths.last() {
            let g = &games[i];
            assert_eq!(
                last["alliesAlive"].as_i64().unwrap() as usize,
                g.allies().filter(|p| !p.dead).count()
            );
            assert_eq!(
                last["enemiesAlive"].as_i64().unwrap() as usize,
                g.enemies().filter(|p| !p.dead).count()
            );
        }
    }
    let my_deaths = events_of(&outs, "lol.my_death").len();
    assert_eq!(cards, my_deaths);
    assert!(my_deaths >= 10, "{my_deaths}");
    assert!(respawns >= my_deaths - 1, "{respawns}");
    let events: Vec<&(&str, Map<String, Value>, f64)> =
        outs.iter().flat_map(|(_, o)| o.events.iter()).collect();
    let all_deaths = events.iter().filter(|e| e.0 == "lol.death").count();
    let enemy_deaths = events
        .iter()
        .filter(|e| e.0 == "lol.death" && e.1["team"] == "enemy")
        .count();
    assert!(all_deaths > my_deaths && enemy_deaths > 0, "两边都报");
    assert!(
        events
            .iter()
            .filter(|e| e.0 == "lol.death")
            .all(|e| e.1["killer"] == ""),
        "这份压过的数据里没有 ChampionKill"
    );
    let text = format!("{events:?}");
    assert!(!text.contains("玩家") && !text.contains("对手"), "{text}");
    // 换一局（对局 id 变了）：第一份只记下样子
    let mut alerts = Alerts::default();
    let dead_at = games.iter().position(|g| g.me().unwrap().dead).unwrap();
    alerts.step(1, None, &games[dead_at - 1], Some(&data), &[]);
    let out = alerts.step(2, None, &games[dead_at], Some(&data), &[]);
    assert!(out.events.is_empty());
}

/// 重伤（2026-11-27 rc.14 试玩后改）：不管你玩什么英雄（我是佛耶戈、换成索拉卡都一样），对面谁身上第一次有了带重伤的
/// 装备就报一次（自带的“出成装了”说“对面岩雀出了重伤”）——湮灭宝珠、棘刺背心这样的小件也算；之后升级成荆棘之甲不再算
/// 第一次，是成装（“反甲”）。
#[test]
fn grievous_wounds_whatever_you_play() {
    let data = data();
    for me in [None, Some("Soraka")] {
        let outs = run(&frames(me), Some(&data), &[]);
        let items = events_of(&outs, "lol.item");
        let grievous: Vec<(String, String)> = items
            .iter()
            .filter(|(_, e)| e["kind"] == "grievous")
            .map(|(_, e)| (e["team"].as_str().unwrap().to_string(), who(e)))
            .collect();
        assert_eq!(
            grievous,
            [
                ("enemy".to_string(), "岩雀".to_string()),
                ("enemy".to_string(), "蕾欧娜".to_string())
            ],
            "{me:?}"
        );
        // 蕾欧娜之后把棘刺背心合成荆棘之甲：不是第一次有重伤，是成装，照成装说（“反甲”）
        assert!(
            items
                .iter()
                .any(|(_, e)| who(e) == "蕾欧娜" && e["kind"] == "completed" && what(e) == "反甲"),
            "{me:?}"
        );
    }
}

/// 巨蛇之牙和复活甲一级，出了就报（海斗的 id 前面多两位也认得）；刚连上时身上已经有棘刺背心的，之后合成荆棘之甲
/// 不算“第一次有重伤”。
#[test]
fn serpents_fang_is_a_key_item_and_an_upgrade_is_not_new_grievous() {
    let item = |id: i64, name: &str| crate::client::live::LiveItem {
        id,
        name: name.into(),
    };
    // 对面：慎、亚索、卢锡安（rift 的第 3、4、5 个人）
    let mut g0 = rift(900.0, 11, json!([]));
    g0.players[3].items = vec![item(3076, "棘刺背心")];
    let mut g1 = g0.clone();
    g1.time = 902.0;
    g1.players[2].items = vec![item(226695, "巨蛇之牙")];
    g1.players[3].items = vec![item(3075, "荆棘之甲")];
    let mut alerts = Alerts::default();
    alerts.step(7, None, &g0, None, &[]);
    let out = alerts.step(7, None, &g1, None, &[]);
    let items = kinds_in(&out, "lol.item");
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        (who(items[0]), what(items[0]), items[0]["kind"].clone()),
        ("慎".to_string(), "巨蛇之牙".to_string(), json!("key")),
        "对面慎出了巨蛇之牙"
    );
    // 再下一份：亚索又出了一件死刑宣告，也不算第一次
    let mut g2 = g1.clone();
    g2.time = 904.0;
    g2.players[3].items.push(item(3123, "死刑宣告"));
    let out = alerts.step(7, None, &g2, None, &[]);
    assert!(kinds_in(&out, "lol.item").is_empty(), "{:?}", out.events);
}

// ---------- 峡谷（拼的） ----------

/// 峡谷资源：小龙 5:00（之后被拿 + 5 分钟）、巢虫 8:00、先锋 15:00、大龙 20:00（被拿 + 6 分钟）、有一边拿到龙魂以后只刷
/// 远古龙（+ 6 分钟）。每 2 秒看一份（和主循环一样），每次刷新报一次 `lol.objective_soon`，提前 60 秒（自带的“资源快刷了”
/// 默认等到 30 秒前再说——以前推送的时刻，那条说法和时刻由外壳的 `lol_tests.rs` 照这一局逐字比）。
#[test]
fn rift_objectives_thirty_seconds_ahead() {
    let kill = |id: i64, t: f64, kind: &str, dragon: &str, killer: &str| json!({"EventID": id, "EventName": kind, "EventTime": t, "DragonType": dragon, "Stolen": "False", "KillerName": killer});
    // 我方拿了 4 条小龙（5:30、11:00、16:30、22:00），22:00 有了龙魂 → 远古龙 28:00；大龙 21:00 被对面拿了 → 27:00
    let all = [
        json!({"EventID": 0, "EventName": "GameStart", "EventTime": 0.0}),
        kill(1, 330.0, "DragonKill", "Fire", "玩家"),
        kill(2, 660.0, "DragonKill", "Water", "队友"),
        kill(3, 990.0, "DragonKill", "Earth", "玩家"),
        kill(4, 1260.0, "BaronKill", "", "敌人一"),
        kill(5, 1320.0, "DragonKill", "Air", "队友"),
    ];
    let mut alerts = Alerts::default();
    let mut soon: Vec<(f64, String, i64, i64)> = Vec::new();
    let mut t = 2.0;
    while t <= 1800.0 {
        let events: Vec<Value> = all
            .iter()
            .filter(|e| e["EventTime"].as_f64().unwrap() <= t)
            .cloned()
            .collect();
        let out = alerts.step(7, Some(420), &rift(t, 1, Value::Array(events)), None, &[]);
        for e in kinds_in(&out, "lol.objective_soon") {
            soon.push((
                t,
                e["objective"].as_str().unwrap().to_string(),
                e["spawnAt"].as_i64().unwrap(),
                e["secondsLeft"].as_i64().unwrap(),
            ));
        }
        t += 2.0;
    }
    let spawns: Vec<(&str, i64)> = soon.iter().map(|(_, o, s, _)| (o.as_str(), *s)).collect();
    // 以前推送说的（30 秒前）：小龙 5 分、虚空巢虫 8 分、小龙 10 分 30 秒、峡谷先锋 15 分、小龙 16 分、大龙 20 分、
    // 小龙 21 分 30 秒、大龙 27 分、远古龙 28 分刷新
    assert_eq!(
        spawns,
        [
            ("dragon", 300),
            ("grubs", 480),
            ("dragon", 630),
            ("herald", 900),
            ("dragon", 960),
            ("baron", 1200),
            ("dragon", 1290),
            ("baron", 1620),
            ("elder", 1680),
        ]
    );
    for (t, _, spawn, left) in &soon {
        assert_eq!((*spawn as f64 - t, *left), (60.0, 60), "{soon:?}");
    }
    // 规则表就是 2026 赛季的：大龙 20:00（26.1）、先锋 15:00（25.09）、巢虫 8:00
    assert_eq!(RIFT_RULES.baron_first, 1200.0);
    assert_eq!(RIFT_RULES.herald, Some(900.0));
    assert_eq!(RIFT_RULES.grubs, Some(480.0));
}

/// 刚连上（或者一轮慢了）的时候已经在提前量里：照报（还剩几秒照实写，自带的自动化马上说“小龙 5 分刷新”），只报一次；刷了以后
/// 不报。
#[test]
fn an_objective_already_inside_the_lead_is_still_said_once() {
    let mut alerts = Alerts::default();
    assert!(alerts
        .step(7, None, &rift(281.0, 1, json!([])), None, &[])
        .events
        .is_empty());
    let out = alerts.step(7, None, &rift(283.0, 1, json!([])), None, &[]);
    let soon: Vec<(String, i64, i64)> = kinds_in(&out, "lol.objective_soon")
        .into_iter()
        .map(|e| {
            (
                e["objective"].as_str().unwrap().to_string(),
                e["spawnAt"].as_i64().unwrap(),
                e["secondsLeft"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(soon, [("dragon".to_string(), 300, 17)]);
    let again = alerts.step(7, None, &rift(285.0, 1, json!([])), None, &[]);
    assert!(kinds_in(&again, "lol.objective_soon").is_empty());
    // 5:02 才连上：已经刷了，不报
    let mut late = Alerts::default();
    late.step(8, None, &rift(302.0, 1, json!([])), None, &[]);
    let out = late.step(8, None, &rift(304.0, 1, json!([])), None, &[]);
    assert!(kinds_in(&out, "lol.objective_soon").is_empty());
}

/// 快速模式也在峡谷打，资源刷得早：不照峡谷的时间报。局内接口写 `SWIFTPLAY` 的、写 `CLASSIC` 但这局的队列是 480 的都不报。
#[test]
fn swiftplay_gets_no_rift_timers() {
    let said = |queue: Option<i64>, mode: &str| -> usize {
        let mut alerts = Alerts::default();
        let mut n = 0;
        for t in [268.0, 270.0, 272.0] {
            let mut g = rift(t, 1, json!([]));
            g.mode = mode.into();
            n += kinds_in(&alerts.step(7, queue, &g, None, &[]), "lol.objective_soon").len();
        }
        n
    };
    assert_eq!(said(Some(420), "CLASSIC"), 1, "排位照报");
    assert_eq!(said(None, "CLASSIC"), 1, "不知道队列：照 gameMode");
    assert_eq!(said(Some(SWIFTPLAY_QUEUE), "CLASSIC"), 0);
    assert_eq!(said(None, "SWIFTPLAY"), 0);
    assert!(!rift_timers(&rift(1.0, 1, json!([])), Some(480)));
}

/// 一条拿龙事件（`KillerName` 照局内接口：名字不带编号；隐藏了身份的写英雄的称号）。
fn dragon(id: i64, t: f64, kind: &str, killer: &str) -> Value {
    json!({"EventID": id, "EventName": "DragonKill", "EventTime": t, "DragonType": kind, "Stolen": "False", "KillerName": killer})
}

/// 从 `GameStart`（0）起编好号的事件列表。
fn numbered(events: Vec<Value>) -> Value {
    let mut all = vec![json!({"EventID": 0, "EventName": "GameStart", "EventTime": 0.0})];
    all.extend(events);
    for (i, e) in all.iter_mut().enumerate() {
        e["EventID"] = json!(i);
    }
    Value::Array(all)
}

fn spawn_of(game: &LiveGame, objective: Objective) -> Option<f64> {
    next_spawns(game, &RIFT_RULES)
        .into_iter()
        .find(|(o, _)| *o == objective)
        .map(|(_, t)| t)
}

/// 龙魂（2026-11-28 改）：认不出拿龙的是谁的那几条不再都算给对面——两边都可能，说不准就不报龙（不把远古龙说成小龙）；
/// 拿过远古龙就一定有龙魂；两边加起来 7 条一定有一边到了；龙魂那条是最后一条小龙。
#[test]
fn dragon_soul_is_not_made_up_from_unknown_killers() {
    let game = |events: Vec<Value>| rift(1500.0, 11, numbered(events));
    // 对面 2 条 + 认不出的 2 条：以前算成对面龙魂、报远古龙；现在说不准，不报
    let g = game(vec![
        dragon(1, 330.0, "Fire", "敌人一"),
        dragon(2, 660.0, "Water", "某个路人"),
        dragon(3, 990.0, "Earth", "敌人二"),
        dragon(4, 1290.0, "Air", "某个路人"),
    ]);
    assert_eq!(spawn_of(&g, Objective::Dragon), None);
    assert_eq!(spawn_of(&g, Objective::Elder), None);
    assert_eq!(spawn_of(&g, Objective::Baron), Some(1200.0), "大龙不受影响");
    // 我方 1 条 + 认不出的 2 条：哪边都到不了 4 条，照旧刷小龙
    let g = game(vec![
        dragon(1, 330.0, "Fire", "玩家"),
        dragon(2, 660.0, "Water", "某个路人"),
        dragon(3, 990.0, "Earth", "某个路人"),
    ]);
    assert_eq!(spawn_of(&g, Objective::Dragon), Some(1290.0));
    // 3 + 3 + 认不出的 1 条 = 7 条：一定有一边到了，龙魂是最后那条（35:30）→ 远古龙 41:30
    let mut events: Vec<Value> = (1..=6)
        .map(|i| {
            dragon(
                i,
                300.0 * i as f64 + 30.0,
                "Fire",
                if i % 2 == 0 { "敌人一" } else { "队友" },
            )
        })
        .collect();
    events.push(dragon(7, 2130.0, "Chemtech", "某个路人"));
    let g = game(events);
    assert_eq!(spawn_of(&g, Objective::Dragon), None);
    assert_eq!(spawn_of(&g, Objective::Elder), Some(2130.0 + 360.0));
    // 看到了远古龙被拿（之前的小龙认不出是谁的）：一定有龙魂，远古龙被拿 + 6 分钟
    let g = game(vec![
        dragon(1, 330.0, "Fire", "某个路人"),
        dragon(2, 660.0, "Water", "某个路人"),
        dragon(3, 990.0, "Earth", "敌人一"),
        dragon(4, 1290.0, "Air", "敌人一"),
        dragon(5, 1700.0, "Elder", "玩家"),
    ]);
    assert_eq!(spawn_of(&g, Objective::Dragon), None);
    assert_eq!(spawn_of(&g, Objective::Elder), Some(2060.0));
}

/// `KillerName` 的几种写法都认得：名字不带编号（实录的样子）、带编号的 Riot ID、隐藏了身份的人写英雄的称号；抢的龙算抢的那边。
#[test]
fn dragon_killers_are_matched_the_way_the_live_api_names_them() {
    let events = numbered(vec![
        dragon(1, 330.0, "Fire", "敌人一"),
        dragon(2, 660.0, "Water", "敌人一#1"),
        dragon(3, 990.0, "Earth", "疾风剑豪"),
        json!({"EventName": "DragonKill", "EventTime": 1290.0, "DragonType": "Air", "Stolen": "True", "KillerName": "敌人三"}),
    ]);
    let mut g = rift(1500.0, 11, events);
    // 对面亚索隐藏了身份：riotId 是 `#`、名字空、summonerName 是称号
    let yasuo = g.players.iter_mut().find(|p| p.alias == "Yasuo").unwrap();
    yasuo.riot_id = "#".into();
    yasuo.name = String::new();
    yasuo.summoner = "疾风剑豪".into();
    assert_eq!(g.is_ally_name("疾风剑豪"), Some(false));
    assert_eq!(g.is_ally_name("敌人一#1"), Some(false));
    assert_eq!(spawn_of(&g, Objective::Dragon), None, "对面 4 条：龙魂");
    assert_eq!(spawn_of(&g, Objective::Elder), Some(1290.0 + 360.0));
}

/// 事件列表缺了几条（编号断了：断线重连、接口漏了）：不知道缺的是不是拿龙、拿大龙，龙和大龙都不报；巢虫、先锋照报。
#[test]
fn a_gap_in_the_event_list_drops_dragon_and_baron_timers() {
    let events = json!([
        {"EventID": 0, "EventName": "GameStart", "EventTime": 0.0},
        dragon(5, 330.0, "Fire", "玩家"),
    ]);
    let g = rift(800.0, 9, events);
    let kinds: Vec<Objective> = next_spawns(&g, &RIFT_RULES)
        .into_iter()
        .map(|(o, _)| o)
        .collect();
    assert_eq!(kinds, [Objective::Grubs, Objective::Herald]);
    // 编号连着：都在
    let g = rift(800.0, 9, numbered(vec![dragon(1, 330.0, "Fire", "玩家")]));
    let kinds: Vec<Objective> = next_spawns(&g, &RIFT_RULES)
        .into_iter()
        .map(|(o, _)| o)
        .collect();
    assert_eq!(
        kinds,
        [
            Objective::Dragon,
            Objective::Grubs,
            Objective::Herald,
            Objective::Baron
        ]
    );
}

/// 峡谷里到 6 级：慎（全图大招）、对线的亚索（中单，自带的自动化按分路叫“对面中单”）是关键等级，下路卢锡安两样都不是
/// （照报，`spike` 空）。之后再升级不再是关键等级。大乱斗里没有对线对手。
#[test]
fn level_six_names_long_ults_and_the_lane_opponent() {
    let mut alerts = Alerts::default();
    alerts.step(7, None, &rift(400.0, 5, json!([])), None, &[]);
    let out = alerts.step(7, None, &rift(402.0, 6, json!([])), None, &[]);
    let six: Vec<(String, bool, bool, String)> = kinds_in(&out, "lol.level")
        .into_iter()
        .filter(|e| e["spike"] == "ult")
        .map(|e| {
            (
                who(e),
                e["longUlt"] == true,
                e["laneOpponent"] == true,
                e["position"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        six,
        [
            ("慎".to_string(), true, false, "TOP".to_string()),
            ("Yasuo".to_string(), false, true, "MIDDLE".to_string()),
        ],
        "以前一句“对面慎、中单 6 级了”"
    );
    assert!(kinds_in(&out, "lol.level")
        .iter()
        .any(|e| e["alias"] == "Lucian" && e["spike"] == ""));
    assert!(kinds_in(&out, "lol.level")
        .iter()
        .all(|e| e["frame"] == 402));
    let again = alerts.step(7, None, &rift(404.0, 7, json!([])), None, &[]);
    assert!(spikes_in(&again).is_empty());
    // 大乱斗：同样的人，没有分路 → 只有慎
    let aram = |t: f64, level: i64| {
        let mut g = rift(t, level, json!([]));
        g.mode = "ARAM".into();
        for p in &mut g.players {
            p.position = "NONE".into();
        }
        g
    };
    let mut alerts = Alerts::default();
    alerts.step(8, None, &aram(400.0, 5), None, &[]);
    let out = alerts.step(8, None, &aram(402.0, 6), None, &[]);
    assert_eq!(
        spikes_in(&out),
        [("Shen".to_string(), 6, "ult".to_string())]
    );
    assert!(kinds_in(&out, "lol.objective_soon").is_empty());
}

/// 同一份里双方、你自己一起到 6 级、出关键装备：一人一件（以前并成一条推送“对面慎、中单、你和我方金克丝 6 级了”“对面慎出中娅，
/// 你出水银”）；下一份不再报。
#[test]
fn simultaneous_milestones_show_both_teams_and_the_player() {
    let item = |id| crate::client::live::LiveItem {
        id,
        name: String::new(),
    };
    let mut before = rift(400.0, 5, json!([]));
    before.players[0].level = 5;
    before.players[1].level = 5;
    let mut after = rift(402.0, 6, json!([]));
    after.players[0].items = vec![item(3140)];
    after.players[1].items = vec![item(3102)];
    after.players[2].items = vec![item(3157)];
    let mut alerts = Alerts::default();
    assert!(alerts.step(7, None, &before, None, &[]).events.is_empty());
    let out = alerts.step(7, None, &after, None, &[]);
    let six: Vec<(String, String, bool)> = kinds_in(&out, "lol.level")
        .into_iter()
        .filter(|e| e["spike"] == "ult")
        .map(|e| {
            (
                e["team"].as_str().unwrap().to_string(),
                who(e),
                e["me"] == true,
            )
        })
        .collect();
    assert_eq!(six.len(), 4, "{six:?}");
    for want in [
        ("enemy", "慎", false),
        ("enemy", "Yasuo", false),
        ("ally", "金克丝", false),
    ] {
        assert!(
            six.contains(&(want.0.to_string(), want.1.to_string(), want.2)),
            "{want:?}：{six:?}"
        );
    }
    assert!(six.iter().any(|s| s.2), "你也到了 6 级");
    let items: Vec<(String, String, bool, String)> = kinds_in(&out, "lol.item")
        .into_iter()
        .map(|e| {
            (
                e["team"].as_str().unwrap().to_string(),
                who(e),
                e["me"] == true,
                what(e),
            )
        })
        .collect();
    assert_eq!(items.len(), 3);
    for want in [
        ("enemy", "慎", false, "中娅"),
        ("ally", "金克丝", false, "女妖"),
    ] {
        assert!(
            items.contains(&(want.0.into(), want.1.into(), want.2, want.3.into())),
            "{want:?}：{items:?}"
        );
    }
    assert!(items.iter().any(|i| i.2 && i.3 == "水银"), "{items:?}");
    assert!(kinds_in(&out, "lol.item")
        .iter()
        .all(|e| e["kind"] == "key"));
    after.time = 404.0;
    let out = alerts.step(7, None, &after, None, &[]);
    assert!(spikes_in(&out).is_empty() && kinds_in(&out, "lol.item").is_empty());
}

/// 关键等级（2026-11-28 玩家：“卡萨丁天使蒙多到 16 级，船长 13 级”）：我是中单阿狸（一直 5 级），队友上单蒙多；
/// 对面上单船长、中单卡萨丁（对线对手）、下路天使。`levels` 依次是蒙多、船长、卡萨丁、天使的等级。
pub(crate) fn spikes(time: f64, levels: [i64; 4]) -> LiveGame {
    parse_all_game_data(&json!({
        "activePlayer": {"riotId": "玩家#1"},
        "allPlayers": [
            rift_player("玩家", "Ahri", "ORDER", "MIDDLE", 5),
            rift_player("队友", "DrMundo", "ORDER", "TOP", levels[0]),
            rift_player("敌人一", "Gangplank", "CHAOS", "TOP", levels[1]),
            rift_player("敌人二", "Kassadin", "CHAOS", "MIDDLE", levels[2]),
            rift_player("敌人三", "Kayle", "CHAOS", "BOTTOM", levels[3]),
        ],
        "events": {"Events": []},
        "gameData": {"gameMode": "CLASSIC", "gameTime": time},
    }))
    .unwrap()
}

/// 6 级照旧（船长是远距离大招、卡萨丁是对线对手；蒙多、天使 6 级不是关键等级）；船长 13 级、卡萨丁 天使 蒙多 16 级各报一次
/// （`spike = power`），双方都报；之后再升级不再是关键等级。
#[test]
fn key_levels_cover_power_spikes_for_both_teams() {
    let mut alerts = Alerts::default();
    alerts.step(7, None, &spikes(400.0, [5, 5, 5, 5]), None, &[]);
    let out = alerts.step(7, None, &spikes(402.0, [6, 6, 6, 6]), None, &[]);
    assert_eq!(
        spikes_in(&out),
        [
            ("Gangplank".to_string(), 6, "ult".to_string()),
            ("Kassadin".to_string(), 6, "ult".to_string()),
        ],
        "以前一句“对面船长、中单 6 级了”"
    );

    let out = alerts.step(7, None, &spikes(800.0, [12, 13, 12, 12]), None, &[]);
    assert_eq!(
        spikes_in(&out),
        [("Gangplank".to_string(), 13, "power".to_string())],
        "以前“对面船长 13 级了”"
    );

    let out = alerts.step(7, None, &spikes(1500.0, [16, 15, 16, 16]), None, &[]);
    let mut sixteen = spikes_in(&out);
    sixteen.sort();
    assert_eq!(
        sixteen,
        [
            ("DrMundo".to_string(), 16, "power".to_string()),
            ("Kassadin".to_string(), 16, "power".to_string()),
            ("Kayle".to_string(), 16, "power".to_string()),
        ],
        "以前“对面卡萨丁、天使、我方蒙多 16 级了”"
    );

    let out = alerts.step(7, None, &spikes(1600.0, [17, 16, 17, 17]), None, &[]);
    assert!(spikes_in(&out).is_empty());
}

/// 几个关键等级碰在同一份：一人一件，各带自己的等级（以前并成一行“对面船长 13 级了，对面卡萨丁 16 级了”、说“好几个人到
/// 关键等级了”；现在自带的自动化一人一句，说话队列排着说——8b-1 报告“和以前不一样”）。
#[test]
fn different_key_levels_in_one_tick_are_joined() {
    let mut alerts = Alerts::default();
    alerts.step(7, None, &spikes(400.0, [12, 12, 15, 12]), None, &[]);
    let out = alerts.step(7, None, &spikes(402.0, [12, 13, 16, 12]), None, &[]);
    assert_eq!(
        spikes_in(&out),
        [
            ("Gangplank".to_string(), 13, "power".to_string()),
            ("Kassadin".to_string(), 16, "power".to_string()),
        ]
    );
}

/// 峡谷用的一小份装备资料（照 2026-11-23 录的 `items.json`）：无尽之刃、灭世者的死亡之帽、心之钢、海克斯注力刚壁是成装，
/// 暴风之剑（1300，能合成无尽）不是。
pub(crate) fn rift_items() -> GameData {
    let item = |id: i64, name: &str, price: i64, to: Value| json!({"id": id, "name": name, "priceTotal": price, "to": to});
    GameData::from_json(
        &Value::Null,
        &Value::Null,
        &json!([
            item(3031, "无尽之刃", 3500, json!([])),
            item(3089, "灭世者的死亡之帽", 3500, json!([])),
            item(3084, "心之钢", 3000, json!([])),
            item(3073, "海克斯注力刚壁", 3000, json!([])),
            item(1038, "暴风之剑", 1300, json!([3031])),
        ]),
        &Value::Null,
        &Value::Null,
    )
}

#[test]
fn active_item_events_prefer_client_flags_and_never_guess_from_names() {
    let data = GameData::from_json(
        &Value::Null,
        &Value::Null,
        &json!([
            {"id": 3074, "active": true, "priceTotal": 3300},
            {"id": 223074, "active": false, "priceTotal": 3300},
            {"id": 3748, "active": false, "priceTotal": 3300},
            {"id": 223748, "active": true, "priceTotal": 3300},
            {"id": 3036, "active": false, "priceTotal": 3300},
            {"id": 9111, "active": true, "priceTotal": 2500},
            {"id": 9112, "active": false, "priceTotal": 2500},
            {"id": 9113, "priceTotal": 2500},
            {"id": 9114, "active": true, "priceTotal": 100, "to": [9111]}
        ]),
        &Value::Null,
        &Value::Null,
    );
    let item = |id, name: &str| crate::client::live::LiveItem {
        id,
        name: name.into(),
    };
    let before = rift(400.0, 6, json!([]));
    let mut after = rift(402.0, 6, json!([]));
    after.players[0].items = vec![
        item(223074, "贪欲九头蛇"),
        item(223748, "巨型九头蛇"),
        item(223036, "多米尼克领主的致意"),
        item(229111, ""),
        item(9114, "主动小件"),
    ];
    after.players[2].items = vec![
        item(3074, ""),
        item(3748, "巨型九头蛇"),
        item(9112, "被动九头蛇"),
        item(9113, "主动：九头蛇"),
    ];
    let out = run(&[before, after], Some(&data), &[]);
    let events = events_of(&out, "lol.item");
    let active: Vec<_> = events
        .iter()
        .map(|(_, e)| {
            (
                e["itemId"].as_i64().unwrap(),
                e["hasActive"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        active,
        [
            (223074, false),
            (223748, true),
            (223036, false),
            (229111, true),
            (3074, true),
            (3748, false),
            (9112, false),
            (9113, false),
        ]
    );
    assert_eq!(events[2].1["itemShort"], "大米", "旧脚本按事件简称匹配");
    assert_eq!(events[1].1["me"], true);
    assert_eq!(events[4].1["team"], "enemy");
}

#[test]
fn active_flags_do_not_expand_the_event_scope_and_sash_is_not_a_completed_item() {
    let item = |id| crate::client::live::LiveItem {
        id,
        name: String::new(),
    };
    let before = rift(400.0, 6, json!([]));
    let mut after = rift(402.0, 6, json!([]));
    after.players[0].items = vec![
        item(3140),
        item(223157),
        item(3074),
        item(223748),
        item(6698),
        item(3026),
    ];
    let out = run(&[before.clone(), after.clone()], None, &[]);
    let events = events_of(&out, "lol.item");
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].1["completed"], false);
    assert_eq!(events[0].1["firstCompleted"], false);
    assert_eq!(events[1].1["firstCompleted"], true);
    // 已有成装资料但缺 active 标记时，三种九头蛇按编号兜底。
    let mut data = GameData::default();
    data.completed_items.extend([3157, 3074, 3748, 6698, 3026]);
    let out = run(&[before, after], Some(&data), &[]);
    let events = events_of(&out, "lol.item");
    assert_eq!(events.len(), 6);
    assert!(events[..5].iter().all(|(_, e)| e["hasActive"] == true));
    assert_eq!(
        events[5].1["hasActive"], false,
        "复活甲的被动效果不需要手动使用"
    );
}

#[test]
fn first_completed_is_per_player_per_match_and_never_backfilled() {
    let data = rift_items();
    let item = |id| crate::client::live::LiveItem {
        id,
        name: String::new(),
    };
    let mut alerts = Alerts::default();
    let mut game = rift(901.0, 11, json!([]));
    let mut step = |game_id, game: &LiveGame| {
        let out = alerts.step(game_id, None, game, Some(&data), &[]);
        kinds_in(&out, "lol.item")
            .into_iter()
            .map(|e| {
                (
                    e["itemId"].as_i64().unwrap(),
                    e["firstCompleted"].as_bool().unwrap(),
                )
            })
            .collect::<Vec<_>>()
    };
    // 连接时自己已经有成装，队友只有小件。
    game.players[0].items = vec![item(3031)];
    game.players[1].items = vec![item(1038)];
    assert!(step(7, &game).is_empty());
    game.time += 2.0;
    game.players[0].items = vec![item(3089)];
    game.players[1].items = vec![item(3031), item(3089)];
    game.players[2].items = vec![item(3076)]; // 先出重伤小件
    assert_eq!(
        step(7, &game),
        [(3089, false), (3031, true), (3089, false), (3076, false)]
    );
    game.time += 2.0;
    game.players[1].items.clear();
    game.players[2].items = vec![item(223031)];
    assert_eq!(step(7, &game), [(223031, true)]);
    game.time += 2.0;
    game.players[1].items = vec![item(3084)];
    assert_eq!(step(7, &game), [(3084, false)], "卖光了也不重新报首件");
    game.players[1].items.clear();
    assert!(step(8, &game).is_empty());
    game.time += 2.0;
    game.players[1].items = vec![item(3084)];
    assert_eq!(step(8, &game), [(3084, true)]);
}

/// 出成装了（2026-11-28 玩家：“如果某个英雄合成了成装，比如无尽帽子之类的，也直接提醒”）：谁出了成装都报，带玩家的叫法
/// （无尽、帽子）、局内接口里的名字、局内接口没写时客户端资料里的名字（海斗的 id 前面多两位也认得）；小件不算；同一个人同一件
/// 只一次。对面的说一句、队友和你自己的只显示一行由自带的自动化照 `team`、`me` 分。
#[test]
fn any_completed_item_is_shown_and_enemy_ones_are_said() {
    let data = rift_items();
    let item = |id: i64, name: &str| crate::client::live::LiveItem {
        id,
        name: name.into(),
    };
    let g0 = rift(900.0, 11, json!([]));
    let mut alerts = Alerts::default();
    alerts.step(7, None, &g0, Some(&data), &[]);
    let items_of = |out: &Out| -> Vec<(String, String, bool, String)> {
        kinds_in(out, "lol.item")
            .into_iter()
            .map(|e| {
                assert_eq!(e["kind"], "completed");
                (
                    e["team"].as_str().unwrap().to_string(),
                    who(e),
                    e["me"] == true,
                    what(e),
                )
            })
            .collect()
    };
    // 同一份：对面慎出了无尽、我方金克丝出了帽子（以前一行两格“对面慎 无尽 / 我方金克丝 帽子”，只说对面那件）
    let mut g1 = g0.clone();
    g1.time = 902.0;
    g1.players[2].items = vec![item(3031, "无尽之刃")];
    g1.players[1].items = vec![item(3089, "灭世者的死亡之帽")];
    let out = items_of(&alerts.step(7, None, &g1, Some(&data), &[]));
    assert_eq!(
        out,
        [
            (
                "ally".to_string(),
                "金克丝".to_string(),
                false,
                "帽子".to_string()
            ),
            (
                "enemy".to_string(),
                "慎".to_string(),
                false,
                "无尽".to_string()
            ),
        ]
    );
    // 你自己出了无尽（以前只有一行“你出了无尽”，不出声）；暴风之剑（小件）不算
    let mut g2 = g1.clone();
    g2.time = 904.0;
    g2.players[0].items = vec![item(3031, "无尽之刃"), item(1038, "暴风之剑")];
    let out = items_of(&alerts.step(7, None, &g2, Some(&data), &[]));
    assert_eq!(
        out,
        [(
            "ally".to_string(),
            "Ahri".to_string(),
            true,
            "无尽".to_string()
        )]
    );
    // 没有叫法的：局内接口里的名字；局内接口没写名字的：客户端资料里的名字（海斗的 id 前面多两位也认得——8b-1 补上：8a 的
    // 事件只查了这一件自己的 id，以前的推送还查了原来那一件，这里照推送）
    let mut g3 = g2.clone();
    g3.time = 906.0;
    g3.players[2].items.push(item(3084, "心之钢"));
    let out = items_of(&alerts.step(7, None, &g3, Some(&data), &[]));
    assert_eq!(out[0].3, "心之钢", "以前“对面慎出了心之钢”");
    let mut g3 = g3.clone();
    g3.time = 907.0;
    g3.players[4].champion = "卢锡安".into();
    g3.players[4].items = vec![item(223073, "")];
    let out = items_of(&alerts.step(7, None, &g3, Some(&data), &[]));
    assert_eq!(
        out,
        [(
            "enemy".to_string(),
            "卢锡安".to_string(),
            false,
            "海克斯注力刚壁".to_string()
        )],
        "以前“对面卢锡安出了海克斯注力刚壁”"
    );
    // 慎卖了无尽又买回来：不再报
    let mut g4 = g3.clone();
    g4.time = 908.0;
    g4.players[2].items.retain(|i| i.id != 3031);
    assert!(items_of(&alerts.step(7, None, &g4, Some(&data), &[])).is_empty());
    let mut g5 = g4.clone();
    g5.time = 910.0;
    g5.players[2].items.push(item(3031, "无尽之刃"));
    assert!(items_of(&alerts.step(7, None, &g5, Some(&data), &[])).is_empty());
}

/// 刚连上时身上已经有的成装不报；佛耶戈附身时（英雄和第一次看到时不一样）身上是被附身那个人的装备，附身完又变回来，
/// 都不算他出了装备。
#[test]
fn items_seen_at_connect_and_while_possessing_are_not_new() {
    let data = rift_items();
    let item = |id: i64, name: &str| crate::client::live::LiveItem {
        id,
        name: name.into(),
    };
    let mut g0 = rift(900.0, 11, json!([]));
    g0.players[2].alias = "Viego".into();
    g0.players[2].champion = "佛耶戈".into();
    g0.players[2].items = vec![item(3089, "灭世者的死亡之帽")];
    let mut alerts = Alerts::default();
    alerts.step(7, None, &g0, Some(&data), &[]);
    // 附身成我方金克丝：身上是她的无尽
    let mut g1 = g0.clone();
    g1.time = 902.0;
    g1.players[2].alias = "Jinx".into();
    g1.players[2].items = vec![item(3031, "无尽之刃")];
    let out = alerts.step(7, None, &g1, Some(&data), &[]);
    assert!(kinds_in(&out, "lol.item").is_empty(), "{:?}", out.events);
    // 变回来：帽子是连上时就有的
    let mut g2 = g0.clone();
    g2.time = 904.0;
    let out = alerts.step(7, None, &g2, Some(&data), &[]);
    assert!(kinds_in(&out, "lol.item").is_empty(), "{:?}", out.events);
    // 自己出了无尽：报（以前说“对面佛耶戈出了无尽”）
    let mut g3 = g2.clone();
    g3.time = 906.0;
    g3.players[2].items.push(item(3031, "无尽之刃"));
    let out = alerts.step(7, None, &g3, Some(&data), &[]);
    let said: Vec<String> = kinds_in(&out, "lol.item")
        .into_iter()
        .filter(|e| e["team"] == "enemy")
        .map(|e| format!("对面{}出了{}", who(e), what(e)))
        .collect();
    assert_eq!(said, ["对面佛耶戈出了无尽"]);
}

/// 记下的闪现转好了：只在跨过好的那一刻报一次，带分路（峡谷里自带的自动化按分路说“中单闪现好了”；大乱斗、海斗的分路是
/// NONE，按英雄说“亚索闪现好了”）。
#[test]
fn a_marked_spell_coming_back_is_said_once() {
    let flash = SpellUse {
        alias: "Yasuo".into(),
        champion: "亚索".into(),
        spell: "闪现".into(),
        used_at: 200.0,
        ready_at: 500.0,
        notes: Vec::new(),
    };
    let mut alerts = Alerts::default();
    let mut said = Vec::new();
    for t in [496.0, 498.0, 500.0, 502.0, 504.0] {
        let out = alerts.step(
            7,
            None,
            &rift(t, 6, json!([])),
            None,
            std::slice::from_ref(&flash),
        );
        for e in kinds_in(&out, "lol.spell_ready") {
            said.push((
                t,
                e["position"].as_str().unwrap().to_string(),
                e["spell"].as_str().unwrap().to_string(),
            ));
        }
    }
    assert_eq!(said, [(500.0, "MIDDLE".to_string(), "闪现".to_string())]);
    // 大乱斗：分路是 NONE
    let mut alerts = Alerts::default();
    let aram = |t: f64| {
        let mut g = rift(t, 6, json!([]));
        g.mode = "ARAM".into();
        for p in &mut g.players {
            p.position = "NONE".into();
        }
        g
    };
    alerts.step(7, None, &aram(498.0), None, std::slice::from_ref(&flash));
    let out = alerts.step(7, None, &aram(500.0), None, std::slice::from_ref(&flash));
    let e = kinds_in(&out, "lol.spell_ready");
    assert_eq!(
        (e[0]["position"].clone(), e[0]["champion"].clone()),
        (json!("NONE"), json!("亚索"))
    );
}

/// 一波团战同一份里几件一起来（对面死了 3 个、两个人到 6 级、出了中娅）：对面阵亡排在等级、装备前面（一份太多时晚一点也不
/// 要紧的放后面，`crate::pushes::Pacer`）；说话的先后由自带的自动化的 urgency（对面阵亡 2、关键等级 1、出成装了 0）和地基的
/// 说话队列管（ADR 061）。
#[test]
fn a_teamfight_tick_brings_one_push_per_kind_ranked_by_priority() {
    let before = |g: &mut LiveGame| {
        for p in g.players.iter_mut().filter(|p| p.team == "CHAOS") {
            p.level = 5;
        }
    };
    let mut g0 = rift(600.0, 5, json!([]));
    before(&mut g0);
    let mut g1 = rift(602.0, 6, json!([]));
    for p in g1.players.iter_mut().filter(|p| p.team == "CHAOS") {
        p.dead = true;
        p.respawn = 40.0;
        p.items = vec![crate::client::live::LiveItem {
            id: 3157,
            name: "中娅沙漏".into(),
        }];
    }
    let mut alerts = Alerts::default();
    alerts.step(7, None, &g0, None, &[]);
    let out = alerts.step(7, None, &g1, None, &[]);
    let order: Vec<&str> = out
        .events
        .iter()
        .map(|e| e.0)
        .filter(|k| ["lol.enemies_down", "lol.level", "lol.item"].contains(k))
        .collect();
    let first_level = order.iter().position(|k| *k == "lol.level").unwrap();
    assert_eq!(order[0], "lol.enemies_down");
    assert!(order[first_level..]
        .iter()
        .all(|k| *k != "lol.enemies_down"));
    let down = kinds_in(&out, "lol.enemies_down");
    assert_eq!(
        (
            down[0]["longCount"].clone(),
            down[0]["soonestLongRespawnSeconds"].clone()
        ),
        (json!(3), json!(40)),
        "以前“对面死了 3 个，最快 40 秒复活”"
    );
    assert_eq!(spikes_in(&out).len(), 2);
    let items: Vec<String> = kinds_in(&out, "lol.item")
        .into_iter()
        .map(|e| format!("{} {}", who(e), what(e)))
        .collect();
    assert_eq!(items.len(), 3, "以前“对面慎出了中娅，还有 2 件”");
    assert_eq!(items[0], "慎 中娅");
    // 下一份还都死着：不再报
    let mut g2 = g1.clone();
    g2.time = 604.0;
    let out = alerts.step(7, None, &g2, None, &[]);
    assert!(
        kinds_in(&out, "lol.enemies_down").is_empty()
            && spikes_in(&out).is_empty()
            && kinds_in(&out, "lol.item").is_empty(),
        "{:?}",
        out.events
    );
    // 换了一局（对局 id 变了）：从头来，第一份只记下样子
    let out = alerts.step(8, None, &g1, None, &[]);
    assert!(out.events.is_empty());
}

/// 峡谷一份（第 `time` 秒）：我是中单阿狸，对面五个人各还要几秒复活（`None` = 活着）。
pub(crate) fn rift_down(time: f64, respawns: [Option<f64>; 5]) -> LiveGame {
    let enemies = ["Shen", "Yasuo", "Lucian", "LeeSin", "Thresh"];
    let mut players = vec![rift_player("玩家", "Ahri", "ORDER", "MIDDLE", 16)];
    for (i, (alias, respawn)) in enemies.iter().zip(respawns).enumerate() {
        let mut p = rift_player(&format!("敌人{i}"), alias, "CHAOS", "NONE", 16);
        if let Some(r) = respawn {
            p["isDead"] = json!(true);
            p["respawnTimer"] = json!(r);
        }
        players.push(p);
    }
    parse_all_game_data(&json!({
        "activePlayer": {"riotId": "玩家#1"},
        "allPlayers": players,
        "events": {"Events": []},
        "gameData": {"gameMode": "CLASSIC", "gameTime": time},
    }))
    .unwrap()
}

/// 对面阵亡（2026-11-27 rc.14 试玩后改：海斗里一直在报）：每多倒一个报一件，带还要 30 秒以上才复活的几个（`longCount`）和
/// 它们里最快的几秒（`soonestLongRespawnSeconds`）；自带的“对面阵亡”只在这一份刚到 3 个（上一份不到）时说，几个、最快几秒都
/// 按这几个算，上一份已经 3 个的不再说。以前推送还有“两次之间至少 60 秒”：自带的自动化没有照搬（1550 秒那次以前不说、现在说，
/// 8b-1 报告“和以前不一样”）。
#[test]
fn enemies_down_counts_only_long_respawns() {
    let mut alerts = Alerts::default();
    // 刚到 3 个的那一件：（几个，最快几秒）
    let mut said = |time: f64, respawns: [Option<f64>; 5]| -> Option<(i64, i64)> {
        let out = alerts.step(7, None, &rift_down(time, respawns), None, &[]);
        let e = kinds_in(&out, "lol.enemies_down").into_iter().next()?;
        let n = e["longCount"].as_i64().unwrap();
        (n >= 3 && e["previousLongCount"].as_i64().unwrap() < 3)
            .then(|| (n, e["soonestLongRespawnSeconds"].as_i64().unwrap()))
    };
    assert_eq!(said(1500.0, [None; 5]), None);
    // 死了三个，有一个 25 秒就复活：不算
    assert_eq!(
        said(1502.0, [Some(40.0), Some(38.0), Some(25.0), None, None]),
        None
    );
    // 又死一个（45 秒）：够久的刚到 3 个。那个 23 秒的不算进人数和“最快”
    assert_eq!(
        said(
            1504.0,
            [Some(38.0), Some(36.0), Some(23.0), Some(45.0), None]
        ),
        Some((3, 36)),
        "对面死了 3 个，最快 36 秒复活"
    );
    // 上一份已经 3 个：再死一个也不说
    assert_eq!(
        said(
            1506.0,
            [Some(36.0), Some(34.0), Some(21.0), Some(43.0), Some(50.0)]
        ),
        None
    );
    // 都复活了，46 秒后又倒了三个：以前推送离上次不到 60 秒不说；事件照报，刚到 3 个
    assert_eq!(
        said(1540.0, [None, None, None, Some(9.0), Some(16.0)]),
        None
    );
    assert_eq!(
        said(1550.0, [Some(40.0), Some(40.0), Some(40.0), None, None]),
        Some((3, 40))
    );
    // 一分半以后一下倒了四个：说，人数是四个
    assert_eq!(said(1590.0, [None; 5]), None);
    assert_eq!(
        said(
            1602.0,
            [Some(31.0), Some(33.0), Some(35.0), Some(44.0), None]
        ),
        Some((4, 31)),
        "对面死了 4 个，最快 31 秒复活"
    );
}

/// 清单：对局中的六条推送 8b-1 删了（ADR 068“推送怎么拆”），换成同名的自带自动化（默认开）；它们要的事件都登记了、都要“读
/// 客户端数据”；阵亡卡片的页面还在清单里（旧的“对面的装备”页面接住新地址的卡片，老对话里的推送卡片也照旧打得开）。8d-2b 起查
/// 0.2 清单（没有推送这一节；旧地址照 `OLD_PAGES` 换到清单里的卡片）。
#[test]
fn the_manifest_declares_the_in_game_alerts() {
    for (id, kind) in [
        ("enemy-ult", "lol.level"),
        ("enemy-item", "lol.item"),
        ("spell-ready", "lol.spell_ready"),
        ("objective", "lol.objective_soon"),
        ("enemies-down", "lol.enemies_down"),
        ("my-death", "lol.my_death"),
    ] {
        let (_, file) = crate::AUTOMATIONS
            .iter()
            .find(|(file, _)| file.strip_suffix(".luau") == Some(id))
            .unwrap_or_else(|| panic!("{id} 没有自带的自动化"));
        assert!(file.contains(&format!("id = \"{id}\"")), "{id}");
        assert!(file.contains(&format!("event = [\"{kind}\"]")), "{id}");
        assert!(file.contains("default_enabled = true"), "{id}");
        let spec = crate::event_spec(kind).unwrap();
        assert_eq!(spec.needs, ["client"], "{kind}");
    }
    assert!(crate::moved_page(super::super::PAGE_ENEMY_BUILD).is_some());
    // 玩家的叫法：不重复、不和关键装备重，都是短的（两三个字，说得顺）
    let mut ids: Vec<i64> = SHORT_ITEMS.iter().map(|(id, _)| *id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), SHORT_ITEMS.len());
    for (id, name) in SHORT_ITEMS {
        assert!(KEY_ITEMS.iter().all(|(k, _)| k != id), "{id}");
        assert!((2..=4).contains(&name.chars().count()), "{name}");
    }
    // 关键装备两张表一样（以前推送用的和装备事件用的）
    let ids: Vec<i64> = KEY_ITEMS.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids, crate::client::events::KEY_ITEM_IDS);
    // 表里的英雄 id 没有重复
    let mut aliases: Vec<&str> = LONG_ULTS.iter().map(|(a, _)| *a).collect();
    aliases.sort_unstable();
    aliases.dedup();
    assert_eq!(aliases.len(), LONG_ULTS.len());
}

/// ADR 068 第 8a 期：技能转好、对面阵亡、你阵亡时的事件（几个、几秒、谁、对面装备的数据）；资源快刷的事件提前 60 秒、每次刷新
/// 一件，快速模式不报。8a 这里还查“和推送同一帧、推送说的几个几秒就是事件里的”：8b-1 推送删了，换到外壳的 `lol_tests.rs`
/// （事件喂自带的自动化，和冻结的推送逐字比，卡片数据也一样）。
#[test]
fn spell_objective_down_and_death_events_come_with_their_pushes() {
    // 技能转好
    let flash = SpellUse {
        alias: "Yasuo".into(),
        champion: "亚索".into(),
        spell: "闪现".into(),
        used_at: 200.0,
        ready_at: 500.0,
        notes: Vec::new(),
    };
    let mut alerts = Alerts::default();
    for t in [496.0, 498.0, 500.0, 502.0] {
        let out = alerts.step(
            7,
            None,
            &rift(t, 6, json!([])),
            None,
            std::slice::from_ref(&flash),
        );
        let events = kinds_in(&out, "lol.spell_ready");
        assert_eq!(events.len(), usize::from(t == 500.0), "{t}");
        if let Some(e) = events.first() {
            assert_eq!(
                Value::Object((*e).clone()),
                // 8b-1 审查：多了 seq（这局第几件技能转好，自带的自动化照它轮换说法）
                json!({"team": "enemy", "champion": "亚索", "alias": "Yasuo", "position": "MIDDLE",
                       "me": false, "spell": "闪现", "usedAt": 200.0, "readyAt": 500.0, "frame": 500, "seq": 1})
            );
        }
    }
    // 对面又倒了人（审查后）：每多倒一个就报一件（门槛交给自动化）
    let mut alerts = Alerts::default();
    let down = [
        rift_down(1500.0, [None; 5]),
        rift_down(1502.0, [Some(40.0), None, None, None, None]),
        rift_down(1504.0, [Some(38.0), Some(20.0), None, None, None]),
        rift_down(
            1506.0,
            [Some(36.0), Some(18.0), Some(45.0), Some(44.0), None],
        ),
        rift_down(1508.0, [None; 5]),
        rift_down(1510.0, [Some(40.0), Some(38.0), Some(31.0), None, None]),
    ];
    let mut reported = Vec::new();
    let mut recent = Vec::new();
    for g in &down {
        let out = alerts.step(7, None, g, None, &[]);
        let events = kinds_in(&out, "lol.enemies_down");
        assert!(events.len() <= 1);
        for e in &events {
            reported.push((
                g.time,
                e["count"].as_i64().unwrap(),
                e["previousCount"].as_i64().unwrap(),
                e["longCount"].as_i64().unwrap(),
                e["previousLongCount"].as_i64().unwrap(),
            ));
            recent.push((
                e["recentMaxLongCount"].as_i64().unwrap(),
                e["seq"].as_i64().unwrap(),
            ));
        }
    }
    // 8b-1 审查：之前 60 秒里（不算这一份）最多几个——1510 那一份之前 1506 到过 3 个；seq 从 1 数
    assert_eq!(recent, [(0, 1), (1, 2), (1, 3), (3, 4)]);
    assert_eq!(
        reported,
        [
            (1502.0, 1, 0, 1, 0),
            (1504.0, 2, 1, 1, 1),
            (1506.0, 4, 2, 3, 1),
            (1510.0, 3, 0, 3, 0),
        ]
    );
    // 你阵亡时：lol.my_death 带对面、我自己、装备总价算不算得出、几秒复活、这局的编号和第几次（自带的“你阵亡时”的卡片数据
    // 就是这些，和以前推送的卡片一样由 `lol_tests.rs` 比）；对面的装备是同一份（第二次阵亡标出新出的）
    let data = data();
    let games = frames(None);
    let mut alerts = Alerts::default();
    let mut deaths = 0;
    let mut at_last: Option<std::collections::HashMap<String, Vec<i64>>> = None;
    for g in &games {
        let out = alerts.step(9100001, None, g, Some(&data), &[]);
        if let Some(event) = out.events.iter().find(|e| e.0 == "lol.my_death") {
            deaths += 1;
            assert_eq!(
                event.1["enemies"],
                json!(crate::client::events::enemy_rows(
                    g,
                    Some(&data),
                    at_last.as_ref()
                ))
            );
            assert_eq!(
                event.1["myStats"],
                json!(crate::client::events::my_row(g, Some(&data)))
            );
            assert_eq!(event.1["goldKnown"], true);
            assert_eq!(
                event.1["respawnSeconds"],
                g.me().unwrap().respawn.max(0.0).round() as i64
            );
            assert_eq!(
                (event.1["gameId"].clone(), event.1["deathCount"].clone()),
                (json!(9100001), json!(deaths))
            );
            let size = serde_json::to_string(&event.1).unwrap().len();
            assert!(size < 8_000, "大小适中：{size} 字节");
            at_last = Some(
                g.enemies()
                    .map(|p| (p.key(), p.items.iter().map(|i| i.id).collect()))
                    .collect(),
            );
        }
    }
    assert!(deaths >= 2, "{deaths}");
    // 资源快刷：提前 60 秒一件，每次刷新一次（以前的推送提前 30 秒，同一次刷新、同一个时间）
    let kill = |id: i64, t: f64, kind: &str, killer: &str| json!({"EventID": id, "EventName": kind, "EventTime": t, "DragonType": "Fire", "Stolen": "False", "KillerName": killer});
    let all = [
        json!({"EventID": 0, "EventName": "GameStart", "EventTime": 0.0}),
        kill(1, 330.0, "DragonKill", "玩家"),
    ];
    let mut alerts = Alerts::default();
    let mut soon: Vec<(f64, String, i64, i64)> = Vec::new();
    let mut t = 2.0;
    while t <= 1000.0 {
        let events: Vec<Value> = all
            .iter()
            .filter(|e| e["EventTime"].as_f64().unwrap() <= t)
            .cloned()
            .collect();
        let out = alerts.step(7, Some(420), &rift(t, 1, Value::Array(events)), None, &[]);
        for e in kinds_in(&out, "lol.objective_soon") {
            soon.push((
                t,
                e["objective"].as_str().unwrap().to_string(),
                e["spawnAt"].as_i64().unwrap(),
                e["secondsLeft"].as_i64().unwrap(),
            ));
        }
        t += 2.0;
    }
    assert_eq!(
        soon,
        [
            (240.0, "dragon".to_string(), 300, 60),
            (420.0, "grubs".to_string(), 480, 60),
            (570.0, "dragon".to_string(), 630, 60),
            (840.0, "herald".to_string(), 900, 60),
        ]
    );
    // 快速模式：不报
    let mut alerts = Alerts::default();
    for t in [238.0, 240.0, 242.0] {
        let out = alerts.step(7, Some(SWIFTPLAY_QUEUE), &rift(t, 1, json!([])), None, &[]);
        assert!(out.events.iter().all(|e| e.0 != "lol.objective_soon"));
    }
}

/// 8b-1 审查：同一波团战里剩余复活秒数掉到 30 以下、又有人倒下让 `longCount` 再到 3：这一件的 `recentMaxLongCount` 是 3
/// （之前 60 秒里到过），自带的“对面倒了一片”照它不再说；60 秒以后再到 3 个的那一件是新的一波（`recentMaxLongCount` 不到 3）。
#[test]
fn enemies_down_remembers_the_last_minute_when_respawns_dip_under_thirty() {
    let mut alerts = Alerts::default();
    let frames = [
        rift_down(1500.0, [None; 5]),
        // 三个久的：到 3
        rift_down(1502.0, [Some(33.0), Some(32.0), Some(31.0), None, None]),
        // 剩余秒数有一个掉到 30 以下：久的剩 2 个
        rift_down(1504.0, [Some(31.0), Some(30.0), Some(29.0), None, None]),
        // 又倒了两个（剩余秒数长）：久的又到 3（3 秒以内）
        rift_down(
            1505.0,
            [Some(30.0), Some(29.0), Some(28.0), Some(45.0), Some(44.0)],
        ),
        // 都复活了；一分多钟以后新的一波
        rift_down(1560.0, [None; 5]),
        rift_down(1570.0, [Some(45.0), Some(44.0), Some(43.0), None, None]),
    ];
    let mut seen = Vec::new();
    for g in &frames {
        let out = alerts.step(7, None, g, None, &[]);
        for e in kinds_in(&out, "lol.enemies_down") {
            seen.push((
                g.time,
                e["longCount"].as_i64().unwrap(),
                e["previousLongCount"].as_i64().unwrap(),
                e["recentMaxLongCount"].as_i64().unwrap(),
            ));
        }
    }
    assert_eq!(
        seen,
        [(1502.0, 3, 0, 0), (1505.0, 3, 2, 3), (1570.0, 3, 0, 0),]
    );
}
