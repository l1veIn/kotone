//! 英雄联盟的事件目录由插件登记（插件重构第 7 步，ADR 036 D4、ADR 038 D3 第 10 条）：
//! - 插件报给游戏中心的每种事都在 `plugin.toml` 的 `[[events]]` 里，登记的每种也真的会报（原则 15、16）；
//! - 界面上的名字（messages）和清单一致；
//! - 旧的自动化（配置里存着 `lol.*` 触发）照样读得进来、照样触发；插件关着时保存照常，只是说清楚不会发生（原则 19、21）：
//!   这几条要用自动化库（`kotone-script`），插件不依赖它（`kotone-plugin-api` 的 `tests/boundaries.rs`），ADR 067 第 1 期审查后
//!   原样搬进外壳的测试（`apps/desktop/src-tauri/tests/lol_automations.rs`）。

use serde_json::{json, Map, Value};

use std::collections::HashMap;

use kotone_core::catalog::EventCatalog;
use kotone_core::settings::Settings;
use kotone_plugin_api::{event_catalog, Plugin};

use crate::client::events::{death_events, new_events, Roster};
use crate::client::live::{parse_all_game_data, tests as l, LiveGame, LivePlayer};
use crate::{manifest, LolPlugin};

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

fn registered() -> Vec<String> {
    manifest().events.iter().map(|e| e.kind.clone()).collect()
}

/// `plugins/lol/src` 下的全部 Rust 源码（路径，内容）。
fn sources() -> Vec<(String, String)> {
    fn walk(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push((
                    path.display().to_string(),
                    std::fs::read_to_string(&path).unwrap(),
                ));
            }
        }
    }
    let mut out = Vec::new();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut out,
    );
    out
}

/// 一段源码里的字符串字面量 `"lol.<名字>"`（名字是小写、数字、下划线）。
fn lol_literals(text: &str) -> Vec<String> {
    text.split('"')
        .skip(1)
        .step_by(2)
        .filter(|s| {
            s.strip_prefix("lol.").is_some_and(|name| {
                !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            })
        })
        .map(str::to_string)
        .collect()
}

/// `host.game_event(<游戏>, <类型>, …)` 的第二个参数（原样，去空白）。
fn game_event_kinds(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (at, _) in text.match_indices(".game_event(") {
        let args = &text[at + ".game_event(".len()..];
        let mut depth = 0;
        let mut commas = Vec::new();
        for (i, c) in args.char_indices() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' if depth == 0 => break,
                ')' | ']' | '}' => depth -= 1,
                ',' if depth == 0 => commas.push(i),
                _ => {}
            }
            if commas.len() == 2 {
                break;
            }
        }
        if let [first, second] = commas[..] {
            out.push(args[first + 1..second].trim().to_string());
        }
    }
    out
}

/// 插件报的每种事都登记过：局内接口的事件列表全都换得出来、都在清单里；直接 `game_event` 报的字面量也都在；
/// 不是字面量的只能是 `new_events` 换出来的 `kind`。反过来，登记的每种源码里都报得出（没有空登记）。
#[test]
fn every_emitted_event_is_registered() {
    let registered = registered();
    assert!(!registered.is_empty());

    // 局内接口的事件列表：每种认得的都放进来一次
    let mut v = l::sample_json();
    v["events"]["Events"] = json!([
        {"EventID": 1, "EventName": "FirstBlood", "EventTime": 90.0, "Recipient": "玩家"},
        {"EventID": 2, "EventName": "DragonKill", "EventTime": 300.0, "DragonType": "Elder", "Stolen": "False", "KillerName": "敌人一"},
        {"EventID": 3, "EventName": "HeraldKill", "EventTime": 400.0, "Stolen": "True", "KillerName": "玩家"},
        {"EventID": 4, "EventName": "BaronKill", "EventTime": 1200.0, "Stolen": "False", "KillerName": "玩家"},
        {"EventID": 5, "EventName": "TurretKilled", "EventTime": 500.0, "TurretKilled": "Turret_T2_L_03_A", "KillerName": "玩家"},
        {"EventID": 6, "EventName": "InhibKilled", "EventTime": 800.0, "InhibKilled": "Barracks_T1_C1", "KillerName": "敌人二"},
        {"EventID": 7, "EventName": "Multikill", "EventTime": 812.0, "KillerName": "敌人二", "KillStreak": 5},
        {"EventID": 8, "EventName": "Ace", "EventTime": 815.0, "Acer": "敌人二", "AcingTeam": "CHAOS"},
        {"EventID": 9, "EventName": "ChampionKill", "EventTime": 901.0, "KillerName": "玩家", "VictimName": "敌人一"}
    ]);
    let game = parse_all_game_data(&v).unwrap();
    let live = new_events(&v, &game, 0);
    assert_eq!(live.len(), 8, "每种认得的事都换出来了");
    // 比前后两份局内数据报的：阵亡（两边）、我阵亡了、我复活了（ADR 046 D6、D7）
    let alive = l::mayhem_hidden_json();
    let down = mayhem_with_dead(10.0, &["玩家甲", "对手子"]);
    let mut compared = deaths(&alive, &down);
    compared.extend(deaths(&down, &mayhem_with_dead(30.0, &[])));
    let kinds: Vec<&str> = compared.iter().map(|e| e.0).collect();
    assert_eq!(
        kinds,
        ["lol.death", "lol.my_death", "lol.death", "lol.my_respawn"]
    );
    let compared: Vec<(&str, Map<String, Value>)> =
        compared.into_iter().map(|(k, d, _)| (k, d)).collect();
    for (kind, data) in live
        .iter()
        .map(|(_, kind, data, _)| (*kind, data))
        .chain(compared.iter().map(|(kind, data)| (*kind, data)))
    {
        let spec = manifest()
            .events
            .iter()
            .find(|e| e.kind == kind)
            .unwrap_or_else(|| panic!("{kind} 没在 plugin.toml 的 [[events]] 里登记"));
        for field in data.keys() {
            assert!(
                spec.data.contains_key(field),
                "{kind} 的 data.{field} 没登记"
            );
        }
        // 反过来：登记的字段都会报（`lol.death` 的每个字段每件都有）
        if kind == "lol.death" || kind == "lol.my_death" {
            for field in spec.data.keys() {
                assert!(data.contains_key(field), "{kind} 没报 data.{field}");
            }
        }
    }

    // 源码：client/events.rs 里的 lol.* 都是事件；game_event 的类型要么是登记过的字面量，要么是上面那个 kind
    let mut seen = Vec::new();
    for (path, text) in sources() {
        let path = path.replace('\\', "/");
        if path.ends_with("/event_catalog_tests.rs") {
            continue; // 这个文件自己（注释里写着 game_event 的样子）
        }
        if path.ends_with("/client/events.rs") {
            for kind in lol_literals(&text) {
                assert!(registered.contains(&kind), "{path}：{kind} 没登记");
                seen.push(kind);
            }
        }
        for arg in game_event_kinds(&text) {
            match arg.strip_prefix('"').and_then(|a| a.strip_suffix('"')) {
                Some(kind) => {
                    assert!(
                        registered.iter().any(|r| r == kind),
                        "{path}：{kind} 没登记"
                    );
                    seen.push(kind.to_string());
                }
                None => assert_eq!(
                    arg, "kind",
                    "{path}：game_event 的类型要是字面量或 new_events 的 kind"
                ),
            }
        }
    }
    for kind in &registered {
        assert!(seen.contains(kind), "{kind} 登记了，但插件从不报它");
    }
}

/// 界面上的名字：`plugin_lol_event_<名字>` 中文和清单的 label 一样，英文也有。
#[test]
fn messages_match_the_registered_events() {
    let zh: Map<String, Value> =
        serde_json::from_str(include_str!("../messages/zh-CN.json")).unwrap();
    let en: Map<String, Value> = serde_json::from_str(include_str!("../messages/en.json")).unwrap();
    for spec in &manifest().events {
        let key = format!(
            "plugin_lol_event_{}",
            spec.kind.strip_prefix("lol.").unwrap()
        );
        assert_eq!(
            zh.get(&key).and_then(Value::as_str),
            Some(spec.label.as_str()),
            "{key}"
        );
        assert!(
            en.get(&key)
                .and_then(Value::as_str)
                .is_some_and(|t| !t.is_empty()),
            "en {key}"
        );
    }
}

/// 宿主把开着的插件登记的事并进目录；插件关着、“读客户端数据”关着时还认得，只是标着不会发生。
#[test]
fn the_host_catalog_follows_the_plugin_switches() {
    let plugin = LolPlugin::new();
    let catalog = |s: &Settings| event_catalog([plugin.manifest()], s);
    let on = catalog(&Settings::default());
    for kind in registered() {
        let entry = on.get(&kind).unwrap();
        assert_eq!(entry.adapter, "lol");
        assert_eq!(entry.games, ["lol"]);
        assert!(entry.off.is_none(), "{kind}");
    }
    let mut closed = Settings::default();
    closed.plugins.entry("lol".into()).or_default().enabled = Some(false);
    let closed = catalog(&closed);
    assert!(closed.knows("lol.*"));
    assert_eq!(
        closed.get("lol.dragon_kill").unwrap().off.as_deref(),
        Some("英雄联盟插件关着")
    );
    let mut no_client = Settings::default();
    no_client
        .plugins
        .entry("lol".into())
        .or_default()
        .sources
        .insert("client".into(), false);
    assert_eq!(
        catalog(&no_client).get("lol.ace").unwrap().off.as_deref(),
        Some("英雄联盟插件的“读客户端数据”关着")
    );
    // 只有本体的目录（没有英雄联盟插件）：一种 lol.* 都不认得
    assert!(!EventCatalog::generic().knows("lol.*"));
}
