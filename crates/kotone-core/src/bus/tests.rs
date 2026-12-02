use serde_json::json;

use super::*;
use crate::catalog::Author;

fn started(game: &str) -> Event {
    Event::new("game.started", Caller::plugin("game-library")).in_game(game)
}

/// 没登记的类型直接报错，谁也收不到；登记了的填上 id、序号、版本、时间。
#[test]
fn publishing_an_unregistered_type_is_an_error() {
    let bus = Bus::default();
    let all = bus.subscribe("all", Filter::all(), 16);
    let err = bus
        .publish(Event::new("demo.item", Caller::plugin("demo")))
        .unwrap_err();
    assert_eq!(err, PublishError::Unregistered("demo.item".into()));
    assert!(err.to_string().contains("没有在事件目录里登记"));
    assert!(all.try_recv().is_none());

    let first = bus.publish(started("lol")).unwrap();
    let second = bus.publish(started("cs2")).unwrap();
    assert_eq!((first.seq, second.seq), (1, 2));
    assert!(first.id.starts_with("evt_") && first.id != second.id);
    assert_eq!(first.version, FIRST_VERSION);
    assert!(first.time_ms > 0);
    assert_eq!(all.try_recv().unwrap(), first);
    assert_eq!(all.try_recv().unwrap(), second);
}

/// 宿主装上的目录（插件登记的）认得插件的事。
#[test]
fn the_host_installs_the_merged_catalog() {
    let bus = Bus::default();
    let mut catalog = EventCatalog::generic();
    catalog
        .add(crate::catalog::CatalogEntry {
            spec: crate::catalog::EventSpec {
                kind: "demo.item".into(),
                label: "买了装备".into(),
                data: [("item".to_string(), "装备".to_string())].into(),
                needs: Vec::new(),
                untrusted: false,
                external: true,
                starts_match: false,
            },
            adapter: "demo".into(),
            plugin: Some(("demo".into(), "示例".into())),
            games: vec!["demo".into()],
            off: None,
            version: FIRST_VERSION,
            external: true,
            triggers: true,
        })
        .unwrap();
    bus.set_lookup(Arc::new(move |kind| catalog.info(kind)));
    let mut data = Map::new();
    data.insert("item".into(), json!("长剑"));
    let sent = bus
        .publish(
            Event::new("demo.item", Caller::plugin("demo"))
                .in_game("demo")
                .with_data(data),
        )
        .unwrap();
    assert_eq!(sent.field("item"), Some(&json!("长剑")));
}

/// ADR 069 第 4 期（审查 1）：游戏插件在清单里声明“这件事是一局的开始”（`starts_match`），总线发的时候照目录填上，
/// 自动化的触发照它清零每局次数（以前是游戏中心合成的 `game.match_started`）；没声明的不填。
#[test]
fn a_declared_match_start_is_marked_when_published() {
    let bus = Bus::default();
    let mut catalog = EventCatalog::generic();
    for (kind, starts_match) in [("demo.loading", true), ("demo.item", false)] {
        catalog
            .add(crate::catalog::CatalogEntry {
                spec: crate::catalog::EventSpec {
                    kind: kind.into(),
                    label: "示例".into(),
                    data: Default::default(),
                    needs: Vec::new(),
                    untrusted: false,
                    external: true,
                    starts_match,
                },
                adapter: "demo".into(),
                plugin: Some(("demo".into(), "示例".into())),
                games: vec!["demo".into()],
                off: None,
                version: FIRST_VERSION,
                external: true,
                triggers: true,
            })
            .unwrap();
    }
    bus.set_lookup(Arc::new(move |kind| catalog.info(kind)));
    let send = |kind: &str| {
        bus.publish(Event::new(kind, Caller::plugin("demo")).in_game("demo"))
            .unwrap()
    };
    // 发的一方填了也不算：照目录
    let mut forged = Event::new("demo.item", Caller::plugin("demo")).in_game("demo");
    forged.starts_match = true;
    assert!(send("demo.loading").starts_match);
    assert!(!send("demo.item").starts_match);
    assert!(!bus.publish(forged).unwrap().starts_match);
}

/// 开发模式下 `data` 要合 Schema：要是对象、字段都登记过。
#[test]
fn data_has_to_fit_the_schema_in_development() {
    let bus = Bus::default().checking_schema(true);
    let mut extra = Map::new();
    extra.insert("elapsedSeconds".into(), json!(3));
    extra.insert("secret".into(), json!("x"));
    let err = bus
        .publish(Event::new("game.stopped", Caller::plugin("game-library")).with_data(extra))
        .unwrap_err();
    assert!(
        matches!(&err, PublishError::Schema(why) if why.contains("data.secret")),
        "{err:?}"
    );
    let mut not_object = Event::new("game.stopped", Caller::plugin("game-library"));
    not_object.data = json!([1, 2]);
    assert!(matches!(
        bus.publish(not_object),
        Err(PublishError::Schema(_))
    ));
    let mut fine = Map::new();
    fine.insert("elapsedSeconds".into(), json!(3));
    assert!(bus
        .publish(Event::new("game.stopped", Caller::plugin("game-library")).with_data(fine))
        .is_ok());
}

/// 慢的订阅方（一直不读）不挡发的一方，也不挡别的订阅方；它丢了几件记着。
#[test]
fn a_slow_subscriber_never_blocks_the_publisher_and_counts_what_it_dropped() {
    let bus = Bus::default().with_rate_limit(1_000);
    let slow = bus.subscribe("slow", Filter::all(), 2);
    let fast = bus.subscribe("fast", Filter::all(), 64);
    let started_at = Instant::now();
    for i in 0..10 {
        bus.publish(started(&format!("g{i}"))).unwrap();
    }
    assert!(
        started_at.elapsed() < Duration::from_secs(1),
        "发的一方没有等慢的订阅方"
    );
    assert_eq!(slow.dropped(), 8);
    assert_eq!(fast.dropped(), 0);
    let got: Vec<String> = std::iter::from_fn(|| fast.try_recv())
        .map(|e| e.game_id().to_string())
        .collect();
    assert_eq!(got.len(), 10);
    assert_eq!(got[0], "g0");
    // 慢的那个收到的是满之前的两件
    assert_eq!(slow.try_recv().unwrap().game_id(), "g0");
    assert_eq!(slow.try_recv().unwrap().game_id(), "g1");
    assert!(slow.try_recv().is_none());
}

/// 不再收的订阅方（接收端 drop 了）下次发的时候清掉。
#[test]
fn dropped_subscriptions_are_cleaned_up() {
    let bus = Bus::default();
    let gone = bus.subscribe("gone", Filter::all(), 4);
    drop(gone);
    bus.publish(started("lol")).unwrap();
    assert!(bus.inner.lock().unwrap().subscribers.is_empty());
}

/// 每个来源每秒最多 20 件，超了的丢掉；别的来源不受影响。
#[test]
fn each_source_is_rate_limited() {
    let bus = Bus::default();
    let all = bus.subscribe("all", Filter::all(), 64);
    let results: Vec<_> = (0..25)
        .map(|i| bus.publish(started(&format!("g{i}"))))
        .collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), RATE_LIMIT);
    assert!(matches!(
        results.last().unwrap(),
        Err(PublishError::RateLimited {
            limit: RATE_LIMIT,
            ..
        })
    ));
    let other = Event::new("game.started", Caller::plugin("lol")).in_game("lol");
    assert!(bus.publish(other).is_ok(), "别的来源照常");
    assert_eq!(
        std::iter::from_fn(|| all.try_recv()).count(),
        RATE_LIMIT + 1
    );
}

/// `automation.*`（Kotone 替自动化发的）上总线，但不交给自动化的触发（ADR 057“玩家定的”）。
#[test]
fn automation_events_never_reach_the_trigger_subscriber() {
    let bus = Bus::default();
    let triggers = bus.subscribe("on", Filter::triggerable(), 16);
    let all = bus.subscribe("all", Filter::all(), 16);
    let mut data = Map::new();
    data.insert("id".into(), json!("a-1"));
    bus.publish(Event::new("automation.deleted", Caller::Kotone).with_data(data))
        .unwrap();
    bus.publish(started("lol")).unwrap();
    assert_eq!(triggers.try_recv().unwrap().kind, "game.started");
    assert!(triggers.try_recv().is_none());
    assert_eq!(all.try_recv().unwrap().kind, "automation.deleted");
    assert_eq!(all.try_recv().unwrap().kind, "game.started");
}

/// 按类型订阅：精确、`<前缀>.*`。
#[test]
fn subscribers_filter_by_type() {
    let bus = Bus::default();
    let ended = bus.subscribe("recap", Filter::types(["game.match_ended"]), 4);
    let game = bus.subscribe("game", Filter::types(["game.*"]), 16);
    bus.publish(started("lol")).unwrap();
    let mut data = Map::new();
    data.insert("elapsedSeconds".into(), json!(600));
    bus.publish(
        Event::new("game.match_ended", Caller::plugin("lol"))
            .in_game("lol")
            .with_data(data),
    )
    .unwrap();
    assert_eq!(ended.try_recv().unwrap().kind, "game.match_ended");
    assert!(ended.try_recv().is_none());
    assert_eq!(std::iter::from_fn(|| game.try_recv()).count(), 2);
    assert!(type_matches("*", "demo.item"));
    assert!(type_matches("demo.*", "demo.item"));
    assert!(!type_matches("demo.*", "demox.item"));
    assert!(!type_matches("demo.*", "demo"));
}

/// ADR 057 以前存下的事件（执行记录里触发它的那一件）照样读得进来。
#[test]
fn events_stored_before_the_bus_still_load() {
    let old: Event = serde_json::from_value(json!({
        "id": "lol-7", "type": "lol.dragon", "game": "lol", "match": "", "time": 5,
        "gameTime": 600.5, "source": "lol/live-client", "data": {"killer": "某人"}
    }))
    .unwrap();
    assert_eq!(old.kind, "lol.dragon");
    assert_eq!(old.source, Caller::plugin("lol"));
    assert_eq!(old.time_ms, 5);
    assert_eq!(old.match_id, None);
    assert_eq!(old.game_id(), "lol");
    assert_eq!(old.version, FIRST_VERSION);
    let now = serde_json::to_value(
        Event::new(
            "automation.finished",
            Caller::automation("a-1", Author::Player),
        )
        .at(9),
    )
    .unwrap();
    assert_eq!(now["type"], "automation.finished");
    assert_eq!(now["source"]["kind"], "automation");
    assert_eq!(now["timeMs"], 9);
    assert!(now.get("game").is_none() && now.get("match").is_none());
    let back: Event = serde_json::from_value(now).unwrap();
    assert_eq!(back.source, Caller::automation("a-1", Author::Player));
}

#[test]
fn only_every_tenfold_drop_is_logged() {
    let logged: Vec<u64> = (1..=1000).filter(|n| worth_logging(*n)).collect();
    assert_eq!(logged, [1, 10, 100, 1000]);
}

/// Kotone 自己报的不受频率上限（上限是给插件这些外来来源的）：一秒发 30 件全发出去。
#[test]
fn kotone_itself_is_not_rate_limited() {
    let bus = Bus::default();
    let all = bus.subscribe("all", Filter::all(), 64);
    for i in 0..30 {
        let mut data = Map::new();
        data.insert("id".into(), json!(format!("m{i}")));
        bus.publish(Event::new("model.download.progress", Caller::Kotone).with_data(data))
            .unwrap();
    }
    assert_eq!(std::iter::from_fn(|| all.try_recv()).count(), 30);
}

/// 直接收的订阅方：drop 把手就摘掉；它 panic 了不连累总线（锁不毒化，别的照收）。
#[test]
fn taps_detach_on_drop_and_a_panicking_tap_does_not_poison_the_bus() {
    let bus = Bus::default();
    let got = Arc::new(AtomicU64::new(0));
    let counter = got.clone();
    let tap = bus.tap(
        Filter::all(),
        Box::new(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
        }),
    );
    let bad = bus.tap(Filter::all(), Box::new(|_| panic!("坏的订阅方")));
    assert_eq!(bus.taps(), 2);
    bus.publish(started("lol")).unwrap();
    bus.publish(started("cs2")).unwrap();
    assert_eq!(got.load(Ordering::Relaxed), 2, "坏的那个没挡住别的");
    drop(bad);
    drop(tap);
    assert_eq!(bus.taps(), 0);
    bus.publish(started("dota2")).unwrap();
    assert_eq!(got.load(Ordering::Relaxed), 2, "摘掉以后不再收");
    assert!(bus.inner.lock().unwrap().taps.is_empty());
}
