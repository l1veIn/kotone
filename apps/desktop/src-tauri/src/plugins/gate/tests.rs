//! ADR 061 第 3 期“怎么验收”：游戏语音插件的后台调 `Host::say` 在插件关着时被拒；插件后台自己调 `player_says` 被拒；
//! `synthesize` 在入口回调外被拒。“同传页面点‘开始’能发起她的一轮”第 4 步 6b 换了做法（ADR 071：首页跑同传自带的自动化“开始听
//! 队友”，`ask()` 交给她，`automation/interpreter_tests.rs`）：`Host::player_says` 没有插件用了，宿主不再放行（谁调都拒）。
//!
//! 放行规则只有一份：[`HostGate`]（`DesktopHost` 带着的就是它，两种来历一一对应 `DesktopHost::for_plugin` /
//! `for_call`）。`DesktopHost` 本身要一个真的 `AppHandle`，单元测试里起不来；这里的 [`TestHost`] 只把三个方法转给
//! `HostGate`，不另写规则。

use std::path::PathBuf;
use std::sync::Arc;

use kotone_plugin_api::{BoxFuture, Host, Observation, Plugin};
use serde_json::{json, Map, Value};

use super::*;
use crate::plugins::plugins::builtins;

/// 内置插件（老表里的和走插件桥的：网易云音乐第 4 步 4a 搬上了桥，这里照样找得到它）。
fn plugin(id: &str) -> &'static Arc<dyn Plugin> {
    builtins()
        .find(|p| p.manifest().id == id)
        .unwrap_or_else(|| panic!("没有内置插件 {id}"))
}

fn switched(id: &str, on: bool) -> kotone_core::settings::Settings {
    let mut settings = kotone_core::settings::Settings::default();
    settings.plugins.insert(
        id.to_string(),
        kotone_core::settings::PluginConfig {
            enabled: Some(on),
            ..Default::default()
        },
    );
    settings
}

/// 一份插件宿主：`say` / `synthesize` 先问 [`HostGate`]（和 `DesktopHost` 一样），放行了就记下来；`player_says` 和 `DesktopHost`
/// 一样不实现（老契约的默认：拒绝，第 4 步 6b）。
struct TestHost {
    id: String,
    gate: HostGate,
    settings: kotone_core::settings::Settings,
    said: Mutex<Vec<String>>,
}

impl TestHost {
    /// 插件自己的后台那一份（`DesktopHost::for_plugin`）。
    fn background(id: &str, clicks: &Arc<PageClicks>) -> Arc<Self> {
        Self::with(id, HostGate::background(plugin(id).manifest()), clicks)
    }

    /// `caller` 调 `tool` 那一次的那一份（`plugins::call` → `DesktopHost::for_call`）；放掉 `CallEnd` 这一次就结束了。
    fn for_call(
        id: &str,
        tool: &str,
        caller: &Caller,
        clicks: &Arc<PageClicks>,
    ) -> (Arc<Self>, CallEnd) {
        let (scope, end) = CallScope::open(id, tool, caller);
        let gate = HostGate::for_call(plugin(id).manifest(), scope);
        (Self::with(id, gate, clicks), end)
    }

    /// [`TestHost::for_call`]，入口方法照 `table` 认。
    fn for_call_in(
        table: &kotone_core::output::method::MethodTable,
        id: &str,
        tool: &str,
        caller: &Caller,
        clicks: &Arc<PageClicks>,
    ) -> (Arc<Self>, CallEnd) {
        let (scope, end) = CallScope::open_in(table, id, tool, caller);
        let gate = HostGate::for_call(plugin(id).manifest(), scope);
        (Self::with(id, gate, clicks), end)
    }

    /// 这个插件自己的页面调 `tool` 那一次：走插件桥的插件的页面调用记为玩家（`Caller::Player`），`call_from_page` 补上“是页面”
    /// （`plugins::page_caller`，第 4 步 4a 音乐、6a 同传）。
    fn for_page(id: &str, tool: &str, clicks: &Arc<PageClicks>) -> (Arc<Self>, CallEnd) {
        let (scope, end) = CallScope::open(id, tool, &Caller::Player);
        let gate = HostGate::for_call(plugin(id).manifest(), scope.page_call(true));
        (Self::with(id, gate, clicks), end)
    }

    /// `clicks`：测试里记点击的那一份（6b 起这份宿主不再用掉点击，`player_says` 一律拒；标“玩家开的”的测试直接问 `HostGate`）。
    fn with(id: &str, gate: HostGate, clicks: &Arc<PageClicks>) -> Arc<Self> {
        let _ = clicks;
        Arc::new(Self {
            id: id.to_string(),
            gate,
            settings: switched(id, true),
            said: Mutex::new(Vec::new()),
        })
    }
}

impl Host for TestHost {
    fn plugin(&self) -> &str {
        &self.id
    }
    fn enabled(&self) -> bool {
        true
    }
    fn source_enabled(&self, _: &str) -> bool {
        true
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn data_dir(&self) -> PathBuf {
        PathBuf::new()
    }
    fn spawn(&self, _: BoxFuture<'static, ()>) {}
    fn process_ids(&self, _: &str) -> Vec<u32> {
        Vec::new()
    }
    fn process_command_line(&self, _: u32) -> Option<String> {
        None
    }
    fn game_observe(&self, _: &str, _: Observation) {}
    fn game_claim(&self, _: &str, _: bool) {}
    fn game_event(&self, _: &str, _: &str, _: &str, _: Map<String, Value>, _: Option<f64>) {}
    fn say(&self, text: &str) -> BoxFuture<'static, Result<(), String>> {
        let result = self.gate.say(&self.settings);
        if result.is_ok() {
            self.said.lock().unwrap().push(text.to_string());
        }
        Box::pin(async move { result })
    }
    fn synthesize(&self, _: &str) -> BoxFuture<'static, Result<(Vec<f32>, u32), String>> {
        let result = self.gate.synthesize().map(|()| (vec![0.0; 16], 16_000));
        Box::pin(async move { result })
    }
}

/// 默认关的插件的后台循环（启动时那份宿主，没有调用范围）调 `Host::say`：插件关着时被拒，开着时放行（进说话队列）。
/// 调工具那一次的宿主也一样只看开关。（第 4 步 3b 以前拿游戏语音插件查；它搬上插件桥以后老插件表里默认关的是原神，断言照旧。
/// 第 4 步 5a 原神也搬上了插件桥，老插件表里没有默认关的了：照旧拿原神包成的老插件的清单（合成的，默认关照旧）查这道闸，断言照旧。）
#[tokio::test]
async fn a_plugin_that_is_off_cannot_make_her_speak() {
    let clicks = Arc::new(PageClicks::default());
    let genshin = plugin("genshin").manifest();
    assert!(!genshin.enabled_by_default, "原神默认关");
    let background = HostGate::background(genshin);
    let refusal = background
        .say(&kotone_core::settings::Settings::default())
        .expect_err("默认关着：被拒");
    assert!(refusal.contains("原神"), "{refusal}");
    assert!(background.say(&switched("genshin", false)).is_err());
    assert_eq!(
        background.say(&switched("genshin", true)),
        Ok(()),
        "开着时照旧能说"
    );
    // 经宿主：开着的后台那份能说
    let host = TestHost::background("genshin", &clicks);
    assert!(host.say("我去拿龙了").await.is_ok());
    assert_eq!(host.said.lock().unwrap().as_slice(), ["我去拿龙了"]);
    // 默认开的同传，玩家关了也一样；调工具那一次的宿主也只看开关
    let (scope, _end) = CallScope::open("interpreter", "interpreter.show", &Caller::companion());
    let gate = HostGate::for_call(plugin("interpreter").manifest(), scope);
    assert!(gate.say(&switched("interpreter", false)).is_err());
    assert!(gate.say(&switched("interpreter", true)).is_ok());
}

/// 真宿主里的同传（进程内）：页面调用经它调真插件（`builtin::call_bridged`，`BridgePlugin::call` 走的就是它；`BridgePlugin::call`
/// 本身要全局的插件桥，单元测试里不起）。
async fn interpreter_host() -> (kotone_plugin::host::PluginHost, tempfile::TempDir) {
    let home = tempfile::tempdir().unwrap();
    struct Svc;
    impl kotone_plugin::host::Services for Svc {}
    let host = kotone_plugin::host::PluginHost::new(
        kotone_plugin::host::HostConfig::new(home.path(), "0.2.0-test"),
        Arc::new(Svc),
        Arc::new(kotone_core::bus::Bus::default()),
    );
    let (manifest, launch) = crate::plugins::host::builtin::launches()
        .into_iter()
        .find(|(m, _)| m.id == "interpreter")
        .unwrap();
    host.add(manifest, launch).unwrap();
    (host, home)
}

/// 页面调同传的一个工具，经真宿主调。
async fn press(
    plugin_host: &kotone_plugin::host::PluginHost,
    host: &Arc<TestHost>,
    tool: &str,
) -> Result<kotone_plugin_api::ToolResult, String> {
    let legacy = crate::plugins::host::builtin::find("interpreter")
        .unwrap()
        .legacy;
    crate::plugins::host::builtin::call_bridged(
        plugin_host,
        legacy.as_ref(),
        "同传",
        tool,
        json!({}),
        host.as_ref(),
    )
    .await
}

/// 同传页面点“开始”：6a 以前页面调 `interpreter.page.start` 那一次替玩家对她说一句、发起她的一轮；第 4 步 6b 换成首页跑同传自带
/// 的自动化“开始听队友”（`kotone.automation.run`，记为玩家；它 `ask()` 叫她，那一轮能派标“玩家开的”后台的事——
/// `automation/interpreter_tests.rs` 锁着那句话和“玩家开的”，`only_a_fresh_click_on_the_home_page_asks_for_the_player` 锁着
/// 页面跑 → 替玩家说 → 交给她那一段的接线）。这里锁旧路关上了：玩家刚点过，旧按钮也调不到、没人替玩家说话。
#[tokio::test]
async fn the_old_interpreter_page_buttons_are_gone_and_speak_for_no_one() {
    let (plugin_host, _home) = interpreter_host().await;
    let clicks = Arc::new(PageClicks::default());
    for old in ["interpreter.page.start", "interpreter.page.stop"] {
        clicks.record("interpreter", Instant::now());
        let (host, _end) = TestHost::for_page("interpreter", old, &clicks);
        assert!(press(&plugin_host, &host, old).await.is_err(), "{old}");
        assert!(host.said.lock().unwrap().is_empty());
    }
    // 首页的状态照常读得到（换掉旧按钮的那一个）
    clicks.record("interpreter", Instant::now());
    let (host, _end) = TestHost::for_page("interpreter", "interpreter.home", &clicks);
    let home = press(&plugin_host, &host, "interpreter.home")
        .await
        .expect("首页的状态");
    let home = home.structured_content.unwrap_or(home.content);
    assert!(home.get("sessions").is_some(), "{home}");
    assert!(host.said.lock().unwrap().is_empty());
}

/// 插件后台自己调 `player_says`（启动时那份宿主，没有调用范围）：被拒，玩家刚点过也一样。
#[test]
fn the_plugin_s_own_background_cannot_speak_for_the_player() {
    let clicks = Arc::new(PageClicks::default());
    clicks.record("interpreter", Instant::now());
    let background = TestHost::background("interpreter", &clicks);
    assert!(background.player_says("帮我盯着队友说的话").is_err());
    assert!(background.said.lock().unwrap().is_empty());
}

/// `Host::player_says` 6a 以前只在“玩家刚在这个插件的页面上点了”的那一次页面调用里放行（没点、点了超过 3 秒、点的是别的插件、
/// 点击已经用过、不是页面调的、调用已经结束以后都被拒）。第 4 步 6b 唯一用它的同传换成首页跑自带的自动化，宿主不再放行：以前被拒
/// 的照旧被拒，以前放行的那一次（刚点过、自己的页面调的）现在也拒（更严）。
#[tokio::test]
async fn player_says_needs_a_fresh_click_and_the_page_call_it_came_with() {
    let now = Instant::now();
    let clicks = Arc::new(PageClicks::default());
    // 没点过
    let (host, _end) = TestHost::for_page("interpreter", "interpreter.home", &clicks);
    assert!(host.player_says("x").is_err());
    // 点了超过 3 秒
    if let Some(old) = now.checked_sub(CLICK_VALID_FOR + Duration::from_millis(1)) {
        clicks.record("interpreter", old);
        assert!(host.player_says("x").is_err(), "过期的点击不算");
    }
    // 点的是别的插件的页面
    clicks.record("music", Instant::now());
    assert!(host.player_says("x").is_err());
    // 刚点过、自己的页面调的：6a 以前放行，现在也拒
    clicks.record("interpreter", Instant::now());
    assert!(host.player_says("开始").is_err());
    assert!(clicks.fresh("interpreter", Instant::now()), "点击没被用掉");
    // 不是这个插件自己的页面调的：外部 Agent、她、热键、别的插件的页面、记为玩家但不是页面调的
    for caller in [
        Caller::tool_service(),
        Caller::companion(),
        Caller::hotkey(),
        Caller::plugin("music"),
        Caller::Player,
    ] {
        clicks.record("interpreter", Instant::now());
        let (other, _end) = TestHost::for_call("interpreter", "interpreter.home", &caller, &clicks);
        assert!(other.player_says("开始").is_err(), "{caller:?}");
    }
    // 调用结束以后
    let (kept, end) = TestHost::for_page("interpreter", "interpreter.home", &clicks);
    drop(end);
    assert!(kept.player_says("开始").is_err());
    assert!(host.said.lock().unwrap().is_empty());
}

/// 老插件表里登记的入口方法的表（第 4 步 3b 以前游戏语音插件的 `voice_chat.say` 就登记在这里）：游戏语音搬上插件桥以后老插件表
/// 里没有登记入口方法的插件了，老宿主这道门照旧要管，测试拿一个老插件表里的插件（音乐）的工具登记成 `game_voice.say` 的方法来查
/// （以前直接用游戏语音插件；断言一条不少）。
fn table_with_an_old_entry_method() -> kotone_core::output::method::MethodTable {
    use kotone_core::output::method::{Method, GAME_VOICE_SAY};
    let mut table = crate::foundation::output::methods::table().clone();
    table
        .register(Method::plugin_tool(GAME_VOICE_SAY, "music", "music.play"))
        .unwrap();
    table
}

/// `synthesize` 只在入口回调里：登记成入口方法的工具被调的那一次放行，不管是谁调的；插件后台、别的工具、调用结束以后都被拒。
#[tokio::test]
async fn synthesize_only_inside_the_entry_callback() {
    let table = table_with_an_old_entry_method();
    assert_eq!(
        table.entry_of_tool("music", "music.play"),
        Some("game_voice.say")
    );
    assert_eq!(table.entry_of_tool("music", "music.pause"), None);
    assert_eq!(table.entry_of_tool("lol", "music.play"), None);
    let clicks = Arc::new(PageClicks::default());
    for caller in [
        Caller::companion(),
        Caller::tool_service(),
        Caller::hotkey(),
        Caller::plugin("music"),
    ] {
        let (host, _end) = TestHost::for_call_in(&table, "music", "music.play", &caller, &clicks);
        assert!(host.synthesize("我去拿龙了").await.is_ok(), "{caller:?}");
    }
    // 插件后台
    let background = TestHost::background("music", &clicks);
    assert!(background.synthesize("我去拿龙了").await.is_err());
    // 别的工具
    let (test, _end) = TestHost::for_call_in(
        &table,
        "music",
        "music.pause",
        &Caller::companion(),
        &clicks,
    );
    assert!(test.synthesize("我去拿龙了").await.is_err());
    // 调用结束以后
    let (kept, end) =
        TestHost::for_call_in(&table, "music", "music.play", &Caller::companion(), &clicks);
    drop(end);
    assert!(kept.synthesize("我去拿龙了").await.is_err());
    // 真的方法登记里老插件表的插件没有入口方法了：音乐的工具不算（游戏语音的方法在插件桥，新宿主管）
    let (real, _end) = TestHost::for_call("music", "music.play", &Caller::companion(), &clicks);
    assert!(real.synthesize("我去拿龙了").await.is_err());
}

/// 登记的入口方法都是真有的工具：老来源那一份里的是老插件表里插件的真工具（第 4 步 3b 起一个都没有了），走插件桥的内置插件
/// 清单里的 `[[methods]]` 是它清单里的真工具（游戏语音的 `game-voice.say`；以前这里断言老来源那一份不空，游戏语音搬走以后
/// 改查插件桥这边不空）。
#[test]
fn entry_methods_are_real_plugin_tools() {
    for method in crate::foundation::output::methods::table()
        .all()
        .iter()
        .filter(|m| m.tool.is_some())
    {
        let (id, tool) = (method.plugin_id().unwrap(), method.tool.as_deref().unwrap());
        assert!(
            plugin(id).tools().iter().any(|t| t.name == tool),
            "{id} 没有工具 {tool}"
        );
        assert_eq!(entry_of(id, tool), Some(method.entry.as_str()));
    }
    let mut bridged = Vec::new();
    for builtin in crate::plugins::host::builtin::BUILTINS {
        let manifest = kotone_plugin::Manifest::from_toml(builtin.manifest).unwrap();
        for method in manifest
            .methods
            .iter()
            .filter_map(|m| m.tool.as_deref().map(|tool| (m.entry, tool.to_string())))
        {
            assert!(
                manifest.tools.iter().any(|t| t.name == method.1),
                "{} 没有工具 {}",
                manifest.id,
                method.1
            );
            bridged.push(method);
        }
    }
    assert!(!bridged.is_empty());
}

/// ADR 062 第 2 期：“玩家开的”只在两种时机里标得上——玩家刚在这个插件自己的页面上点了的那一次页面调用（只看点击、不用掉），和她处理玩家亲口的话的那一轮里调插件工具的那一次。插件自己的后台、没点过的页面、过期的点击、
/// 别的插件的页面、外部 Agent、自动化、热键、后台的事、她不是在处理玩家的话的那一轮、调用结束以后，都标不上。
#[test]
fn only_a_fresh_click_or_the_player_s_own_words_can_mark_player_started() {
    use kotone_core::stop::PlayerStarted;
    let manifest = plugin("music").manifest();
    let marks = PlayerStarted::default();
    let clicks = PageClicks::default();
    let now = Instant::now();
    let mark = |gate: &HostGate, clicks: &PageClicks| {
        let result = gate.mark_player_started(&marks, "playing", clicks, now);
        let marked = marks.any("music");
        marks.clear("music", "playing");
        (result.is_ok(), marked)
    };
    let call = |caller: &Caller, players_words: bool| {
        let (scope, end) = CallScope::open("music", "music.play", caller);
        (
            HostGate::for_call(manifest, scope.players_turn(caller, players_words)),
            end,
        )
    };

    // 插件自己的后台：玩家刚点过也标不上
    clicks.record("music", now);
    assert_eq!(
        mark(&HostGate::background(manifest), &clicks),
        (false, false)
    );

    // 自己的页面、刚点了：标得上，点击还在（不用掉）
    let (page, _end) = call(&Caller::plugin("music"), false);
    assert_eq!(mark(&page, &clicks), (true, true));
    assert!(clicks.fresh("music", now), "看一眼，不用掉");
    // 没点过、点的是别的插件、点击过期
    let none = PageClicks::default();
    assert_eq!(mark(&page, &none), (false, false));
    none.record("interpreter", now);
    assert_eq!(mark(&page, &none), (false, false));
    if let Some(old) = now.checked_sub(CLICK_VALID_FOR + Duration::from_millis(1)) {
        none.record("music", old);
        assert_eq!(mark(&page, &none), (false, false), "过期的点击不算");
    }
    // 别的插件的页面（点了也不算）
    let (other_page, _end) = call(&Caller::plugin("interpreter"), false);
    assert_eq!(mark(&other_page, &clicks), (false, false));
    // 第 4 步 4a：音乐走插件桥以后，它的页面调用记为玩家（`Caller::Player`），`call_from_page` 补上“是页面”：一样只认刚点过的
    let (scope, _end) = CallScope::open("music", "music.play", &Caller::Player);
    let bridged_page = HostGate::for_call(manifest, scope.page_call(true));
    assert_eq!(mark(&bridged_page, &clicks), (true, true));
    assert_eq!(mark(&bridged_page, &none), (false, false), "没点过");
    let (scope, _end) = CallScope::open("music", "music.play", &Caller::Player);
    let not_page = HostGate::for_call(manifest, scope.page_call(false));
    assert_eq!(mark(&not_page, &clicks), (false, false), "不是页面调的");

    // 她处理玩家亲口的话的那一轮：标得上，不要点击
    let (her, _end) = call(&Caller::companion(), true);
    assert_eq!(mark(&her, &none), (true, true));
    // 她不是在处理玩家的话的那一轮（自动化 ask()、后台交回结果）
    let (her_alone, _end) = call(&Caller::companion(), false);
    assert_eq!(mark(&her_alone, &none), (false, false));
    // 别的调用方说自己“在处理玩家的话”也不算
    for caller in [
        Caller::Companion { background: true },
        Caller::tool_service(),
        Caller::hotkey(),
        Caller::automation("a-1", kotone_core::catalog::Author::Player),
        Caller::Player,
    ] {
        let (gate, _end) = call(&caller, true);
        assert_eq!(mark(&gate, &none), (false, false), "{caller:?}");
    }
    // 调用结束以后（插件把这份宿主留给了后台）
    let (kept, end) = call(&Caller::companion(), true);
    drop(end);
    assert_eq!(mark(&kept, &clicks), (false, false));

    // 插件桥按件取消以前只有音乐能标：别的内置插件在自己的页面上刚点了、或者她处理玩家的话时调，都标不上（第 4 步 3b：
    // 游戏语音搬上插件桥，老插件表里换成原神；第 4 步 5a 原神也搬上了桥，这道闸照它包成的老插件的清单查，断言照旧）
    for id in ["interpreter", "genshin", "lol"] {
        clicks.record(id, now);
        let page = Caller::plugin(id);
        let (scope, _end) = CallScope::open(id, "x", &page);
        let gate = HostGate::for_call(plugin(id).manifest(), scope);
        assert!(gate.mark_player_started(&marks, "x", &clicks, now).is_err());
        let (scope, _end) = CallScope::open(id, "x", &Caller::companion());
        let gate = HostGate::for_call(
            plugin(id).manifest(),
            scope.players_turn(&Caller::companion(), true),
        );
        assert!(gate.mark_player_started(&marks, "x", &clicks, now).is_err());
        assert!(!marks.any(id), "{id}");
    }
}

/// 停下（ADR 062 第 2 期）：标着“玩家开的”的插件（音乐在放）不调它的 `stop` 钩子，别的照调；去掉标记以后照调。
#[test]
fn the_stop_hook_spares_a_plugin_with_something_the_player_started() {
    use std::sync::atomic::AtomicUsize;

    use kotone_core::stop::{PlayerStarted, StartedBy};
    use kotone_plugin_api::{Manifest, ToolResult, ToolSpec};

    struct Stoppable {
        manifest: Manifest,
        stopped: AtomicUsize,
    }
    impl Plugin for Stoppable {
        fn manifest(&self) -> &Manifest {
            &self.manifest
        }
        fn tools(&self) -> Vec<ToolSpec> {
            Vec::new()
        }
        fn call<'a>(
            &'a self,
            _: Arc<dyn Host>,
            _: &'a str,
            _: &'a Value,
        ) -> BoxFuture<'a, Result<ToolResult, String>> {
            Box::pin(async { Err("没有工具".to_string()) })
        }
        fn stop(&self) {
            self.stopped.fetch_add(1, Ordering::SeqCst);
        }
    }
    let make = |id: &str| {
        let mut manifest = plugin("music").manifest().clone();
        manifest.id = id.to_string();
        Arc::new(Stoppable {
            manifest,
            stopped: AtomicUsize::new(0),
        })
    };
    let (music, voice) = (make("music"), make("game-voice"));
    let plugins: Vec<Arc<dyn Plugin>> = vec![music.clone(), voice.clone()];
    let marks = PlayerStarted::default();
    marks
        .mark("music", "playing", StartedBy::PageClick)
        .unwrap();
    assert_eq!(crate::plugins::plugins::stop_all_in(&plugins, &marks), 1);
    assert_eq!(music.stopped.load(Ordering::SeqCst), 0, "玩家开的：不停");
    assert_eq!(voice.stopped.load(Ordering::SeqCst), 1);
    marks.clear("music", "playing");
    assert_eq!(crate::plugins::plugins::stop_all_in(&plugins, &marks), 2);
    assert_eq!(music.stopped.load(Ordering::SeqCst), 1, "标记去掉了：照停");
}

/// ADR 062 第 5 件：正在执行的入口回调（例如 `game_voice.say` 的方法）“停下”时取消——回调的 future 被丢掉、调用方拿到
/// “停下了”；做完的不受影响；取消以后新来的照常。
#[tokio::test]
async fn stopping_cancels_entry_callbacks_in_flight() {
    let calls = Arc::new(EntryCalls::default());
    let dropped = Arc::new(AtomicBool::new(false));
    struct Flag(Arc<AtomicBool>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }
    let running = {
        let (calls, dropped) = (calls.clone(), dropped.clone());
        tokio::spawn(async move {
            calls
                .run(async move {
                    let _flag = Flag(dropped);
                    std::future::pending::<Result<(), String>>().await
                })
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        calls.run(async { Ok::<_, String>(7) }).await,
        Ok(7),
        "做完的照常"
    );
    assert_eq!(calls.cancel_all(), 1);
    assert_eq!(running.await.unwrap(), Err(ENTRY_STOPPED.to_string()));
    assert!(dropped.load(Ordering::SeqCst), "回调的 future 被丢掉了");
    assert_eq!(calls.cancel_all(), 0, "做完的、取消的都从名单里拿掉了");
    assert_eq!(
        calls.run(async { Ok::<_, String>(8) }).await,
        Ok(8),
        "之后照常"
    );
}
