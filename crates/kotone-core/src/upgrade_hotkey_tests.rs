//! 热键只剩两种（ADR 063 第 2 期，ADR 072 搬迁表的第一版）：旧写法的热键升级成什么。生成自动化的那几条（`two_kinds_of_hotkeys`）
//! ADR 067 第 1 期随它搬进 `kotone-script`（`kotone_script::upgrade` 的测试），这里留不碰自动化的。

use super::*;
use crate::hotkey_bindings::{Binding, CMD_CALL};
use crate::hotkey_custom::Action;
use crate::hotkey_hold::Press;
use serde_json::json;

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
