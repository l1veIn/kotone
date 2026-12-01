use serde_json::json;

use super::*;

fn process() -> Caller {
    Caller::plugin(GAME_LIBRARY)
}

fn seen(phase: Phase, native: &str) -> Observation {
    Observation {
        phase,
        native_phase: native.into(),
        attrs: Map::new(),
        source: String::new(),
    }
}

fn kinds(events: &[Event]) -> Vec<&str> {
    events.iter().map(|e| e.kind.as_str()).collect()
}

#[test]
fn a_game_without_adapter_is_one_match_from_start_to_exit() {
    let mut hub = Hub::default();
    let started = hub.observe("genshin", seen(Phase::Running, ""), &process(), 1_000);
    assert_eq!(
        kinds(&started),
        ["game.started", "game.phase_changed", "game.match_started"]
    );
    assert_eq!(started[1].data["from"], "stopped");
    assert_eq!(started[1].data["to"], "running");
    let state = hub.state("genshin").unwrap().clone();
    assert_eq!(state.match_id, "genshin-1000");
    assert_eq!(started[2].match_of(), "genshin-1000");
    assert_eq!(started[0].source, process());
    // 没变：不发事件
    assert!(hub
        .observe("genshin", seen(Phase::Running, ""), &process(), 3_000)
        .is_empty());

    let stopped = hub.observe("genshin", seen(Phase::Stopped, ""), &process(), 201_000);
    assert_eq!(
        kinds(&stopped),
        ["game.match_ended", "game.phase_changed", "game.stopped"]
    );
    assert_eq!(stopped[0].data["elapsedSeconds"], 200);
    assert_eq!(
        stopped[0].match_of(),
        "genshin-1000",
        "结束的事还带着这一局"
    );
    assert_eq!(stopped[2].data["elapsedSeconds"], 200);
    assert!(hub.state("genshin").is_none());
    assert_eq!(hub.recent("genshin", 100).len(), 6);
}

#[test]
fn lol_phases_make_matches_between_lobby_and_end_of_game() {
    let mut hub = Hub::default();
    let mut all = Vec::new();
    let steps = [
        (Phase::Menu, "Lobby"),
        (Phase::Queue, "Matchmaking"),
        (Phase::PreMatch, "ChampSelect"),
        (Phase::Loading, "InProgress"),
        (Phase::InMatch, "InProgress"),
        (Phase::PostMatch, "EndOfGame"),
        (Phase::Menu, "Lobby"),
        (Phase::Stopped, ""),
    ];
    for (i, (phase, native)) in steps.into_iter().enumerate() {
        all.extend(hub.observe(
            "lol",
            seen(phase, native),
            &Caller::plugin("lol"),
            1_000 * (i as u64 + 1),
        ));
    }
    let names: Vec<&str> = kinds(&all)
        .into_iter()
        .filter(|k| *k != "game.phase_changed")
        .collect();
    assert_eq!(
        names,
        [
            "game.started",
            "game.match_started",
            "game.match_ended",
            "game.stopped"
        ]
    );
    let started = all.iter().find(|e| e.kind == "game.match_started").unwrap();
    let ended = all.iter().find(|e| e.kind == "game.match_ended").unwrap();
    assert_eq!(started.match_id, ended.match_id);
    assert_eq!(ended.data["elapsedSeconds"], 3);
    let to_loading = all
        .iter()
        .find(|e| e.kind == "game.phase_changed" && e.data["to"] == "loading")
        .unwrap();
    assert_eq!(to_loading.data["native"], "InProgress");
    assert_eq!(to_loading.match_id, started.match_id);
    assert!(all.iter().all(|e| e.source == Caller::plugin("lol")));
}

#[test]
fn focus_and_game_specific_events_only_for_running_games() {
    let demo = || Caller::plugin("demo");
    let mut hub = Hub::default();
    assert!(hub.focus(Some("demo"), 1).is_empty(), "没在跑的游戏不算");
    assert!(hub
        .push("demo", "demo.ace", &demo(), Map::new(), None, 1)
        .is_none());
    hub.observe("demo", seen(Phase::InMatch, "InProgress"), &demo(), 2);
    hub.observe("cs2", seen(Phase::Running, ""), &process(), 2);
    assert_eq!(kinds(&hub.focus(Some("demo"), 3)), ["game.focused"]);
    assert!(hub.focus(Some("demo"), 4).is_empty());
    let switched = hub.focus(Some("cs2"), 5);
    assert_eq!(kinds(&switched), ["game.focused", "game.unfocused"]);
    assert_eq!(switched[0].game_id(), "cs2");
    assert_eq!(switched[0].source, process(), "切前台后台是游戏库看的");
    let ace = hub
        .push(
            "demo",
            "demo.ace",
            &demo(),
            json!({"team": "ally"}).as_object().unwrap().clone(),
            Some(612.5),
            6,
        )
        .unwrap();
    assert_eq!(ace.match_of(), hub.state("demo").unwrap().match_id);
    assert_eq!(ace.game_time, Some(612.5));
    let envelope = serde_json::to_value(&ace).unwrap();
    assert_eq!(envelope["type"], "demo.ace");
    assert_eq!(envelope["gameTime"], 612.5);
    assert!(envelope["match"].as_str().unwrap().starts_with("demo-"));
}

#[test]
fn recent_events_are_capped() {
    let mut hub = Hub::default();
    let demo = Caller::plugin("demo");
    hub.observe("demo", seen(Phase::InMatch, ""), &demo, 0);
    for i in 0..(RECENT_EVENTS as u64 + 20) {
        hub.push("demo", "demo.tower_down", &demo, Map::new(), None, i);
    }
    assert_eq!(hub.recent("demo", 1000).len(), RECENT_EVENTS);
    assert_eq!(hub.recent("demo", 3).len(), 3);
}
