//! 第 4 步 4a（ADR 068）的验收（Rust 这一半）：网易云音乐以前的推送 `login`（登录过期，卡片）成了网易云音乐插件自带的自动化
//! “登录过期提醒”（`plugins/music/automations/login-expired.luau`）。这里照启动时那样装上内置插件和它们自带的自动化、照真的读法
//! 记成实例，事件照插件真的记法造（[`music::login::expired_event`] / [`music::login::logged_in_event`]，事件名照插件的常量，外壳
//! 的代码里不写插件的事件名），真的脚本引擎跑真的程序；卡片是假的（只记下来）。
//!
//! 回放的对照是以前推送的规则（`plugins/music/src/login_push.rs` 的 `one_card_per_expiry_that_turns_into_logged_in`，删了）：
//! 过期了一张卡片（“登录过期”的页面，数据 `{stage: "expired"}`），同一次过期再来还是同一个 key（Kotone 重启以后也是：编号插件
//! 记着）；登好了同一个 key 原地变成 `{stage: "done", nickname}`；没过期时登好了什么都不放；不给她留说明。卡片的页面从外壳里的
//! `ui://kotone/music/login` 换成插件的 `ui://music/cards/login`（旧地址照 `OLD_PAGES` 显示成它）；以前推送只有标题“登录过期”，
//! 卡片输出要一句摘要（悬浮窗、游戏里看到的就是它）。

use std::path::Path;
use std::sync::{Arc, Mutex};

use kotone_core::bus::{Bus, Event};
use kotone_core::catalog::Caller;
use kotone_core::permissions::{PluginAutomations, Table};
use kotone_core::settings::Settings;
use kotone_plugin::host::{HostConfig, NoServices, PluginHost};
use kotone_plugin_music as music;
use kotone_script::library::{Automation, AutomationLibrary};
use kotone_script::triggers::{Armed, Triggers};
use kotone_script::{
    Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::{json, Map, Value};

const T: u64 = 1_800_000_000_000;

fn manifest() -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(music::MANIFEST).unwrap()
}

fn instance(name: &str) -> String {
    format!("{}.{name}", music::ID)
}

/// 照启动时那样装上内置插件（清单 + 进程内，不启动）和它们自带的自动化。
fn host(home: &Path) -> PluginHost {
    let host = PluginHost::with_runtime(
        HostConfig::new(home, "0.2.0-test"),
        Arc::new(NoServices),
        Arc::new(Bus::default()),
        tauri::async_runtime::handle().inner().clone(),
    );
    for (manifest, launch) in crate::plugins::host::builtin::launches() {
        host.add(manifest, launch).unwrap();
    }
    for (id, files) in crate::plugins::host::builtin::automations() {
        host.embed_automations(&id, files).unwrap();
    }
    host
}

/// 权限表里网易云音乐那一行：Kotone 自己带的（第二档默认开）。
fn table() -> Table {
    let mut table = Table::default();
    table.plugin_automations.insert(
        music::ID.into(),
        PluginAutomations {
            name: manifest().name,
            builtin: true,
            declared_tools: super::bundled::declared_tools(&manifest()),
            ..PluginAutomations::default()
        },
    );
    table
}

fn synced(
    library: &AutomationLibrary,
    host: &PluginHost,
    settings: &Settings,
    name: &str,
) -> Automation {
    let events = super::bundled::tests::events(host, settings);
    let bundles = super::bundled::bundles_with(host, settings, &events, &table());
    library.set_bundles(bundles).unwrap();
    library.get(&instance(name)).expect("记成了实例")
}

fn account() -> music::Account {
    music::Account {
        id: "1".into(),
        nickname: "小琴".into(),
        avatar_url: None,
        vip: false,
    }
}

/// 插件发的“登录过期了”（数据照插件真的记法）。
fn expired(at: u64) -> Event {
    Event::new(music::EVENT_LOGIN_EXPIRED, Caller::plugin(music::ID))
        .at(at)
        .with_data(music::login::expired_event(at).as_object().unwrap().clone())
}

/// 插件发的“登好了”（过期以后登好的带那一次的编号）。
fn logged_in(expired_at: Option<u64>, at: u64) -> Event {
    Event::new(music::EVENT_LOGGED_IN, Caller::plugin(music::ID))
        .at(at)
        .with_data(
            music::login::logged_in_event(&account(), expired_at)
                .as_object()
                .unwrap()
                .clone(),
        )
}

fn fires(automation: &Automation, event: &Event) -> bool {
    let armed: Vec<Armed> = automation
        .on
        .iter()
        .filter_map(|trigger| trigger.as_event())
        .map(|trigger| Armed {
            id: &automation.id,
            trigger,
        })
        .collect();
    !Triggers::default().on_event(&armed, event, 1).is_empty()
}

fn program(automation: &Automation) -> String {
    let full = super::automation_json(automation, true);
    full["action"]["source"].as_str().unwrap().to_string()
}

/// 假宿主：卡片只记下来；别的都不做。
#[derive(Default)]
struct CardHost {
    cards: Mutex<Vec<Card>>,
}

impl CardHost {
    /// 这件事触发它的话跑一次（参数 = 实例现在的值 + 事件的全部字段）。
    fn on(self: &Arc<Self>, automation: &Automation, event: &Event) -> bool {
        if !fires(automation, event) || super::instance_runs(automation).is_err() {
            return false;
        }
        let args: Map<String, Value> =
            kotone_script::library::instance_event_args(&automation.params, event).unwrap();
        let report = kotone_script::run_with_args(
            &program(automation),
            &args,
            self.clone() as Arc<dyn ScriptHost>,
            Limits::default(),
            Cancel::default(),
        );
        assert_eq!(report.outcome, Outcome::Finished, "{report:?}");
        true
    }

    fn cards(&self) -> Vec<Card> {
        self.cards.lock().unwrap().clone()
    }
}

impl ScriptHost for CardHost {
    fn now_ms(&self) -> u64 {
        0
    }
    fn sleep(&self, _: u64, cancel: &Cancel) -> bool {
        !cancel.is_cancelled()
    }
    fn game_focused(&self) -> bool {
        false
    }
    fn key(&self, _: KeyAction, _: &str) -> Result<(), String> {
        Err("测试不按键".into())
    }
    fn type_text(&self, _: &str) -> Result<(), String> {
        Err("测试不打字".into())
    }
    fn chat(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Err("不发聊天".into())
    }
    fn brightness(&self, _: Region) -> Result<f64, String> {
        Err("没有屏幕".into())
    }
    fn color_at(&self, _: f64, _: f64) -> Result<[u8; 3], String> {
        Err("没有屏幕".into())
    }
    fn pixels(&self, _: Region) -> Result<Pixels, String> {
        Err("没有屏幕".into())
    }
    fn ocr(&self, _: Region) -> Result<Vec<TextLine>, String> {
        Err("没有屏幕".into())
    }
    fn image(&self, _: &str) -> Result<Pixels, String> {
        Err("没有图片".into())
    }
    fn mouse(&self, _: MouseAction) -> Result<(), String> {
        Err("测试不点鼠标".into())
    }
    fn say(&self, _: &Say, _: bool) -> Result<(), String> {
        Err("不说话".into())
    }
    fn danmaku(&self, _: &str) -> Result<(), String> {
        Err("不弹幕".into())
    }
    fn card(&self, card: &Card) -> Result<(), String> {
        self.cards.lock().unwrap().push(card.clone());
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        Err("不叫她".into())
    }
    fn tool(&self, _: &str, _: &Value) -> Result<ToolReply, String> {
        Err("不调工具".into())
    }
}

/// 验收：和以前的推送同一张卡片——过期了一张（插件的“登录过期”卡片、`{stage: "expired"}`、key 是这一次过期的编号），同一次
/// 过期再来（这一次启动里补发、Kotone 重启以后）还是同一个 key；登好了同一个 key 原地变成 `{stage: "done", nickname}`；
/// 没过期时登好了什么都不放；不给她留说明。实例默认开（以前的推送默认开）。
#[test]
fn the_login_card_is_the_same_as_the_old_push() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &Settings::default(), "login-expired");
    let listed = super::automation_json(&auto, false);
    assert_eq!(listed["instance"]["plugin"], music::ID);
    assert_eq!(
        listed["instance"]["enabled"], true,
        "默认开（和以前的推送一样）"
    );
    assert!(listed["instance"].get("blocked").is_none(), "{listed}");

    let run = Arc::new(CardHost::default());
    // 没过期时登好了：什么都不放（以前推送：logged_in 返回 None）
    assert!(run.on(&auto, &logged_in(None, T)));
    assert!(run.cards().is_empty());

    assert!(run.on(&auto, &expired(T)));
    assert!(run.on(&auto, &expired(T)), "补发、重启以后是同一次过期");
    let [first, again] = run.cards().try_into().unwrap();
    assert_eq!(first, again, "同一次过期同一张");
    assert_eq!(first.key.as_deref(), Some(format!("login:{T}").as_str()));
    let ui = first.ui.as_ref().unwrap();
    assert_eq!(ui.uri, music::LOGIN_CARD);
    assert_eq!(ui.data, json!({"stage": "expired"}));
    assert!(!first.tell_her, "不给她留说明");
    assert!(first.summary.contains("登录过期"), "{}", first.summary);
    assert!(first.summary.chars().count() <= 40);
    // 以前推送的页面（外壳里的 ui://kotone/music/login）照插件给的旧地址显示成这张
    assert_eq!(
        crate::plugins::host::builtin::moved_page("ui://kotone/music/login"),
        Some(music::LOGIN_CARD)
    );

    assert!(run.on(&auto, &logged_in(Some(T), T + 60_000)));
    let done = run.cards().last().cloned().unwrap();
    assert_eq!(done.key, first.key, "原地变成已登录");
    let ui = done.ui.as_ref().unwrap();
    assert_eq!(ui.uri, music::LOGIN_CARD);
    assert_eq!(ui.data, json!({"stage": "done", "nickname": "小琴"}));
    assert!(done.summary.contains("小琴"), "{}", done.summary);
    assert!(!done.tell_her);

    // 下一次过期是新的一张
    assert!(run.on(&auto, &expired(T + 3_600_000)));
    assert_ne!(run.cards().last().unwrap().key, first.key);

    // 同样的几件事再来一遍：同样的卡片
    let replay = Arc::new(CardHost::default());
    for event in [
        logged_in(None, T),
        expired(T),
        expired(T),
        logged_in(Some(T), T + 60_000),
        expired(T + 3_600_000),
    ] {
        replay.on(&auto, &event);
    }
    assert_eq!(replay.cards(), run.cards());
    tauri::async_runtime::block_on(host.shutdown());
}

/// 昵称太长：摘要一行最多 40 个字（第 40 个字换成“…”），卡片里照样是完整的昵称。
#[test]
fn a_long_nickname_is_clipped_in_the_summary_only() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let auto = synced(&library, &host, &Settings::default(), "login-expired");
    let run = Arc::new(CardHost::default());
    let long = "琴".repeat(60);
    let event = Event::new(music::EVENT_LOGGED_IN, Caller::plugin(music::ID))
        .at(T)
        .with_data(
            json!({"nickname": long, "expiredAt": T})
                .as_object()
                .unwrap()
                .clone(),
        );
    assert!(run.on(&auto, &event));
    let card = run.cards().pop().unwrap();
    assert_eq!(card.summary.chars().count(), 40, "{}", card.summary);
    assert!(card.summary.ends_with('…'));
    assert_eq!(card.ui.unwrap().data["nickname"], json!(long));
    tauri::async_runtime::block_on(host.shutdown());
}

/// 验收：实例关掉——不触发、没有卡片；网易云音乐关着——它带的实例标“插件关着”、不跑。
#[test]
fn no_card_when_the_automation_or_the_plugin_is_off() {
    let home = tempfile::tempdir().unwrap();
    let host = host(home.path());
    let library = AutomationLibrary::open(home.path().join("automations.json")).unwrap();
    let run = Arc::new(CardHost::default());
    let mut off = Settings::default();
    off.plugins.entry(music::ID.into()).or_default().enabled = Some(false);
    let plugin_off = synced(&library, &host, &off, "login-expired");
    let listed = super::automation_json(&plugin_off, false);
    assert_eq!(listed["instance"]["blocked"], "pluginOff", "{listed}");
    assert!(!run.on(&plugin_off, &expired(T)));
    assert!(run.cards().is_empty());

    let auto = synced(&library, &host, &Settings::default(), "login-expired");
    let disabled = library.set_instance(&auto.id, Some(false), None).unwrap();
    assert!(!run.on(&disabled, &expired(T)));
    assert!(!run.on(&disabled, &logged_in(Some(T), T + 1)));
    assert!(run.cards().is_empty());
    tauri::async_runtime::block_on(host.shutdown());
}
