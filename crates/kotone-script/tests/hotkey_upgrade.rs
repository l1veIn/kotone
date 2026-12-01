//! ADR 063“怎么验收”第 2 条（升级测试）：配置里一条“打开页面”的热键，升级以后变成一条玩家写的自动化，按下（模拟的按下事件，
//! 不发真实按键）就跑它，它调 `ui.open` 打开那一页。
//!
//! 走的是真的：读配置（`settings::load_from`，旧写法照读）→ 升级（`upgrade::two_kinds_of_hotkeys`，宿主启动时调的那一份）→
//! 登记计划（`hotkey_table::registration_plan`）→ 钩子的匹配器（`HookMatcher`）报出这个键 → 热键表里这一条（`find_row`）指向生成的
//! 自动化 → 脚本引擎跑它的程序（这一次带着“这个键”）。宿主只是记下 `tool()` 调了什么。桌面那一段（`hotkey_run::press` →
//! `automation::run_saved_by_hotkey` → 程序里 `tool("ui.open")` 转到 `hotkey_run::open_page_for_player`：窗口拿到前面，照以前玩家
//! 自己按的样子打开）要 `AppHandle`，进手动验收清单。
//!
//! ADR 写的是 `page: "automation"`（「自动化」页）；以前能绑的页面里没有「自动化」页（只有设置的各页和插件的页面，
//! `plugins::hotkey_page`），这里用设置里的「权限」页，打开的路是同一条。

use std::sync::{Arc, Mutex};

use kotone_core::hotkey::{parse_hotkey, HookEvent, HookMatcher, HotkeyMode, KeyAction as Edge};
use kotone_core::hotkey_custom::{find_row, Action};
use kotone_core::hotkey_hold::{Press, ThisKey};
use kotone_core::hotkey_table::{registration_plan, Sources};
use kotone_core::upgrade::ToolInProgram;
use kotone_script::{
    run, Cancel, Card, KeyAction, Limits, MouseAction, Outcome, Pixels, Region, Say, ScriptHost,
    TextLine, ToolReply,
};
use serde_json::json;

/// 记下 `tool()` 调了什么的宿主（程序只调工具）。
#[derive(Default)]
struct Recorder {
    calls: Mutex<Vec<(String, serde_json::Value)>>,
    key: Option<ThisKey>,
}

impl ScriptHost for Recorder {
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
        Err("没有窗口".into())
    }
    fn type_text(&self, _: &str) -> Result<(), String> {
        Err("没有窗口".into())
    }
    fn chat(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Err("没有窗口".into())
    }
    fn brightness(&self, _: Region) -> Result<f64, String> {
        Err("没有窗口".into())
    }
    fn color_at(&self, _: f64, _: f64) -> Result<[u8; 3], String> {
        Err("没有窗口".into())
    }
    fn pixels(&self, _: Region) -> Result<Pixels, String> {
        Err("没有窗口".into())
    }
    fn ocr(&self, _: Region) -> Result<Vec<TextLine>, String> {
        Err("没有窗口".into())
    }
    fn image(&self, _: &str) -> Result<Pixels, String> {
        Err("没有图".into())
    }
    fn mouse(&self, _: MouseAction) -> Result<(), String> {
        Err("没有窗口".into())
    }
    fn say(&self, _: &Say, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn danmaku(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn card(&self, _: &Card) -> Result<(), String> {
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<bool, String> {
        Ok(false)
    }
    fn require_window(&self) -> Result<(), String> {
        Err("没有绑窗口".into())
    }
    fn tool(&self, name: &str, args: &serde_json::Value) -> Result<ToolReply, String> {
        self.calls
            .lock()
            .unwrap()
            .push((name.to_string(), args.clone()));
        Ok(ToolReply::Value(json!({"opened": true, "status": "shown"})))
    }
    fn this_key(&self) -> Option<ThisKey> {
        self.key.clone()
    }
}

#[test]
fn a_page_hotkey_is_upgraded_and_pressing_it_opens_the_page() {
    const PAGE: &str = "ui://kotone/settings/permissions";
    // 0.2.0 以前的配置：呼叫键、停下、一条“打开页面”的热键（玩家起了名字）
    let dir = std::env::temp_dir().join(format!("kotone-063-upgrade-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.json");
    std::fs::write(
        &path,
        serde_json::to_string(&json!({
            "hotkeys": {"bindings": [
                {"key": "Ctrl+Backquote", "command": "kotone.call"},
                {"key": "Ctrl+Shift+F12", "command": "kotone.stop"},
                {"key": "F9", "page": PAGE, "id": "p1", "label": "看权限"}
            ]}
        }))
        .unwrap(),
    )
    .unwrap();
    let mut settings = kotone_core::settings::load_from(&path);
    let _ = std::fs::remove_dir_all(&dir);

    // 升级（宿主启动时那一步）：程序里 `ui.open` 能调
    let upgrade = kotone_script::upgrade::two_kinds_of_hotkeys(
        &settings.hotkeys,
        &|tool| {
            if tool == "ui.open" {
                ToolInProgram::Runs
            } else {
                ToolInProgram::Unknown
            }
        },
        &|_| false,
        1,
    )
    .expect("有要搬的");
    let [automation] = upgrade.automations.as_slice() else {
        panic!("{:?}", upgrade.automations)
    };
    assert_eq!(automation.name, "热键：看权限");
    settings.hotkeys.bindings = upgrade.bindings.clone();
    settings.sync_hotkey_mirrors();

    // 登记：还是 F9、一直管用、不用听，按一下
    let plan = registration_plan(&Sources {
        settings: &settings,
        profiles: &[],
        plugins: &[],
        custom: None,
    });
    let planned = plan.iter().find(|p| p.id == "custom.p1").expect("登记了");
    assert_eq!(
        (planned.combo.as_str(), planned.hold, planned.always),
        ("F9", false, true)
    );
    assert_eq!(planned.when.as_string(), "always");
    assert_eq!(planned.error, None);

    // 模拟按下 F9（钩子的匹配器，不发真实按键）
    let spec = parse_hotkey(&planned.combo).unwrap();
    let mut matcher = HookMatcher::new(parse_hotkey("F12").unwrap(), HotkeyMode::Toggle);
    matcher.set_enabled(false);
    matcher.set_named_spec_mode(&planned.id, Some(spec), HotkeyMode::Toggle);
    let pressed = matcher.on_key(spec.vk, Edge::Down);
    assert!(pressed.swallow);
    let Some(HookEvent::NamedHotkey { id }) = pressed.event else {
        panic!("{:?}", pressed.event)
    };

    // 这一条指向生成的自动化；跑它的程序（这一次带着“这个键”）
    let index = find_row(&settings.hotkeys, &id).unwrap();
    let Some(Action::Automation { id: target, .. }) = settings.hotkeys.bindings[index].action()
    else {
        panic!("{:?}", settings.hotkeys.bindings[index])
    };
    assert_eq!(target, automation.id);
    let host = Arc::new(Recorder {
        key: Some(ThisKey::pressed_now(Press::Tap)),
        ..Default::default()
    });
    let report = run(
        automation.action.source(),
        host.clone(),
        Limits::default(),
        Cancel::default(),
    );
    assert_eq!(report.outcome, Outcome::Finished, "{:?}", report.log);
    assert_eq!(
        *host.calls.lock().unwrap(),
        vec![("ui.open".to_string(), json!({"page": PAGE}))],
        "打开的就是原来那一页"
    );
}

/// ADR 063“按了效果不变”：以前的“调一个工具”热键变成的程序真跑一遍，`tool()` 收到的参数和原来热键上写的一模一样
/// （审查后补：以前只比源码，把跑不起来的源码当了期望）。参数写不进程序原样回来的，根本不生成程序（kotone-core 的
/// `arguments_that_would_not_come_back_unchanged_keep_the_hotkey`）。
#[test]
fn a_tool_hotkey_turned_into_a_program_sends_the_same_arguments() {
    for args in [
        json!({}),
        json!({"text": "集合打龙\n先别 \"上\"", "channel": "team"}),
        json!({"patch": {"language": "en", "weird key": [1, "two", {"k": true}], "n": -42, "f": 0.25}}),
        json!({"end": "关键字当键", "nested": {"deep": [[1, 2], [3]]}, "big": 8_999_999_999_999_999_i64}),
    ] {
        assert!(kotone_core::upgrade::lua_round_trips(&args), "{args}");
        let hotkeys: kotone_core::hotkey_bindings::HotkeysConfig = serde_json::from_value(json!({
            "bindings": [{"key": "F8", "tool": "music", "args": args.clone(), "id": "t"}]
        }))
        .unwrap();
        let upgrade = kotone_script::upgrade::two_kinds_of_hotkeys(
            &hotkeys,
            &|_| ToolInProgram::Runs,
            &|_| false,
            1,
        )
        .expect("变成了自动化");
        let source = upgrade.automations[0].action.source().to_string();
        let host = Arc::new(Recorder::default());
        let report = run(&source, host.clone(), Limits::default(), Cancel::default());
        assert_eq!(
            report.outcome,
            Outcome::Finished,
            "{source}: {:?}",
            report.log
        );
        assert_eq!(
            *host.calls.lock().unwrap(),
            vec![("music".to_string(), args.clone())],
            "{source}"
        );
    }
}
