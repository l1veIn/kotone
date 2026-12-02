//! 第三方插件的事经总线以后触发照样匹配。ADR 067 第 1 期触发搬进 `kotone-script`，这条测试从 `kotone_core::games` 的测试跟着
//! 搬来；ADR 069 第 4 期删了游戏中心（`Hub`：合成阶段、分局、最近几件事），“带上这一局”“不进最近几件事”两段随它删了。

use serde_json::{json, Map};

use super::*;
use kotone_core::bus::{Bus, Filter};
use kotone_core::catalog::{Caller, EventInfo};
/// ADR 047 D5、ADR 057：第三方插件的事宿主直接发到总线：游戏没在跑也收；触发照样匹配。
#[test]
fn third_party_events_skip_the_recent_list() {
    let bus = Bus::new(std::sync::Arc::new(|kind: &str| {
        (kind == "zzz-od.run_finished").then(|| EventInfo {
            version: 1,
            triggers: true,
            external: true,
            fields: vec!["to".into()],
            untrusted: false,
            starts_match: false,
        })
    }));
    let watch = bus.subscribe("watch", Filter::triggerable(), 4);
    let mut data = Map::new();
    data.insert("to".into(), json!("success"));
    let outside = |game: &str, now: u64| {
        bus.publish(
            Event::new("zzz-od.run_finished", Caller::plugin("zzz-od"))
                .in_game(game)
                .at(now)
                .with_data(data.clone()),
        )
        .unwrap()
    };
    let alone = outside("", 1_000);
    assert_eq!(alone.game, None);
    assert!(alone.match_id.is_none());
    let during = outside("zzz", 3_000);
    assert_ne!(during.id, alone.id);
    assert_eq!(watch.try_recv().unwrap(), alone);
    assert_eq!(watch.try_recv().unwrap(), during);
    let on: EventTrigger =
        serde_json::from_value(json!({"event": ["zzz-od.run_finished"], "game": "zzz"})).unwrap();
    assert!(trigger_matches(&on, &during));
    assert!(
        !trigger_matches(&on, &alone),
        "限定了游戏的触发不认没有游戏的事"
    );
}
