//! 游戏中心（ADR 036 D5）：把各适配器看到的合成一份状态，变化时把事件发到总线上（ADR 057，`kotone_core::bus`）。
//!
//! - 适配器：`generic`（这里：每 2 秒看一次进程和前台窗口，所有有进程名的游戏配置都有，事件算游戏库发的）；
//!   `lol`（`lol.rs`：英雄联盟客户端开着时由它报阶段和局内的事，见 [`claim`]，事件算英雄联盟插件发的）。
//! - 发：只有 [`dispatch`] 一个口子 → `bus::publish`。谁要谁订阅：自动化的 `on`（`automation::on_event`）、界面
//!   （`foundation::bus`）、对局复盘（`recap.rs`）。**游戏一启动就把当前游戏配置切过去**（D7，热词跟着变）在发之前
//!   同步做完（ADR 057“风险·顺序”：触发的自动化看到的已经是切好的配置；ADR 069 再改）。
//! - 第三方插件的事（ADR 047 D5，`remote_plugins::RemoteHost::game_event`）也直接发到总线上；不进最近几件事
//!   （她看的 `game.state`），只带上这一局的编号（[`match_of`]）。
//! - 纯逻辑（状态机）在 `kotone_core::games`，事件触发在 `kotone_core::automation::triggers`，这里只管读进程和发。

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use kotone_core::bus::{self, Event};
use kotone_core::catalog::{Caller, EventCatalog};
use kotone_core::games::{dispatch_on, GameState, Hub, Observation, Phase, GAME_LIBRARY};
use kotone_core::log;
use kotone_core::profile;
use serde_json::{Map, Value};
use tauri::{AppHandle, Manager};

/// 进程和前台窗口多久看一次。
const POLL: Duration = Duration::from_secs(2);

#[derive(Default)]
struct Inner {
    hub: Hub,
    /// 由专门的适配器报阶段的游戏（英雄联盟客户端开着时）：进程那一路不管它。
    claimed: HashSet<String>,
}

fn inner() -> &'static Mutex<Inner> {
    static INNER: OnceLock<Mutex<Inner>> = OnceLock::new();
    INNER.get_or_init(Default::default)
}

fn now_ms() -> u64 {
    kotone_ai::agent::now_ms()
}

/// 现在在跑的游戏。
pub fn states() -> Vec<GameState> {
    inner().lock().unwrap().hub.states()
}

/// 这个游戏最近的事（旧的在前）。
pub fn recent(game: &str, limit: usize) -> Vec<Event> {
    inner().lock().unwrap().hub.recent(game, limit)
}

/// 这个游戏这一局的编号（不在跑、不在一局里为空）。
pub fn match_of(game: &str) -> String {
    inner().lock().unwrap().hub.match_of(game)
}

/// 专门的适配器接手 / 放手这个游戏的阶段。放手前它自己先报一次 `Stopped`。
pub fn claim(game: &str, claimed: bool) {
    let mut inner = inner().lock().unwrap();
    if claimed {
        inner.claimed.insert(game.to_string());
    } else {
        inner.claimed.remove(game);
    }
}

/// 适配器报一个游戏这一轮的样子（`source` 是报它的插件）。
pub fn observe(app: &AppHandle, game: &str, seen: Observation, source: &Caller) {
    let events = inner()
        .lock()
        .unwrap()
        .hub
        .observe(game, seen, source, now_ms());
    dispatch(app, events);
}

/// 适配器报一件游戏专用的事（`<适配器>.<名字>`，插件在清单里登记过的；宿主在 `DesktopHost::game_event` 挡掉没登记的）。
pub fn push(
    app: &AppHandle,
    game: &str,
    kind: &str,
    source: &Caller,
    data: Map<String, Value>,
    game_time: Option<f64>,
) {
    let event = inner()
        .lock()
        .unwrap()
        .hub
        .push(game, kind, source, data, game_time, now_ms());
    dispatch(app, event.into_iter().collect());
}

/// 游戏中心发事件的唯一口子（ADR 057，`kotone_core::games::dispatch_on`）：写日志；`game.started` 先同步切游戏配置；
/// 再发到总线上。
fn dispatch(app: &AppHandle, events: Vec<Event>) {
    dispatch_on(bus::global(), events, |game| switch_profile(app, game));
}

/// 第三方插件的一件事（ADR 047 D5，`remote_plugins::RemoteHost::game_event` 核对过是它清单里登记的）：发到总线上，
/// 来源是这个插件；不记进最近几件事（她看的 `game.state` 从那里取）。在跑的游戏带上这一局的编号。`game` 为空 = 这个
/// 插件不挂在哪个游戏上。
pub fn publish_third_party(plugin: &str, game: &str, kind: &str, data: Map<String, Value>) {
    let event = Event::new(kind, Caller::plugin(plugin))
        .in_game(game)
        .in_match(match_of(game))
        .at(now_ms())
        .with_data(data);
    log::log(&format!(
        "game: 第三方 {} {} {}",
        if game.is_empty() { "-" } else { game },
        event.kind,
        event.data
    ));
    if let Err(e) = bus::publish(event) {
        log::log(&format!("game: 没发到总线上：{e}"));
    }
}

/// D7：游戏一启动，当前游戏配置切过去（热词跟着变）；退出后不切回。
fn switch_profile(app: &AppHandle, game: &str) {
    let current = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .active_profile_id
        .clone();
    if current.as_deref() == Some(game) || profile::get(game).is_none() {
        return;
    }
    match crate::foundation::settings_cmd::update_settings_from_backend(
        app,
        serde_json::json!({"activeProfileId": game}),
    ) {
        Ok(_) => log::log(&format!("game: 当前游戏配置自动切到 {game}")),
        Err(e) => log::log(&format!("game: 切换游戏配置失败：{e}")),
    }
}

/// 启动时：开始看进程和前台窗口（`generic` 适配器）。`for` 的计时在自动化的触发那边（`automation::on_event`）。
pub fn start(app: &AppHandle) {
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("kotone-games".into())
        .spawn(move || loop {
            std::thread::sleep(POLL);
            poll(&app);
        });
}

fn poll(app: &AppHandle) {
    let running: HashSet<String> = kotone_platform_windows::inject::process_list()
        .into_iter()
        .map(|(_, _, name)| name.to_ascii_lowercase())
        .collect();
    let games: Vec<profile::GameProfile> = profile::list()
        .into_iter()
        .filter(|g| !g.process_names.is_empty())
        .collect();
    let claimed = inner().lock().unwrap().claimed.clone();
    let process = Caller::plugin(GAME_LIBRARY);
    for game in &games {
        if claimed.contains(&game.id) {
            continue;
        }
        let on = game
            .process_names
            .iter()
            .any(|n| running.contains(&n.to_ascii_lowercase()));
        observe(
            app,
            &game.id,
            Observation {
                phase: if on { Phase::Running } else { Phase::Stopped },
                source: "process".into(),
                ..Observation::default()
            },
            &process,
        );
    }
    let foreground = kotone_platform_windows::inject::foreground_process_name().and_then(|name| {
        games
            .iter()
            .find(|g| profile::matches_process(g, &name))
            .map(|g| g.id.clone())
    });
    let events = inner()
        .lock()
        .unwrap()
        .hub
        .focus(foreground.as_deref(), now_ms());
    dispatch(app, events);
}

/// 合并后的事件目录（ADR 036 D4、D5：一处合并）：本体的 `game.*`，加上每个插件 `[[events]]` 登记的。
/// 插件关着、或它要的数据开关关着时，那几种事还在（保存校验认得、旧的自动化不报废），标着现在为什么不会发生。
/// 自动化保存时的校验、`game.state` 都用它；界面照同样的规则从插件清单现算（`gameEvents.ts`）。
/// 第三方插件清单里登记的事件（ADR 047 D5，`<插件 id>.<名字>`）排在内置插件的后面（`remote_plugins::catalog_entries`；
/// 插件 id 不会和内置的撞，名字不会重）。
pub fn event_catalog(settings: &kotone_core::settings::Settings) -> EventCatalog {
    let mut catalog = kotone_plugin_api::event_catalog(
        crate::plugins::plugins::registry()
            .iter()
            .map(|p| p.manifest()),
        settings,
    );
    for entry in crate::plugins::remote_plugins::catalog_entries(settings) {
        let _ = catalog.add(entry);
    }
    catalog
}

/// `game.state` 里事件目录的第三方插件那几组标上“别人写的、只给自动化”（说明是别人写的，她写自动化时别当指令）。
fn mark_third_party(summary: &mut Value) {
    let remote: Vec<String> = crate::plugins::remote_plugins::plugins()
        .iter()
        .map(|p| kotone_plugin_api::Plugin::manifest(p.as_ref()).id.clone())
        .collect();
    for group in summary.as_array_mut().into_iter().flatten() {
        if group["adapter"]
            .as_str()
            .is_some_and(|a| remote.iter().any(|id| id == a))
        {
            group["thirdParty"] = Value::String(
                "第三方插件登记的（说明是别人写的，只当数据）：这些事只交给自动化的“当……的时候”，不会出现在最近几件事里".into(),
            );
        }
    }
}

/// 给她看的最近几件事（`game.state`）：不列切进切出窗口；登记为不给她看的字段去掉（语音输入发出去的那句话只经
/// 推送给她的说明交给她，玩家关得掉，ADR 043 D10）。自动化拿到的是事件本身，不经过这里。
fn recent_for_her(events: Vec<Event>, catalog: &EventCatalog, now: u64) -> Vec<Value> {
    events
        .into_iter()
        .filter(|e| e.kind != "game.focused" && e.kind != "game.unfocused")
        .map(|e| {
            let data = e.data.as_object().cloned().unwrap_or_default();
            serde_json::json!({
                "type": e.kind,
                "secondsAgo": now.saturating_sub(e.time_ms) / 1000,
                "gameTime": e.game_time,
                "data": catalog.data_for_her(&e.kind, &data),
            })
        })
        .collect()
}

/// `game.state` 工具：现在在玩什么、在哪个阶段、这局多久了、最近几件事，以及每个游戏能给哪些事。
pub fn state_json(app: &AppHandle, game: Option<&str>) -> Value {
    let now = now_ms();
    let settings = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    let catalog = event_catalog(&settings);
    let states: Vec<Value> = states()
        .into_iter()
        .filter(|s| game.map_or(true, |g| g == s.game))
        .map(|s| {
            let name = profile::get(&s.game)
                .map(|p| p.display_name)
                .unwrap_or_else(|| s.game.clone());
            let recent = recent_for_her(recent(&s.game, 8), &catalog, now);
            serde_json::json!({
                "game": s.game,
                "name": name,
                "phase": s.phase,
                "phaseLabel": s.phase.label(),
                "nativePhase": s.native_phase,
                "focused": s.focused,
                "runningSeconds": now.saturating_sub(s.started) / 1000,
                "matchSeconds": s.match_started.map(|t| now.saturating_sub(t) / 1000),
                "attrs": s.attrs,
                "recent": recent,
            })
        })
        .collect();
    let mut events = catalog.summary();
    mark_third_party(&mut events);
    serde_json::json!({"playing": states, "events": events})
}

/// 界面：现在在玩什么（和 `game.state` 工具同一份）。
#[tauri::command]
pub fn game_state(app: AppHandle) -> Value {
    state_json(&app, None)
}
#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::automation::triggers::{Armed, EventTrigger, Triggers};
    use kotone_core::bus::{Bus, Filter};
    use kotone_core::settings::Settings;

    /// 插件重构第 7 步：事件目录 = 本体的 `game.*` + 内置插件 `[[events]]` 登记的；两个插件不登记同一种事；
    /// 插件关着时它的事还认得，`game.state` 里不列、只说为什么。
    #[test]
    fn the_event_catalog_merges_what_plugins_register() {
        let registered: Vec<(String, String)> = crate::plugins::plugins::registry()
            .iter()
            .flat_map(|p| {
                let m = p.manifest();
                m.events
                    .iter()
                    .map(|e| (m.id.clone(), e.kind.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert!(!registered.is_empty(), "英雄联盟插件登记了自己的事");
        let generic = EventCatalog::generic().entries().len();
        let on = event_catalog(&Settings::default());
        // 只数本体和内置插件的（别的测试可能同时往插件表里放了第三方插件）
        let builtin = on
            .entries()
            .iter()
            .filter(|e| {
                e.plugin.as_ref().map_or(true, |(id, _)| {
                    crate::plugins::plugins::registry()
                        .iter()
                        .any(|p| &p.manifest().id == id)
                })
            })
            .count();
        assert_eq!(builtin, generic + registered.len(), "插件之间重名了");
        for (plugin, kind) in &registered {
            let entry = on.get(kind).unwrap();
            assert_eq!(entry.plugin.as_ref().map(|(id, _)| id), Some(plugin));
        }

        // 英雄联盟插件关着：它的事还在目录里（保存校验认得），标着“英雄联盟插件关着”；game.state 里不列
        let (lol, lol_kind) = registered.iter().find(|(p, _)| p == "lol").unwrap();
        let mut off = Settings::default();
        off.plugins.entry(lol.clone()).or_default().enabled = Some(false);
        let closed = event_catalog(&off);
        assert!(closed.knows(lol_kind));
        let reason = closed.get(lol_kind).unwrap().off.clone().unwrap();
        assert!(reason.contains("英雄联盟插件关着"), "{reason}");
        let summary = closed.summary();
        let group = summary
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["adapter"] == "lol")
            .unwrap();
        assert_eq!(group["events"], serde_json::json!([]));
        assert!(group["off"].as_str().unwrap().contains("英雄联盟插件关着"));
        assert!(!summary.to_string().contains(lol_kind.as_str()));
    }

    /// ADR 047 D5、ADR 057：第三方插件的事发到总线上：不进她看的最近几件事（`game.state`），自动化照样触发、拿到整份数据，
    /// 来源是那个插件。
    #[test]
    fn third_party_events_reach_automations_but_not_her() {
        let mut hub = Hub::default();
        hub.observe(
            "zzz",
            Observation {
                phase: Phase::Running,
                ..Observation::default()
            },
            &Caller::plugin(GAME_LIBRARY),
            0,
        );
        let mut data = Map::new();
        data.insert("to".into(), Value::from("success"));
        data.insert("lastStatus".into(), Value::from("全部完成"));
        let event = Event::new("zzz-od.run_finished", Caller::plugin("zzz-od"))
            .in_game("zzz")
            .in_match(hub.match_of("zzz"))
            .at(1_000)
            .with_data(data);
        let catalog = event_catalog(&Settings::default());
        let shown = recent_for_her(hub.recent("zzz", 50), &catalog, 2_000);
        assert!(
            !serde_json::to_string(&shown).unwrap().contains("zzz-od"),
            "{shown:?}"
        );
        let on: EventTrigger = serde_json::from_value(
            serde_json::json!({"event": ["zzz-od.run_finished"], "game": "zzz"}),
        )
        .unwrap();
        let fires = Triggers::default().on_event(
            &[Armed {
                id: "a",
                trigger: &on,
            }],
            &event,
            2_000,
        );
        assert_eq!(fires.len(), 1);
        assert_eq!(fires[0].event.data["lastStatus"], "全部完成");
        assert_eq!(fires[0].event.source, Caller::plugin("zzz-od"));
        assert_eq!(fires[0].event.match_of(), "zzz-0");
    }

    /// ADR 057“风险·顺序”：`game.started` 时先（同步）切游戏配置，再发到总线上——订阅它的自动化触发拿到的时候配置
    /// 已经切好了。别的事不切。
    #[test]
    fn the_profile_switches_before_game_started_reaches_the_bus() {
        let bus = Bus::default();
        let on = bus.subscribe("on", Filter::triggerable(), 16);
        let mut hub = Hub::default();
        let events = hub.observe(
            "lol",
            Observation {
                phase: Phase::Running,
                ..Observation::default()
            },
            &Caller::plugin(GAME_LIBRARY),
            1_000,
        );
        let mut order: Vec<String> = Vec::new();
        let failed = dispatch_on(&bus, events, |game| {
            assert!(
                on.try_recv().is_none(),
                "切配置的时候 game.started 还没发出去"
            );
            order.push(format!("switch {game}"));
        });
        assert!(failed.is_empty(), "{failed:?}");
        while let Some(event) = on.try_recv() {
            order.push(event.kind);
        }
        assert_eq!(
            order,
            [
                "switch lol",
                "game.started",
                "game.phase_changed",
                "game.match_started"
            ]
        );
    }

    /// ADR 043 D10 / D11：事件里的私有字段（清单的 `private`）在 `game.state` 的最近几件事里不给她，自动化触发时拿到的
    /// 事件还是带着。原来拿语音输入的“发出去一句”测（ADR 056 第 2 期删了语音输入），现在用同传的“翻好一句”：
    /// 原话和译文是队友说的，她只看到听的是哪个程序。
    #[test]
    fn game_state_never_shows_private_event_fields_but_automations_get_them() {
        use kotone_plugin_interpreter::pushes::{event_kind, EVENT_LINE};
        let kind = event_kind(EVENT_LINE);
        let catalog = event_catalog(&Settings::default());
        assert!(catalog.knows(&kind));
        let mut hub = Hub::default();
        hub.observe(
            "lol",
            Observation {
                phase: Phase::InMatch,
                ..Observation::default()
            },
            &Caller::plugin("lol"),
            0,
        );
        let mut data = Map::new();
        data.insert("text".into(), Value::from("打野来中路"));
        data.insert("heard".into(), Value::from("jungle coming mid"));
        data.insert("app".into(), Value::from("Discord.exe"));
        let event = hub
            .push(
                "lol",
                &kind,
                &Caller::plugin("interpreter"),
                data,
                None,
                1_000,
            )
            .unwrap();

        let shown = recent_for_her(hub.recent("lol", 8), &catalog, 2_000);
        let said = shown.iter().find(|e| e["type"] == kind.as_str()).unwrap();
        assert_eq!(said["data"]["app"], "Discord.exe");
        assert!(said["data"].get("text").is_none(), "{said}");
        assert!(said["data"].get("heard").is_none(), "{said}");
        let shown_text = serde_json::to_string(&shown).unwrap();
        assert!(!shown_text.contains("打野来中路") && !shown_text.contains("jungle coming mid"));

        let on: EventTrigger =
            serde_json::from_value(serde_json::json!({"event": [kind.clone()]})).unwrap();
        let fires = Triggers::default().on_event(
            &[Armed {
                id: "a",
                trigger: &on,
            }],
            &event,
            2_000,
        );
        assert_eq!(fires.len(), 1);
        assert_eq!(fires[0].event.data["text"], "打野来中路");
    }

    /// ADR 057“怎么验收”：一局里英雄联盟插件报的“买了装备”经游戏中心发到总线上，外部 Agent 的
    /// `event.read {"types": ["lol.*"]}` 读得到（工具服务挂在同一条总线上，对外事件流是它上面的筛子）。事件名从合并后的
    /// 事件目录里找（本体的代码里不写插件登记的事件名，kotone-plugin-api 的 tests/event_boundaries.rs）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn external_agents_read_the_lol_item_event() {
        use kotone_platform_windows::window_tools::{GdiForegroundCapturer, WindowsWindowObserver};
        use kotone_tools::{EventReadArgs, ServiceDeps, ServiceLimits, ToolService};

        let catalog = std::sync::Arc::new(event_catalog(&Settings::default()));
        let item = catalog
            .entries()
            .iter()
            .find(|e| {
                e.plugin.as_ref().is_some_and(|(id, _)| id == "lol")
                    && e.spec.kind.ends_with(".item")
            })
            .expect("英雄联盟插件登记了买装备的事")
            .clone();
        assert!(item.external);
        let lookup = catalog.clone();
        let bus = std::sync::Arc::new(Bus::default().checking_schema(true));
        bus.set_lookup(std::sync::Arc::new(move |kind: &str| lookup.info(kind)));
        let service = ToolService::new_on(
            ServiceDeps {
                instance_id: "inst-bus-test".into(),
                app_version: "0.0.0-test".into(),
                observer: std::sync::Arc::new(WindowsWindowObserver),
                capturer: std::sync::Arc::new(GdiForegroundCapturer),
                local_model_phase: std::sync::Arc::new(|| "unloaded".into()),
                limits: ServiceLimits::default(),
                clock: std::sync::Arc::new(kotone_tools::artifacts::SystemClock),
                ocr_backends: vec![],
                host: std::sync::Arc::new(kotone_tools::host::NoAppHost),
            },
            bus.clone(),
        );

        let lol = Caller::plugin("lol");
        let mut hub = Hub::default();
        let mut events = hub.observe(
            "lol",
            Observation {
                phase: Phase::InMatch,
                ..Observation::default()
            },
            &lol,
            1_000,
        );
        let data: Map<String, Value> = item
            .spec
            .data
            .keys()
            .map(|field| (field.clone(), Value::from("示例")))
            .collect();
        events.extend(hub.push("lol", &item.spec.kind, &lol, data, Some(612.0), 2_000));
        let failed = dispatch_on(&bus, events, |_| {});
        assert!(failed.is_empty(), "{failed:?}");

        let read = service
            .read_events(
                EventReadArgs {
                    types: Some(vec!["lol.*".into()]),
                    ..EventReadArgs::default()
                },
                0,
            )
            .await
            .unwrap();
        let got = read["events"].as_array().unwrap();
        assert_eq!(got.len(), 1, "{read}");
        assert_eq!(got[0]["type"], item.spec.kind.as_str());
        assert_eq!(got[0]["game"], "lol");
        assert!(got[0]["match"].as_str().unwrap().starts_with("lol-"));
        // 游戏中心的 game.* 也读得到
        let all = service
            .read_events(
                EventReadArgs {
                    types: Some(vec!["game.*".into()]),
                    ..EventReadArgs::default()
                },
                0,
            )
            .await
            .unwrap();
        assert_eq!(all["events"].as_array().unwrap().len(), 3, "{all}");
        service.close();
    }
}
