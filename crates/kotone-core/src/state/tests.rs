//! 共享世界状态表的测试（ADR 075 第 1 期“怎么验收”里属于这一期的几条，和上限、节流、订阅、字段说明）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::*;

/// 假时钟：从一个时刻起，手动往前拨。
#[derive(Clone)]
struct FakeClock {
    start: Instant,
    offset_ms: Arc<AtomicU64>,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            offset_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    fn advance(&self, ms: u64) {
        self.offset_ms.fetch_add(ms, Ordering::SeqCst);
    }

    fn store(&self) -> StateStore {
        let clock = self.clone();
        StateStore::with_clock(Limits::default(), move || {
            clock.start + Duration::from_millis(clock.offset_ms.load(Ordering::SeqCst))
        })
    }
}

fn farm() -> Owner {
    Owner::plugin("farm")
}

/// 收完现在攒着的帧。
fn drain(sub: &StateSubscription) -> Vec<Change> {
    std::iter::from_fn(|| sub.try_recv()).collect()
}

#[test]
fn put_patch_get_and_clear() {
    let store = StateStore::new();
    assert_eq!(store.get("farm", None).unwrap(), None);
    let written = store
        .put(&farm(), "farm", json!({"me": {"gold": 100, "alive": true}}))
        .unwrap();
    assert!(matches!(
        written,
        Written::Changed {
            version: 1,
            frame: Frame::Unwatched
        }
    ));
    store
        .patch(
            &farm(),
            "farm",
            &json!({"me": {"gold": 120, "hp": null}, "phase": "in_match"}),
        )
        .unwrap();
    assert_eq!(
        store.get("farm", None).unwrap(),
        Some(json!({"me": {"gold": 120, "alive": true}, "phase": "in_match"}))
    );
    assert_eq!(
        store.get("farm", Some("me.gold")).unwrap(),
        Some(json!(120))
    );
    assert_eq!(store.get("farm", Some("me.nope")).unwrap(), None);
    // 和现在一样的不算变化
    assert_eq!(
        store
            .patch(&farm(), "farm", &json!({"phase": "in_match"}))
            .unwrap(),
        Written::Unchanged
    );
    assert_eq!(store.snapshot("farm").unwrap().version, 2);
    // put 整块覆盖
    store.put(&farm(), "farm", json!({"n": 1})).unwrap();
    assert_eq!(store.get("farm", None).unwrap(), Some(json!({"n": 1})));
    assert_eq!(store.namespaces(), ["farm"]);
    assert!(store.clear("farm"));
    assert!(!store.clear("farm"), "清空过了");
    assert_eq!(store.get("farm", None).unwrap(), None);
    assert!(store.snapshot("farm").is_none());
    assert!(store.namespaces().is_empty());
    // patch 从空的开始合
    store
        .patch(&farm(), "farm", &json!({"a": {"b": 1}}))
        .unwrap();
    assert_eq!(
        store.get("farm", None).unwrap(),
        Some(json!({"a": {"b": 1}}))
    );
}

#[test]
fn paths_index_arrays_and_reject_empty_segments() {
    let store = StateStore::new();
    store
        .put(
            &farm(),
            "farm",
            json!({"players": [{"name": "a", "cs": 150}, {"name": "b"}], "1": "key"}),
        )
        .unwrap();
    assert_eq!(
        store.get("farm", Some("players.0.cs")).unwrap(),
        Some(json!(150))
    );
    assert_eq!(
        store.get("farm", Some("players.1.name")).unwrap(),
        Some(json!("b"))
    );
    assert_eq!(store.get("farm", Some("players.9")).unwrap(), None);
    assert_eq!(store.get("farm", Some("players.x")).unwrap(), None);
    // 对象的键是数字也能读
    assert_eq!(store.get("farm", Some("1")).unwrap(), Some(json!("key")));
    for bad in ["players..cs", ".players", "players."] {
        assert!(
            matches!(store.get("farm", Some(bad)), Err(StateError::BadPath(_))),
            "{bad}"
        );
    }
    assert!(store.get("farm", Some(&"a.".repeat(150))).is_err());
}

/// 键里有点（观察项的结果在 `watches.<事件全名>` 下，事件全名带点）：方括号带引号的写法走得进去，和点分可以混着用
/// （ADR 075 第 2 期审查）。
#[test]
fn bracketed_quoted_segments_reach_keys_with_dots() {
    let store = StateStore::new();
    store
        .put(
            &Owner::plugin("farm"),
            "farm",
            json!({"watches": {"farm.ripe": {"status": "ripe", "plots": [3, 4]}}, "a": {"b": 1}}),
        )
        .unwrap();
    let get = |path: &str| store.get("farm", Some(path)).unwrap();
    assert_eq!(get(r#"watches["farm.ripe"].status"#), Some(json!("ripe")));
    assert_eq!(get("watches['farm.ripe'].status"), Some(json!("ripe")));
    assert_eq!(get(r#"watches["farm.ripe"].plots[1]"#), Some(json!(4)));
    assert_eq!(get(r#"watches["farm.ripe"]["plots"][0]"#), Some(json!(3)));
    assert_eq!(get(r#"["a"].b"#), Some(json!(1)));
    assert_eq!(get("a.b"), Some(json!(1)), "点分照旧");
    // 点分走不进带点的键
    assert_eq!(get("watches.farm.ripe.status"), None);
    assert_eq!(
        parse_path(r#"watches["farm.ripe"].status"#).unwrap(),
        ["watches", "farm.ripe", "status"]
    );
    for bad in [
        r#"a[""]"#,
        r#"a["x"#,
        r#"a["x]"#,
        r#"a["x"]b"#,
        r#"a.["x"]"#,
        "a[x]",
        "a[]",
        "a]",
        "a[0",
        r#"a["x"]."#,
        r#"a["x"].."#,
    ] {
        assert!(
            matches!(parse_path(bad), Err(StateError::BadPath(_))),
            "{bad}"
        );
    }
}

/// 字段表里带点的键写成带引号的方括号，拿这个路径（去掉 `[]` 的数组那段）读得到。
#[test]
fn field_paths_bracket_keys_with_dots() {
    let fields = super::schema::fields(&json!({"type": "object", "properties": {
        "watches": {"type": "object", "properties": {
            "farm.ripe": {"type": "object", "properties": {"plot": {"type": "integer", "description": "哪块地"}}}}},
        "gold": {"type": "integer"}}}));
    let paths: Vec<&str> = fields.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "watches",
            r#"watches["farm.ripe"]"#,
            r#"watches["farm.ripe"].plot"#,
            "gold"
        ]
    );
    let store = StateStore::new();
    store
        .put(
            &Owner::plugin("farm"),
            "farm",
            json!({"watches": {"farm.ripe": {"plot": 3}}}),
        )
        .unwrap();
    assert_eq!(store.get("farm", Some(paths[2])).unwrap(), Some(json!(3)));
}

/// ADR 075 验收：第三方插件写 `kotone` 或别的插件的命名空间被拒；地基也只能写自己的。
#[test]
fn only_the_owner_writes_a_namespace() {
    let store = StateStore::new();
    let not_yours = |r: Result<Written, StateError>| matches!(r, Err(StateError::NotYours { .. }));
    assert!(not_yours(store.put(
        &farm(),
        KOTONE,
        json!({"playing": []})
    )));
    assert!(not_yours(store.patch(&farm(), KOTONE, &json!({"x": 1}))));
    assert!(not_yours(store.put(&farm(), "hello", json!({"x": 1}))));
    assert!(not_yours(store.put(
        &Owner::Kotone,
        "farm",
        json!({"x": 1})
    )));
    // 冒充名字叫 kotone 的插件也不行
    assert!(not_yours(store.put(
        &Owner::plugin(KOTONE),
        KOTONE,
        json!({})
    )));
    let err = store
        .put(&farm(), "hello", json!({"x": 1}))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("plugin:farm") && err.contains("hello"),
        "{err}"
    );
    assert!(store.namespaces().is_empty(), "拒绝的一样都没写进去");
    // 自己的可以
    assert!(store.put(&farm(), "farm", json!({"x": 1})).is_ok());
    assert!(store.put(&Owner::Kotone, KOTONE, json!({"x": 1})).is_ok());
    // 命名空间的名字不对
    let long = "a".repeat(33);
    for bad in ["", "Farm", "farm.me", "-farm", "farm-", long.as_str()] {
        assert!(
            matches!(
                store.put(&Owner::plugin(bad), bad, json!({})),
                Err(StateError::BadNamespace(_))
            ),
            "{bad:?}"
        );
    }
    // 拥有者只能由写的一方给，从命名空间只反推得出标签
    assert_eq!(owner_label(KOTONE), Owner::Kotone.label());
    assert_eq!(owner_label("farm"), farm().label());
}

/// ADR 075 风险一节：只收结构化 JSON（顶层是对象），单命名空间 256 KB。
#[test]
fn snapshots_are_json_objects_up_to_256_kb() {
    let store = StateStore::new();
    assert_eq!(store.limits().max_bytes, 256 * 1024);
    for not_object in [json!([1, 2]), json!("截图的 base64"), json!(3), Value::Null] {
        assert_eq!(
            store.put(&farm(), "farm", not_object.clone()),
            Err(StateError::NotObject),
            "{not_object}"
        );
    }
    assert_eq!(
        store.patch(&farm(), "farm", &json!(["x"])),
        Err(StateError::NotObject)
    );
    // 正好 256 KB 收，多一个字节不收（旧的那份留着）
    let pad = |n: usize| json!({ "s": "x".repeat(n) });
    let overhead = serde_json::to_vec(&pad(0)).unwrap().len();
    store
        .put(&farm(), "farm", pad(MAX_BYTES - overhead))
        .unwrap();
    let err = store
        .put(&farm(), "farm", pad(MAX_BYTES - overhead + 1))
        .unwrap_err();
    assert_eq!(
        err,
        StateError::TooLarge {
            size: MAX_BYTES + 1,
            max: MAX_BYTES
        }
    );
    assert_eq!(
        serde_json::to_vec(&store.get("farm", None).unwrap().unwrap())
            .unwrap()
            .len(),
        MAX_BYTES
    );
    // patch 合并后超了也不收
    assert!(matches!(
        store.patch(&farm(), "farm", &json!({"t": "y"})),
        Err(StateError::TooLarge { .. })
    ));
}

/// 读-改-写在一把锁里，调用方能在锁里拒（第 2 期插件桥：连接作废了、不合清单的 Schema）；拒了的不写。
#[test]
fn update_lets_the_caller_reject_inside_the_lock() {
    let store = StateStore::new();
    store.put(&farm(), "farm", json!({"hp": 1})).unwrap();
    let rejected = store.update(&farm(), "farm", |now| {
        assert_eq!(now, Some(&json!({"hp": 1})));
        Err("连接作废了")
    });
    assert_eq!(rejected, Err(UpdateError::Rejected("连接作废了")));
    assert_eq!(store.get("farm", None).unwrap(), Some(json!({"hp": 1})));
    // 表这边的检查照样在：结果不是对象
    assert_eq!(
        store.update(&farm(), "farm", |_| Ok::<_, ()>(json!([1]))),
        Err(UpdateError::State(StateError::NotObject))
    );
}

/// 很多线程一起 patch 不同的字段：一个都不丢（读-合并-写不交错）。
#[test]
fn concurrent_patches_never_lose_a_field() {
    let store = StateStore::new();
    let handles: Vec<_> = (0..8)
        .map(|n| {
            let store = store.clone();
            std::thread::spawn(move || {
                for i in 0..50 {
                    store
                        .patch(&farm(), "farm", &json!({ format!("t{n}"): i }))
                        .unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let value = store.get("farm", None).unwrap().unwrap();
    for n in 0..8 {
        assert_eq!(value[format!("t{n}")], 49);
    }
}

/// ADR 075：写入频率每秒最多 10 帧，超了的节流，只留最新一帧，不丢最新态。读永远是最新的。
#[test]
fn frames_are_throttled_to_ten_a_second_keeping_the_latest() {
    let clock = FakeClock::new();
    let store = clock.store();
    let sub = store.subscribe("on.when", &["farm"], 64);
    // 一秒里写 25 次（每 40 毫秒一次）：前 10 次马上送，后 15 次合并
    for gold in 1..=25 {
        let written = store.put(&farm(), "farm", json!({ "gold": gold })).unwrap();
        let expected = if gold <= 10 {
            Frame::Sent
        } else {
            Frame::Deferred
        };
        assert_eq!(
            written,
            Written::Changed {
                version: gold,
                frame: expected
            },
            "第 {gold} 次"
        );
        // 读不等节流：永远是刚写的那份
        assert_eq!(store.get("farm", Some("gold")).unwrap(), Some(json!(gold)));
        clock.advance(40);
    }
    let frames = drain(&sub);
    assert_eq!(frames.len(), 10);
    assert_eq!(
        frames
            .iter()
            .map(|c| c.value.as_ref().unwrap()["gold"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        (1..=10).collect::<Vec<_>>()
    );
    // 第一帧在 0 毫秒，现在 1000 毫秒，正好到空档：送一帧，是最新的那份
    let due = store.flush();
    let late = drain(&sub);
    assert_eq!(late.len(), 1, "合并成一帧");
    assert_eq!(late[0].version, 25);
    assert_eq!(late[0].value.as_ref().unwrap()["gold"], 25);
    assert_eq!(late[0].kind, ChangeKind::Updated);
    assert_eq!(due, None, "没有在等的了");
    // 再 flush 也不重复送
    store.flush();
    assert!(drain(&sub).is_empty());
}

/// 节流的帧还没送出去时又写了：送出去的是最后写的那份；没到空档时 flush 不送、告诉下一次什么时候到点。
#[test]
fn a_deferred_frame_waits_for_the_window_and_carries_the_newest_state() {
    let clock = FakeClock::new();
    let store = clock.store();
    let sub = store.subscribe("t", &[], 64);
    for gold in 1..=10 {
        store.put(&farm(), "farm", json!({ "gold": gold })).unwrap();
    }
    assert_eq!(drain(&sub).len(), 10);
    clock.advance(300);
    store.put(&farm(), "farm", json!({"gold": 11})).unwrap();
    clock.advance(300);
    store
        .patch(&farm(), "farm", &json!({"gold": 12, "hp": 5}))
        .unwrap();
    assert!(store.flush().is_some(), "在等空档");
    assert!(drain(&sub).is_empty(), "没到空档不送");
    clock.advance(400);
    assert_eq!(store.flush(), None);
    let frames = drain(&sub);
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0].value.as_deref(),
        Some(&json!({"gold": 12, "hp": 5}))
    );
}

/// 真时钟的表：节流的那一帧不用谁来取，到点自己送出去（送帧的线程只在有帧在等时才有）。
#[test]
fn the_real_clock_store_sends_the_deferred_frame_by_itself() {
    let store = StateStore::new();
    let sub = store.subscribe("t", &["farm"], 64);
    for gold in 1..=15 {
        store.put(&farm(), "farm", json!({ "gold": gold })).unwrap();
    }
    assert_eq!(drain(&sub).len(), 10);
    let late = sub
        .recv_timeout(Duration::from_secs(5))
        .expect("到了空档送出最新的那一帧");
    assert_eq!(late.value.unwrap()["gold"], 15);
    assert!(
        sub.recv_timeout(Duration::from_millis(1300)).is_none(),
        "只送一次"
    );
}

/// 清空不节流、马上送；等空档的帧作废（清空以后不会再把旧的送出去）。
#[test]
fn clearing_is_sent_at_once_and_drops_the_pending_frame() {
    let clock = FakeClock::new();
    let store = clock.store();
    let sub = store.subscribe("t", &["farm"], 64);
    for gold in 1..=12 {
        store.put(&farm(), "farm", json!({ "gold": gold })).unwrap();
    }
    assert_eq!(drain(&sub).len(), 10);
    assert!(store.clear("farm"));
    let cleared = drain(&sub);
    assert_eq!(cleared.len(), 1);
    assert_eq!(cleared[0].kind, ChangeKind::Cleared);
    assert_eq!(cleared[0].value, None);
    assert_eq!(cleared[0].version, 13);
    clock.advance(2000);
    assert_eq!(store.flush(), None);
    assert!(drain(&sub).is_empty(), "清空前等着的那一帧不送了");
}

/// 只在有订阅时干活：没人订阅时写不记帧（不建通知、不起线程）；订阅只收自己要的命名空间；接收端 drop 了就摘掉。
#[test]
fn subscribers_only_get_their_namespaces_and_nothing_happens_without_them() {
    let clock = FakeClock::new();
    let store = clock.store();
    assert_eq!(store.subscribers(), 0);
    for gold in 1..=30 {
        assert_eq!(
            store.put(&farm(), "farm", json!({ "gold": gold })).unwrap(),
            Written::Changed {
                version: gold,
                frame: Frame::Unwatched
            }
        );
    }
    assert_eq!(store.flush(), None, "没有在等的帧");
    let only_hello = store.subscribe("hello", &["hello"], 8);
    let everything = store.subscribe("all", &[], 8);
    assert_eq!(store.subscribers(), 2);
    store.put(&farm(), "farm", json!({"gold": 31})).unwrap();
    store
        .put(&Owner::plugin("hello"), "hello", json!({"hi": true}))
        .unwrap();
    assert_eq!(
        drain(&only_hello)
            .iter()
            .map(|c| c.namespace.as_str())
            .collect::<Vec<_>>(),
        ["hello"]
    );
    assert_eq!(
        drain(&everything)
            .iter()
            .map(|c| c.namespace.as_str())
            .collect::<Vec<_>>(),
        ["farm", "hello"]
    );
    drop(only_hello);
    store
        .put(&Owner::plugin("hello"), "hello", json!({"hi": false}))
        .unwrap();
    assert_eq!(store.subscribers(), 1, "drop 了的摘掉");
    // 订阅方满了：写的一方不等，这一帧合并掉、记一笔；它取走一帧腾出位置后补上最新的——最后收到的是表里现在的 gold=33
    let tiny = store.subscribe("tiny", &["farm"], 1);
    clock.advance(5000);
    store.put(&farm(), "farm", json!({"gold": 32})).unwrap();
    store.put(&farm(), "farm", json!({"gold": 33})).unwrap();
    assert_eq!(tiny.dropped(), 1);
    let got = drain(&tiny);
    assert_eq!(
        got.iter()
            .map(|c| c.value.as_ref().unwrap()["gold"].clone())
            .collect::<Vec<_>>(),
        [json!(32), json!(33)],
        "满了以后最终仍收到最新的 gold=33"
    );
    assert_eq!(
        got.last().unwrap().version,
        store.snapshot("farm").unwrap().version
    );
    assert_eq!(tiny.name(), "tiny");
}

/// 接收端满了：落后的命名空间在腾出位置时补发最新快照；中间漏掉过清空的先补那一次清空；别的命名空间各补各的。
/// ADR 075 第 3 期审查：等帧的一方能被叫醒（自动化存了一条新的 `on.when`，线程马上对表）：`recv_timeout` 马上返回 None，
/// 帧照常收；`try_recv` 跳过叫醒的信号；订阅摘掉以后没有 waker。
#[test]
fn a_waiting_subscriber_can_be_woken() {
    let clock = FakeClock::new();
    let store = clock.store();
    let sub = store.subscribe("when", &["farm"], 8);
    let waker = sub.waker().expect("挂着就有");
    let started = Instant::now();
    let thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        waker.wake();
    });
    assert_eq!(sub.recv_timeout(Duration::from_secs(20)), None);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "叫醒了就不等满"
    );
    thread.join().unwrap();
    // 叫醒在前、帧在后：try_recv 跳过叫醒，帧照收
    sub.waker().unwrap().wake();
    store.put(&farm(), "farm", json!({"gold": 1})).unwrap();
    let got = drain(&sub);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].value.as_deref(), Some(&json!({"gold": 1})));
    // 叫醒以后先拿到的是 None（醒了），再等就是帧
    sub.waker().unwrap().wake();
    store.put(&farm(), "farm", json!({"gold": 2})).unwrap();
    assert_eq!(sub.recv_timeout(Duration::from_secs(5)), None);
    assert_eq!(
        sub.recv_timeout(Duration::from_secs(5))
            .and_then(|c| c.value),
        Some(Arc::new(json!({"gold": 2})))
    );
    let waker = sub.waker().unwrap();
    drop(sub);
    waker.wake(); // 摘掉了也不出错
    assert_eq!(store.subscribers(), 0);
}

#[test]
fn a_full_subscriber_catches_up_with_the_newest_state() {
    let clock = FakeClock::new();
    let store = clock.store();
    let hello = Owner::plugin("hello");
    let sub = store.subscribe("slow", &[], 1);
    store.put(&farm(), "farm", json!({"gold": 1})).unwrap();
    store.put(&farm(), "farm", json!({"gold": 2})).unwrap();
    assert!(store.clear("farm"));
    store.put(&farm(), "farm", json!({"gold": 4})).unwrap();
    store.put(&hello, "hello", json!({"hi": 1})).unwrap();
    store.put(&hello, "hello", json!({"hi": 2})).unwrap();
    assert_eq!(sub.dropped(), 5, "满着的时候来的都合并掉了");
    let got: Vec<(String, u64, ChangeKind, Option<Value>)> = drain(&sub)
        .into_iter()
        .map(|c| {
            (
                c.namespace,
                c.version,
                c.kind,
                c.value.map(|v| (*v).clone()),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            (
                "farm".to_string(),
                1,
                ChangeKind::Updated,
                Some(json!({"gold": 1}))
            ),
            ("farm".to_string(), 3, ChangeKind::Cleared, None),
            (
                "farm".to_string(),
                4,
                ChangeKind::Updated,
                Some(json!({"gold": 4}))
            ),
            (
                "hello".to_string(),
                2,
                ChangeKind::Updated,
                Some(json!({"hi": 2}))
            ),
        ]
    );
    // 补完了就不再落后：之后照常一帧一帧收
    store.put(&farm(), "farm", json!({"gold": 5})).unwrap();
    assert_eq!(drain(&sub).len(), 1);
    // 落后的命名空间后来被清空、一直空着：补的就是那一帧清空
    store.put(&hello, "hello", json!({"hi": 3})).unwrap();
    store.put(&hello, "hello", json!({"hi": 4})).unwrap();
    assert!(store.clear("hello"));
    let got = drain(&sub);
    assert_eq!(got.len(), 2);
    assert_eq!((got[0].version, got[0].kind), (3, ChangeKind::Updated));
    assert_eq!(
        (got[1].version, got[1].kind, got[1].value.clone()),
        (5, ChangeKind::Cleared, None)
    );
    // 落后时有一帧在等空档：送帧的时候照样补到它
    let throttled = store.subscribe("throttled", &["farm"], 1);
    clock.advance(5000);
    for gold in 6..=20 {
        store.put(&farm(), "farm", json!({ "gold": gold })).unwrap();
    }
    assert_eq!(throttled.try_recv().unwrap().version, 6);
    clock.advance(1000);
    store.flush();
    let last = drain(&throttled).pop().unwrap();
    assert_eq!(last.value.unwrap()["gold"], 20);
    drop(sub);
}

/// 起不了送帧线程：不记成“在跑”，下一次要等空档时再试着起；起来了照样把最新的送到。
#[test]
fn a_failed_flusher_spawn_is_retried() {
    static TRIES: AtomicU64 = AtomicU64::new(0);
    fn first_fails(inner: std::sync::Weak<store::Inner>) -> std::io::Result<()> {
        if TRIES.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(std::io::Error::other("测试：起不来"));
        }
        store::spawn_flusher(inner)
    }
    let limits = Limits {
        frames_per_sec: 1,
        ..Limits::default()
    };
    let store = StateStore::with_spawner(limits, Arc::new(Instant::now), true, first_fails);
    let sub = store.subscribe("t", &["farm"], 8);
    let written = |gold: u64| match store.put(&farm(), "farm", json!({ "gold": gold })).unwrap() {
        Written::Changed { frame, .. } => frame,
        Written::Unchanged => unreachable!(),
    };
    assert_eq!(written(1), Frame::Sent);
    assert_eq!(written(2), Frame::Deferred);
    assert_eq!(TRIES.load(Ordering::SeqCst), 1, "第一次没起来");
    assert_eq!(written(3), Frame::Deferred);
    assert_eq!(
        TRIES.load(Ordering::SeqCst),
        2,
        "下一次要等空档时又试了一次"
    );
    assert_eq!(sub.try_recv().unwrap().version, 1);
    let late = sub
        .recv_timeout(Duration::from_secs(5))
        .expect("线程起来了，到点送出最新的那一帧");
    assert_eq!(late.value.unwrap()["gold"], 3);
}

/// 一张表一个送帧线程：它在等晚到点的命名空间时，别的命名空间有更早到点的帧，叫醒它按早的送，不跟着晚的一起等。
#[test]
fn an_earlier_deferred_frame_wakes_the_flusher() {
    let limits = Limits {
        frames_per_sec: 1,
        ..Limits::default()
    };
    let store = StateStore::with_limits(limits);
    let sub = store.subscribe("t", &[], 16);
    let hello = Owner::plugin("hello");
    let start = Instant::now();
    // b（hello）先送一帧：它下一个空档在 start + 1 s
    store.put(&hello, "hello", json!({"hi": 1})).unwrap();
    std::thread::sleep(Duration::from_millis(700));
    // a（farm）晚 0.7 s 送一帧，再写一次要等到 start + 1.7 s：线程起来、等到那时
    store.put(&farm(), "farm", json!({"gold": 1})).unwrap();
    store.put(&farm(), "farm", json!({"gold": 2})).unwrap();
    // 让线程先睡下（它这时只看得到 farm 在等）
    std::thread::sleep(Duration::from_millis(100));
    // b 再写一次：它 start + 1 s 就该送
    store.put(&hello, "hello", json!({"hi": 2})).unwrap();
    assert_eq!(drain(&sub).len(), 2);
    let first = sub
        .recv_timeout(Duration::from_secs(5))
        .expect("等空档的帧送出来");
    let at = start.elapsed();
    assert_eq!(
        first.namespace, "hello",
        "早到点的先送（没叫醒的话两帧一起在 1.7 s 送，farm 排前面）"
    );
    assert!(
        at < Duration::from_millis(1500),
        "hello 不该等到 farm 的空档：{at:?}"
    );
    let second = sub.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(second.namespace, "farm");
    assert_eq!(second.value.unwrap()["gold"], 2);
}

#[test]
fn schemas_are_registered_by_their_owner() {
    let store = StateStore::new();
    let farm_schema = NamespaceSchema::new(
        "farm",
        farm(),
        "农场",
        json!({"type": "object", "properties": {
            "me": {"type": "object", "properties": {
                "gold": {"type": "integer", "description": "身上的金币", "unit": "枚"},
                "alive": {"type": "boolean", "description": "活着"}
            }},
            "players": {"type": "array", "items": {"type": "object", "properties": {
                "cs": {"type": ["integer", "null"], "description": "补刀数"}
            }}}
        }}),
    );
    store.register_schema(farm_schema.clone()).unwrap();
    assert_eq!(store.schema("farm"), Some(farm_schema.clone()));
    assert_eq!(
        serde_json::to_value(farm_schema.fields()).unwrap(),
        json!([
            {"path": "me", "type": "object"},
            {"path": "me.gold", "type": "integer", "description": "身上的金币", "unit": "枚"},
            {"path": "me.alive", "type": "boolean", "description": "活着"},
            {"path": "players", "type": "array"},
            {"path": "players[].cs", "type": "integer | null", "description": "补刀数"}
        ])
    );
    // 拥有者对不上、不是对象的不收
    assert!(matches!(
        store.register_schema(NamespaceSchema::new("hello", farm(), "", json!({}))),
        Err(StateError::NotYours { .. })
    ));
    assert!(matches!(
        store.register_schema(NamespaceSchema::new(KOTONE, farm(), "", json!({}))),
        Err(StateError::NotYours { .. })
    ));
    assert_eq!(
        store.register_schema(NamespaceSchema::new("farm", farm(), "", json!(true))),
        Err(StateError::NotObject)
    );
    assert_eq!(store.schemas().len(), 1);
    assert!(store.unregister_schema("farm"));
    assert!(store.schema("farm").is_none());
}

/// 进程里那一张：`kotone` 命名空间登记好了说明、有初始的样子，只有地基能写。
#[test]
fn the_global_store_has_the_kotone_namespace() {
    let store = global();
    let schema = store.schema(KOTONE).expect("登记了 kotone 的说明");
    assert_eq!(schema.owner, Owner::Kotone);
    let value = store.get(KOTONE, None).unwrap().expect("有初始的样子");
    for field in ["playing", "hearing", "working", "plugins", "companion"] {
        assert!(value.get(field).is_some(), "{field}");
    }
    assert!(store.put(&farm(), KOTONE, json!({})).is_err());
}

/// 和插件桥 `kotone-plugin` 的 `json::merge_patch` 用同一组 RFC 7386 附录 A 的例子。
#[test]
fn merge_patch_follows_rfc_7386() {
    let cases = [
        (json!({"a": "b"}), json!({"a": "c"}), json!({"a": "c"})),
        (
            json!({"a": "b"}),
            json!({"b": "c"}),
            json!({"a": "b", "b": "c"}),
        ),
        (json!({"a": "b"}), json!({"a": null}), json!({})),
        (
            json!({"a": "b", "b": "c"}),
            json!({"a": null}),
            json!({"b": "c"}),
        ),
        (json!({"a": ["b"]}), json!({"a": "c"}), json!({"a": "c"})),
        (
            json!({"a": {"b": "c"}}),
            json!({"a": {"b": "d", "c": null}}),
            json!({"a": {"b": "d"}}),
        ),
        (json!(["a", "b"]), json!(["c", "d"]), json!(["c", "d"])),
        (json!({"a": "b"}), json!(["c"]), json!(["c"])),
        (
            json!({"e": null}),
            json!({"a": 1}),
            json!({"e": null, "a": 1}),
        ),
        (
            json!([1, 2]),
            json!({"a": "b", "c": null}),
            json!({"a": "b"}),
        ),
        (
            json!({}),
            json!({"a": {"bb": {"ccc": null}}}),
            json!({"a": {"bb": {}}}),
        ),
    ];
    for (mut target, patch, want) in cases {
        merge_patch(&mut target, &patch);
        assert_eq!(target, want, "patch {patch}");
    }
}

/// 求值器的接口是对象安全的（第 3 期按 `Box<dyn Evaluator>` 接进自动化），`eval` 是 `eval_all` 的一条。
#[test]
fn the_evaluator_interface_is_object_safe() {
    struct GoldOver(i64);
    impl Evaluator for GoldOver {
        fn check(&self, condition: &str) -> Result<(), EvalError> {
            if condition.len() > MAX_CONDITION_LEN {
                return Err(EvalError::Syntax("太长".into()));
            }
            Ok(())
        }
        fn eval_all(&self, snapshot: &Value, conditions: &[&str]) -> Vec<Result<bool, EvalError>> {
            conditions
                .iter()
                .map(|_| Ok(snapshot["gold"].as_i64().unwrap_or(0) >= self.0))
                .collect()
        }
    }
    let evaluator: Box<dyn Evaluator> = Box::new(GoldOver(3000));
    assert_eq!(
        evaluator.eval(&json!({"gold": 3050}), "gold >= 3000"),
        Ok(true)
    );
    assert_eq!(
        evaluator.eval(&json!({"gold": 10}), "gold >= 3000"),
        Ok(false)
    );
    assert!(evaluator.check(&"x".repeat(MAX_CONDITION_LEN + 1)).is_err());
    let limits = EvalLimits::default();
    assert!(limits.max_steps > 0 && limits.max_time <= Duration::from_millis(10));
}
