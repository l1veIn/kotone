//! 第三方插件的事经总线、游戏中心（`kotone_core::games::Hub`）以后触发照样匹配。ADR 067 第 1 期触发搬进 `kotone-script`，这条测试
//! 从 `kotone_core::games` 的测试跟着搬来（测试名和断言不变；`process`、`seen` 照那边的写法）。

use serde_json::{json, Map};

use super::*;
use kotone_core::bus::{Bus, Filter};
use kotone_core::catalog::{Caller, EventInfo};
use kotone_core::games::{Hub, Observation, Phase, GAME_LIBRARY};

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

/// ADR 047 D5、ADR 057：第三方插件的事不经 Hub 合成，宿主直接发到总线：不进最近几件事（她看的 `game.state`）；
/// 游戏没在跑也收；在跑的游戏带上这一局（[`Hub::match_of`]）；触发照样匹配。
#[test]
fn third_party_events_skip_the_recent_list() {
    let mut hub = Hub::default();
    let bus = Bus::new(std::sync::Arc::new(|kind: &str| {
        (kind == "zzz-od.run_finished").then(|| EventInfo {
            version: 1,
            triggers: true,
            external: true,
            fields: vec!["to".into()],
            untrusted: false,
        })
    }));
    let watch = bus.subscribe("watch", Filter::triggerable(), 4);
    let mut data = Map::new();
    data.insert("to".into(), json!("success"));
    let outside = |hub: &Hub, game: &str, now: u64| {
        bus.publish(
            Event::new("zzz-od.run_finished", Caller::plugin("zzz-od"))
                .in_game(game)
                .in_match(hub.match_of(game))
                .at(now)
                .with_data(data.clone()),
        )
        .unwrap()
    };
    let alone = outside(&hub, "", 1_000);
    assert_eq!(alone.game, None);
    assert!(alone.match_id.is_none());
    hub.observe("zzz", seen(Phase::Running, ""), &process(), 2_000);
    let during = outside(&hub, "zzz", 3_000);
    assert_eq!(during.match_of(), "zzz-2000", "在跑的游戏带上这一局");
    assert_ne!(during.id, alone.id);
    assert_eq!(watch.try_recv().unwrap(), alone);
    assert_eq!(watch.try_recv().unwrap(), during);
    assert!(
        hub.recent("zzz", 50)
            .iter()
            .all(|e| !e.kind.starts_with("zzz-od.")),
        "不进最近几件事"
    );
    assert!(hub.recent("", 50).is_empty());
    let on: EventTrigger =
        serde_json::from_value(json!({"event": ["zzz-od.run_finished"], "game": "zzz"})).unwrap();
    assert!(trigger_matches(&on, &during));
    assert!(
        !trigger_matches(&on, &alone),
        "限定了游戏的触发不认没有游戏的事"
    );
}
