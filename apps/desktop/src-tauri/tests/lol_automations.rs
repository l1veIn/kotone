//! 英雄联盟的事按自动化的触发、入参对得上（原则 19、21）：旧的自动化（配置里存着 `lol.*` 触发）照样读得进来、照样触发；插件
//! 关着时保存照常，只是说清楚不会发生；插件带的对局结束、进加载界面播报突破口两条自动化（ADR 067 第 5 期起是
//! `plugins/lol/automations/*.luau`，玩家库里记成实例）对得上登记的事，老用户以前装的那两条升级时搬到实例上；录的一局经总线
//! 触发同样的自动化。
//!
//! ADR 067 第 1 期审查后从英雄联盟插件的 `event_catalog_tests.rs` 原样搬来（测试名和断言不变）：这几条要用自动化库
//! （`kotone-script`），插件不依赖它（`kotone-plugin` 的 `tests/plugin_boundaries.rs`），外壳本来就同时依赖插件和自动化。放在外壳的
//! 集成测试（`tests/`）里，不在 `src/`：本体的代码里不写插件登记的事件名（`kotone-core` 的 `tests/event_boundaries.rs`）。
//! 局内数据用插件 `test-support` 特性给的那一份；`deaths`、`game_event`、`mayhem_with_dead` 照插件测试里的写法抄过来（插件那边
//! 还在用 `deaths`、`mayhem_with_dead`）。
//!
//! 第 4 步 8d-2b：英雄联盟搬上插件桥，旧清单（`kotone_plugin_lol::manifest()`）和旧插件表的事件目录
//! （老插件契约的 `event_catalog`）删了。事件目录改照启动以后那样拼：本体的加上插件桥的宿主照 0.2 清单登记的
//! （[`lol_events`]，`kotone_plugin::host::catalog_entries`；插件关着时宿主标“「英雄联盟」插件关着”，以前旧插件表写“英雄联盟插件
//! 关着”）。回放的事件不带对局 id（`in_match`）：插件桥上的插件报的事件和以前旧插件表报到总线的一样，不带对局 id（8d-2a 交接）。

use std::collections::HashMap;

use serde_json::{json, Map, Value};

use kotone_core::bus::Event;
use kotone_core::catalog::{Caller, EventCatalog};
use kotone_core::settings::Settings;
use kotone_plugin_lol::client::events::{death_events, new_events, MyDeaths, Roster};
use kotone_plugin_lol::client::live::{parse_all_game_data, tests as l, LiveGame, LivePlayer};
use kotone_script::bundled::{parse, PluginBundle};
use kotone_script::library::{trigger_hints, AutomationDraft, AutomationLibrary, CreatedBy};
use kotone_script::triggers::{
    trigger_matches, validate_trigger, Armed, EventTrigger, TriggerNotes, Triggers,
};

/// 合并后的事件目录（照启动以后：本体的加上插件桥的宿主照英雄联盟的 0.2 清单登记的；插件关着时照宿主
/// `plugins::host::catalog_entries_in` 标着）。
fn lol_events(settings: &Settings) -> EventCatalog {
    let manifest = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
    let on = settings.plugin_enabled(&manifest.id, true);
    let mut catalog = EventCatalog::generic();
    for mut entry in kotone_plugin::host::catalog_entries(&manifest, true) {
        if !on {
            entry.off = Some(format!("「{}」插件关着", manifest.name));
        }
        catalog.add(entry).unwrap();
    }
    catalog
}

/// 比前后两份局内数据报的阵亡、复活（[`death_events`]，每个人第一次看到时的样子按 `before`）。
fn deaths(before: &Value, after: &Value) -> Vec<(&'static str, Map<String, Value>, f64)> {
    let before = parse_all_game_data(before).unwrap();
    let first: HashMap<String, LivePlayer> = before
        .players
        .iter()
        .map(|p| (p.key(), p.clone()))
        .collect();
    let after: LiveGame = parse_all_game_data(after).unwrap();
    death_events(
        &Roster::of(&before),
        &after,
        &first,
        None,
        None,
        MyDeaths::default(),
    )
}

/// 一件插件报的事 → 游戏中心里的样子（自动化按它触发）。
fn game_event(n: usize, (kind, data, time): (&'static str, Map<String, Value>, f64)) -> Event {
    Event::new(kind, Caller::plugin("lol"))
        .in_game("lol")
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
        .at(1)
        .at_game_time(Some(time))
        .with_data(data);
    let armed: Vec<Armed> = list
        .iter()
        .map(|a| Armed {
            id: &a.id,
            trigger: a.on.as_ref().unwrap().as_event().unwrap(),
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
    // 我阵亡了、我复活了：现在由比前后两份局内数据的那一处报，旧字段照旧（respawnSeconds；ADR 068 第 8a 期只加了对面装备
    // 卡片的数据 enemies、myStats、goldKnown 和同帧分组的 frame，已存的自动化照样触发）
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
    assert_eq!(events[1].data["respawnSeconds"], 12);
    let mut fields: Vec<&str> = events[1]
        .data
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort();
    // 第 4 步 8b-1 加了这局的编号、第几次阵亡（自带的自动化“我阵亡时看对面装备”一局一张卡片、写第几次；只加不减）
    assert_eq!(
        fields,
        [
            "deathCount",
            "enemies",
            "frame",
            "gameId",
            "goldKnown",
            "myStats",
            "respawnSeconds"
        ]
    );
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
    let events = lol_events(&closed);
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
        events.notes(saved.on.as_ref().unwrap().as_event().unwrap()),
        // 8d-2b：插件桥的宿主写插件名带书名号（以前旧插件表写“英雄联盟插件关着”）
        ["「英雄联盟」插件关着，这个触发不会发生；到「插件」里打开以后照常触发"]
    );
    // 重新打开也还在
    let reopened = AutomationLibrary::open(path).unwrap();
    assert_eq!(
        reopened
            .get("auto-1")
            .unwrap()
            .on
            .unwrap()
            .as_event()
            .unwrap()
            .event,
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
    let catalog = lol_events(&Settings::default());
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
    let catalog = lol_events(&Settings::default());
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
    let (wrong_on, right_on) = (
        wrong.on.clone().unwrap().as_event().unwrap().clone(),
        right.on.clone().unwrap().as_event().unwrap().clone(),
    );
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

/// 英雄联盟插件带的自动化（`plugins/lol/automations/*.luau`，ADR 067 第 5 期）照插件桥的规矩读成一份交给自动化库的插件（和外壳
/// `automation::bundled::builtin_bundles` 同一套：`bundled::parse` 读、按合并后的事件目录查触发）。`off` = 插件关着。
fn lol_bundle(settings: &Settings) -> PluginBundle {
    let events = lol_events(settings);
    // 热键触发的（8b-3 的四条一键喊话）：8d-2b 起 0.2 清单照规矩声明了热键资源（以前旧插件表的清单没有，当声明过）
    let manifest = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
    let hotkey = manifest
        .resources
        .iter()
        .any(|r| r.kind == kotone_plugin::manifest::ResourceKind::Hotkey);
    assert!(hotkey);
    let automations = kotone_plugin_lol::AUTOMATIONS
        .iter()
        .map(|(file, text)| {
            let stem = file.strip_suffix(".luau").unwrap();
            let mut bundled = parse("lol", stem, text, hotkey).unwrap();
            if let Some(on) = &bundled.on {
                bundled.on = Some(
                    validate_trigger(on.as_event().unwrap(), &events)
                        .unwrap()
                        .into(),
                );
            }
            bundled
        })
        .collect();
    let off = settings
        .plugins
        .get("lol")
        .and_then(|p| p.enabled)
        .is_some_and(|on| !on);
    PluginBundle {
        plugin: "lol".into(),
        name: "英雄联盟".into(),
        version: "0.2.0-test".into(),
        blocked: off.then(|| "pluginOff".into()),
        automations,
    }
}

fn lol_off() -> Settings {
    let mut off = Settings::default();
    off.plugins.insert(
        "lol".into(),
        serde_json::from_value(json!({"enabled": false})).unwrap(),
    );
    off
}

/// ADR 050 第 6 条：英雄联盟插件带的“这局打得特别好或特别差时她说几句”（以前清单 `[[automations]]`，ADR 067 第 5 期起是
/// `automations/game-end-cheer.luau`，在玩家库里记成实例 `lol.game-end-cheer`）对得上插件登记的 `lol.game_end`：按合并后的
/// 事件目录装上它（默认开、不开一局一次、会叫她不绑窗口）；插件开着时触发是有效的、不会被标成“不会发生”，保存时没有提醒；
/// 插件关着也装（事不来就不触发，标着插件关着）；删不掉（插件带的只能关）；程序读的字段都由事件的同名字段填上；这局结算的一件事
/// 触发它。
#[test]
fn the_builtin_game_end_automation_fits_the_registered_event() {
    use kotone_script::library::{instance_event_args, validate_args};
    const ID: &str = "lol.game-end-cheer";
    let dir = std::env::temp_dir().join(format!(
        "kotone-lol-game-end-builtin-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // 8d-2b 起编进来的文件名带 `.luau`（和交给插件桥宿主的一样）
    let stems: Vec<&str> = kotone_plugin_lol::AUTOMATIONS
        .iter()
        .map(|(file, _)| file.strip_suffix(".luau").unwrap())
        .collect();
    // 第 4 步 8b-1 起还带对局中的六条、8b-2 起还带卡片那五条（以前的推送，ADR 068）、8b-3 起还带四条一键喊话（以前的热键预设）
    assert_eq!(
        stems,
        [
            "game-end-cheer",
            "scout-on-loading",
            "enemy-ult",
            "enemy-item",
            "spell-ready",
            "objective",
            "enemies-down",
            "my-death",
            "opening",
            "summary",
            "today",
            "champ-select",
            "augment-pick",
            "augment-scan",
            "shout-enemy-flash",
            "shout-enemy-records",
            "shout-ally-records",
            "shout-premade"
        ]
    );
    // 插件关着：目录里照样有这件事（标着不会发生），照样装
    let library = AutomationLibrary::open(dir.join("automations.json")).unwrap();
    assert!(library.set_bundles(vec![lol_bundle(&lol_off())]).unwrap());
    let a = library.get(ID).unwrap();
    assert_eq!(a.name, "英雄联盟这局打得特别好或特别差时她说几句");
    assert!(!a.description.contains("  "), "{}", a.description);
    assert!(a.action.uses().asks && !a.action.uses().window);
    // 插件带的程序是说明块后面那段（开头带着说明块后的换行）
    let source = a.action.source();
    assert!(
        source
            .trim_start()
            .starts_with("-- 这局打得特别好或特别差才叫她"),
        "{source}"
    );
    assert!(source.contains("local LOSS_STREAK = 3"), "{source}");
    assert!(source.contains("ask(\"这局刚结束"), "{source}");
    assert!(source.contains("没什么特别想说的就不说"), "{source}");
    validate_args(&a.params, &Map::new()).unwrap();
    {
        let instance = a.instance.as_ref().unwrap();
        assert!(instance.enabled, "只在特别的局才叫她：默认开（ADR 050）");
        assert_eq!(instance.blocked.as_deref(), Some("pluginOff"));
        let on = a.on.as_ref().unwrap().as_event().unwrap();
        assert!(
            !on.enabled,
            "插件关着：开关开着也不跑（实例的触发记成“不跑”）"
        );
        assert_eq!(on.game.as_deref(), Some("lol"));
        assert!(on.matches.is_empty() && !on.once_per_match && on.cooldown_seconds == 0);
    }
    // 删不掉（插件带的只能关）；再交一次不重复装
    assert!(!library.delete(ID).unwrap());
    assert!(!library.set_bundles(vec![lol_bundle(&lol_off())]).unwrap());
    assert!(library.get(ID).is_some());
    // 插件开着：照常跑
    library
        .set_bundles(vec![lol_bundle(&Settings::default())])
        .unwrap();
    let a = library.get(ID).unwrap();
    let on = a.on.clone().unwrap().as_event().unwrap().clone();
    assert!(on.enabled, "只在特别的局才叫她：默认开（ADR 050）");
    let events = lol_events(&Settings::default());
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
    // 程序读的字段（以前是四个参数，现在照实例的规矩直接从事件来）都由这件事的同名字段填上（字段都是清单里登记过的，见
    // auto_cards 的测试）
    let args = instance_event_args(&a.params, &event).unwrap();
    for field in ["win", "damage_rank", "penta_kill", "today_loss_streak"] {
        assert!(source.contains(&format!("args.{field}")), "{field}");
        assert!(args.contains_key(field), "{field}: {args:?}");
    }
    let armed = [Armed {
        id: &a.id,
        trigger: &on,
    }];
    let fired = Triggers::default().on_event(&armed, &event, 1);
    assert_eq!(fired.len(), 1);
    assert!(trigger_matches(&on, &event));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 英雄联盟进加载界面播报突破口（以前本体写的 `builtin-lol-scout-on-loading`，ADR 067 第 5 期起是英雄联盟插件带的
/// `automations/scout-on-loading.luau`）：装上就是关着的（每次花一次 AI 调用，ADR 036 D8）、一局一次、进加载界面时触发、会叫她
/// 不绑窗口、交给她的那句话和以前一字不差；触发照合并后的事件目录有效。ADR 069 第 4 期（审查 1）：游戏中心合成的
/// `game.phase_changed`（to = loading）不再发生，照 ADR 068 推送表改成英雄联盟插件自己报的 `lol.loading`——这里发的就是插件
/// 发的那一件（[`kotone_plugin_lol::loading_event`]），经总线（照合并后的事件目录，清单里声明了它是一局的开始）交给触发：
/// 进加载触发它，进对局不报、不触发；客户端不关接着打第二局，“每局一次”照样再触发一次。
#[test]
fn the_lol_scout_template_is_installed_switched_off_and_valid() {
    const ID: &str = "lol.scout-on-loading";
    let dir = std::env::temp_dir().join(format!("kotone-lol-scout-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let library = AutomationLibrary::open(dir.join("automations.json")).unwrap();
    library
        .set_bundles(vec![lol_bundle(&Settings::default())])
        .unwrap();
    let a = library.get(ID).unwrap();
    let on = a.on.clone().unwrap().as_event().unwrap().clone();
    assert!(!on.enabled, "每次花一次 AI 调用：默认关（ADR 036 D8）");
    assert!(on.once_per_match);
    assert_eq!(on.event, ["lol.loading"]);
    assert_eq!(on.game.as_deref(), Some("lol"));
    assert!(on.matches.is_empty());
    assert_eq!(
        a.action.source().trim(),
        "ask(\"这局进加载界面了。用 lol.scout 看看对面谁是突破口，用一句话告诉我原因（说成信息，不贴标签）。\")"
    );
    let uses = a.action.uses();
    assert!(!uses.window && uses.asks && !uses.speaks, "{uses:?}");
    let events = lol_events(&Settings::default());
    assert_eq!(validate_trigger(&on, &events).unwrap(), on);
    let mut armed_on = on.clone();
    armed_on.enabled = true;
    let armed = [Armed {
        id: &a.id,
        trigger: &armed_on,
    }];
    // 插件发的（宿主经 `Host::game_event` 发到总线：在这个游戏里、来源是英雄联盟插件）
    let bus = kotone_core::bus::Bus::default();
    bus.set_lookup(std::sync::Arc::new(move |kind| events.info(kind)));
    let published = |from: &str, to: &str, game_id: i64| {
        kotone_plugin_lol::loading_event(from, to, Some(game_id)).map(|(kind, data)| {
            bus.publish(
                Event::new(kind, Caller::plugin("lol"))
                    .in_game("lol")
                    .with_data(data),
            )
            .unwrap()
        })
    };
    assert!(published("loading", "in_match", 1).is_none(), "进对局不报");
    let first = published("pre_match", "loading", 1).unwrap();
    assert!(first.starts_match, "清单里声明了它是一局的开始");
    assert_eq!(first.field("gameId"), Some(&json!(1)));
    let mut triggers = Triggers::default();
    assert_eq!(triggers.on_event(&armed, &first, 1).len(), 1);
    let second = published("post_match", "loading", 2).unwrap();
    assert_eq!(
        triggers.on_event(&armed, &second, 3).len(),
        1,
        "客户端不关，第二局照样触发"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 0.2.0 以前装进玩家库里的英雄联盟两条，原样冻结：突破口是本体以前装的那份（`kotone-script` 的夹具），
/// 这局打得特别好或特别差是英雄联盟清单 `[[automations]]` 装上的那份（`tests/fixtures/builtin-lol-game-end-cheer-0.1.json`，
/// 照以前 `BuiltinAutomation::install` 校验过的样子）。都是从 1872e99a 的父提交生成的。
fn shipped_lol() -> (Value, Value) {
    let all: Vec<Value> = serde_json::from_str(include_str!(
        "../../../../crates/kotone-script/tests/fixtures/builtin-automations-0.1.json"
    ))
    .unwrap();
    let scout = all
        .into_iter()
        .find(|a| a["id"] == "builtin-lol-scout-on-loading")
        .unwrap();
    let cheer =
        serde_json::from_str(include_str!("fixtures/builtin-lol-game-end-cheer-0.1.json")).unwrap();
    (scout, cheer)
}

/// 写一份老用户的库：这两条（`builtin` 里记着两条），升级一次，返回（这一次的结果、库、记的几笔）。
fn retire_lol(
    dir: &std::path::Path,
    scout: Value,
    cheer: Value,
    on_a_hotkey: &dyn Fn(&str) -> bool,
) -> (
    Vec<kotone_script::library::Retired>,
    AutomationLibrary,
    Vec<String>,
) {
    use kotone_script::upgrade::{retire_builtin, retire_notes, RetireContext};
    let path = dir.join("automations.json");
    let _ = std::fs::remove_file(&path);
    std::fs::write(
        &path,
        serde_json::to_vec(&json!({
            "version": 1, "nextId": 1,
            "builtin": ["builtin-lol-scout-on-loading", "builtin-lol-game-end-cheer"],
            "automations": [scout, cheer],
        }))
        .unwrap(),
    )
    .unwrap();
    let library = AutomationLibrary::open(path.clone()).unwrap();
    let bundles = [lol_bundle(&Settings::default())];
    let context = RetireContext {
        bundles: &bundles,
        plugins: &["lol"],
        on_a_hotkey,
    };
    let retire = |library: &AutomationLibrary| {
        library
            .retire_builtins(&|id, before| retire_builtin(id, before, &context))
            .unwrap()
    };
    let done = retire(&library).unwrap();
    let notes = retire_notes(&done, &bundles)
        .into_iter()
        .map(String::from)
        .collect();
    library.set_bundles(bundles.to_vec()).unwrap();
    // 只做一次：再来、重开都不动
    assert!(retire(&library).is_none());
    assert!(retire(&AutomationLibrary::open(path).unwrap()).is_none());
    (done, library, notes)
}

/// ADR 072 搬迁表“本体自带的 9 条”那一行里英雄联盟的两条（玩家 2026-11-29 定的），没改过的：老用户库里的
/// `builtin-lol-scout-on-loading`（玩家打开了）和 `builtin-lol-game-end-cheer`（玩家关了）和最后发行的那份一样（只差开关），
/// 升级时搬到英雄联盟插件的实例上——开关照带，原条目去掉，记一笔；只做一次。
#[test]
fn old_lol_builtins_move_to_the_plugin_instances_with_the_players_switches() {
    use kotone_script::library::Retire;
    let dir = std::env::temp_dir().join(format!("kotone-lol-retire-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut scout, mut cheer) = shipped_lol();
    scout["on"]["enabled"] = json!(true);
    cheer["on"]["enabled"] = json!(false);
    let (done, library, notes) = retire_lol(&dir, scout, cheer, &|_| false);
    assert!(
        done.iter().all(|d| matches!(d.what, Retire::Move(_))),
        "{done:?}"
    );
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(
        notes.iter().any(|n| n
            .contains("「英雄联盟进加载界面播报突破口」现在是「英雄联盟」插件带的自动化（开着）")),
        "{notes:?}"
    );
    assert!(notes.iter().any(|n| n.contains("（关着）")), "{notes:?}");
    assert!(
        library.get("builtin-lol-scout-on-loading").is_none(),
        "原条目去掉"
    );
    assert!(library.get("builtin-lol-game-end-cheer").is_none());
    let scout = library.get("lol.scout-on-loading").unwrap();
    assert!(scout.instance.as_ref().unwrap().enabled, "玩家打开的照开");
    let cheer = library.get("lol.game-end-cheer").unwrap();
    assert!(!cheer.instance.as_ref().unwrap().enabled, "玩家关了的照关");
    assert!(cheer.params.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 审查第 1、2 条：玩家改过的（程序、名字、说明、触发里除了开关的字段、加了定时、改了一个插件那条已经没有的参数的缺省值），或者有
/// 热键指向它（三种写法由外壳认，这里只交“指着”）——不搬：原样留着当玩家自己的（`createdBy` 是玩家，改过的都在），插件带的那条
/// 记成关着（免得同一局叫她两次），记一笔“你改过，留成你自己的；插件带的那条先关着”。只做一次。原来这条测试里的数据（程序改成
/// `ask("x")` / `ask("y")`、“今天现在几连败”的缺省值改成 5）在这里，断言从“搬走”改成“留下、实例关着”。
#[test]
fn edited_old_lol_builtins_stay_the_players_and_the_plugin_ones_start_off() {
    use kotone_script::library::{CreatedBy, Retire};
    let dir = std::env::temp_dir().join(format!("kotone-lol-retire-edited-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let check = |scout: Value, cheer: Value, hotkey: &dyn Fn(&str) -> bool, what: &str| {
        let (done, library, notes) = retire_lol(&dir, scout.clone(), cheer.clone(), hotkey);
        assert!(
            done.iter()
                .all(|d| matches!(d.what, Retire::KeepBeside(..))),
            "{what}：{done:?}"
        );
        for (old, instance) in [
            (&scout, "lol.scout-on-loading"),
            (&cheer, "lol.game-end-cheer"),
        ] {
            let id = old["id"].as_str().unwrap();
            let mine = library
                .get(id)
                .unwrap_or_else(|| panic!("{what}：{id} 留着"));
            assert_eq!(mine.created_by, CreatedBy::User, "{what}");
            assert_eq!(
                serde_json::to_value(&mine.action).unwrap(),
                old["action"],
                "{what}：程序照留"
            );
            assert_eq!(
                serde_json::to_value(&mine.params).unwrap(),
                old["params"],
                "{what}：参数照留"
            );
            assert_eq!(mine.name, old["name"].as_str().unwrap(), "{what}");
            assert_eq!(
                serde_json::to_value(&mine.on).unwrap()["enabled"],
                old["on"]["enabled"],
                "{what}：玩家那条的开关不动"
            );
            assert!(
                !library.get(instance).unwrap().instance.unwrap().enabled,
                "{what}：插件带的 {instance} 先关着"
            );
        }
        assert_eq!(notes.len(), 2, "{what}：{notes:?}");
        assert!(
            notes
                .iter()
                .all(|n| n.contains("你改过，留成你自己的；「英雄联盟」插件带的那条先关着")),
            "{what}：{notes:?}"
        );
    };
    let (shipped_scout, shipped_cheer) = shipped_lol();

    // 原来这条测试的数据：程序都改了，“今天现在几连败”的缺省值改成 5（插件那条已经没有这个参数，带不过去）
    let mut scout = shipped_scout.clone();
    scout["on"]["enabled"] = json!(true);
    scout["action"]["source"] = json!("ask(\"x\")");
    let mut cheer = shipped_cheer.clone();
    cheer["on"]["enabled"] = json!(false);
    cheer["action"]["source"] = json!("ask(\"y\")");
    cheer["params"][3]["default"] = json!(5);
    check(scout, cheer, &|_| false, "改了程序");

    // 程序没动，只改了别的：名字 / 说明 / 一局一次 / 冷却 / 定时 / 一个参数的缺省值
    let mut scout = shipped_scout.clone();
    scout["on"]["oncePerMatch"] = json!(false);
    let mut cheer = shipped_cheer.clone();
    cheer["params"][3]["default"] = json!(5);
    check(scout, cheer, &|_| false, "改了一局一次、参数的缺省值");
    let mut scout = shipped_scout.clone();
    scout["name"] = json!("看对面谁好打");
    let mut cheer = shipped_cheer.clone();
    cheer["on"]["cooldownSeconds"] = json!(60);
    check(scout, cheer, &|_| false, "改了名字、冷却");
    let mut scout = shipped_scout.clone();
    scout["description"] = json!("我自己的说明");
    let mut cheer = shipped_cheer.clone();
    cheer["schedule"] = json!({"cron": "0 8 * * *", "enabled": false, "args": {}});
    check(scout, cheer, &|_| false, "改了说明、加了定时");
    let mut scout = shipped_scout.clone();
    scout["on"]["match"] = json!({"to": "in_game"});
    let mut cheer = shipped_cheer.clone();
    cheer.as_object_mut().unwrap().remove("on");
    check(scout, cheer, &|_| false, "改了触发的条件、删了触发");

    // 一个字都没改，但有热键指向它：也留下
    check(
        shipped_scout.clone(),
        shipped_cheer.clone(),
        &|id| id.starts_with("builtin-lol-"),
        "有热键指向",
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// ADR 057 验收“回放里同一串事件触发的自动化和以前一样”：录的海斗里一帧一帧的事（进对局、拿龙、团灭、队友一个个倒下、
/// 十个人同一帧全倒）发到总线上（英雄联盟插件报的事，在这个游戏里、来源是它；以前经游戏中心发事件的口子
/// `games::dispatch_on` 补上“这一局”，ADR 069 第 4 期游戏中心删了，宿主直接发），自动化的触发从总线上收（只要能触发自动化的），
/// 和不经总线直接交给 `Triggers` 的结果一样；一件都没丢、没被限流（每个来源每秒 20 件，一帧就是一次轮询）。游戏中心合成的
/// `game.match_started`（“每局一次”的那一条触发）不再发生，这条触发删了（ADR 069：游戏库不再合成阶段和局）。
#[test]
fn the_recorded_match_fires_the_same_automations_through_the_bus() {
    use kotone_core::bus::{Bus, Filter};

    let catalog = std::sync::Arc::new(lol_events(&Settings::default()));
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
    ];
    let armed: Vec<Armed> = triggers
        .iter()
        .map(|(id, trigger)| Armed { id, trigger })
        .collect();

    let lol = Caller::plugin("lol");
    let mut frames: Vec<Vec<Event>> = Vec::new();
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
                .map(|(kind, data, time)| {
                    Event::new(kind, lol.clone())
                        .in_game("lol")
                        .at(2_000 + n as u64)
                        .at_game_time(Some(time))
                        .with_data(data)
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
        let failed: Vec<String> = frame
            .into_iter()
            .filter_map(|e| bus.publish(e).err().map(|err| err.to_string()))
            .collect();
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

/// ADR 068 第 8a 期验收：英雄联盟“事实变事件”。录的海斗和拼的一局峡谷一份一份地看（插件 `test-support` 的 `replay`）：
/// - 同一帧的事件带同一个 `frame`（游戏时间取整）；五种都有（关键等级那几件带 `spike`），对面倒了人、还没到“对面阵亡”的门槛
///   （还要 30 秒以上才复活的刚到 3 个）也报；“资源快刷了”的 `lol.objective_soon` 在刷新前 60 秒报。
///   8b-1 起对局中的推送删了（ADR 068“推送怎么拆”：说法归插件自带的自动化），8a 这里“和推送同一帧、反过来也一样”的对照换到
///   外壳的 `automation/lol_tests.rs`：冻结的事件喂自带的自动化，和冻结的推送逐字比（同一帧、同一句；资源快刷了的自动化等到
///   还剩 30 秒再说，说的时刻和以前推送的那一份差不到 2 秒）。
/// - 经总线：照主循环每 2 秒一轮、排着的 1.2 秒以后补发过插件的 `Pacer`（`replay::paced`），照总线的规矩（每个来源从第一件
///   起一秒一个窗口）数，每个窗口不超过 20 件、一件不丢（登记的字段对得上，总线查 Schema）；同样要紧的照来的顺序，要紧的
///   （阵亡、对面又倒了人）晚不过一个补发窗口，别的晚不过两个。
#[test]
fn the_068_events_come_in_frames_and_pass_the_bus() {
    use kotone_core::bus::{Bus, Filter, RATE_LIMIT};
    use kotone_plugin_lol::replay;

    let mayhem = replay::recorded_mayhem();
    let rift = replay::rift_story();
    let kinds = [
        "lol.level",
        "lol.item",
        "lol.spell_ready",
        "lol.enemies_down",
        "lol.my_death",
    ];
    let mut seen = std::collections::BTreeSet::new();
    let mut downs_below_three = 0;
    for frame in mayhem.iter().chain(&rift) {
        for e in &frame.events {
            if kinds.contains(&e.0) && (e.0 != "lol.level" || e.1["spike"] != "") {
                seen.insert(e.0);
            }
            if e.0 == "lol.enemies_down" && e.1["longCount"].as_i64().unwrap() < 3 {
                downs_below_three += 1;
            }
            if let Some(f) = e.1.get("frame") {
                assert_eq!(
                    f,
                    &json!(frame.time.round() as i64),
                    "{} 秒：{}",
                    frame.time,
                    e.0
                );
            }
        }
    }
    assert!(downs_below_three > 0, "对面倒了人、还没到 3 个也报");
    assert_eq!(seen.len(), kinds.len(), "{seen:?}");
    // 资源快刷：刷新前 60 秒报，同一次刷新只报一次
    let soon: Vec<(f64, String, i64)> = rift
        .iter()
        .flat_map(|f| f.events.iter().filter(|e| e.0 == "lol.objective_soon"))
        .map(|e| {
            (
                e.2,
                e.1["objective"].as_str().unwrap().to_string(),
                e.1["spawnAt"].as_i64().unwrap(),
            )
        })
        .collect();
    assert!(!soon.is_empty());
    for (at, _, spawn) in &soon {
        assert_eq!(*spawn as f64 - at, 60.0);
    }
    let once: std::collections::BTreeSet<(String, i64)> =
        soon.iter().map(|(_, o, s)| (o.clone(), *s)).collect();
    assert_eq!(once.len(), soon.len(), "{soon:?}");

    // 经总线：一轮一条新总线（隔开限流的那一秒，和上面的回放一样），总线查 Schema
    let catalog = std::sync::Arc::new(lol_events(&Settings::default()));
    let frames: Vec<replay::Frame> = mayhem.into_iter().chain(rift).collect();
    // 每件事：（要紧的程度，类型，游戏时间，第几帧）
    let all: Vec<(u8, String, f64, usize)> = frames
        .iter()
        .enumerate()
        .flat_map(|(n, f)| {
            f.events
                .iter()
                .map(move |e| (kotone_plugin_lol::pacer::rank(e.0), e.0.to_string(), e.2, n))
        })
        .collect();
    let biggest = frames.iter().map(|f| f.events.len()).max().unwrap();
    let sends = replay::paced(&frames);
    // 照总线的规矩分窗口：从窗口里第一件起满一秒，下一件开新窗口
    let mut windows: Vec<Vec<kotone_plugin_lol::pacer::Paced>> = Vec::new();
    let mut opened: Option<std::time::Duration> = None;
    let mut delivered = Vec::new();
    for (at, sent) in &sends {
        if opened.map_or(true, |o| *at - o >= std::time::Duration::from_secs(1)) {
            opened = Some(*at);
            windows.push(Vec::new());
        }
        windows.last_mut().unwrap().extend(sent.iter().cloned());
        delivered.extend(
            sent.iter()
                .map(|e| (e.kind.to_string(), e.time.unwrap(), *at)),
        );
    }
    let mut events_out = Vec::new();
    for (n, round) in windows.iter().enumerate() {
        assert!(
            round.len() <= RATE_LIMIT,
            "第 {n} 个窗口 {} 件",
            round.len()
        );
        let lookup = catalog.clone();
        let bus = Bus::default().checking_schema(true);
        bus.set_lookup(std::sync::Arc::new(move |kind: &str| lookup.info(kind)));
        let on = bus.subscribe("automation.on", Filter::triggerable(), 1024);
        for e in round {
            let event = Event::new(e.kind, Caller::plugin("lol"))
                .in_game("lol")
                .at(10_000 + n as u64)
                .at_game_time(e.time)
                .with_data(e.data.clone());
            bus.publish(event)
                .unwrap_or_else(|err| panic!("第 {n} 轮 {} 没发出去：{err}", e.kind));
        }
        let received: Vec<Event> = std::iter::from_fn(|| on.try_recv()).collect();
        assert_eq!(received.len(), round.len(), "第 {n} 个窗口丢了");
        events_out.extend(received.into_iter().map(|e| (e.kind, e.game_time.unwrap())));
    }
    // 一件不丢：发出去的和报的一样多、一样的几件；同样要紧的照来的顺序
    assert_eq!(events_out.len(), all.len());
    assert_eq!(
        events_out,
        delivered
            .iter()
            .map(|(k, t, _)| (k.clone(), *t))
            .collect::<Vec<_>>()
    );
    for rank in 0..=2u8 {
        let came: Vec<(String, f64)> = all
            .iter()
            .filter(|e| e.0 == rank)
            .map(|e| (e.1.clone(), e.2))
            .collect();
        let went: Vec<(String, f64)> = delivered
            .iter()
            .filter(|e| kotone_plugin_lol::pacer::rank(&e.0) == rank)
            .map(|e| (e.0.clone(), e.1))
            .collect();
        assert_eq!(went, came, "要紧的程度 {rank}：一件不丢、照来的顺序");
    }
    // 晚多久：第 n 帧在主循环的第 n 轮（n × 2 秒）交给 Pacer；同一件事（类型 + 游戏时间）按出现的先后对上
    let window = kotone_plugin_lol::pacer::WINDOW;
    let mut latest = [std::time::Duration::ZERO; 3];
    let mut pending: std::collections::HashMap<(String, u64), std::collections::VecDeque<usize>> =
        std::collections::HashMap::new();
    for (_, kind, time, n) in &all {
        pending
            .entry((kind.clone(), time.to_bits()))
            .or_default()
            .push_back(*n);
    }
    for (kind, time, at) in &delivered {
        let n = pending
            .get_mut(&(kind.clone(), time.to_bits()))
            .and_then(|q| q.pop_front())
            .unwrap();
        let late = *at - replay::MAIN_LOOP * n as u32;
        let rank = kotone_plugin_lol::pacer::rank(kind) as usize;
        latest[rank] = latest[rank].max(late);
    }
    assert!(latest[0] <= window, "要紧的最多晚一个窗口：{latest:?}");
    assert!(latest.iter().all(|l| *l <= window * 2), "{latest:?}");
    println!("一帧最多 {biggest} 件（过 Pacer 之前），最晚 {latest:?}");
}
