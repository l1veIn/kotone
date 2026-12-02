use std::collections::HashMap;

use serde_json::{json, Map, Value};

use super::*;
use kotone_core::bus::Event;
use kotone_core::catalog::{
    generic_events, kotone_events, Caller, CatalogEntry, EventSpec, FIRST_VERSION, GENERIC_ADAPTER,
    GENERIC_SCOPE, KOTONE_ADAPTER,
};

fn data(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}
/// 一个假的插件“示例”（适配器 `demo`）登记的事：本体不认识任何具体游戏的事，测试也用不着英雄联盟。
fn demo_spec(kind: &str, label: &str, fields: &[&str]) -> EventSpec {
    EventSpec {
        kind: kind.into(),
        label: label.into(),
        data: fields
            .iter()
            .map(|f| (f.to_string(), format!("{f} 的说明")))
            .collect(),
        needs: vec!["live".into()],
        untrusted: false,
        external: true,
        starts_match: false,
    }
}

fn demo_entry(spec: EventSpec, off: Option<&str>) -> CatalogEntry {
    CatalogEntry {
        spec,
        adapter: "demo".into(),
        plugin: Some(("demo".into(), "示例".into())),
        games: vec!["demo".into()],
        off: off.map(str::to_string),
        version: FIRST_VERSION,
        external: true,
        triggers: true,
    }
}

/// 本体的 `game.*` 加上“示例”插件登记的事；`off` 是插件关着时的原因。
fn demo_catalog(off: Option<&str>) -> EventCatalog {
    let mut catalog = EventCatalog::generic();
    for spec in [
        demo_spec("demo.boss_down", "打掉了首领", &["team", "boss", "stolen"]),
        demo_spec("demo.ace", "团灭", &["team"]),
        demo_spec("demo.multikill", "三杀以上", &["team", "count"]),
    ] {
        catalog.add(demo_entry(spec, off)).unwrap();
    }
    catalog
}

fn trigger(value: serde_json::Value) -> EventTrigger {
    serde_json::from_value(value).unwrap()
}

#[test]
fn triggers_are_checked_before_saving() {
    let events = demo_catalog(None);
    let ok = validate_trigger(
        &trigger(json!({
            "event": [" game.phase_changed "], "game": "demo", "match": {"to": ["loading", "in_match"]}, "for": 60
        })),
        &events,
    )
    .unwrap();
    assert_eq!(ok.event, ["game.phase_changed"]);
    assert_eq!(ok.mode, RunMode::Single);
    assert!(ok.enabled);
    assert!(validate_trigger(&trigger(json!({"event": ["demo.*"]})), &events).is_ok());
    assert!(validate_trigger(
        &trigger(json!({"event": ["game.*", "demo.boss_down"]})),
        &events
    )
    .is_ok());
    for (bad, want) in [
        (json!({"event": []}), "至少"),
        (json!({"event": ["demo.pentakill"]}), "没有"),
        (json!({"event": ["foo.*"]}), "没有"),
        (json!({"event": ["dem.*"]}), "没有"),
        (
            json!({"event": ["demo.ace"], "for": 10}),
            "game.phase_changed",
        ),
        (
            json!({"event": ["demo.ace"], "match": {"team": {"a": 1}}}),
            "match.team",
        ),
        (
            json!({"event": ["game.phase_changed"], "for": 99999}),
            "for",
        ),
    ] {
        let error = validate_trigger(&trigger(bad.clone()), &events).unwrap_err();
        assert!(error.contains(want), "{bad} → {error}");
    }
    // 不认识的字段直接拒（打错字不会悄悄失效）
    assert!(
        serde_json::from_value::<EventTrigger>(json!({"event": ["demo.ace"], "when": 1})).is_err()
    );
    // 只有本体的目录（插件没装）：插件的事认不得
    let error = validate_trigger(
        &trigger(json!({"event": ["demo.ace"]})),
        &EventCatalog::generic(),
    )
    .unwrap_err();
    assert!(error.contains("没有“demo.ace”"), "{error}");
}

/// 插件关着：它登记的事还认得（保存成功、旧的不报废），保存时说清楚“这个触发不会发生”（原则 21）。
#[test]
fn a_closed_plugins_events_still_validate_with_a_note() {
    let closed = demo_catalog(Some("示例插件关着"));
    let open = demo_catalog(None);
    let only_demo =
        trigger(json!({"event": ["demo.boss_down", "demo.ace"], "match": {"team": "enemy"}}));
    assert!(validate_trigger(&only_demo, &closed).is_ok());
    assert!(open.notes(&only_demo).is_empty());
    assert_eq!(
        closed.notes(&only_demo),
        ["示例插件关着，这个触发不会发生；到「插件」里打开以后照常触发"]
    );
    // 前缀也一样
    let any = trigger(json!({"event": ["demo.*"]}));
    assert_eq!(closed.notes(&any).len(), 1);
    // 和通用的事混着写：只说不会发生的那几种。ADR 069 第 4 期删了游戏中心，本体的 `game.*` 也不会再发生了（原来这里只有
    // 示例插件那一条）
    let mixed = trigger(json!({"event": ["game.match_ended", "demo.ace"]}));
    assert_eq!(
        closed.notes(&mixed),
        [
            format!(
                "{}：这个触发不会再发生",
                kotone_core::catalog::RETIRED_GAME_EVENTS
            ),
            "示例插件关着，这个触发不会发生；到「插件」里打开以后照常触发".to_string(),
        ]
    );
    let mixed_open = trigger(json!({"event": ["game.match_ended", "demo.ace"]}));
    assert_eq!(
        open.notes(&mixed_open),
        [format!(
            "{}：其中“一局结束了”不会再发生",
            kotone_core::catalog::RETIRED_GAME_EVENTS
        )]
    );
    // 触发关着：不用提醒
    let mut paused = only_demo.clone();
    paused.enabled = false;
    assert!(closed.notes(&paused).is_empty());
    // 本体的事：ADR 069 第 4 期以前从不提醒；删了游戏中心以后提醒“不会再发生”，不叫人去「插件」里打开
    assert_eq!(
        closed.notes(&trigger(json!({"event": ["game.phase_changed"]}))),
        [format!(
            "{}：这个触发不会再发生",
            kotone_core::catalog::RETIRED_GAME_EVENTS
        )]
    );
}

/// `game.state` 的事件目录：按适配器分组；插件关着时不列它的事，只说为什么、怎么办。
#[test]
fn the_summary_lists_what_can_happen_now() {
    let open = demo_catalog(None).summary();
    assert_eq!(open[0]["adapter"], "generic");
    assert_eq!(open[0]["games"], "所有认得的游戏");
    assert!(open[0].get("plugin").is_none());
    assert_eq!(open[1]["adapter"], "demo");
    assert_eq!(open[1]["plugin"], "示例");
    assert_eq!(open[1]["games"], "demo");
    assert_eq!(open[1]["events"].as_array().unwrap().len(), 3);
    assert_eq!(open[1]["events"][0]["type"], "demo.boss_down");
    assert!(open[1]["events"][0]["data"]["boss"].is_string());
    assert!(open[1].get("off").is_none());

    let closed = demo_catalog(Some("示例插件关着")).summary();
    assert_eq!(closed[1]["events"], json!([]));
    assert_eq!(
        closed[1]["off"],
        "示例插件关着：这些事现在都不会发生；到「插件」里打开以后才有"
    );
    // 本体的：ADR 069 第 4 期以前照常列出；删了游戏中心以后都不会再发生，和关着的插件一样只说为什么
    assert_eq!(closed[0]["events"], json!([]));
    assert!(closed[0]["off"]
        .as_str()
        .unwrap()
        .starts_with(kotone_core::catalog::RETIRED_GAME_EVENTS));
    assert_eq!(open[0]["events"], json!([]));
}

#[test]
fn two_plugins_cannot_register_the_same_event() {
    let mut catalog = demo_catalog(None);
    let error = catalog
        .add(demo_entry(demo_spec("demo.ace", "又一个团灭", &[]), None))
        .unwrap_err();
    assert!(error.contains("示例插件"), "{error}");
    let error = catalog
        .add(demo_entry(demo_spec("game.started", "x", &[]), None))
        .unwrap_err();
    assert!(error.contains("本体"), "{error}");
    assert_eq!(
        catalog.entries().len(),
        EventCatalog::generic().entries().len() + 3
    );
}

fn event(kind: &str, game: &str, data: serde_json::Value) -> Event {
    Event::new(kind, Caller::plugin("test"))
        .in_game(game)
        .in_match(format!("{game}-1"))
        .with_data(data.as_object().cloned().unwrap_or_default())
}

#[test]
fn matching_is_a_subset_with_arrays_as_or() {
    let t = trigger(json!({"event": ["demo.boss_down"], "game": "demo",
        "match": {"team": "enemy", "boss": ["golem", "dragon"]}}));
    let fire = event(
        "demo.boss_down",
        "demo",
        json!({"team": "enemy", "boss": "golem", "stolen": false}),
    );
    assert!(trigger_matches(&t, &fire), "多出来的字段不影响");
    assert!(!trigger_matches(
        &t,
        &event(
            "demo.boss_down",
            "demo",
            json!({"team": "ally", "boss": "golem"})
        )
    ));
    assert!(!trigger_matches(
        &t,
        &event("demo.boss_down", "demo", json!({"team": "enemy"}))
    ));
    assert!(!trigger_matches(
        &t,
        &event(
            "demo.boss_down",
            "cs2",
            json!({"team": "enemy", "boss": "golem"})
        )
    ));
    let any = trigger(json!({"event": ["demo.*"], "match": {"count": 5}}));
    assert!(trigger_matches(
        &any,
        &event("demo.multikill", "demo", json!({"count": 5.0}))
    ));
    assert!(!trigger_matches(
        &any,
        &event("demox.multikill", "demo", json!({"count": 5}))
    ));
    let mut off = any.clone();
    off.enabled = false;
    assert!(!trigger_matches(
        &off,
        &event("demo.multikill", "demo", json!({"count": 5}))
    ));
}

#[test]
fn once_per_match_and_cooldown() {
    let once = trigger(json!({"event": ["demo.boss_down"], "oncePerMatch": true}));
    let every = trigger(json!({"event": ["demo.boss_down"]}));
    let cooled = trigger(json!({"event": ["demo.boss_down"], "cooldownSeconds": 60}));
    let armed = [
        Armed {
            id: "once",
            trigger: &once,
        },
        Armed {
            id: "every",
            trigger: &every,
        },
        Armed {
            id: "cooled",
            trigger: &cooled,
        },
    ];
    let boss = event("demo.boss_down", "demo", json!({}));
    let mut t = Triggers::default();
    let mut fired: HashMap<String, u32> = HashMap::new();
    for i in 0..5u64 {
        for f in t.on_event(&armed, &boss, i * 10_000) {
            *fired.entry(f.automation).or_default() += 1;
        }
    }
    assert_eq!(fired["once"], 1);
    assert_eq!(fired["every"], 5, "触发本身不限次数（每局叫她几次看 ask）");
    // 0 秒、40 秒都在 60 秒冷却里只算第一次；（0、10、20、30、40 秒）
    assert_eq!(fired["cooled"], 1);

    // 一局结束：次数清零
    t.on_event(
        &armed,
        &event("game.match_ended", "demo", json!({})),
        100_000,
    );
    let again: Vec<String> = t
        .on_event(&armed, &boss, 200_000)
        .into_iter()
        .map(|f| f.automation)
        .collect();
    assert_eq!(again, ["once", "every", "cooled"]);
}

/// ADR 045 D2：按游戏事件触发时每个自动化每局最多叫她 3 次，按（自动化，游戏）记；一局结束、游戏退出清零。
#[test]
fn asks_are_capped_per_automation_game_and_match() {
    let mut t = Triggers::default();
    let take = |t: &mut Triggers, a: &str, g: &str| t.take_ask(a, g, ASKS_PER_MATCH);
    for _ in 0..ASKS_PER_MATCH {
        assert!(take(&mut t, "scout", "lol"));
    }
    assert!(!take(&mut t, "scout", "lol"), "第 4 次不交给她");
    assert!(take(&mut t, "scout", "cs2"), "别的游戏另算");
    assert!(take(&mut t, "other", "lol"), "别的自动化另算");
    // 一局结束：这个游戏的清零，别的游戏不动
    t.on_event(&[], &event("game.match_ended", "lol", json!({})), 1);
    assert!(take(&mut t, "scout", "lol"));
    assert!(take(&mut t, "scout", "cs2"));
    assert!(take(&mut t, "scout", "cs2"));
    assert!(!take(&mut t, "scout", "cs2"));
    // 游戏退出也清零
    t.on_event(&[], &event("game.stopped", "cs2", json!({})), 2);
    assert!(take(&mut t, "scout", "cs2"));
    // 别的事不清零
    t.on_event(&[], &event("game.phase_changed", "lol", json!({})), 3);
    assert!(take(&mut t, "scout", "lol"));
    assert!(take(&mut t, "scout", "lol"));
    assert!(!take(&mut t, "scout", "lol"));
}

/// ADR 069 第 3 期：插件声明成“游戏关了”的信号由外壳认出来、调 `match_over`——这个游戏的每局次数、每局叫她的次数清零，
/// 别的游戏不动（本体不写插件的事件名）。
#[test]
fn match_over_clears_one_games_counts() {
    let mut t = Triggers::default();
    let take = |t: &mut Triggers, a: &str, g: &str| t.take_ask(a, g, ASKS_PER_MATCH);
    for _ in 0..ASKS_PER_MATCH {
        assert!(take(&mut t, "recap", "lol"));
        assert!(take(&mut t, "recap", "cs2"));
    }
    assert!(!take(&mut t, "recap", "lol"));
    t.match_over("lol");
    assert!(take(&mut t, "recap", "lol"), "这个游戏清零了");
    assert!(!take(&mut t, "recap", "cs2"), "别的游戏不动");
}

/// ADR 069 第 4 期（审查 1）：游戏中心删了，`game.match_started` 不再发生；一局开始由游戏插件在清单里声明
/// （`starts_match`，总线照事件目录填 `Event::starts_match`，例如英雄联盟的“进加载界面了”）。这件事先清零这个游戏的
/// 每局次数、每局叫她的次数，再判它触发谁：同一个客户端开着打第二局，“每局一次”的照样触发，叫她的次数重新算。
#[test]
fn a_declared_match_start_begins_a_new_match() {
    let once = trigger(json!({"event": ["demo.loading"], "oncePerMatch": true}));
    let armed = [Armed {
        id: "scout",
        trigger: &once,
    }];
    let mut loading = event("demo.loading", "demo", json!({}));
    loading.starts_match = true;
    let mut t = Triggers::default();
    let take = |t: &mut Triggers, a: &str, g: &str| t.take_ask(a, g, ASKS_PER_MATCH);
    for round in 0..3u64 {
        assert_eq!(
            t.on_event(&armed, &loading, round * 1000).len(),
            1,
            "第 {round} 局"
        );
        for _ in 0..ASKS_PER_MATCH {
            assert!(take(&mut t, "scout", "demo"));
        }
        assert!(!take(&mut t, "scout", "demo"));
    }
    // 没声明的同一件事（同一局里又来一次）：不清零，“每局一次”不再触发
    let mut again = loading.clone();
    again.starts_match = false;
    assert!(t.on_event(&armed, &again, 9_000).is_empty());
    assert!(!take(&mut t, "scout", "demo"));
    // 别的游戏的一局开始不动这个游戏
    let mut other = event("demo.loading", "other", json!({}));
    other.starts_match = true;
    t.on_event(&[], &other, 10_000);
    assert!(!take(&mut t, "scout", "demo"));
}

#[test]
fn for_waits_until_the_phase_has_held() {
    let t60 = trigger(json!({"event": ["game.phase_changed"], "game": "lol",
        "match": {"to": "in_match"}, "for": 60}));
    let armed = [Armed {
        id: "ward",
        trigger: &t60,
    }];
    let to_match = event(
        "game.phase_changed",
        "lol",
        json!({"from": "loading", "to": "in_match"}),
    );
    let mut t = Triggers::default();
    assert!(t.on_event(&armed, &to_match, 0).is_empty());
    assert!(t.tick(&armed, 59_000).is_empty());
    let fired = t.tick(&armed, 60_000);
    assert_eq!(fired.len(), 1);
    assert_eq!(fired[0].event.data["to"], "in_match");
    assert!(t.tick(&armed, 120_000).is_empty(), "只跑一次");

    // 等的时候阶段变了：作废
    assert!(t.on_event(&armed, &to_match, 200_000).is_empty());
    let left = event(
        "game.phase_changed",
        "lol",
        json!({"from": "in_match", "to": "post_match"}),
    );
    t.on_event(&armed, &left, 230_000);
    assert!(t.tick(&armed, 300_000).is_empty());

    // 等的时候自动化被关了：不跑
    assert!(t.on_event(&armed, &to_match, 400_000).is_empty());
    let mut off = t60.clone();
    off.enabled = false;
    let disabled = [Armed {
        id: "ward",
        trigger: &off,
    }];
    assert!(t.tick(&disabled, 460_000).is_empty());
}

#[test]
fn catalog_names_follow_the_naming_rule() {
    // 本体只登记通用的 game.*（游戏专用的事由插件在 plugin.toml 里登记，原则 15）
    for s in generic_events() {
        s.check(GENERIC_SCOPE).unwrap();
        assert!(s.needs.is_empty());
    }
    // 外加 Kotone 自己发的 automation.*、工具服务和地基替外部 Agent 报的（ADR 057），它们不能触发自动化。名字照旧
    // （`agent.request.claimed` 这种中间带点的是对外事件流原来的名字）：最后一个点前面当范围，写法照同一条规矩查
    for s in kotone_events() {
        let (scope, _) = s.kind.rsplit_once('.').unwrap();
        s.check(scope).unwrap();
        assert!(s.needs.is_empty());
    }
    let generic = EventCatalog::generic();
    assert_eq!(
        generic.entries().len(),
        generic_events().len() + kotone_events().len()
    );
    // 本体的 `game.*`：ADR 069 第 4 期删了游戏中心，标着不会再发生（原来断言都会发生）；Kotone 自己发的照常
    assert!(generic.entries().iter().all(|e| e.plugin.is_none()
        && e.version == FIRST_VERSION
        && e.off.is_some() == (e.adapter == GENERIC_ADAPTER)));
    for e in generic.entries() {
        if e.spec.kind.starts_with("game.") {
            assert!(
                e.adapter == GENERIC_ADAPTER && e.triggers,
                "{}",
                e.spec.kind
            );
            assert!(
                e.external,
                "ADR 057 第 2 期起游戏事件也给外部 Agent：{}",
                e.spec.kind
            );
        } else {
            assert!(
                e.adapter == KOTONE_ADAPTER && !e.triggers,
                "{}",
                e.spec.kind
            );
            // 对外事件流原来就有的都给；本地诊断的流程记录（ADR 057 第 3 期新登记的）不给
            assert_eq!(
                e.external,
                e.spec.kind != "kotone.process",
                "{}",
                e.spec.kind
            );
        }
    }
    // 写法的检查真能抓到违反（插件的清单也用它）
    for (bad, want) in [
        (demo_spec("demo.BossDown", "x", &[]), "demo.<名字>"),
        (demo_spec("game.boss_down", "x", &[]), "demo.<名字>"),
        (demo_spec("demo.", "x", &[]), "demo.<名字>"),
        (demo_spec("demo.boss_down", " ", &[]), "说明"),
        (
            demo_spec("demo.boss_down", "x", &["boss_name"]),
            "camelCase",
        ),
    ] {
        let error = bad.check("demo").unwrap_err();
        assert!(error.contains(want), "{} → {error}", bad.kind);
    }
    demo_spec("demo.boss_down", "打掉了首领", &["bossName"])
        .check("demo")
        .unwrap();
}

/// ADR 057 第 4 期：私有字段删了（伙伴能不能看由权限定，ADR 059）。别人说的原话登记成“不可信”：总线发的时候记在
/// 事件上，自动化和伙伴拿到的都是整份；`game.state` 给她看的目录里那种事标着“只当数据”。
#[test]
fn untrusted_events_carry_the_whole_data_and_a_mark() {
    let mut spec = demo_spec("demo.said", "说了一句", &["text", "channel"]);
    spec.needs.clear();
    spec.untrusted = true;
    assert!(spec.check("demo").is_ok());
    let mut catalog = EventCatalog::generic();
    catalog.add(demo_entry(spec, None)).unwrap();
    assert!(catalog.info("demo.said").unwrap().untrusted);
    assert!(!catalog.info("game.started").unwrap().untrusted);

    // 插件报的事由宿主直接发到总线上（ADR 069 第 4 期删了游戏中心，不再经 Hub）
    let demo = Caller::plugin("demo");
    let event = Event::new("demo.said", demo)
        .in_game("demo")
        .at(1)
        .with_data(data(&[
            ("text", json!("打野来中路")),
            ("channel", json!("team")),
        ]));
    let bus = kotone_core::bus::Bus::default().checking_schema(true);
    let lookup = catalog.clone();
    bus.set_lookup(std::sync::Arc::new(move |kind: &str| lookup.info(kind)));
    let sent = bus.publish(event).unwrap();
    assert!(sent.untrusted, "总线记在事件上");
    assert_eq!(serde_json::to_value(&sent).unwrap()["untrusted"], true);
    // 自动化：整份
    let on = trigger(json!({"event": ["demo.said"]}));
    let fires = Triggers::default().on_event(
        &[Armed {
            id: "a",
            trigger: &on,
        }],
        &sent,
        2,
    );
    assert_eq!(fires.len(), 1);
    assert_eq!(fires[0].event.data["text"], "打野来中路");
    assert!(fires[0].event.untrusted);
    // 给她看的目录：那种事标着只当数据，别的不标
    let summary = catalog.summary();
    let events: Vec<&Value> = summary
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["events"].as_array().unwrap())
        .collect();
    let said = events.iter().find(|e| e["type"] == "demo.said").unwrap();
    assert_eq!(said["untrusted"], kotone_core::catalog::UNTRUSTED_NOTE);
    assert_eq!(said["data"]["text"], "text 的说明", "字段照常列出来");
    assert!(events
        .iter()
        .filter(|e| e["type"] != "demo.said")
        .all(|e| e.get("untrusted").is_none()));
    let started = bus
        .publish(kotone_core::bus::Event::new(
            "game.started",
            Caller::plugin("game-library"),
        ))
        .unwrap();
    assert!(!started.untrusted);
    assert!(serde_json::to_value(&started)
        .unwrap()
        .get("untrusted")
        .is_none());
}

/// ADR 057“玩家定的”：Kotone 替自动化发的 `automation.*` 在目录里，但自动化的 `on` 写不了它（不会互相触发转圈）；
/// `game.state` 给她看的目录里也不列。
#[test]
fn automation_events_cannot_trigger_automations() {
    let events = demo_catalog(None);
    assert!(events.knows("automation.finished"));
    for on in [
        json!({"event": ["automation.finished"]}),
        json!({"event": ["automation.*"]}),
        json!({"event": ["game.started", "automation.saved"]}),
    ] {
        let error = validate_trigger(&trigger(on.clone()), &events).unwrap_err();
        assert!(error.contains("不能触发自动化"), "{on} → {error}");
    }
    assert!(validate_trigger(&trigger(json!({"event": ["game.started"]})), &events).is_ok());
    let summary = events.summary().to_string();
    assert!(!summary.contains("automation."), "{summary}");
    assert!(!events.info("automation.finished").unwrap().triggers);
    assert!(events.info("game.started").unwrap().triggers);
}

/// 事件目录里每一种事都有 Schema（由登记的字段生成，不许多出别的字段）。
#[test]
fn every_event_in_the_catalog_has_a_schema() {
    let events = demo_catalog(None);
    for e in events.entries() {
        let schema = e.spec.schema();
        assert_eq!(schema["type"], "object", "{}", e.spec.kind);
        assert_eq!(schema["additionalProperties"], false);
        let properties = schema["properties"].as_object().unwrap();
        assert_eq!(
            properties.keys().collect::<Vec<_>>(),
            e.spec.data.keys().collect::<Vec<_>>()
        );
        let info = events.info(&e.spec.kind).unwrap();
        assert_eq!(info.fields.len(), properties.len());
    }
    let ended = events.info("game.match_ended").unwrap();
    assert!(ended
        .check_data("game.match_ended", &json!({"elapsedSeconds": 3}))
        .is_ok());
    assert!(ended
        .check_data("game.match_ended", &json!({"other": 3}))
        .is_err());
    assert!(events.info("demo.nope").is_none());
}
