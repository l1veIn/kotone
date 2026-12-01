//! 英雄联盟的事按自动化的触发、入参对得上（原则 19、21）：旧的自动化（配置里存着 `lol.*` 触发）照样读得进来、照样触发；插件
//! 关着时保存照常，只是说清楚不会发生；内置的对局结束自动化对得上登记的事；录的一局经总线触发同样的自动化。
//!
//! ADR 067 第 1 期审查后从英雄联盟插件的 `event_catalog_tests.rs` 原样搬来（测试名和断言不变）：这几条要用自动化库
//! （`kotone-script`），插件不依赖它（`kotone-plugin-api` 的 `tests/boundaries.rs`），外壳本来就同时依赖插件和自动化。放在外壳的
//! 集成测试（`tests/`）里，不在 `src/`：本体的代码里不写插件登记的事件名（`kotone-plugin-api` 的 `tests/event_boundaries.rs`）。
//! 局内数据用插件 `test-support` 特性给的那一份；`deaths`、`game_event`、`mayhem_with_dead` 照插件测试里的写法抄过来（插件那边
//! 还在用 `deaths`、`mayhem_with_dead`）。

use std::collections::HashMap;

use serde_json::{json, Map, Value};

use kotone_core::bus::Event;
use kotone_core::catalog::{Caller, EventCatalog};
use kotone_core::settings::Settings;
use kotone_plugin_api::event_catalog;
use kotone_plugin_lol::client::events::{death_events, new_events, Roster};
use kotone_plugin_lol::client::live::{parse_all_game_data, tests as l, LiveGame, LivePlayer};
use kotone_plugin_lol::manifest;
use kotone_script::library::{trigger_hints, AutomationDraft, AutomationLibrary, CreatedBy};
use kotone_script::triggers::{
    trigger_matches, validate_trigger, Armed, EventTrigger, TriggerNotes, Triggers,
};

/// 比前后两份局内数据报的阵亡、复活（[`death_events`]，每个人第一次看到时的样子按 `before`）。
fn deaths(before: &Value, after: &Value) -> Vec<(&'static str, Map<String, Value>, f64)> {
    let before = parse_all_game_data(before).unwrap();
    let first: HashMap<String, LivePlayer> = before
        .players
        .iter()
        .map(|p| (p.key(), p.clone()))
        .collect();
    let after: LiveGame = parse_all_game_data(after).unwrap();
    death_events(&Roster::of(&before), &after, &first, None)
}

/// 一件插件报的事 → 游戏中心里的样子（自动化按它触发）。
fn game_event(n: usize, (kind, data, time): (&'static str, Map<String, Value>, f64)) -> Event {
    Event::new(kind, Caller::plugin("lol"))
        .in_game("lol")
        .in_match("lol-1")
        .at(n as u64)
        .at_game_time(Some(time))
        .with_data(data)
}

/// 那把录的海斗（我是佛耶戈）：`dead` 里的人（`riotIdGameName` 或隐藏了身份的人的 `summonerName`）死着。
fn mayhem_with_dead(time: f64, dead: &[&str]) -> Value {
    let mut v = l::mayhem_hidden_json();
    v["gameData"]["gameTime"] = json!(time);
    for p in v["allPlayers"].as_array_mut().unwrap() {
        let name = p["riotIdGameName"].as_str().unwrap().to_string();
        let summoner = p["summonerName"].as_str().unwrap().to_string();
        if dead.contains(&name.as_str()) || dead.contains(&summoner.as_str()) {
            p["isDead"] = json!(true);
            p["respawnTimer"] = json!(12.0);
        }
    }
    v
}

/// 原则 19：旧版本存下的自动化（`on` 里写着 `lol.*`）照样读得进来、照样触发；插件关着时改一改照样保存，
/// 只是说清楚“英雄联盟插件关着，这个触发不会发生”。
#[test]
fn old_automations_with_lol_triggers_still_load_and_fire() {
    let dir =
        std::env::temp_dir().join(format!("kotone-lol-old-automations-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("automations.json");
    // 0.2.0-rc.7 写下的样子（事件目录还在本体里的时候）
    let old = json!({
        "version": 1, "nextId": 3, "builtin": [],
        "automations": [
            {"id": "auto-1", "name": "对面拿龙提醒", "description": "", "params": [],
             "action": {"kind": "speak", "text": "对面拿了小龙", "delivery": ["voice"]},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["lol.dragon_kill"], "game": "lol", "match": {"team": "enemy"},
                    "for": 0, "mode": "single", "oncePerMatch": false, "cooldownSeconds": 0, "enabled": true}},
            {"id": "auto-2", "name": "英雄联盟的任何事", "params": [],
             "action": {"kind": "prompt", "text": "说一句"},
             "createdBy": "agent", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["lol.*"], "enabled": true}},
            // ADR 046 D7：我阵亡 / 复活、团灭改成和 lol.death 同一处报以后，已存的照样触发、字段不变
            {"id": "auto-3", "name": "我阵亡了", "params": [],
             "action": {"kind": "speak", "text": "别急", "delivery": ["voice"]},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["lol.my_death"], "game": "lol", "enabled": true}},
            {"id": "auto-4", "name": "我复活了", "params": [],
             "action": {"kind": "speak", "text": "上吧", "delivery": ["voice"]},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["lol.my_respawn"], "game": "lol", "enabled": true}},
            {"id": "auto-5", "name": "被团灭了", "params": [],
             "action": {"kind": "speak", "text": "稳住", "delivery": ["voice"]},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["lol.ace"], "game": "lol", "match": {"team": "enemy"}, "enabled": true}}
        ]
    });
    std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let list = library.list();
    assert_eq!(list.len(), 5);

    // 照样触发：插件报的龙（new_events 换出来的）对得上
    let mut v = l::sample_json();
    v["events"]["Events"] = json!([
        {"EventID": 7, "EventName": "DragonKill", "EventTime": 600.5, "DragonType": "Fire", "Stolen": "True", "KillerName": "敌人一"}
    ]);
    let game = parse_all_game_data(&v).unwrap();
    let (_, kind, data, time) = new_events(&v, &game, 0).remove(0);
    let event = Event::new(kind, Caller::plugin("lol"))
        .in_game("lol")
        .in_match("lol-1")
        .at(1)
        .at_game_time(Some(time))
        .with_data(data);
    let armed: Vec<Armed> = list
        .iter()
        .map(|a| Armed {
            id: &a.id,
            trigger: a.on.as_ref().unwrap(),
        })
        .collect();
    // 触发了哪几个（按 id 排，列表的顺序不管）
    let fired_by = |event: &Event| -> Vec<String> {
        let mut ids: Vec<String> = Triggers::default()
            .on_event(&armed, event, 1)
            .into_iter()
            .map(|f| f.automation)
            .collect();
        ids.sort();
        ids
    };
    assert_eq!(fired_by(&event), ["auto-1", "auto-2"]);
    // 我阵亡了、我复活了：现在由比前后两份局内数据的那一处报，字段照旧（只有 respawnSeconds）
    let alive = l::mayhem_hidden_json();
    let down = mayhem_with_dead(10.0, &["玩家甲"]);
    let mut compared = deaths(&alive, &down);
    compared.extend(deaths(&down, &mayhem_with_dead(30.0, &[])));
    let events: Vec<Event> = compared
        .into_iter()
        .enumerate()
        .map(|(n, e)| game_event(n, e))
        .collect();
    let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["lol.death", "lol.my_death", "lol.my_respawn"]);
    assert_eq!(events[1].data.clone(), json!({"respawnSeconds": 12}));
    assert_eq!(events[2].data, json!({}));
    assert_eq!(fired_by(&events[1]), ["auto-2", "auto-3"]);
    assert_eq!(fired_by(&events[2]), ["auto-2", "auto-4"]);
    assert_eq!(
        fired_by(&events[0]),
        ["auto-2"],
        "lol.death 只有 lol.* 接得到"
    );
    // 团灭照旧是局内接口的事件列表换出来的
    let mut v = l::sample_json();
    v["events"]["Events"] = json!([
        {"EventID": 8, "EventName": "Ace", "EventTime": 815.0, "Acer": "敌人二", "AcingTeam": "CHAOS"}
    ]);
    let game = parse_all_game_data(&v).unwrap();
    let (_, kind, data, time) = new_events(&v, &game, 0).remove(0);
    assert_eq!(
        fired_by(&game_event(9, (kind, data, time))),
        ["auto-2", "auto-5"]
    );

    // 插件关着时改个名字再保存：照常保存（不报废），提醒里说清楚
    let mut closed = Settings::default();
    closed.plugins.entry("lol".into()).or_default().enabled = Some(false);
    let events = event_catalog([manifest()], &closed);
    let first = list.iter().find(|a| a.id == "auto-1").unwrap();
    let draft = AutomationDraft {
        id: Some(first.id.clone()),
        name: "对面拿龙提醒（改）".into(),
        description: String::new(),
        params: vec![],
        action: first.action.clone(),
        schedule: None,
        on: first.on.clone(),
    };
    let saved = library
        .save(draft.clone(), CreatedBy::User, &events)
        .unwrap();
    assert_eq!(saved.on, first.on);
    assert_eq!(
        events.notes(saved.on.as_ref().unwrap()),
        ["英雄联盟插件关着，这个触发不会发生；到「插件」里打开以后照常触发"]
    );
    // 重新打开也还在
    let reopened = AutomationLibrary::open(path).unwrap();
    assert_eq!(
        reopened.get("auto-1").unwrap().on.unwrap().event,
        ["lol.dragon_kill"]
    );
    // 没装英雄联盟插件（只有本体的目录）：认不得，说“没有这种游戏事件”
    let error = library
        .save(draft, CreatedBy::User, &EventCatalog::generic())
        .unwrap_err();
    assert!(error.contains("没有“lol.dragon_kill”"), "{error}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR 046 的验收场景“队友都倒了放首歌”的触发：保存时认得（插件登记的 `lol.death` 和它的字段），一波里队友一个个倒下
/// 只触发一次（最后一个倒下的那件）；`team: "ally"` 省了的话，只剩我活着时对面再死一个也会触发。
#[test]
fn the_last_ally_down_trigger_fires_once() {
    let trigger: EventTrigger = serde_json::from_value(json!({
        "event": ["lol.death"], "game": "lol",
        "match": {"team": "ally", "meAlive": true, "alliesAlive": 1}, "cooldownSeconds": 60
    }))
    .unwrap();
    let catalog = event_catalog([manifest()], &Settings::default());
    let trigger = validate_trigger(&trigger, &catalog).unwrap();
    assert!(catalog.notes(&trigger).is_empty());
    // 我（佛耶戈）还活着，队友四个同一份数据里倒下，对面也死了一个
    let alive = mayhem_with_dead(600.0, &[]);
    let wiped = mayhem_with_dead(
        602.0,
        &["玩家乙", "玩家丙", "卡牌大师", "无极剑圣", "对手寅"],
    );
    let events: Vec<Event> = deaths(&alive, &wiped)
        .into_iter()
        .enumerate()
        .map(|(n, e)| game_event(n, e))
        .collect();
    assert_eq!(events.len(), 5);
    let armed = [Armed {
        id: "bgm",
        trigger: &trigger,
    }];
    let mut triggers = Triggers::default();
    let fired: Vec<String> = events
        .iter()
        .flat_map(|e| triggers.on_event(&armed, e, 1))
        .map(|f| f.automation)
        .collect();
    assert_eq!(fired, ["bgm"]);
    let last = events
        .iter()
        .find(|e| trigger_matches(&trigger, e))
        .unwrap();
    assert_eq!(last.data["team"], "ally");
    assert_eq!(last.data["alliesAlive"], 1);
    // 省了 team：对面那件（我方只剩我、对面 4 个）也对得上
    let mut loose = trigger.clone();
    loose.matches.remove("team");
    let enemy = events.iter().filter(|e| trigger_matches(&loose, e)).count();
    assert!(enemy >= 1);
    // 下一份对面又死一个：我方还是只剩我，team = ally 的不触发
    let more = mayhem_with_dead(
        604.0,
        &[
            "玩家乙",
            "玩家丙",
            "卡牌大师",
            "无极剑圣",
            "对手寅",
            "对手卯",
        ],
    );
    let next: Vec<Event> = deaths(&wiped, &more)
        .into_iter()
        .enumerate()
        .map(|(n, e)| game_event(10 + n, e))
        .collect();
    assert_eq!(next.len(), 1);
    assert!(!trigger_matches(&trigger, &next[0]));
    assert!(trigger_matches(&loose, &next[0]), "所以 team 不能省");
}

/// 2026-11-27 玩家机器上她存的“队友都倒了放首歌”（摘要）：触发只写了 `team: ally`、开了一局一次和 120 秒冷却，“只剩我”
/// 写在程序里。第一个倒下的队友就触发了（程序 return，可这一局的一次已经用掉），最后一个队友倒下时不再触发；保存时提醒
/// 一句（`trigger_hints`，不拦）。照 `lol.death` 的 `alliesAlive` 说明里的配方写进 `on.match`，就只在最后一个倒下时
/// 触发，保存时也没有提醒。
#[test]
fn a_condition_left_in_the_program_spends_the_once_per_match() {
    let catalog = event_catalog([manifest()], &Settings::default());
    let about = &catalog.get("lol.death").unwrap().spec.data["alliesAlive"];
    assert!(
        about.contains("“队友都倒了、只剩我”= match {team: ally, alliesAlive: 1, meAlive: true}"),
        "{about}"
    );
    let dir = std::env::temp_dir().join(format!("kotone-lol-last-ally-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let library = AutomationLibrary::open(dir.join("automations.json")).unwrap();
    let save = |value: Value| {
        let draft: AutomationDraft = serde_json::from_value(value).unwrap();
        library.save(draft, CreatedBy::Companion, &catalog).unwrap()
    };
    let wrong = save(json!({
        "name": "队友都倒了放首歌",
        "params": [{"name": "allies_alive", "type": "number", "default": 0}],
        "action": {"kind": "program", "source": "if type(args.allies_alive) == \"number\" and args.allies_alive > 1 then return end\nlocal r = tool(\"music\", { action = \"play\", query = \"雨爱\" })"},
        "on": {"event": ["lol.death"], "game": "lol", "match": {"team": "ally"}, "oncePerMatch": true, "cooldownSeconds": 120}
    }));
    let right = save(json!({
        "name": "队友都倒了放首歌（改）",
        "action": {"kind": "program", "source": "tool(\"music\", { action = \"play\", query = \"雨爱\" })"},
        "on": {"event": ["lol.death"], "game": "lol", "match": {"team": "ally", "alliesAlive": 1, "meAlive": true}, "oncePerMatch": true}
    }));
    let hints = trigger_hints(&wrong, &catalog);
    assert_eq!(hints.len(), 1, "{hints:?}");
    assert!(
        hints[0].contains("args.allies_alive（alliesAlive）"),
        "{}",
        hints[0]
    );
    assert!(trigger_hints(&right, &catalog).is_empty());
    // 一波里队友一个个倒下（我还活着）：错的那份第一个倒下就触发、最后一个不触发；改过的只在最后一个触发
    let events: Vec<Event> = deaths(
        &mayhem_with_dead(600.0, &[]),
        &mayhem_with_dead(602.0, &["玩家乙", "玩家丙", "卡牌大师", "无极剑圣"]),
    )
    .into_iter()
    .enumerate()
    .map(|(n, e)| game_event(n, e))
    .collect();
    let (wrong_on, right_on) = (wrong.on.clone().unwrap(), right.on.clone().unwrap());
    let armed = [
        Armed {
            id: "wrong",
            trigger: &wrong_on,
        },
        Armed {
            id: "right",
            trigger: &right_on,
        },
    ];
    let mut triggers = Triggers::default();
    let fired: Vec<(String, i64)> = events
        .iter()
        .flat_map(|e| triggers.on_event(&armed, e, 1))
        .map(|f| (f.automation, f.event.data["alliesAlive"].as_i64().unwrap()))
        .collect();
    assert_eq!(
        fired,
        [("wrong".to_string(), 4), ("right".to_string(), 1)],
        "错的那份在还剩 4 个人时就用掉了这一局的一次"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR 050 第 6 条：清单 `[[automations]]` 里的“这局打得特别好或特别差时她说几句”对得上插件登记的 `lol.game_end`：本体按
/// 合并后的事件目录装上它（id 不变、默认开、不开一局一次、会叫她不绑窗口）；插件开着时触发是有效的、不会被标成“不会发生”，
/// 保存时没有提醒；插件关着也装（事不来就不触发），删了不装回；程序里的参数都由事件的同名字段填上；这局结算的一件事触发它。
#[test]
fn the_builtin_game_end_automation_fits_the_registered_event() {
    use kotone_script::library::{event_args, validate_args};
    const ID: &str = "builtin-lol-game-end-cheer";
    let dir = std::env::temp_dir().join(format!(
        "kotone-lol-game-end-builtin-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // 插件契约把 `[[automations]]` 读成不透明的值，外壳装的时候转（ADR 067 第 1 期审查后；和外壳的
    // `automation::builtin_automation` 一样是 serde 转成 `BuiltinAutomation`）
    let specs = &manifest()
        .automations
        .iter()
        .map(|a| {
            serde_json::from_value::<kotone_script::library::BuiltinAutomation>(a.clone()).unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        specs.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        [ID]
    );
    // 插件关着：目录里照样有这件事（标着不会发生），照样装
    let mut off = Settings::default();
    off.plugins.insert(
        "lol".into(),
        serde_json::from_value(json!({"enabled": false})).unwrap(),
    );
    let library = AutomationLibrary::open(dir.join("automations.json")).unwrap();
    assert!(library
        .ensure_builtin(specs, &event_catalog([manifest()], &off))
        .unwrap());
    let a = library.get(ID).unwrap();
    assert_eq!(a.name, "英雄联盟这局打得特别好或特别差时她说几句");
    assert!(!a.description.contains("  "), "{}", a.description);
    assert!(a.action.uses().asks && !a.action.uses().window);
    let source = a.action.source();
    assert!(
        source.starts_with("-- 这局打得特别好或特别差才叫她"),
        "{source}"
    );
    assert!(source.contains("local LOSS_STREAK = 3"), "{source}");
    assert!(source.contains("ask(\"这局刚结束"), "{source}");
    assert!(source.contains("没什么特别想说的就不说"), "{source}");
    validate_args(&a.params, &Map::new()).unwrap();
    {
        let on = a.on.as_ref().unwrap();
        assert!(on.enabled, "只在特别的局才叫她：默认开（ADR 050）");
        assert_eq!(on.game.as_deref(), Some("lol"));
        assert!(on.matches.is_empty() && !on.once_per_match && on.cooldown_seconds == 0);
    }
    // 删了不装回
    library.delete(ID).unwrap();
    assert!(!library
        .ensure_builtin(specs, &event_catalog([manifest()], &off))
        .unwrap());
    assert!(library.get(ID).is_none());
    let on = a.on.clone().unwrap();
    let events = event_catalog([manifest()], &Settings::default());
    assert_eq!(validate_trigger(&on, &events).unwrap(), on);
    assert!(events.notes(&on).is_empty(), "{:?}", events.notes(&on));
    assert!(trigger_hints(&a, &events).is_empty());
    let event = Event::new("lol.game_end", Caller::plugin("lol"))
        .in_game("lol")
        .at(1)
        .with_data(
            serde_json::from_value(
                json!({"win": true, "queue": "海克斯大乱斗", "durationSeconds": 1112,
            "champion": "寒冰", "kills": 12, "deaths": 3, "assists": 20, "damageRank": 1,
            "pentaKill": false, "todayWinStreak": 3, "todayLossStreak": 0}),
            )
            .unwrap(),
        );
    // 每个参数都由这件事的同名字段填上（字段都是清单里登记过的，见 auto_cards 的测试）
    let args = event_args(&a.params, &event);
    assert_eq!(args.len(), a.params.len(), "{args:?}");
    let armed = [Armed {
        id: &a.id,
        trigger: &on,
    }];
    let fired = Triggers::default().on_event(&armed, &event, 1);
    assert_eq!(fired.len(), 1);
    assert!(trigger_matches(&on, &event));
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR 057 验收“回放里同一串事件触发的自动化和以前一样”：录的海斗里一帧一帧的事（进对局、拿龙、团灭、队友一个个倒下、
/// 十个人同一帧全倒）经游戏中心发事件的口子（`games::dispatch_on`）发到总线上，自动化的触发从总线上收（只要能触发
/// 自动化的），和不经总线直接交给 `Triggers` 的结果一样；一件都没丢、没被限流（每个来源每秒 20 件，一帧就是一次轮询）。
#[test]
fn the_recorded_match_fires_the_same_automations_through_the_bus() {
    use kotone_core::bus::{Bus, Filter};
    use kotone_core::games::{dispatch_on, Hub, Observation, Phase};

    let catalog = std::sync::Arc::new(event_catalog([manifest()], &Settings::default()));
    // ADR 057 第 2 期：英雄联盟的事都给外部 Agent（`event.read` 读得到）
    assert!(catalog
        .entries()
        .iter()
        .filter(|e| e.spec.kind.starts_with("lol."))
        .all(|e| e.external));
    let trigger = |value: Value| -> EventTrigger {
        validate_trigger(&serde_json::from_value(value).unwrap(), &catalog).unwrap()
    };
    let triggers = [
        (
            "enemy-dragon",
            trigger(
                json!({"event": ["lol.dragon_kill"], "game": "lol", "match": {"team": "enemy"}}),
            ),
        ),
        ("anything", trigger(json!({"event": ["lol.*"]}))),
        (
            "my-death",
            trigger(json!({"event": ["lol.my_death"], "game": "lol"})),
        ),
        (
            "my-respawn",
            trigger(json!({"event": ["lol.my_respawn"], "game": "lol"})),
        ),
        (
            "aced",
            trigger(json!({"event": ["lol.ace"], "game": "lol", "match": {"team": "enemy"}})),
        ),
        (
            "last-ally",
            trigger(json!({"event": ["lol.death"], "game": "lol",
            "match": {"team": "ally", "meAlive": true, "alliesAlive": 1}, "cooldownSeconds": 60})),
        ),
        (
            "match",
            trigger(json!({"event": ["game.match_started"], "game": "lol", "oncePerMatch": true})),
        ),
    ];
    let armed: Vec<Armed> = triggers
        .iter()
        .map(|(id, trigger)| Armed { id, trigger })
        .collect();

    let lol = Caller::plugin("lol");
    let mut hub = Hub::default();
    let mut frames: Vec<Vec<Event>> = vec![hub.observe(
        "lol",
        Observation {
            phase: Phase::InMatch,
            native_phase: "InProgress".into(),
            ..Observation::default()
        },
        &lol,
        1_000,
    )];
    let live = |events: &[(&str, &str)]| {
        let mut v = l::sample_json();
        v["events"]["Events"] = Value::Array(
            events
                .iter()
                .map(|(name, extra)| {
                    let mut e: Value = serde_json::from_str(extra).unwrap();
                    e["EventName"] = json!(name);
                    e
                })
                .collect(),
        );
        let game = parse_all_game_data(&v).unwrap();
        new_events(&v, &game, 0)
            .into_iter()
            .map(|(_, kind, data, time)| (kind, data, time))
            .collect::<Vec<_>>()
    };
    let everyone: Vec<String> = l::mayhem_hidden_json()["allPlayers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let name = p["riotIdGameName"].as_str().unwrap();
            if name.is_empty() {
                p["summonerName"].as_str().unwrap().to_string()
            } else {
                name.to_string()
            }
        })
        .collect();
    let everyone: Vec<&str> = everyone.iter().map(String::as_str).collect();
    let alive = mayhem_with_dead(600.0, &[]);
    let wiped = mayhem_with_dead(
        602.0,
        &["玩家乙", "玩家丙", "卡牌大师", "无极剑圣", "对手寅"],
    );
    let more = mayhem_with_dead(
        604.0,
        &[
            "玩家乙",
            "玩家丙",
            "卡牌大师",
            "无极剑圣",
            "对手寅",
            "对手卯",
        ],
    );
    let reported = [
        live(&[(
            "DragonKill",
            r#"{"EventID": 7, "EventTime": 600.5, "DragonType": "Fire", "Stolen": "True", "KillerName": "敌人一"}"#,
        )]),
        live(&[(
            "Ace",
            r#"{"EventID": 8, "EventTime": 815.0, "Acer": "敌人二", "AcingTeam": "CHAOS"}"#,
        )]),
        deaths(&alive, &wiped),
        deaths(&wiped, &more),
        deaths(
            &mayhem_with_dead(700.0, &[]),
            &mayhem_with_dead(702.0, &everyone),
        ),
        deaths(
            &mayhem_with_dead(702.0, &everyone),
            &mayhem_with_dead(730.0, &[]),
        ),
    ];
    for (n, frame) in reported.into_iter().enumerate() {
        frames.push(
            frame
                .into_iter()
                .filter_map(|(kind, data, time)| {
                    hub.push("lol", kind, &lol, data, Some(time), 2_000 + n as u64)
                })
                .collect(),
        );
    }
    assert!(frames.iter().all(|f| !f.is_empty()));
    let biggest = frames.iter().map(Vec::len).max().unwrap();
    assert!(biggest <= kotone_core::bus::RATE_LIMIT, "一帧 {biggest} 件");

    type Fired = (String, String, Value, String);
    let fired = |fires: Vec<kotone_script::triggers::Fire>| -> Vec<Fired> {
        fires
            .into_iter()
            .map(|f| {
                let m = f.event.match_of().to_string();
                (f.automation, f.event.kind, f.event.data, m)
            })
            .collect()
    };
    let mut direct = Triggers::default();
    let mut through_bus = Triggers::default();
    let mut total = 0;
    for (n, frame) in frames.into_iter().enumerate() {
        let now = 10_000 * (n as u64 + 1);
        let want: Vec<Fired> = frame
            .iter()
            .flat_map(|e| fired(direct.on_event(&armed, e, now)))
            .collect();
        // 一帧是一次轮询（2 秒一次）：每帧一条新总线，等于隔开了限流的那一秒
        let lookup = catalog.clone();
        let bus = Bus::default().checking_schema(true);
        bus.set_lookup(std::sync::Arc::new(move |kind: &str| lookup.info(kind)));
        let on = bus.subscribe("automation.on", Filter::triggerable(), 1024);
        let sent = frame.len();
        let failed = dispatch_on(&bus, frame, |_| {});
        assert!(failed.is_empty(), "第 {n} 帧没发出去：{failed:?}");
        let received: Vec<Event> = std::iter::from_fn(|| on.try_recv()).collect();
        assert_eq!(received.len(), sent, "第 {n} 帧丢了");
        assert_eq!(on.dropped(), 0);
        let got: Vec<Fired> = received
            .iter()
            .flat_map(|e| fired(through_bus.on_event(&armed, e, now)))
            .collect();
        assert_eq!(got, want, "第 {n} 帧");
        total += want.len();
    }
    assert!(total >= 8, "这串事确实触发了好几条自动化：{total}");
}
