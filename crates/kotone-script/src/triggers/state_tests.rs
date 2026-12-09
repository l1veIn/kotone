//! `on.when`（状态边沿触发，ADR 075 第 3 期）的验收：1Hz 连续写只触发一次、回差、`for_secs`（假时钟）、清空 / 换局复位、
//! 条件出错不改状态、定向订阅。命名空间用一个假的插件 `farm`（本体不认识任何具体游戏的插件，测试也用不着英雄联盟）。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;

use super::*;
use crate::when::LuauConditions;
use kotone_core::bus::Event;
use kotone_core::catalog::Caller;
use kotone_core::state::{Limits, Owner, StateStore};

/// 假时钟上的状态表 + 订阅 + 边沿：时间只在 [`Bench::at`] 时走。
struct Bench {
    store: StateStore,
    start: Instant,
    now: Arc<Mutex<Instant>>,
    watch: WhenWatch,
    edges: WhenEdges,
    evaluator: LuauConditions,
    triggers: Vec<(String, StateTrigger)>,
    fires: Vec<(u64, WhenFire)>,
    /// 现在是第几毫秒。
    ms: u64,
}

fn when(state: &str, condition: &str) -> StateTrigger {
    StateTrigger {
        state: state.into(),
        when: condition.into(),
        for_secs: 0,
        reset_when: None,
        once_per_match: false,
        cooldown_seconds: 0,
        enabled: true,
    }
}

impl Bench {
    fn new(triggers: &[(&str, StateTrigger)]) -> Self {
        let start = Instant::now();
        let now = Arc::new(Mutex::new(start));
        let clock = now.clone();
        let store = StateStore::with_clock(Limits::default(), move || *clock.lock().unwrap());
        let mut bench = Self {
            store,
            start,
            now,
            watch: WhenWatch::new("test-on-when"),
            edges: WhenEdges::new(),
            evaluator: LuauConditions::default(),
            triggers: triggers
                .iter()
                .map(|(id, t)| (id.to_string(), t.clone()))
                .collect(),
            fires: Vec::new(),
            ms: 0,
        };
        bench.arm();
        bench
    }

    /// 照现在的触发对一遍（桌面端每次自动化列表变了都这样）：换订阅（旧订阅里没取的帧照常处理）、装上。
    fn arm(&mut self) {
        let triggers = self.triggers.clone();
        let armed: Vec<ArmedWhen> = triggers
            .iter()
            .map(|(id, trigger)| ArmedWhen { id, trigger })
            .collect();
        let ms = self.ms;
        if let Some(left) = self
            .watch
            .follow(&self.store, WhenEdges::namespaces(&armed))
        {
            for change in left {
                let fired = self.edges.on_change(&armed, &change, &self.evaluator, ms);
                self.fires.extend(fired.into_iter().map(|f| (ms, f)));
            }
        }
        let store = &self.store;
        let fired = self.edges.arm(
            &armed,
            |ns| store.snapshot(ns).map(|s| s.value),
            &self.evaluator,
            ms,
        );
        self.fires.extend(fired.into_iter().map(|f| (ms, f)));
    }

    /// 存了一条（桌面端 `automation::store`）：照保存那一刻的快照记下初始状态（还没对表、没装上）。
    fn save(&mut self, id: &str, trigger: StateTrigger) -> SaveCheck {
        let snapshot = self.store.snapshot(&trigger.state).map(|s| s.value);
        let check = check_now(&trigger, snapshot.as_deref(), &self.evaluator);
        self.edges.prime(id, &trigger, check.was_true(), self.ms);
        self.triggers.retain(|(i, _)| i != id);
        self.triggers.push((id.to_string(), trigger));
        check
    }

    /// 写一份 farm 的快照（不处理帧）。
    fn write(&mut self, second: u64, value: serde_json::Value) {
        self.ms = second * 1000;
        *self.now.lock().unwrap() = self.start + Duration::from_secs(second);
        self.store
            .put(&Owner::plugin("farm"), "farm", value)
            .unwrap();
    }

    /// 时间走到第 `ms` 毫秒：送出该送的帧、处理，再看 `for_secs` 有没有到点。
    fn at(&mut self, ms: u64) {
        self.ms = ms;
        *self.now.lock().unwrap() = self.start + Duration::from_millis(ms);
        self.store.flush();
        let triggers = self.triggers.clone();
        let armed: Vec<ArmedWhen> = triggers
            .iter()
            .map(|(id, trigger)| ArmedWhen { id, trigger })
            .collect();
        while let Some(change) = self.watch.try_recv() {
            let fired = self.edges.on_change(&armed, &change, &self.evaluator, ms);
            self.fires.extend(fired.into_iter().map(|f| (ms, f)));
        }
        let store = &self.store;
        let fired = self.edges.tick(
            &armed,
            |ns| store.snapshot(ns).map(|s| s.value),
            &self.evaluator,
            ms,
        );
        self.fires.extend(fired.into_iter().map(|f| (ms, f)));
    }

    /// 第 `second` 秒插件写 `farm.me.gold`（照 1Hz）。
    fn gold(&mut self, second: u64, gold: i64) {
        *self.now.lock().unwrap() = self.start + Duration::from_secs(second);
        self.store
            .put(
                &Owner::plugin("farm"),
                "farm",
                json!({"me": {"gold": gold, "alive": true}}),
            )
            .unwrap();
        self.at(second * 1000);
    }

    fn fired(&self) -> usize {
        self.fires.len()
    }
}

/// ADR 075 验收：1Hz 连续写 100 次 `me.gold = 3050, 3100, …`，`when = "me.gold >= 3000"` 只触发 1 次。
#[test]
fn a_hundred_writes_at_one_hertz_fire_once() {
    let mut bench = Bench::new(&[("rich", when("farm", "me.gold >= 3000"))]);
    assert!(bench.watch.watching());
    for i in 0..100 {
        bench.gold(i, 3050 + 50 * i as i64);
    }
    assert_eq!(bench.fired(), 1, "{:?}", bench.fires);
    let (at, fire) = &bench.fires[0];
    assert_eq!(*at, 0, "第一次写就成立");
    assert_eq!(fire.automation, "rich");
    assert_eq!(
        fire.cause,
        WhenCause {
            state: "farm".into(),
            when: "me.gold >= 3000".into(),
            for_secs: 0
        },
        "运行记录里看得出是哪个条件触发的"
    );
}

/// ADR 075 验收：加 `reset_when = "me.gold < 2500"` 后跌到 2700 再涨回 3100 不触发，跌到 2400 再涨回 3000 才触发第 2 次。
/// 不写 `reset_when` 的同一串：条件一变假就复位，跌到 2700 再涨回来就触发。
#[test]
fn reset_when_is_hysteresis() {
    let mut hysteresis = when("farm", "me.gold >= 3000");
    hysteresis.reset_when = Some("me.gold < 2500".into());
    let mut bench = Bench::new(&[
        ("with-reset", hysteresis),
        ("plain", when("farm", "me.gold >= 3000")),
    ]);
    let count = |bench: &Bench, id: &str| {
        bench
            .fires
            .iter()
            .filter(|(_, f)| f.automation == id)
            .count()
    };
    for (second, gold) in [(0, 3050), (1, 3100), (2, 2700), (3, 3100)] {
        bench.gold(second, gold);
    }
    assert_eq!(count(&bench, "with-reset"), 1, "2700 不算复位");
    assert_eq!(count(&bench, "plain"), 2, "没有回差：2700 就复位了");
    for (second, gold) in [(4, 2400), (5, 2600), (6, 3000), (7, 3200)] {
        bench.gold(second, gold);
    }
    assert_eq!(
        count(&bench, "with-reset"),
        2,
        "跌到 2400 复位，涨回 3000 触发第 2 次"
    );
    let second = bench
        .fires
        .iter()
        .filter(|(_, f)| f.automation == "with-reset")
        .nth(1)
        .unwrap();
    assert_eq!(second.0, 6000);
}

/// ADR 075 验收：`for_secs = 3`：只满足 2 秒就变假不触发，连续满 3 秒触发 1 次（假时钟）。状态表写同样的值不发帧，满 3 秒
/// 那一刻靠自己的计时器到点再求一次。
#[test]
fn for_secs_needs_the_condition_to_hold() {
    let mut held = when("farm", "me.gold >= 3000");
    held.for_secs = 3;
    let mut bench = Bench::new(&[("held", held)]);
    bench.gold(0, 3050);
    assert_eq!(bench.edges.next_due(), Some(3000));
    bench.at(1000);
    bench.gold(2, 3050); // 一样的值：不发帧
    assert_eq!(bench.fired(), 0);
    bench.gold(2, 100); // 第 2 秒变假
    assert_eq!(bench.edges.next_due(), None, "计时作废");
    for ms in [2500, 3000, 4000, 6000] {
        bench.at(ms);
    }
    assert_eq!(bench.fired(), 0, "只满足 2 秒");

    bench.gold(10, 3100);
    bench.at(11_000);
    bench.at(12_000);
    assert_eq!(bench.fired(), 0);
    assert_eq!(bench.edges.next_due(), Some(13_000));
    bench.at(13_000); // 中间没有新帧
    assert_eq!(bench.fired(), 1, "连续满 3 秒");
    assert_eq!(bench.fires[0].0, 13_000);
    assert_eq!(bench.fires[0].1.cause.for_secs, 3);
    for ms in [14_000, 20_000, 60_000] {
        bench.at(ms);
    }
    bench.gold(61, 3200);
    assert_eq!(bench.fired(), 1, "一直成立不重复");
}

/// ADR 075 验收：插件停止或崩溃（命名空间清空，`Cleared` 帧）后依赖它的 `on.when` 状态位复位：再成立时会再触发，在等的
/// `for_secs` 作废。
#[test]
fn clearing_the_namespace_resets_its_conditions() {
    let mut held = when("farm", "me.gold >= 3000");
    held.for_secs = 5;
    let mut bench = Bench::new(&[
        ("rich", when("farm", "me.gold >= 3000")),
        ("held", held),
        ("other", when("barn", "hay > 1")),
    ]);
    bench
        .store
        .put(&Owner::plugin("barn"), "barn", json!({"hay": 2}))
        .unwrap();
    bench.gold(0, 3050);
    assert_eq!(bench.fired(), 2, "rich、other");
    assert_eq!(bench.edges.state_of("rich"), Some((true, None)));
    assert_eq!(bench.edges.state_of("held"), Some((false, Some(0))));
    // 插件停了 / 崩了：宿主清空它的命名空间
    *bench.now.lock().unwrap() = bench.start + Duration::from_secs(2);
    assert!(bench.store.clear("farm"));
    bench.at(2000);
    assert_eq!(bench.edges.state_of("rich"), Some((false, None)), "复位");
    assert_eq!(
        bench.edges.state_of("held"),
        Some((false, None)),
        "等的作废"
    );
    assert_eq!(
        bench.edges.state_of("other"),
        Some((true, None)),
        "别的命名空间不管"
    );
    bench.at(5000);
    assert_eq!(bench.fired(), 2, "清空了，held 不会到点触发");
    // 插件又开了，写进来还成立：再触发
    bench.gold(10, 3050);
    assert_eq!(bench.fired(), 3);
    assert_eq!(bench.fires[2].1.automation, "rich");
}

fn event(kind: &str, game: &str) -> Event {
    Event::new(kind, Caller::plugin("test")).in_game(game)
}

/// 一局开始：游戏插件在清单里声明了 `starts_match` 的事（总线发的时候照事件目录填 [`Event::starts_match`]）。ADR 069
/// 第 4 期以前是游戏中心合成的 `game.match_started`。
fn match_start(game: &str) -> Event {
    let mut event = event("farm.loading", game);
    event.starts_match = true;
    event
}

/// 对局切换：一局开始（[`match_start`]）复位和游戏 id 同名的命名空间；别的事不复位——一局结束不复位（局后结算的
/// 快照多半还成立，复位了局后会多报一次），游戏关了由外壳照游戏库的“游戏关了”信号另外复位（ADR 069 第 4 期：游戏中心的
/// `game.stopped` / `game.match_*` 不再发生）。第 3 期审查后换局要复位哪些由宿主给的 [`GamePlugins`] 定（这里没有插件登记
/// 游戏，只剩同名的那一个，结果和以前一样）。
#[test]
fn a_new_match_resets_the_game_namespace() {
    let none = GamePlugins::default();
    assert_eq!(match_switched(&match_start("farm"), &none), ["farm"]);
    // 没声明 starts_match 的事不复位（名字像也不算；以前的 game.* 名字不再认）
    assert!(match_switched(&event("farm.loading", "farm"), &none).is_empty());
    assert!(match_switched(&event("farm.game_end", "farm"), &none).is_empty());
    assert!(match_switched(&event("game.match_started", "farm"), &none).is_empty());
    assert!(match_switched(&event("game.stopped", "farm"), &none).is_empty());
    assert!(match_switched(&match_start(""), &none).is_empty());
    assert!(match_switched(
        &{
            let mut e = Event::new("farm.loading", Caller::plugin("test"));
            e.starts_match = true;
            e
        },
        &none
    )
    .is_empty());

    let mut bench = Bench::new(&[("rich", when("farm", "me.gold >= 3000"))]);
    bench.gold(0, 3050);
    assert_eq!(bench.fired(), 1);
    // 上一局最后的样子还成立；新的一局开始
    for namespace in match_switched(&match_start("farm"), &none) {
        bench.edges.reset(&namespace);
    }
    bench.gold(1, 3100);
    assert_eq!(bench.fired(), 2, "不把上一局带进下一局");
}

/// 刚装上（存的时候）条件已经成立的不触发（照 Home Assistant 的模板触发），要先变假再成立。没有快照的当不成立。
#[test]
fn already_true_when_armed_does_not_fire() {
    let mut bench = Bench::new(&[]);
    bench.gold(0, 3050);
    bench.triggers = vec![("rich".into(), when("farm", "me.gold >= 3000"))];
    bench.arm();
    bench.gold(1, 3100);
    assert_eq!(bench.fired(), 0);
    bench.gold(2, 100);
    bench.gold(3, 3000);
    assert_eq!(bench.fired(), 1);
    // 改了条件：边沿状态重来（照新条件现在的样子）
    bench.triggers = vec![("rich".into(), when("farm", "me.gold >= 2000"))];
    bench.arm();
    assert_eq!(bench.edges.state_of("rich"), Some((true, None)));
    bench.gold(4, 2500);
    assert_eq!(bench.fired(), 1);
    // 关掉：不求值；再开：照现在的样子重新装
    bench.triggers[0].1.enabled = false;
    bench.arm();
    assert_eq!(bench.edges.state_of("rich"), None);
    assert!(!bench.watch.watching(), "没有开着的 on.when：不订阅");
}

/// 定向评估：没有开着的 `on.when` 就不订阅状态表（零开销：没人订阅时状态表连帧都不记）；只订阅用到的命名空间，别的命名空间
/// 写多少次都不求值。
#[test]
fn only_watched_namespaces_are_evaluated() {
    let mut off = when("farm", "me.gold >= 3000");
    off.enabled = false;
    let bench = Bench::new(&[("off", off)]);
    assert!(!bench.watch.watching());
    assert_eq!(bench.store.subscribers(), 0);

    let mut bench = Bench::new(&[("rich", when("farm", "me.gold >= 3000"))]);
    assert_eq!(bench.store.subscribers(), 1);
    assert_eq!(
        bench.watch.namespaces().iter().collect::<Vec<_>>(),
        vec!["farm"]
    );
    for second in 0..5 {
        bench
            .store
            .put(
                &Owner::plugin("barn"),
                "barn",
                json!({"me": {"gold": 9000 + second}}),
            )
            .unwrap();
        bench.at(second * 1000);
    }
    assert_eq!(bench.fired(), 0, "barn 不归它管");
    assert_eq!(
        bench.evaluator.compiled(),
        0,
        "farm 还没有快照、barn 的帧不送来：一次都没求过"
    );
    // 换了命名空间：换订阅
    bench.triggers = vec![("rich".into(), when("barn", "me.gold >= 3000"))];
    bench.arm();
    assert_eq!(bench.store.subscribers(), 1);
    assert_eq!(
        bench.edges.state_of("rich"),
        Some((true, None)),
        "barn 现在就成立"
    );
}

/// 条件出错（读了不存在的字段的字段）当不知道：不改状态；超时（`Budget`）也一样。死循环在运行时被中止，不拖住别的条件。
#[test]
fn errors_leave_the_edge_alone() {
    let mut bench = Bench::new(&[
        ("rich", when("farm", "me.gold >= 3000")),
        ("broken", when("farm", "me.bag.size > 1")),
        (
            "spin",
            when(
                "farm",
                "(function() while me.alive do end return true end)()",
            ),
        ),
    ]);
    bench.gold(0, 3050);
    assert_eq!(bench.fired(), 1);
    assert_eq!(bench.edges.state_of("broken"), Some((false, None)));
    assert_eq!(bench.edges.state_of("spin"), Some((false, None)));
    // 写坏了的快照：me 不是表了，rich 求不出来，不复位
    *bench.now.lock().unwrap() = bench.start + Duration::from_secs(1);
    bench
        .store
        .put(&Owner::plugin("farm"), "farm", json!({"me": 1}))
        .unwrap();
    bench.at(1000);
    assert_eq!(bench.edges.state_of("rich"), Some((true, None)));
    bench.gold(2, 3100);
    assert_eq!(bench.fired(), 1);
}

/// 保存时就报：命名空间不对、条件不是表达式、调了有副作用的函数、死循环、秒数太大。
#[test]
fn saving_checks_the_state_trigger() {
    let evaluator = LuauConditions::default();
    let check = |t: StateTrigger| validate_state_trigger(&t, &evaluator);
    let ok = check(StateTrigger {
        state: " farm ".into(),
        when: " me.gold >= 3000 ".into(),
        for_secs: 3,
        reset_when: Some("  ".into()),
        once_per_match: true,
        cooldown_seconds: 60,
        enabled: true,
    })
    .unwrap();
    assert_eq!(ok.state, "farm");
    assert_eq!(ok.when, "me.gold >= 3000");
    assert_eq!(ok.reset_when, None);
    assert!(ok.once_per_match);
    assert_eq!(ok.cooldown_seconds, 60);
    let error = |t: StateTrigger| check(t).unwrap_err();
    assert!(error(when("Farm!", "x")).contains("命名空间"));
    assert!(error(when("", "x")).contains("命名空间"));
    assert!(error(when("farm", "")).contains("on.when"));
    assert!(error(when("farm", "x = 1")).contains("on.when"));
    assert!(error(when("farm", "say(\"钱够了\")")).contains("不能调 say"));
    assert!(error(when("farm", "(function() while true do end end)()")).contains("on.when"));
    let mut bad_reset = when("farm", "me.gold >= 3000");
    bad_reset.reset_when = Some("tool(\"say\", {})".into());
    assert!(error(bad_reset).contains("on.reset_when"));
    let mut long = when("farm", "me.gold >= 3000");
    long.for_secs = 3601;
    assert!(error(long).contains("for_secs"));
}

/// `on` 的两种写法：写了 `state` / `when` 的是状态条件（`for_secs` / `reset_when` 照 ADR 的写法也认，存成 camelCase），
/// 别的照事件触发读，原来的 JSON 一个字节都不变。
#[test]
fn the_two_kinds_of_on() {
    let event: Trigger = serde_json::from_value(json!({"event": ["game.match_started"]})).unwrap();
    assert!(event.as_event().is_some());
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        json!({"event": ["game.match_started"], "for": 0, "mode": "single", "oncePerMatch": false, "cooldownSeconds": 0, "enabled": true})
    );
    let state: Trigger = serde_json::from_value(
        json!({"state": "farm", "when": "me.gold >= 3000", "for_secs": 3, "reset_when": "me.gold < 2500"}),
    )
    .unwrap();
    let t = state.as_state().unwrap();
    assert_eq!(
        (t.for_secs, t.reset_when.as_deref()),
        (3, Some("me.gold < 2500"))
    );
    assert!(state.enabled());
    assert_eq!(state.mode(), RunMode::Single);
    assert_eq!(
        serde_json::to_value(&state).unwrap(),
        json!({"state": "farm", "when": "me.gold >= 3000", "forSecs": 3, "resetWhen": "me.gold < 2500", "enabled": true})
    );
    let back: Trigger = serde_json::from_value(serde_json::to_value(&state).unwrap()).unwrap();
    assert_eq!(back, state);
    // 两种混着写、写错字段：报错
    for bad in [
        json!({"state": "farm", "when": "x", "event": ["game.match_started"]}),
        json!({"state": "farm", "when": "x", "cooldown": 3}),
        json!({"when": "x"}),
        json!({"event": ["game.match_started"], "whenever": 1}),
    ] {
        assert!(
            serde_json::from_value::<Trigger>(bad.clone()).is_err(),
            "{bad}"
        );
    }
}

/// 第 3 期审查 1：存好以后、线程对表装上以前条件从不成立变成成立的照样触发（以前装上时“已经成立”当触发过，这一次被吞掉）；
/// 线程手上的列表比保存早（对表时还没有它）也不丢；有回差的一样。保存那一刻已经成立的照旧不触发。
#[test]
fn a_change_between_saving_and_arming_still_fires() {
    let mut bench = Bench::new(&[]);
    bench.gold(0, 100);
    let mut rich = when("farm", "me.gold >= 3000");
    rich.reset_when = Some("me.gold < 2500".into());
    assert_eq!(bench.save("rich", rich.clone()), SaveCheck::False);
    // 线程这一次对表时手上的列表还没有它：记下的初始状态留着
    let saved = std::mem::take(&mut bench.triggers);
    bench.arm();
    assert_eq!(bench.edges.state_of("rich"), None);
    bench.triggers = saved;
    // 装上以前变真了（没订阅，帧没人收）
    bench.write(1, json!({"me": {"gold": 3200, "alive": true}}));
    bench.arm();
    assert_eq!(bench.fired(), 1, "装上那一刻补走一步：触发");
    assert_eq!(bench.fires[0].1.automation, "rich");
    bench.gold(2, 3300);
    assert_eq!(bench.fired(), 1, "一直成立不重复");

    // 保存那一刻已经成立：装上时不触发，要先变假（回差）再成立
    let mut bench = Bench::new(&[]);
    bench.gold(0, 3100);
    assert_eq!(bench.save("rich", rich), SaveCheck::True);
    bench.write(1, json!({"me": {"gold": 3400, "alive": true}}));
    bench.arm();
    assert_eq!(bench.fired(), 0);
    bench.gold(2, 2400);
    bench.gold(3, 3000);
    assert_eq!(bench.fired(), 1);
    // 保存时求不出来的：当不成立，保存结果里提醒（桌面端）
    assert!(matches!(
        check_now(
            &when("farm", "me.bag.size > 1"),
            Some(&json!({"me": {}})),
            &bench.evaluator
        ),
        SaveCheck::Error(_)
    ));
    assert_eq!(
        check_now(&when("farm", "x"), None, &bench.evaluator),
        SaveCheck::NoSnapshot
    );
}

/// 第 3 期审查 1：已经装着、规则没变的再存一次（改名、改程序）不动边沿；记下的初始状态过了 [`state::PENDING_TTL_MS`] 还没装上就扔掉。
#[test]
fn saving_again_keeps_the_edge_and_stale_primes_expire() {
    let mut bench = Bench::new(&[("rich", when("farm", "me.gold >= 3000"))]);
    bench.gold(0, 3100);
    assert_eq!(bench.fired(), 1);
    bench.save("rich", when("farm", "me.gold >= 3000"));
    bench.arm();
    assert_eq!(bench.edges.state_of("rich"), Some((true, None)));
    assert_eq!(bench.fired(), 1);

    let mut bench = Bench::new(&[]);
    bench.gold(0, 100);
    bench.save("late", when("farm", "me.gold >= 3000"));
    let saved = std::mem::take(&mut bench.triggers);
    bench.at(state::PENDING_TTL_MS + 1000);
    bench.arm(); // 列表里一直没有它：过期扔掉
    bench.triggers = saved;
    bench.write(70, json!({"me": {"gold": 3100, "alive": true}}));
    bench.arm();
    assert_eq!(
        bench.fired(),
        0,
        "过期以后按启动时的规矩：装上时已经成立不算"
    );
}

/// 第 3 期审查 5：换局复位管这个游戏的插件——插件 id 和游戏 id 不同名（第三方的 `lol-helper` 清单写 `games = ["lol"]`、
/// 一个插件管两个游戏）也复位；和游戏同名的命名空间照旧算。
#[test]
fn a_new_match_resets_plugins_whose_id_is_not_the_game() {
    let games = GamePlugins::new([
        ("lol-helper".to_string(), vec!["lol".to_string()]),
        (
            "steam".to_string(),
            vec!["cs2".to_string(), "dota2".to_string()],
        ),
        ("music".to_string(), Vec::new()),
    ]);
    assert_eq!(
        match_switched(&match_start("lol"), &games),
        ["lol", "lol-helper"]
    );
    assert_eq!(
        match_switched(&match_start("dota2"), &games),
        ["dota2", "steam"]
    );
    assert!(match_switched(&event("lol.match_over", "lol"), &games).is_empty());
    assert!(games.per_match("lol-helper") && games.per_match("steam") && games.per_match("lol"));
    assert!(!games.per_match("music") && !games.per_match("kotone"));

    let mut bench = Bench::new(&[("rich", when("farm", "me.gold >= 3000"))]);
    let games = GamePlugins::new([("farm".to_string(), vec!["harvest-moon".to_string()])]);
    bench.gold(0, 3050);
    for namespace in match_switched(&match_start("harvest-moon"), &games) {
        bench.edges.reset(&namespace);
    }
    bench.gold(1, 3100);
    assert_eq!(bench.fired(), 2, "farm 管 harvest-moon：新的一局复位");
}

/// 第 3 期审查 9：回差放开的那一帧条件还成立：不触发，要先看到不成立再成立（不取决于有没有下一帧）。
#[test]
fn after_release_the_condition_must_turn_false_first() {
    let mut rich = when("farm", "me.gold >= 3000");
    rich.reset_when = Some("not me.alive".into());
    let mut bench = Bench::new(&[("rich", rich)]);
    bench.gold(0, 3100);
    assert_eq!(bench.fired(), 1);
    // 死了（回差成立）、钱还够：放开，但条件还成立
    bench.write(1, json!({"me": {"gold": 3100, "alive": false}}));
    bench.at(1000);
    assert_eq!(bench.edges.state_of("rich"), Some((false, None)));
    assert!(bench.edges.waits_for_false("rich"));
    // 复活、钱还够：还是不触发（没见过不成立）
    bench.write(2, json!({"me": {"gold": 3200, "alive": true}}));
    bench.at(2000);
    bench.at(5000);
    assert_eq!(bench.fired(), 1);
    // 花掉（不成立）再攒够：触发
    bench.gold(6, 500);
    assert!(!bench.edges.waits_for_false("rich"));
    bench.gold(7, 3000);
    assert_eq!(bench.fired(), 2);
}

/// 第 3 期审查 9：新一局的第一帧比一局开始的事（[`match_start`]）先到：那一帧照上一局的状态算（不触发），换局事件复位，下一帧成立
/// 才触发；事件先到的照常。两种先后都是这一局触发一次。
#[test]
fn a_new_match_frame_before_the_event_fires_on_the_next_frame() {
    let none = GamePlugins::default();
    for frame_first in [true, false] {
        let mut bench = Bench::new(&[("alive", when("farm", "me.alive"))]);
        bench.gold(0, 100);
        assert_eq!(bench.fired(), 1, "上一局");
        let switch = |bench: &mut Bench| {
            for namespace in match_switched(&match_start("farm"), &none) {
                bench.edges.reset(&namespace);
            }
        };
        if frame_first {
            bench.gold(10, 0); // 新一局的第一帧（还活着）
            assert_eq!(bench.fired(), 1, "先到的那一帧照上一局算");
            switch(&mut bench);
            assert_eq!(bench.fired(), 1, "复位不拿手上的快照马上求");
            bench.gold(11, 10);
        } else {
            switch(&mut bench);
            bench.gold(10, 0);
        }
        assert_eq!(bench.fired(), 2, "frame_first = {frame_first}");
        bench.gold(12, 20);
        assert_eq!(bench.fired(), 2);
    }
}

/// 第 3 期审查 10：换订阅时旧订阅里还没取的帧不丢（先订新的，再把旧的取干净交给边沿）。
#[test]
fn switching_subscriptions_keeps_frames_already_queued() {
    let mut bench = Bench::new(&[("rich", when("farm", "me.gold >= 3000"))]);
    bench.gold(0, 100);
    // 帧进了旧订阅、还没取，就换订阅（多了一个 barn）
    bench.write(1, json!({"me": {"gold": 3100, "alive": true}}));
    bench.store.flush();
    bench.triggers.push(("hay".into(), when("barn", "hay > 1")));
    bench.arm();
    assert_eq!(bench.fired(), 1, "旧订阅里的那一帧照样处理");
    assert_eq!(bench.watch.namespaces().len(), 2);
    assert_eq!(bench.store.subscribers(), 1, "旧的放掉了");
}

/// 第 3 期审查 6：保存时拿空快照试跑查不出“有数据才死循环”的条件；运行时连续 [`state::MAX_OVERRUNS`] 次超时就停掉这一条（只停这一条，
/// 原因交给调用方），超时过的排到批尾不挤掉别的；再存一次重新算。
#[test]
fn a_condition_that_keeps_timing_out_is_paused() {
    let sneaky = "(function() if me then while true do end end return false end)()";
    let evaluator = LuauConditions::default();
    assert!(
        validate_state_trigger(&when("farm", sneaky), &evaluator).is_ok(),
        "保存时查不出来"
    );
    let mut bench = Bench::new(&[
        ("sneaky", when("farm", sneaky)),
        ("rich", when("farm", "me.gold >= 3000")),
    ]);
    // 直接一批一批地求（不经状态表送帧），数得清是第几次
    let triggers = bench.triggers.clone();
    let armed: Vec<ArmedWhen> = triggers
        .iter()
        .map(|(id, trigger)| ArmedWhen { id, trigger })
        .collect();
    let poor = json!({"me": {"gold": 100, "alive": true}});
    for n in 1..state::MAX_OVERRUNS {
        let fired = bench
            .edges
            .evaluate(&armed, "farm", &poor, &bench.evaluator, u64::from(n));
        assert!(fired.is_empty());
        assert_eq!(bench.edges.paused("sneaky"), None, "第 {n} 次还不停");
    }
    let rich = json!({"me": {"gold": 3100, "alive": true}});
    let fired = bench
        .edges
        .evaluate(&armed, "farm", &rich, &bench.evaluator, 10);
    assert_eq!(fired.len(), 1, "rich 照常");
    assert_eq!(fired[0].automation, "rich");
    let paused = bench.edges.take_paused();
    assert_eq!(paused.len(), 1, "第 5 次停掉");
    assert_eq!(paused[0].0, "sneaky");
    assert!(paused[0].1.contains("连续 5 次"), "{}", paused[0].1);
    assert!(bench.edges.paused("sneaky").is_some());
    assert!(bench.edges.take_paused().is_empty(), "取走了");
    // 停掉以后不再求：rich 照常
    let compiled = bench.evaluator.compiled();
    bench
        .edges
        .evaluate(&armed, "farm", &poor, &bench.evaluator, 11);
    let fired = bench
        .edges
        .evaluate(&armed, "farm", &rich, &bench.evaluator, 12);
    assert_eq!(fired.len(), 1);
    assert_eq!(bench.evaluator.compiled(), compiled);
    assert!(bench.edges.take_paused().is_empty());
    // 再存一次：重新算
    let was = bench.edges.paused("sneaky").map(str::to_string);
    assert!(was.is_some());
    assert_eq!(
        bench
            .edges
            .prime("sneaky", &when("farm", sneaky), false, 7000),
        was,
        "返回停掉的原因（保存结果里提一句）"
    );
    assert_eq!(bench.edges.paused("sneaky"), None);
}

/// 第 3 期审查 6：超时过的排到一批的最后（总时限到了被挤掉的是它，不是别的条件）；被挤掉（`Skipped`）的不算超时。
#[test]
fn conditions_that_timed_out_go_to_the_end_of_the_batch() {
    use kotone_core::state::EvalLimits;
    let spin = "(function() if me then while true do end end return false end)()";
    let mut bench = Bench::new(&[
        ("spin-a", when("farm", spin)),
        ("spin-b", when("farm", &format!("{spin} or false"))),
        ("rich", when("farm", "me.gold >= 3000")),
    ]);
    // 一批只够跑一条超时的：第一批 spin-a 超时、spin-b 和 rich 没轮上
    bench.evaluator = LuauConditions::new(EvalLimits {
        max_time: Duration::from_millis(20),
        batch_time: Duration::from_millis(25),
        max_steps: u64::MAX,
        ..EvalLimits::default()
    });
    bench.gold(0, 3100);
    // 第二批：spin-a 超时过，排到最后；spin-b、rich 先跑
    bench.gold(1, 3200);
    assert!(
        bench.fires.iter().any(|(_, f)| f.automation == "rich"),
        "rich 没被超时过的挤掉：{:?}",
        bench.fires
    );
}

/// 第 3 期审查 3：状态条件触发的 `ask()` 次数：分局的命名空间每局 3 次、清空 / 换局清零；不分局的每小时 3 次；被挡时说清楚。
#[test]
fn asks_are_counted_per_match_or_per_hour() {
    let mut asks = WhenAsks::new();
    for i in 0..3 {
        assert!(asks.take("a", "lol-helper", true, i).is_ok());
    }
    let why = asks.take("a", "lol-helper", true, 10).unwrap_err();
    assert!(why.contains("这一局") && why.contains("3 次"), "{why}");
    assert!(asks.take("b", "lol-helper", true, 10).is_ok(), "各记各的");
    asks.reset("lol-helper");
    assert!(asks.take("a", "lol-helper", true, 11).is_ok(), "换局清零");

    let hour = state::ASK_WINDOW_MS;
    for i in 0..3 {
        assert!(asks.take("a", "kotone", false, i * 1000).is_ok());
    }
    let why = asks.take("a", "kotone", false, 5000).unwrap_err();
    assert!(why.contains("这一小时"), "{why}");
    assert!(asks.take("a", "kotone", false, hour - 1).is_err());
    assert!(
        asks.take("a", "kotone", false, hour + 1).is_ok(),
        "一小时以前的那次不算了"
    );
    asks.reset("kotone");
    assert!(asks.take("a", "kotone", false, hour + 2).is_ok());
}

/// `on.when` 的 `once_per_match`：同一个对局周期内即使条件反复变假再变真也只触发一次；
/// 命名空间清空或换局复位后才能再次触发。
#[test]
fn once_per_match_fires_once_until_reset() {
    let mut trigger = when("farm", "me.gold >= 3000");
    trigger.once_per_match = true;
    let mut bench = Bench::new(&[("rich-once", trigger)]);

    bench.gold(0, 3100);
    assert_eq!(bench.fired(), 1, "首次成立触发");

    // 反复跌破再回到阈值：同一局不再触发
    bench.gold(1, 1000);
    bench.gold(2, 3200);
    bench.gold(3, 500);
    bench.gold(4, 3500);
    assert_eq!(bench.fired(), 1, "同一局内不再重复触发");

    // 换局 / 命名空间复位后恢复触发
    bench.edges.reset("farm");
    bench.gold(5, 3600);
    assert_eq!(bench.fired(), 2, "复位后下一局重新触发");
}

/// `on.when` 的 `cooldown_seconds`：在冷却时间内即使条件变假再变真（且满足 `for_secs`）也不触发；
/// 超过冷却时间且再次出现上升沿时才触发，并且校验拒绝超过 86400 秒的冷却值。
#[test]
fn cooldown_seconds_throttles_retriggers_and_validates_range() {
    let mut bad = when("farm", "me.gold >= 3000");
    bad.cooldown_seconds = 86401;
    assert!(
        validate_state_trigger(&bad, &LuauConditions::default()).is_err(),
        "超过 86400 秒的冷却应被拒绝"
    );

    let mut trigger = when("farm", "me.gold >= 3000");
    trigger.cooldown_seconds = 60;
    let mut bench = Bench::new(&[("rich-cd", trigger)]);

    // t=0s 首次触发
    bench.gold(0, 3100);
    assert_eq!(bench.fired(), 1);

    // t=10s 变假，t=20s 变真（仍在 60s 冷却内）-> 抑制
    bench.gold(10, 1000);
    bench.gold(20, 3200);
    assert_eq!(bench.fired(), 1, "冷却期内再次成立不应触发");

    // t=50s 变假，t=61s 变真（超过 60s 冷却）-> 再次触发
    bench.gold(50, 1000);
    bench.gold(61, 3300);
    assert_eq!(bench.fired(), 2, "冷却结束后新的上升沿应正常触发");
}
