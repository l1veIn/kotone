//! 升级时和自动化有关的那几步的测试（ADR 067 第 1 期随代码从 `kotone_core::upgrade` 的测试搬来，测试名和断言不变）：程序里的
//! 函数改名，热键只剩两种（ADR 063 第 2 期，ADR 072 搬迁表的第一版）里生成自动化的那几条。

use super::*;
use crate::library::tools_called;
use kotone_core::hotkey_bindings::{migrate_hotkeys_json, HotkeysConfig};
use kotone_core::hotkey_custom::Action;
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

/// ADR 061 第 2 期 + ADR 072：存下来的程序里的旧函数名改成新名字；注释、字符串、字段、表键、自己定义的同名东西不动。
#[test]
fn saved_programs_are_rewritten_to_the_new_names() {
    for (old, new) in [
        ("toast(\"喝水\")", "danmaku(\"喝水\")"),
        ("push(args.text)", "line(args.text)"),
        (
            "say(args.text, { toast = true })",
            "say(args.text, { danmaku = true })",
        ),
        (
            "if args.to == \"failed\" then
  push(\"出错了\")
else
  toast 'x'
end",
            "if args.to == \"failed\" then
  line(\"出错了\")
else
  danmaku 'x'
end",
        ),
        ("local f = toast f('x')", "local f = danmaku f('x')"),
        ("_G.push('x')", "_G.line('x')"),
        (
            "say(tostring(n) .. \" 秒\", { toast = true }) push(\"push('x') -- toast\")",
            "say(tostring(n) .. \" 秒\", { danmaku = true }) line(\"push('x') -- toast\")",
        ),
        // 程序自己占了新名字（循环变量、local、全局函数、参数）：改成 `_G.新名字`，玩家的同名东西挡不住本体的函数
        (
            "for _, line in ipairs({ 'a', 'b' }) do push(line) end",
            "for _, line in ipairs({ 'a', 'b' }) do _G.line(line) end",
        ),
        (
            "local line = 'x' push(line)",
            "local line = 'x' _G.line(line)",
        ),
        (
            "function line(x) log(x) end push('a')",
            "function line(x) log(x) end _G.line('a')",
        ),
        (
            "local function f(danmaku) toast(danmaku) end f('a')",
            "local function f(danmaku) _G.danmaku(danmaku) end f('a')",
        ),
        ("_G.push('x') local line = 1", "_G.line('x') local line = 1"),
        // 反引号字符串：插值里的是代码，改；字面的字不改
        ("log(`push {push('x')}`)", "log(`push {line('x')}`)"),
    ] {
        assert_eq!(program_source(old).as_deref(), Some(new), "{old}");
    }
    for unchanged in [
        "say(\"toast\")",
        "-- push('x')
say('a')",
        "local t = { toast = 1, push = 2 } say(tostring(t.toast))",
        "t:push(1)",
        "local function push(x) log(x) end push('a')",
        "local toast = 1 say(tostring(toast))",
        "key({ toast = true })",
        "say('x') danmaku('y') line('z')",
        // 玩家自己定义了旧名字（全局赋值、全局函数、参数、循环变量）：那是玩家自己的东西
        "push = function(x) log(x) end push('a')",
        "function toast(x) log(x) end toast('a')",
        "local function f(push) push('a') end f(log)",
        "for _, toast in ipairs({}) do toast() end",
        "log(`push 了 {1}`)",
    ] {
        assert_eq!(program_source(unchanged), None, "{unchanged}");
    }
    // 改写以后再读一遍不再改（不会改两次）
    let once = program_source("toast('a') push('b')").unwrap();
    assert_eq!(program_source(&once), None);
}

/// 第 4 步 3b（ADR 068，审查 1）：程序里调的改了名的工具（游戏语音的 `voice_chat.*`，参数前后一样）照对照表改成新名字（引号照
/// 原样）；和函数改名一起改；字符串、注释、字段、程序自己定义的 `tool` 里的不动；改过一次再读不再改。
#[test]
fn saved_programs_call_the_renamed_tools() {
    for (old, new) in [
        (
            r#"tool("voice_chat.say", { text = args.text })"#,
            r#"tool("game-voice.say", { text = args.text })"#,
        ),
        (
            r#"tool("game_voice.say", { text = args.text })"#,
            r#"tool("game-voice.say", { text = args.text })"#,
        ),
        (
            "tool 'voice_chat.status' tool('voice_chat.default_mic', { use = true })",
            "tool 'game-voice.status' tool('game-voice.default_mic', { use = true })",
        ),
        (
            "push('装') tool(\"voice_chat.install\") tool(\"voice_chat.test\")",
            "line('装') tool(\"game-voice.install\") tool(\"game-voice.test\")",
        ),
        (
            "_G.tool('voice_chat.say', { text = 'gg' })",
            "_G.tool('game-voice.say', { text = 'gg' })",
        ),
        // 第 4 步 4a：网易云的 music 改名 music.player（参数照留）
        (
            "tool('music', { action = 'next' }) tool('music.state')",
            "tool('music.player', { action = 'next' }) tool('music.state')",
        ),
    ] {
        assert_eq!(program_source(old).as_deref(), Some(new), "{old}");
        assert_eq!(program_source(new), None, "改过一次不再改：{new}");
    }
    for unchanged in [
        "say('voice_chat.say')",
        "-- tool('voice_chat.say')\nsay('a')",
        "log(t.tool) say(\"tool('voice_chat.test')\")",
        "local function tool(x) log(x) end tool('voice_chat.say')",
        "tool('game-voice.status') tool('music.player')",
    ] {
        assert_eq!(program_source(unchanged), None, "{unchanged}");
    }
    // 改写出来的程序调的就是新名字
    assert_eq!(
        tools_called(
            &program_source("tool('voice_chat.say', { text = 'a' }) tool('voice_chat.status')")
                .unwrap()
        )
        .unwrap(),
        ["game-voice.say", "game-voice.status"]
    );
}

/// ADR 069 第 4 期（审查 5，保守）：绑了删掉的 `game.*` / `profiles.*` 的热键不删、不变成自动化，原样留在热键表里（连确认）；
/// 不登记、热键页的原因和升级记的那一笔由宿主给（`kotone_core::upgrade::removed_tool_hotkey_notes`、`hotkey_bind::state`）。
#[test]
fn hotkeys_bound_to_removed_tools_stay_as_they_are() {
    let old = table(json!([
        {"key": "F5", "tool": "game.focus", "id": "g1"},
        {"key": "F6", "tool": "profiles.save", "args": {"id": "x"}, "id": "g2", "confirmed": true},
        {"key": "F7", "tool": "nobody.thing", "id": "n1"}
    ]));
    // 宿主的目录里当然也没有它们（这里故意说 Unknown：删掉的工具不看目录）
    assert!(
        two_kinds_of_hotkeys(&old, &|_| ToolInProgram::Unknown, &|_| false, 42).is_none(),
        "什么都不改"
    );
    // 和别的要改的在一起时：它们照样原样在原来的位置
    let mut mixed = old.clone();
    mixed.bindings.push(
        table(json!([{"key": "F8", "page": "ui://kotone/settings/permissions", "id": "p1"}]))
            .bindings[0]
            .clone(),
    );
    let up = two_kinds_of_hotkeys(&mixed, &callable, &|_| false, 42).unwrap();
    assert_eq!(up.bindings[..3], old.bindings[..]);
    assert_eq!(up.automations.len(), 1, "只有打开页面那条变成自动化");
    assert!(
        up.notes.iter().all(|n| !n.contains("这个工具没了")),
        "{:?}",
        up.notes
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
    assert_eq!(automation.created_by, crate::library::CreatedBy::User);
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

/// 自动化库收升级生成的自动化：一条过不了（名字太长、程序调自动化自己的工具……）只跳过那一条、说原因，其余照收；已经有这个
/// id 的算收了、不动；收满 200 个以后的跳过。
#[test]
fn the_library_adopts_upgraded_automations_one_by_one() {
    use crate::library::{AutomationLibrary, MAX_AUTOMATIONS};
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
    automations[2].action = crate::library::AutomationBody::Program(crate::library::ProgramBody {
        source: r#"tool("automation.run", {id = "x"})"#.into(),
    });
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

/// 第 4 步 10b 审查：每一笔在写它的地方就带着哪一类，不再照说法猜。热键升级的几种：变成自动化的照搬；要先点“允许”的、留着但
/// 热键上的确认去掉了的（“照旧能按；确认去掉了”：权限里设成每次问的要玩家去改一下才照旧，算变化）是变化；“启动 / 停止本地语音
/// 识别”去掉了是恢复默认。
#[test]
fn hotkey_upgrade_notes_carry_their_kind() {
    use kotone_core::upgrade::notes::Kind;
    let old = table(json!([
        {"key": "F1", "tool": "settings.update", "args": {"patch": {"language": "en"}}, "id": "t1"},
        {"key": "F3", "tool": "game_chat.send", "args": {"text": "gg"}, "id": "t3", "confirmed": []},
        {"key": "F9", "page": "ui://kotone/settings/permissions", "id": "p1"},
        {"key": "F10", "command": "kotone.speech-toggle"}
    ]));
    let up = two_kinds_of_hotkeys(&old, &callable, &|_| false, 1).unwrap();
    let kind_of = |part: &str| {
        let found: Vec<_> = up.notes.iter().filter(|n| n.contains(part)).collect();
        assert_eq!(found.len(), 1, "“{part}”：{:?}", up.notes);
        found[0].kind
    };
    assert_eq!(
        kind_of("照旧能按；以前在「设置 → 热键」的确认去掉了"),
        Kind::Changed
    );
    assert_eq!(kind_of("要先在「自动化」页点“允许”"), Kind::Changed);
    assert_eq!(
        kind_of("（打开页面 ui://kotone/settings/permissions）变成了一条自动化"),
        Kind::Carried
    );
    assert_eq!(kind_of("“启动 / 停止本地语音识别”的热键"), Kind::Reset);
    assert_eq!(up.notes.len(), 5, "{:?}", up.notes);
}

/// 第 4 步 10c：旧的“调工具”热键用 `settings.update` 写了 0.2.0 不认的设置（挪走的输出项、插件的推送开关）：搬成的自动化程序照原样
/// 生成（不改写），记一笔“别的变化”写明该改成什么；搬不成、留着的热键也记一笔，说去「设置 → 热键」删掉、照着写一条自动化。写新路径的不记。
#[test]
fn tool_hotkeys_writing_stale_settings_get_a_note_and_keep_their_program() {
    use kotone_core::upgrade::notes::Kind;
    let old = table(json!([
        {"key": "F1", "tool": "settings.update", "args": {"patch": {"assistant": {"danmakuFontSize": 24}}}, "id": "t1"},
        {"key": "F2", "tool": "settings.update", "args": {"patch": {"plugins": {"lol": {"pushes": {"x": false}}}, "list": []}}, "id": "t2"},
        {"key": "F3", "tool": "settings.update", "args": {"patch": {"output": {"danmaku": {"fontSize": 24}}}}, "id": "t3"}
    ]));
    let up = two_kinds_of_hotkeys(&old, &callable, &|_| false, 1).unwrap();
    let generated = up.automations.iter().find(|a| a.id == "hotkey-t1").unwrap();
    assert_eq!(
        generated.action.source(),
        r#"tool("settings.update", {patch = {assistant = {danmakuFontSize = 24}}})"#,
        "程序照原样，不改写"
    );
    let stale: Vec<_> = up
        .notes
        .iter()
        .filter(|n| n.contains("0.2.0 不认了"))
        .collect();
    assert_eq!(stale.len(), 2, "{:?}", up.notes);
    assert!(stale.iter().all(|n| n.kind == Kind::Changed));
    assert!(
        stale[0].contains("自动化「热键：调用 settings.update」（热键「F1」搬来的）"),
        "{}",
        stale[0]
    );
    assert!(
        stale[0].contains("assistant.danmakuFontSize 改成 output.danmaku.fontSize"),
        "{}",
        stale[0]
    );
    assert!(stale[0].contains(kotone_core::upgrade::STALE_FIX_IN_AUTOMATION));
    assert!(stale[1].contains("热键「F2」"), "{}", stale[1]);
    assert!(stale[1].contains("plugins.lol.pushes"), "{}", stale[1]);
    assert!(stale[1].contains(kotone_core::upgrade::STALE_FIX_IN_HOTKEY));
    assert!(
        !up.notes
            .iter()
            .any(|n| n.contains("F3") && n.contains("不认了")),
        "新路径不记"
    );
}
