//! ADR 061 第 3 期、ADR 062 第 2 期的放行：“玩家开的”什么时候标得上；“停下”时入口回调取消、标着“玩家开的”的插件不停。
//!
//! 放行规则只有一份：[`HostGate`]（外壳交给插件的那一份 `plugins::PluginScope` 带着的就是它，两种来历一一对应
//! `PluginScope::background` / `for_call`）。`PluginScope` 本身要一个真的 `AppHandle`，单元测试里起不来；这里直接问
//! `HostGate`，不另写规则。
//!
//! ADR 068 收尾（第 9c 期）删了老宿主的 `Host::say` / `Host::synthesize` / `Host::player_says`（走插件桥的插件说话、合成走桥
//! 自己的门，`kotone-plugin` 的宿主服务；桥不提供 `player_says`），测这几道门的四条跟着删：`a_plugin_that_is_off_cannot_make_her_speak`、
//! `the_plugin_s_own_background_cannot_speak_for_the_player`、`player_says_needs_a_fresh_click_and_the_page_call_it_came_with`、
//! `synthesize_only_inside_the_entry_callback`（连同它的 `table_with_an_old_entry_method`）。新路那边对应的测试：合成只在入口
//! 回调里是 `crates/kotone-plugin/tests/bridge.rs` 的 `synthesis_only_in_the_voice_callback`；插件关着时它带的自动化不跑是
//! `automation/bundled/tests.rs` 的 `third_party_and_switched_off_plugins_do_not_run_their_automations`（插件桥不给插件直接
//! 说一句的路，也不提供 `player_says`）。

use std::sync::Arc;

use kotone_plugin_api::{BoxFuture, Host, Plugin};
use serde_json::{json, Value};

use super::*;
use crate::plugins::plugins::builtins;

/// 内置插件（走插件桥的，包成旧 `Plugin`）。
fn plugin(id: &str) -> &'static Arc<dyn Plugin> {
    builtins()
        .find(|p| p.manifest().id == id)
        .unwrap_or_else(|| panic!("没有内置插件 {id}"))
}

/// 页面调用那一次交给插件的宿主（只认插件 id；“玩家开的”这里不标，标的测试直接问 [`HostGate`]）。
struct TestHost {
    id: String,
}

impl TestHost {
    /// 这个插件自己的页面调工具那一次：走插件桥的插件的页面调用记为玩家（`Caller::Player`），`call_from_page` 补上“是页面”
    /// （`plugins::page_caller`，第 4 步 4a 音乐、6a 同传）。
    fn for_page(id: &str) -> (Arc<Self>, CallEnd) {
        let (_scope, end) = CallScope::open(id, &Caller::Player);
        (Arc::new(Self { id: id.to_string() }), end)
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
    fn spawn(&self, _: BoxFuture<'static, ()>) {}
}

/// 真宿主里的同传（进程内）：页面调用经它调真插件（`builtin::call_on`，`BridgePlugin::call` 走的就是它；`BridgePlugin::call`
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
    crate::plugins::host::builtin::call_on(plugin_host, "同传", tool, json!({}), host.as_ref())
        .await
}

/// 同传页面点“开始”：6a 以前页面调 `interpreter.page.start` 那一次替玩家对她说一句、发起她的一轮；第 4 步 6b 换成首页跑同传自带
/// 的自动化“开始听队友”（`kotone.automation.run`，记为玩家；它 `ask()` 叫她，那一轮能派标“玩家开的”后台的事——
/// `automation/interpreter_tests.rs` 锁着那句话和“玩家开的”，`only_a_fresh_click_on_the_home_page_asks_for_the_player` 锁着
/// 页面跑 → 替玩家说 → 交给她那一段的接线）。这里锁旧路关上了：玩家刚点过，旧按钮也调不到。（以前还查经老宿主没人替玩家
/// 说话：老宿主的 `Host::say` / `player_says` ADR 068 收尾删了，插件没有路能替玩家说话。）
#[tokio::test]
async fn the_old_interpreter_page_buttons_are_gone_and_speak_for_no_one() {
    let (plugin_host, _home) = interpreter_host().await;
    let clicks = Arc::new(PageClicks::default());
    for old in ["interpreter.page.start", "interpreter.page.stop"] {
        clicks.record("interpreter", Instant::now());
        let (host, _end) = TestHost::for_page("interpreter");
        assert!(press(&plugin_host, &host, old).await.is_err(), "{old}");
    }
    // 首页的状态照常读得到（换掉旧按钮的那一个）
    clicks.record("interpreter", Instant::now());
    let (host, _end) = TestHost::for_page("interpreter");
    let home = press(&plugin_host, &host, "interpreter.home")
        .await
        .expect("首页的状态");
    let home = home.structured_content.unwrap_or(home.content);
    assert!(home.get("sessions").is_some(), "{home}");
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
        let (scope, end) = CallScope::open("music", caller);
        (
            HostGate::for_call("music", scope.players_turn(caller, players_words)),
            end,
        )
    };

    // 插件自己的后台：玩家刚点过也标不上
    clicks.record("music", now);
    assert_eq!(
        mark(&HostGate::background("music"), &clicks),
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
    let (scope, _end) = CallScope::open("music", &Caller::Player);
    let bridged_page = HostGate::for_call("music", scope.page_call(true));
    assert_eq!(mark(&bridged_page, &clicks), (true, true));
    assert_eq!(mark(&bridged_page, &none), (false, false), "没点过");
    let (scope, _end) = CallScope::open("music", &Caller::Player);
    let not_page = HostGate::for_call("music", scope.page_call(false));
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
        assert_eq!(plugin(id).manifest().id, id, "是内置插件");
        let (scope, _end) = CallScope::open(id, &page);
        let gate = HostGate::for_call(id, scope);
        assert!(gate.mark_player_started(&marks, "x", &clicks, now).is_err());
        let (scope, _end) = CallScope::open(id, &Caller::companion());
        let gate = HostGate::for_call(id, scope.players_turn(&Caller::companion(), true));
        assert!(gate.mark_player_started(&marks, "x", &clicks, now).is_err());
        assert!(!marks.any(id), "{id}");
    }
}

/// 停下（ADR 062 第 2 期）：标着“玩家开的”的插件（音乐在放）不调它的 `stop` 钩子，别的照调；去掉标记以后照调。
///
/// 第 9c 期改写：以前拿两个实现旧契约 `Plugin::stop` 的替身交给旧插件表那条停法（`stop_all_in`，返回调了几个）；那条停法随旧表
/// 删了，改成真的插件桥宿主里两个进程内的假插件（`host::stop_fakes`），经外壳的停法（`stop_plugin_methods_in`）停，宿主问“玩家
/// 开的”照同一张标记表。断言照旧：标着的不停、别的停一次，去掉标记以后两个都停（宿主发了几个通知 = 以前调了几个钩子）。
#[tokio::test]
async fn the_stop_hook_spares_a_plugin_with_something_the_player_started() {
    use kotone_core::stop::{PlayerStarted, StartedBy};

    let marks = Arc::new(PlayerStarted::default());
    let rig =
        crate::plugins::host::stop_fakes::Stoppables::new(&["music", "game-voice"], marks.clone())
            .await;
    marks
        .mark("music", "playing", StartedBy::PageClick)
        .unwrap();
    let entry_calls = EntryCalls::default();
    let stop = || {
        crate::plugins::plugins::stop_plugin_methods_in(
            &entry_calls,
            Some(&rig.host),
            crate::plugins::plugins::STOP_REASON,
        )
    };
    assert_eq!(rig.host.stop_methods("数一数").notified, 1);
    rig.wait_stopped("game-voice", 1).await;
    assert_eq!(stop(), 0, "没有正在执行的入口回调");
    rig.wait_stopped("game-voice", 2).await;
    assert_eq!(rig.stopped("music"), 0, "玩家开的：不停");
    marks.clear("music", "playing");
    assert_eq!(rig.host.stop_methods("数一数").notified, 2);
    rig.wait_stopped("music", 1).await;
    assert_eq!(rig.stopped("music"), 1, "标记去掉了：照停");
    rig.shutdown().await;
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
