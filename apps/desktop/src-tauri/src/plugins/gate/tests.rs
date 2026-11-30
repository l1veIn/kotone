//! ADR 061 第 3 期“怎么验收”：游戏语音插件的后台调 `Host::say` 在插件关着时被拒；同传页面点“开始”能发起她的一轮，
//! 插件后台自己调 `player_says` 被拒；`synthesize` 在入口回调外被拒。
//!
//! 放行规则只有一份：[`HostGate`]（`DesktopHost` 带着的就是它，两种来历一一对应 `DesktopHost::for_plugin` /
//! `for_call`）。`DesktopHost` 本身要一个真的 `AppHandle`，单元测试里起不来；这里的 [`TestHost`] 只把三个方法转给
//! `HostGate`，不另写规则。

use std::path::PathBuf;
use std::sync::Arc;

use kotone_plugin_api::{BoxFuture, Host, Observation, Plugin};
use serde_json::{json, Map, Value};

use super::*;
use crate::plugins::plugins::registry;

fn plugin(id: &str) -> &'static Arc<dyn Plugin> {
    registry()
        .iter()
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

/// 一份插件宿主：`say` / `synthesize` / `player_says` 先问 [`HostGate`]（和 `DesktopHost` 一样），放行了就记下来。
struct TestHost {
    id: String,
    gate: HostGate,
    settings: kotone_core::settings::Settings,
    clicks: Arc<PageClicks>,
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

    fn with(id: &str, gate: HostGate, clicks: &Arc<PageClicks>) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_string(),
            gate,
            settings: switched(id, true),
            clicks: clicks.clone(),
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
    fn player_says(&self, text: &str) -> Result<(), String> {
        self.gate.player_says(&self.clicks, Instant::now())?;
        self.said.lock().unwrap().push(text.to_string());
        Ok(())
    }
}

/// 游戏语音插件的后台循环（启动时那份宿主，没有调用范围）调 `Host::say`：插件关着时被拒，开着时放行（进说话队列）。
/// 调工具那一次的宿主也一样只看开关。
#[tokio::test]
async fn a_plugin_that_is_off_cannot_make_her_speak() {
    let clicks = Arc::new(PageClicks::default());
    let voice = plugin("game-voice").manifest();
    assert!(!voice.enabled_by_default, "游戏语音默认关");
    let background = HostGate::background(voice);
    let refusal = background
        .say(&kotone_core::settings::Settings::default())
        .expect_err("默认关着：被拒");
    assert!(refusal.contains("游戏语音"), "{refusal}");
    assert!(background.say(&switched("game-voice", false)).is_err());
    assert_eq!(
        background.say(&switched("game-voice", true)),
        Ok(()),
        "开着时照旧能说"
    );
    // 经宿主：开着的后台那份能说
    let host = TestHost::background("game-voice", &clicks);
    assert!(host.say("我去拿龙了").await.is_ok());
    assert_eq!(host.said.lock().unwrap().as_slice(), ["我去拿龙了"]);
    // 默认开的同传，玩家关了也一样；调工具那一次的宿主也只看开关
    let (scope, _end) = CallScope::open("interpreter", "interpreter.show", &Caller::companion());
    let gate = HostGate::for_call(plugin("interpreter").manifest(), scope);
    assert!(gate.say(&switched("interpreter", false)).is_err());
    assert!(gate.say(&switched("interpreter", true)).is_ok());
}

/// 同传页面点“开始”：宿主记下点击，页面调 `interpreter.start` 那一次能替玩家对她说那句话、发起她的一轮。
#[tokio::test]
async fn a_click_on_the_interpreter_page_starts_her_turn() {
    let clicks = Arc::new(PageClicks::default());
    let page = Caller::plugin("interpreter");
    clicks.record("interpreter", Instant::now());
    let (host, end) = TestHost::for_call("interpreter", "interpreter.start", &page, &clicks);
    let result = plugin("interpreter")
        .call(host.clone(), "interpreter.start", &json!({}))
        .await
        .expect("点了开始就能说");
    let said = host.said.lock().unwrap().clone();
    assert_eq!(said.len(), 1);
    assert!(
        said[0].starts_with("帮我盯着队友说的话，当同传"),
        "{said:?}"
    );
    assert_eq!(result.content["said"], said[0].as_str());
    drop(end);

    // 点“停止”同理（又点了一下）
    clicks.record("interpreter", Instant::now());
    let (host, _end) = TestHost::for_call("interpreter", "interpreter.stop", &page, &clicks);
    plugin("interpreter")
        .call(host.clone(), "interpreter.stop", &json!({}))
        .await
        .expect("点了停止就能说");
    assert_eq!(
        host.said.lock().unwrap().as_slice(),
        [kotone_plugin_interpreter::STOP_TEXT]
    );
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

/// 只在“玩家刚在这个插件的页面上点了”的那一次页面调用里：没点、点了超过 3 秒、点的是别的插件、点击已经用过、
/// 不是页面调的（外部 Agent、她、别的插件的页面）、调用已经结束以后，都被拒。
#[tokio::test]
async fn player_says_needs_a_fresh_click_and_the_page_call_it_came_with() {
    let page = Caller::plugin("interpreter");
    let start = |caller: &Caller, clicks: &Arc<PageClicks>| {
        TestHost::for_call("interpreter", "interpreter.start", caller, clicks)
    };
    let now = Instant::now();

    // 没点过
    let clicks = Arc::new(PageClicks::default());
    let (host, _end) = start(&page, &clicks);
    assert!(plugin("interpreter")
        .call(host.clone(), "interpreter.start", &json!({}))
        .await
        .is_err());

    // 点了超过 3 秒
    if let Some(old) = now.checked_sub(CLICK_VALID_FOR + Duration::from_millis(1)) {
        clicks.record("interpreter", old);
        assert!(host.player_says("x").is_err(), "过期的点击不算");
    }
    // 刚好 3 秒以内算
    clicks.record("interpreter", now);
    assert_eq!(
        host.gate.player_says(&clicks, now + CLICK_VALID_FOR),
        Ok(())
    );

    // 点的是别的插件的页面
    clicks.record("music", Instant::now());
    assert!(host.player_says("x").is_err());

    // 一次点击只能用一次
    clicks.record("interpreter", Instant::now());
    assert!(host.player_says("开始").is_ok());
    assert!(host.player_says("再说一句").is_err(), "点击用过了");

    // 不是这个插件自己的页面调的：外部 Agent、她、热键、别的插件的页面
    for caller in [
        Caller::tool_service(),
        Caller::companion(),
        Caller::hotkey(),
        Caller::plugin("music"),
    ] {
        clicks.record("interpreter", Instant::now());
        let (other, _end) = start(&caller, &clicks);
        assert!(other.player_says("开始").is_err(), "{caller:?}");
    }

    // 调用结束以后（插件把这份宿主留给了后台）：拿不到放行
    clicks.record("interpreter", Instant::now());
    let (kept, end) = start(&page, &clicks);
    drop(end);
    assert!(kept.player_says("开始").is_err());
}

/// `synthesize` 只在入口回调里：`voice_chat.say`（这一期当 `game_voice.say` 的方法）被调的那一次放行，不管是谁调的；
/// 插件后台、别的工具、调用结束以后都被拒。
#[tokio::test]
async fn synthesize_only_inside_the_entry_callback() {
    assert_eq!(
        entry_of("game-voice", "voice_chat.say"),
        Some("game_voice.say")
    );
    assert_eq!(entry_of("game-voice", "voice_chat.test"), None);
    assert_eq!(entry_of("lol", "voice_chat.say"), None);
    let clicks = Arc::new(PageClicks::default());
    for caller in [
        Caller::companion(),
        Caller::tool_service(),
        Caller::hotkey(),
        Caller::plugin("game-voice"),
    ] {
        let (host, _end) = TestHost::for_call("game-voice", "voice_chat.say", &caller, &clicks);
        assert!(host.synthesize("我去拿龙了").await.is_ok(), "{caller:?}");
    }
    // 插件后台
    let background = TestHost::background("game-voice", &clicks);
    assert!(background.synthesize("我去拿龙了").await.is_err());
    // 别的工具
    let (test, _end) = TestHost::for_call(
        "game-voice",
        "voice_chat.test",
        &Caller::companion(),
        &clicks,
    );
    assert!(test.synthesize("我去拿龙了").await.is_err());
    // 调用结束以后
    let (kept, end) = TestHost::for_call(
        "game-voice",
        "voice_chat.say",
        &Caller::companion(),
        &clicks,
    );
    drop(end);
    assert!(kept.synthesize("我去拿龙了").await.is_err());
}

/// 登记的入口方法（ADR 061 第 4 期起从方法登记里取）都是真有的内置插件工具。
#[test]
fn entry_methods_are_real_plugin_tools() {
    let methods: Vec<_> = crate::foundation::output::methods::table()
        .all()
        .iter()
        .filter(|m| m.tool.is_some())
        .collect();
    assert!(!methods.is_empty());
    for method in methods {
        let (id, tool) = (method.plugin_id().unwrap(), method.tool.as_deref().unwrap());
        assert!(
            plugin(id).tools().iter().any(|t| t.name == tool),
            "{id} 没有工具 {tool}"
        );
        assert_eq!(entry_of(id, tool), Some(method.entry.as_str()));
    }
}
