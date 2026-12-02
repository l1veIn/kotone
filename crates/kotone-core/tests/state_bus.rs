//! ADR 075 验收：写状态表（`state.put` / `state.patch` / 清空）不往事件总线上发任何东西——总线事件数为 0。
//! 单独一个测试文件（单独一个进程）：进程里那一条总线上只有这里发的事，数得准。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use kotone_core::bus::{self, Event, Filter};
use kotone_core::catalog::Caller;
use kotone_core::state::{self, Owner, KOTONE};
use serde_json::json;

#[test]
fn writing_the_state_table_puts_nothing_on_the_event_bus() {
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    let _tap = bus::global().tap(
        Filter::all(),
        Box::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    let sub = bus::subscribe("count", Filter::all(), 1024);
    let store = state::global();
    // 有人订阅状态表（帧照样送给订阅方，不经总线）
    let watcher = store.subscribe("on.when", &[], 1024);
    let farm = Owner::plugin("farm");
    for gold in 0..100 {
        store
            .put(
                &farm,
                "farm",
                json!({"me": {"gold": 3000 + gold * 50, "alive": true}}),
            )
            .unwrap();
        store
            .patch(&farm, "farm", &json!({"me": {"alive": gold % 2 == 0}}))
            .unwrap();
    }
    store
        .patch(&Owner::Kotone, KOTONE, &json!({"working": []}))
        .unwrap();
    assert!(store.clear("farm"));
    assert!(watcher.try_recv().is_some(), "状态表的订阅方收到了帧");
    assert_eq!(seen.load(Ordering::SeqCst), 0, "总线上一件事都没有");
    assert!(sub.try_recv().is_none(), "总线的订阅方什么都没收到");

    // 地基照总线上的游戏事件记“在玩什么”、写进 kotone 命名空间：总线上只有发的那几件，写状态表不多出任何一件
    let _ = kotone_core::catalog::state::board();
    for (kind, at) in [
        ("game.started", 100),
        ("game.focused", 200),
        ("game.stopped", 300),
    ] {
        bus::publish(Event::new(kind, Caller::Kotone).in_game("farm").at(at)).unwrap();
        if kind == "game.focused" {
            assert_eq!(
                store.get(KOTONE, Some("playing.0.focused")).unwrap(),
                Some(json!(true))
            );
        }
    }
    assert_eq!(seen.load(Ordering::SeqCst), 3, "只有发的三件游戏事件");
    assert_eq!(store.get(KOTONE, Some("playing")).unwrap(), Some(json!([])));
}
