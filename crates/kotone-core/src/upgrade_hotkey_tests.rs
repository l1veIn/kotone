//! 热键只剩两种（ADR 063 第 2 期，ADR 072 搬迁表的第一版）：旧写法的热键升级成什么。

use super::*;
use crate::automation::library::tools_called;
use crate::hotkey_bindings::{migrate_hotkeys_json, Binding, HotkeysConfig, CMD_CALL};
use crate::hotkey_custom::Action;
use crate::hotkey_hold::Press;
use serde_json::json;

fn table(entries: serde_json::Value) -> HotkeysConfig {
    serde_json::from_value(json!({ "bindings": entries })).unwrap()
}

/// `game_chat.send`、`lol.shout`、查询类在程序里调不了；改设置要在「自动化」页允许；`nobody.*` 这一次目录里没有；别的能调。
fn callable(tool: &str) -> ToolInProgram {
    match tool {
        "game_chat.send" | "lol.shout" | "lol.scout" => ToolInProgram::Refused,
        "settings.update" => ToolInProgram::NeedsAllow,
        t if t.starts_with("nobody.") => ToolInProgram::Unknown,
        _ => ToolInProgram::Runs,
    }
}

#[test]
fn old_say_and_run_automation_entries_take_the_new_form() {
    let say = Binding(
        json!({"key": "F6", "say": "集合", "id": "q1", "label": "喊集合", "confirmed": []}),
    );
    assert_eq!(
        custom_hotkey_form(&say).unwrap().0,
        json!({"key": "F6", "command": CMD_CALL, "say": "集合", "id": "q1", "label": "喊集合"})
    );
    let run = Binding(
        json!({"key": "F7", "tool": "automation.run", "args": {"id": "a1", "args": {"n": 2}},
        "id": "r1", "press": "hold", "when": "game", "confirmed": ["records-run"]}),
    );
    let new = custom_hotkey_form(&run).unwrap();
    assert_eq!(
        new.0,
        json!({"key": "F7", "automation": "a1", "args": {"n": 2}, "id": "r1", "press": "hold", "when": "game"})
    );
    assert!(matches!(
        new.action(),
        Some(Action::Automation { id: "a1", .. })
    ));
    assert_eq!(new.press(), Press::Hold);
    // 新写法、命令、调工具、打开页面不归它管
    for other in [
        json!({"key": "F6", "command": CMD_CALL, "say": "集合", "id": "q1"}),
        json!({"key": "F7", "automation": "a1", "id": "r1"}),
        json!({"key": "F8", "command": CMD_CALL}),
        json!({"key": "F9", "tool": "music", "args": {}, "id": "t"}),
        json!({"key": "F10", "page": "ui://kotone/settings/models", "id": "p"}),
    ] {
        assert_eq!(custom_hotkey_form(&Binding(other.clone())), None, "{other}");
    }
    // 命令上的确认去掉
    assert_eq!(
        custom_hotkey_form(&Binding(
            json!({"key": "F8", "command": CMD_CALL, "confirmed": []})
        ))
        .unwrap()
        .0,
        json!({"key": "F8", "command": CMD_CALL})
    );
}

/// 验收（ADR 063“怎么验收”第 2 条的升级部分）：一条“打开页面”的热键升级以后变成一条玩家写的自动化
/// `tool("ui.open", {page = …})`，键、名字、`when` 不变，热键指向它。
#[test]
fn a_page_hotkey_becomes_a_players_automation() {
    let old = table(json!([
        {"key": "Ctrl+Shift+F12", "command": "kotone.stop"},
        {"key": "F9", "page": "ui://kotone/settings/permissions", "id": "p1", "label": "看权限", "when": "game"}
    ]));
    let up = two_kinds_of_hotkeys(&old, &callable, &|_| false, 42).unwrap();
    assert_eq!(up.bindings[0], old.bindings[0], "命令不动");
    assert_eq!(
        up.bindings[1].0,
        json!({"key": "F9", "id": "p1", "label": "看权限", "when": "game", "automation": "hotkey-p1"})
    );
    let [automation] = up.automations.as_slice() else {
        panic!("{:?}", up.automations)
    };
    assert_eq!(automation.id, "hotkey-p1");
    assert_eq!(automation.name, "热键：看权限");
    assert_eq!(
        automation.action.source(),
        r#"tool("ui.open", {page = "ui://kotone/settings/permissions"})"#
    );
    assert_eq!(
        automation.created_by,
        crate::automation::library::CreatedBy::User
    );
    assert!(automation.confirmed.is_empty());
    assert_eq!(
        tools_called(automation.action.source()).unwrap(),
        ["ui.open"]
    );
    assert!(up
        .notes
        .iter()
        .any(|n| n.contains("F9") && n.contains("热键：看权限")));
    // 再启动一次：什么都不做
    let again = HotkeysConfig {
        bindings: up.bindings.clone(),
        ..old.clone()
    };
    assert_eq!(two_kinds_of_hotkeys(&again, &callable, &|_| true, 43), None);
}

/// 调工具的热键：程序里能调的变成 `tool("<工具>", <参数>)` 的自动化；**不继承热键上的确认**（那份确认只对玩家按这个键有效，
/// 挂到保存的自动化上她和外部 Agent 也能不问就跑——审查后改的，待玩家定），要问的记一笔“去「自动化」页点允许”。程序里调不了的
/// 照旧留着能按（确认去掉），记一笔；这一次目录里没有的原样留着（连确认），不记。生成的程序真跑一遍、参数原样回来的测试在
/// kotone-script（`tests/hotkey_upgrade.rs`）。
#[test]
fn tool_hotkeys_become_automations_when_a_program_can_call_them() {
    let old = table(json!([
        {"key": "F1", "tool": "settings.update", "args": {"patch": {"language": "en"}}, "id": "t1", "confirmed": ["writes-settings"]},
        {"key": "F2", "tool": "music", "args": {}, "id": "t2"},
        {"key": "F3", "tool": "game_chat.send", "args": {"text": "gg"}, "id": "t3", "confirmed": []},
        {"key": "F4", "tool": "lol.scout", "id": "t4"},
        {"key": "F5", "tool": "nobody.thing", "args": {"x": 1}, "id": "t5", "confirmed": ["x"]}
    ]));
    let up = two_kinds_of_hotkeys(&old, &callable, &|_| false, 1).unwrap();
    let by_id = |id: &str| up.automations.iter().find(|a| a.id == id).unwrap();
    let settings = by_id("hotkey-t1");
    assert_eq!(
        settings.action.source(),
        r#"tool("settings.update", {patch = {language = "en"}})"#
    );
    assert!(settings.confirmed.is_empty(), "不继承热键上的确认");
    assert!(up
        .notes
        .iter()
        .any(|n| n.contains("热键：调用 settings.update") && n.contains("「自动化」页点“允许”")));
    let music = by_id("hotkey-t2");
    assert_eq!(music.action.source(), r#"tool("music")"#, "空参数不写");
    assert!(music.confirmed.is_empty());
    assert!(
        !up.notes
            .iter()
            .any(|n| n.contains("热键：调用 music") && n.contains("允许")),
        "不用问的不记“去允许”"
    );
    assert_eq!(up.automations.len(), 2);
    assert_eq!(up.bindings[0].0["automation"], "hotkey-t1");
    assert!(up.bindings[0].0.get("confirmed").is_none());
    // 程序里调不了：照旧留着，确认去掉
    assert_eq!(
        up.bindings[2].0,
        json!({"key": "F3", "tool": "game_chat.send", "args": {"text": "gg"}, "id": "t3"})
    );
    assert!(matches!(
        up.bindings[2].action(),
        Some(Action::Tool {
            tool: "game_chat.send",
            ..
        })
    ));
    assert_eq!(up.bindings[3], old.bindings[3]);
    assert!(up
        .notes
        .iter()
        .any(|n| n.contains("F3") && n.contains("game_chat.send")));
    assert!(!up.notes.iter().any(|n| n.contains("F4")), "没变的不记");
    // 这一次目录里没有：原样留着（连确认），不记
    assert_eq!(up.bindings[4], old.bindings[4]);
    assert!(!up.notes.iter().any(|n| n.contains("F5")));
}

/// 参数没法原样写进程序的（空数组、带 null、超过 9e15 的整数、`1.0` 这样的整数小数）：按“程序里调不了”留着（确认去掉），
/// 记一笔。
#[test]
fn arguments_that_would_not_come_back_unchanged_keep_the_hotkey() {
    for args in [
        json!({"list": []}),
        json!({"list": [1, null]}),
        json!({"x": null}),
        json!({"big": 9_007_199_254_740_993_u64}),
        json!({"f": 1.0}),
    ] {
        assert!(!lua_round_trips(&args), "{args}");
        let old = table(
            json!([{"key": "F1", "tool": "music", "args": args.clone(), "id": "t", "confirmed": []}]),
        );
        let up = two_kinds_of_hotkeys(&old, &callable, &|_| false, 1).unwrap();
        assert!(up.automations.is_empty(), "{args}");
        assert_eq!(
            up.bindings[0].0,
            json!({"key": "F1", "tool": "music", "args": args, "id": "t"})
        );
        assert!(up.notes.iter().any(|n| n.contains("参数没法原样写进程序")));
    }
    for args in [
        json!({}),
        json!({"a": "x\"y", "n": 3, "f": 0.5, "list": [1, "two", {"k": true}], "nested": {"deep": [[1]]}}),
        json!({"end": 1, "weird key": -2}),
    ] {
        assert!(lua_round_trips(&args), "{args}");
    }
    assert!(!lua_round_trips(&json!([1])), "顶层要是对象");
}

/// 上一次搬到一半（自动化存了、热键表没存）：不再建一份，热键照样指向它。
#[test]
fn an_automation_left_from_a_half_done_upgrade_is_reused() {
    let old = table(json!([{"key": "F9", "page": "ui://kotone/settings/models", "id": "p1"}]));
    let up = two_kinds_of_hotkeys(&old, &callable, &|id| id == "hotkey-p1", 1).unwrap();
    assert!(up.automations.is_empty());
    assert_eq!(up.bindings[0].0["automation"], "hotkey-p1");
    // 没有 id 的条目按下标起名
    let old = table(json!([{"key": "F9", "page": "ui://kotone/settings/models"}]));
    let up = two_kinds_of_hotkeys(&old, &callable, &|_| false, 1).unwrap();
    assert_eq!(up.automations[0].id, "hotkey-0");
    assert_eq!(up.bindings[0].0["id"], "0");
}

/// “启动 / 停止本地语音识别”的热键（ADR 063 第 2 期删掉）：没有热键表的旧配置也从 `runtimeToggleHotkey` 造出来，升级时丢掉、
/// 记一笔；没设过键的不记。
#[test]
fn the_speech_toggle_hotkey_is_dropped_with_a_note() {
    let mut user = json!({"runtimeToggleHotkey": "F11", "automationStopHotkey": "Ctrl+Shift+F12"});
    migrate_hotkeys_json(&mut user);
    let hotkeys: HotkeysConfig = serde_json::from_value(user["hotkeys"].clone()).unwrap();
    let up = two_kinds_of_hotkeys(&hotkeys, &callable, &|_| false, 1).unwrap();
    assert!(up
        .bindings
        .iter()
        .all(|b| b.command_name() != Some("kotone.speech-toggle")));
    assert!(up
        .bindings
        .iter()
        .any(|b| b.command_name() == Some("kotone.stop")));
    assert!(up
        .notes
        .iter()
        .any(|n| n.contains("F11") && n.contains("托盘")));
    let mut user = json!({"runtimeToggleHotkey": ""});
    migrate_hotkeys_json(&mut user);
    let hotkeys: HotkeysConfig = serde_json::from_value(user["hotkeys"].clone()).unwrap();
    assert_eq!(
        two_kinds_of_hotkeys(&hotkeys, &callable, &|_| false, 1),
        None
    );
}

#[test]
fn lua_literals_round_trip_names_and_escapes() {
    assert_eq!(
        lua_literal(&json!({"end": 1, "a_1": true, "1x": null})),
        r#"{["end"] = 1, a_1 = true}"#
    );
    assert_eq!(lua_literal(&json!("tab\there\u{1}")), r#""tab\there\001""#);
    assert_eq!(
        tool_program("ui.open", Some(&json!({}))),
        r#"tool("ui.open")"#
    );
    assert_eq!(tool_program("ui.open", None), r#"tool("ui.open")"#);
}

/// 自动化库收升级生成的自动化：一条过不了（名字太长、程序调自动化自己的工具……）只跳过那一条、说原因，其余照收；已经有这个
/// id 的算收了、不动；收满 200 个以后的跳过。
#[test]
fn the_library_adopts_upgraded_automations_one_by_one() {
    use crate::automation::library::{AutomationLibrary, MAX_AUTOMATIONS};
    let dir = tempfile::tempdir().unwrap();
    let library = AutomationLibrary::open(dir.path().join("automations.json")).unwrap();
    let old = table(json!([
        {"key": "F1", "page": "ui://kotone/settings/models", "id": "a"},
        {"key": "F2", "tool": "music", "args": {"action": "next"}, "id": "b"},
        {"key": "F3", "page": "ui://kotone/settings/sound", "id": "c"}
    ]));
    let up = two_kinds_of_hotkeys(&old, &callable, &|_| false, 1).unwrap();
    let mut automations = up.automations.clone();
    automations[1].name = "名".repeat(41);
    automations[2].action = crate::automation::library::AutomationBody::Program(
        crate::automation::library::ProgramBody {
            source: r#"tool("automation.run", {id = "x"})"#.into(),
        },
    );
    let (adopted, skipped) = library.adopt_upgraded(automations).unwrap();
    assert_eq!(adopted, ["hotkey-a"]);
    assert_eq!(skipped.len(), 2);
    assert_eq!(skipped[0].0, "hotkey-b");
    assert!(skipped[0].1.contains("名字"));
    assert_eq!(skipped[1].0, "hotkey-c");
    assert!(library.get("hotkey-a").is_some() && library.get("hotkey-b").is_none());
    // 已经有了：算收了，不动
    let (adopted, skipped) = library
        .adopt_upgraded(up.automations[..1].to_vec())
        .unwrap();
    assert_eq!(
        (adopted.as_slice(), skipped.len()),
        (&["hotkey-a".to_string()][..], 0)
    );
    // 原来的样子交给宿主（没收进去的换回原来的）
    assert_eq!(up.originals.len(), 3);
    assert_eq!(
        up.originals[1],
        ("hotkey-b".to_string(), old.bindings[1].clone())
    );
    // 收满 200 个以后的跳过（库里已经有 hotkey-a 一个）
    let many: Vec<_> = (0..MAX_AUTOMATIONS)
        .map(|n| {
            let mut a = up.automations[0].clone();
            a.id = format!("hotkey-n{n}");
            a
        })
        .collect();
    let (adopted, skipped) = library.adopt_upgraded(many).unwrap();
    assert_eq!(adopted.len(), MAX_AUTOMATIONS - 1);
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].1.contains("最多保存"), "{:?}", skipped[0]);
}
