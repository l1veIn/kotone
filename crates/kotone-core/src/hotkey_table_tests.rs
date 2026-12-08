//! 热键表的边界（ADR 040 D6）：每一类冲突一条，加上不冲突的、只列用得上的、和设置说明一致。

use super::*;
use crate::assistant::QuickMessage;
use crate::hotkey::{HK_ASSISTANT, HK_AUTOMATION_STOP};
use crate::hotkey_bindings::Binding;
use crate::hotkey_custom::CustomState;
use crate::output::game_chat::ConsoleChat;

/// 发到游戏聊天的方法的按键数据（ADR 063：冲突检查读方法登记；这里照内置游戏的旧配置给）。
fn profiles() -> Vec<GameChatKeys> {
    let mut dota = sample_dota2();
    dota.console_chat = Some(ConsoleChat {
        cfg_dir: "game/dota/cfg".into(),
        trigger_key: "F23".into(),
    });
    GameChatKeys::from_targets(
        &[sample_generic(), sample_lol(), dota, sample_cs2()],
        // 现在在玩的游戏排最前（以前是设置里选中的游戏配置，缺省英雄联盟）
        Some("lol"),
    )
}

fn check_ids(settings: &Settings, key: &str, except: Option<&str>) -> Vec<String> {
    let profiles = profiles();
    let src = Sources {
        settings,
        games: &profiles,
        custom: None,
    };
    check(&src, key, except)
        .conflicts
        .into_iter()
        .map(|c| short_id(&c.id))
        .collect()
}

/// 表里的行 id 是命令的完整名（`kotone.call`）；下面的检查用第 1 期的短 id（`assistant`）写，读起来短。
fn short_id(id: &str) -> String {
    crate::hotkey_bindings::legacy_for(id).map_or_else(|| id.to_string(), |l| l.id.to_string())
}

fn table_of(settings: &Settings) -> HotkeyTable {
    let profiles = profiles();
    let mut table = table(&Sources {
        settings,
        games: &profiles,
        custom: None,
    });
    for row in &mut table.bindings {
        row.id = short_id(&row.id);
        row.conflicts = row.conflicts.iter().map(|c| short_id(c)).collect();
    }
    table
}

fn row<'a>(table: &'a HotkeyTable, id: &str) -> &'a KeyUse {
    table
        .bindings
        .iter()
        .find(|b| b.id == id)
        .unwrap_or_else(|| panic!("{id} 不在表里"))
}

fn quick(hotkey: &str, text: &str) -> QuickMessage {
    QuickMessage {
        id: format!("q-{text}"),
        text: text.into(),
        hotkey: hotkey.into(),
        ..Default::default()
    }
}

#[test]
fn defaults_have_no_conflicts() {
    let settings = Settings::default();
    let table = table_of(&settings);
    for b in &table.bindings {
        assert!(
            b.conflicts.is_empty(),
            "{} ({}) 默认就冲突：{:?}",
            b.id,
            b.key,
            b.conflicts
        );
    }
    // 呼叫键改成没人用的键、或者原样保存：不冲突（不和自己比）
    assert!(check_ids(&settings, "Ctrl+F9", Some(HK_ASSISTANT)).is_empty());
    assert!(check_ids(&settings, settings.call_hotkey(), Some(HK_ASSISTANT)).is_empty());
    // 修饰键不同就不算（CapsLock 和 Shift+CapsLock 是两个键；Ctrl+Enter 不是游戏的 Enter）
    assert_eq!(
        check_ids(&settings, "Shift+CapsLock", Some(HK_AUTOMATION_STOP)),
        Vec::<String>::new()
    );
    assert!(check_ids(&settings, "Ctrl+Enter", Some(HK_ASSISTANT)).is_empty());
    // 认不出的键不算冲突（保存时另外报错）
    assert!(check_ids(&settings, "NotAKey", Some(HK_ASSISTANT)).is_empty());
}

#[test]
fn core_against_core() {
    let settings = Settings {
        automation_stop_hotkey: "Ctrl+Backquote".into(),
        ..Default::default()
    };
    assert_eq!(
        check_ids(&settings, "ctrl + ~", Some(HK_ASSISTANT)),
        vec![HK_AUTOMATION_STOP]
    );
    let table = table_of(&settings);
    assert_eq!(
        row(&table, HK_ASSISTANT).conflicts,
        vec![HK_AUTOMATION_STOP]
    );
    assert_eq!(
        row(&table, HK_AUTOMATION_STOP).conflicts,
        vec![HK_ASSISTANT]
    );
}

/// 第 9c 期以前这里是“本体的键和插件命令的键撞”（插件关着也算）。插件的 `[[commands]]` ADR 068 收尾删了；表里留着的、绑在
/// 以前插件命令上的键（这个版本找不到，原样留着）照旧算冲突：玩家看得到它占着这个键。
#[test]
fn core_against_an_old_plugin_command() {
    let mut settings = Settings::default();
    settings
        .hotkeys
        .bindings
        .push(Binding::command("CapsLock", "test-plugin.talk"));
    let profiles = profiles();
    let src = Sources {
        settings: &settings,
        games: &profiles,
        custom: None,
    };
    let conflicts = check(&src, "CapsLock", Some(HK_ASSISTANT)).conflicts;
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].source, KeySource::Unknown);
    assert!(!conflicts[0].enabled);
}

#[test]
fn against_quick_messages() {
    let mut settings = Settings::default();
    settings.assistant.companion.quick_messages =
        vec![quick("", "不绑键的"), quick("F8", "集合打龙")];
    let (first, second) = ("custom.q-不绑键的", "custom.q-集合打龙");
    assert_eq!(check_ids(&settings, "F8", Some(HK_ASSISTANT)), vec![second]);
    // 第 1、2 期的 id 还认：`quick-message-2` 是快捷指令的第 2 条（改它自己不算冲突）
    assert!(check_ids(&settings, "F8", Some("quick-message-2")).is_empty());
    // 两条快捷指令同一个键：互相冲突
    settings.assistant.companion.quick_messages[0].hotkey = "F8".into();
    let table = table_of(&settings);
    assert_eq!(row(&table, first).conflicts, vec![second]);
    let row2 = row(&table, second);
    assert_eq!(row2.source, KeySource::Custom);
    assert_eq!(row2.action, Some("say"));
    assert_eq!(row2.detail, "集合打龙");
    assert_eq!(row2.label, "快捷指令「集合打龙」");
    assert_eq!(row2.status_id, second);
    // 快捷指令搬进了热键表（第 3 期）
    assert_eq!(row2.field, "hotkeys.bindings");
}

/// 自己加的那一行：名字是玩家起的，没起就用要做的事；运行自动化不用听（识别没跑也登记），跟她说一句要听；
/// 工具、页面这一步还按不了，列成“找不到”、不登记。
#[test]
fn custom_rows_say_what_they_do() {
    let mut settings = Settings::default();
    settings.hotkeys.bindings.extend([
        Binding(serde_json::json!({"key": "F6", "command": "kotone.call", "say": "一句很长很长很长很长很长很长的话呀", "id": "a"})),
        Binding(serde_json::json!({"key": "F7", "automation": "auto-1", "id": "b", "label": "连发"})),
        Binding(serde_json::json!({"key": "F9", "tool": "game_chat.send", "args": {"text": "gg"}, "id": "c"})),
    ]);
    // 直接改了表就照表写回旧字段（不然算“代码直接改了旧字段”，照旧字段对齐）
    settings.sync_hotkey_mirrors();
    let table = table_of(&settings);
    let say = row(&table, "custom.a");
    assert_eq!(say.label, "快捷指令「一句很长很长很长很长很长很长的话…」");
    let auto = row(&table, "custom.b");
    assert_eq!(
        (auto.label.as_str(), auto.action),
        ("连发", Some("automation"))
    );
    assert_eq!(auto.detail, "运行自动化 auto-1");
    let tool = row(&table, "custom.c");
    assert_eq!(
        (tool.label.as_str(), tool.action, tool.source),
        ("调用 game_chat.send", Some("tool"), KeySource::Custom)
    );
    let plan = plan_of(&settings);
    let say = planned(&plan, "custom.a");
    assert_eq!((say.always, say.hint), (false, Some(HintAt::Bubble)));
    let auto = planned(&plan, "custom.b");
    assert_eq!((auto.always, auto.hint), (true, None));
    // 调工具不用听：随应用登记（宿主没说能不能按时当能按，按下时宿主还会再判）
    let tool = planned(&plan, "custom.c");
    assert_eq!((tool.always, tool.error.as_deref()), (true, None));
}

/// 运行自动化、调工具能不能按由宿主算（工具目录、插件开关、权限，ADR 040 D9）：插件关着的不登记也不占键；按不了的不登记，
/// 写原因；权限里设成每次问的热键上没法问（ADR 063 删了绑的时候确认），也按不了、写去哪改；说一句不问宿主。
#[test]
fn custom_rows_follow_what_the_host_says() {
    let mut settings = Settings::default();
    settings.hotkeys.bindings.extend([
        Binding(
            serde_json::json!({"key": "F5", "command": "kotone.call", "say": "一句", "id": "say"}),
        ),
        Binding(serde_json::json!({"key": "F6", "tool": "x.ready", "id": "ready"})),
        Binding(serde_json::json!({"key": "F7", "automation": "x-ask", "id": "ask"})),
        Binding(serde_json::json!({"key": "F8", "tool": "x.denied", "id": "denied"})),
        Binding(serde_json::json!({"key": "F9", "tool": "off.tool", "id": "off"})),
    ]);
    settings.sync_hotkey_mirrors();
    let host = |b: &Binding| match b.id() {
        Some("ask") => CustomState::NeedsConfirm("会修改设置（x.ask）".into()),
        Some("denied") => CustomState::Blocked("用户设置为禁止".into()),
        Some("off") => CustomState::Off,
        Some("say") => panic!("说一句不问宿主"),
        _ => CustomState::Ready,
    };
    let src = Sources {
        settings: &settings,
        games: &[],
        custom: Some(&host),
    };
    let rows = bindings(&src);
    let find = |id: &str| rows.iter().find(|r| r.id == id).unwrap();
    assert_eq!(
        find("custom.ask").blocked.as_deref(),
        Some("会修改设置（x.ask）：热键上没法每次问，去「设置 → 权限」里改成允许")
    );
    assert_eq!(
        find("custom.denied").blocked.as_deref(),
        Some("用户设置为禁止")
    );
    assert!(!find("custom.off").enabled);
    let plan = registration_plan(&src);
    let ids: Vec<&str> = plan.iter().map(|p| p.id.as_str()).collect();
    assert!(!ids.contains(&"custom.off"), "插件关着：不登记也不占键");
    assert!(planned(&plan, "custom.ready").error.is_none());
    assert_eq!(
        planned(&plan, "custom.ask").error.as_deref(),
        Some("会修改设置（x.ask）：热键上没法每次问，去「设置 → 权限」里改成允许")
    );
    assert_eq!(
        planned(&plan, "custom.denied").error.as_deref(),
        Some("用户设置为禁止")
    );
    // 没登记的不占键：后面同一个键的照样拿得到
    settings.hotkeys.bindings.push(Binding(
        serde_json::json!({"key": "F7", "command": "kotone.call", "say": "同一个键", "id": "later"}),
    ));
    settings.sync_hotkey_mirrors();
    let src = Sources {
        settings: &settings,
        games: &[],
        custom: Some(&host),
    };
    assert!(planned(&registration_plan(&src), "custom.later")
        .error
        .is_none());
}

#[test]
fn against_game_chat_keys() {
    let settings = Settings::default();
    // 正在用的游戏配置（英雄联盟）排在最前；英雄联盟的开框和发送都是 Enter，只算一条
    let enter = check_ids(&settings, "Enter", Some(HK_ASSISTANT));
    assert_eq!(
        enter,
        vec![
            "game.lol.open-chat",
            "game.generic.open-chat",
            "game.dota2.open-chat",
            "game.cs2.send"
        ]
    );
    assert_eq!(
        check_ids(&settings, "Shift+Enter", Some(HK_ASSISTANT)),
        vec!["game.lol.channel.all", "game.dota2.channel.all"]
    );
    // CS2 的队伍聊天是 U、所有人是 Y
    assert_eq!(
        check_ids(&settings, "Y", Some(HK_AUTOMATION_STOP)),
        vec!["game.cs2.channel.all"]
    );
    let profiles = profiles();
    let src = Sources {
        settings: &settings,
        games: &profiles,
        custom: None,
    };
    let lol = &check(&src, "Enter", None).conflicts[0];
    assert_eq!(
        (lol.source, lol.game_key),
        (KeySource::Game, Some(GameKey::OpenChat))
    );
    assert_eq!(lol.owner_name.as_deref(), Some("League of Legends"));
    // 游戏的键不进表，但表里的热键撞上它时写着
    let mut bad = Settings::default();
    bad.assistant.hotkey = "Enter".into();
    let table = table_of(&bad);
    assert!(table.bindings.iter().all(|b| b.source != KeySource::Game));
    assert!(row(&table, HK_ASSISTANT)
        .conflicts
        .contains(&"game.lol.open-chat".to_string()));
}

/// ADR 063：冲突检查读方法登记。游戏库经状态表登记的按键方法（每个游戏一个、`*` 记在“通用”名下）查得出冲突，专门插件的
/// 排在游戏库前面；方法登记里没有按键方法时（游戏库没起来、也没有专门插件）没有游戏按键，什么都不冲突。
#[test]
fn game_keys_come_from_the_method_registry() {
    use crate::output::method::{ChatKeys, Method};
    let keys = |open: &str, send: &str| ChatKeys {
        open: open.into(),
        send: send.into(),
        ..ChatKeys::of_target(&sample_generic())
    };
    let methods = vec![
        Method::library_keys("lib", "chat:*", keys("Enter", "Enter")),
        Method::library_keys("lib", "chat:farmsim", keys("T", "Enter")).for_games(&["farmsim"]),
        // 专门插件给 farmsim 的按键排在游戏库前面
        Method::plugin_keys("farm", "keys", keys("Y", "Enter")).for_games(&["farmsim"]),
        Method::library_keys("lib", "chat:minesim", keys("K", "Enter")).for_games(&["minesim"]),
    ];
    let names = |id: &str| (id == "minesim").then(|| "挖矿模拟".to_string());
    let games = GameChatKeys::from_methods(&methods, names, Some("minesim"));
    let ids: Vec<&str> = games.iter().map(|g| g.game.as_str()).collect();
    assert_eq!(ids, ["minesim", "farmsim", crate::known_games::NO_GAME_ID]);
    assert_eq!(games[0].name, "挖矿模拟");
    assert_eq!(games[1].keys.open, "Y", "专门插件的那一份");
    let settings = Settings::default();
    let src = Sources {
        settings: &settings,
        games: &games,
        custom: None,
    };
    let ids = |key: &str| -> Vec<String> {
        check(&src, key, Some(HK_ASSISTANT))
            .conflicts
            .into_iter()
            .map(|c| c.id)
            .collect()
    };
    assert_eq!(ids("K"), ["game.minesim.open-chat"]);
    assert_eq!(ids("Y"), ["game.farmsim.open-chat"]);
    assert!(ids("T").is_empty(), "被专门插件盖住的游戏库按键不算");
    assert_eq!(
        ids("Enter"),
        [
            "game.minesim.send",
            "game.farmsim.send",
            "game.generic.open-chat"
        ]
    );
    // 方法登记里没有按键方法：没有游戏按键
    assert!(GameChatKeys::from_methods(&[], names, None).is_empty());
    let empty = Sources { games: &[], ..src };
    assert!(check(&empty, "Enter", Some(HK_ASSISTANT))
        .conflicts
        .is_empty());
}

#[test]
fn against_the_console_trigger_key() {
    let settings = Settings::default();
    assert_eq!(
        check_ids(&settings, "F23", Some(HK_ASSISTANT)),
        vec!["game.dota2.console"]
    );
    // 没有控制台通道的游戏配置不占 F23（内置的都不带，ADR 032）
    let builtin = GameChatKeys::from_targets(&[sample_lol(), sample_dota2()], None);
    let src = Sources {
        settings: &settings,
        games: &builtin,
        custom: None,
    };
    assert!(check(&src, "F23", Some(HK_ASSISTANT)).conflicts.is_empty());
}

#[test]
fn against_escape() {
    let settings = Settings::default();
    assert_eq!(
        check_ids(&settings, "Escape", Some(HK_ASSISTANT)),
        vec![KEY_ESCAPE]
    );
    assert_eq!(
        check_ids(&settings, "Esc", Some(HK_ASSISTANT)),
        vec![KEY_ESCAPE]
    );
    // Esc 不看修饰键：录音时按 Shift+Esc 一样会取消
    assert_eq!(
        check_ids(&settings, "Shift+Esc", Some(HK_AUTOMATION_STOP)),
        vec![KEY_ESCAPE]
    );
    // （以前用“启动 / 停止本地语音识别”的键举例，ADR 063 第 2 期删了它，换成停下热键）
    let bad = Settings {
        automation_stop_hotkey: "Ctrl+Escape".into(),
        ..Default::default()
    };
    let table = table_of(&bad);
    assert_eq!(row(&table, HK_AUTOMATION_STOP).conflicts, vec![KEY_ESCAPE]);
    assert_eq!(row(&table, KEY_ESCAPE).conflicts, vec![HK_AUTOMATION_STOP]);
    assert_eq!(row(&table, KEY_ESCAPE).source, KeySource::Fixed);
    assert!(
        row(&table, KEY_ESCAPE).page.is_empty(),
        "Esc 不能改，没有“去改”"
    );
}

#[test]
fn lists_every_hotkey_with_its_source_in_page_order() {
    let mut settings = Settings::default();
    // （第 9c 期以前本体后面是测试插件的 5 个命令，插件的 `[[commands]]` 删了；没设的键改用停下热键举例）
    settings.set_binding(crate::hotkey_bindings::CMD_STOP, "");
    settings.sync_hotkey_mirrors();
    settings.assistant.companion.quick_messages = vec![quick("F8", "集合")];
    let table = table_of(&settings);
    let ids: Vec<&str> = table.bindings.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            HK_ASSISTANT,
            HK_AUTOMATION_STOP,
            KEY_ESCAPE,
            "custom.q-集合",
        ]
    );
    let sources: Vec<KeySource> = table.bindings.iter().map(|b| b.source).collect();
    use KeySource::*;
    assert_eq!(sources, vec![Core, Core, Fixed, Custom]);
    // 没设的键也列出来（玩家看得到还能设什么）；规范写法和录键得到的一样
    assert_eq!(row(&table, HK_AUTOMATION_STOP).key, "");
    assert_eq!(row(&table, HK_AUTOMATION_STOP).combo, "");
    assert_eq!(row(&table, HK_ASSISTANT).combo, "Ctrl+Backquote");
}

#[test]
fn the_call_key_lives_in_assistant_hotkey() {
    // 呼叫键在 assistant.hotkey（提醒助手和它的热键退掉了，ADR 052）
    let mut settings = Settings::default();
    settings.assistant.hotkey = "Alt+F9".into();
    let table = table_of(&settings);
    assert_eq!(row(&table, HK_ASSISTANT).field, "assistant.hotkey");
    assert_eq!(row(&table, HK_ASSISTANT).key, "Alt+F9");
}

/// 表里写的字段和“在哪改”和设置说明（她和外部 Agent 读的那张）一致：改了一边忘了另一边就失败。
#[test]
fn fields_and_pages_match_the_settings_guide() {
    let mut settings = Settings::default();
    settings.assistant.companion.quick_messages = vec![quick("F8", "集合")];
    let rows = table_of(&settings).bindings;
    for row in rows.iter().filter(|r| r.source != KeySource::Fixed) {
        let field = crate::config::foundation::field_for(&row.field)
            .unwrap_or_else(|| panic!("{} 的字段 {} 不在设置说明里", row.id, row.field));
        let options: Vec<&str> = field.page.split("，或").map(str::trim).collect();
        assert!(
            options.contains(&row.page.as_str()),
            "{}：表里写 {}，设置说明写 {}",
            row.id,
            row.page,
            field.page
        );
    }
}

#[test]
fn warnings_still_flag_common_game_keys() {
    let settings = Settings::default();
    let profiles = profiles();
    let src = Sources {
        settings: &settings,
        games: &profiles,
        custom: None,
    };
    assert_eq!(check(&src, "F1", Some(HK_ASSISTANT)).warnings.len(), 1);
    assert!(check(&src, "Ctrl+F9", Some(HK_ASSISTANT))
        .warnings
        .is_empty());
}

fn plan_of(settings: &Settings) -> Vec<Planned> {
    registration_plan(&Sources {
        settings,
        games: &[],
        custom: None,
    })
}

fn planned<'a>(plan: &'a [Planned], id: &str) -> &'a Planned {
    plan.iter()
        .find(|p| p.id == id)
        .unwrap_or_else(|| panic!("{id} 不在登记计划里"))
}

#[test]
fn the_plan_follows_the_table_order_and_says_when_each_key_registers() {
    let mut settings = Settings::default();
    settings
        .hotkeys
        .bindings
        .push(crate::hotkey_custom::binding_of(&quick("F8", "集合打龙")));
    settings
        .hotkeys
        .bindings
        .push(crate::hotkey_custom::binding_of(&quick("", "不绑键的")));
    settings.sync_hotkey_mirrors();
    let plan = plan_of(&settings);
    let ids: Vec<&str> = plan.iter().map(|p| p.id.as_str()).collect();
    // 没绑的不登记（第 9c 期以前举的是测试插件没绑的命令，插件的 `[[commands]]` 删了，换成没绑键的快捷指令）
    assert_eq!(
        ids,
        vec![HK_ASSISTANT, HK_AUTOMATION_STOP, "custom.q-集合打龙"]
    );
    assert!(plan.iter().all(|p| p.error.is_none()));
    // 停下一直登记；呼叫、快捷指令要听（识别没跑时只看不吞、气泡提示）
    let stop = planned(&plan, HK_AUTOMATION_STOP);
    assert!(stop.always && stop.hint.is_none());
    let call = planned(&plan, HK_ASSISTANT);
    assert_eq!((call.always, call.hint), (false, Some(HintAt::Bubble)));
    assert_eq!(
        call.command.as_deref(),
        Some(crate::hotkey_bindings::CMD_CALL)
    );
    assert_eq!(
        planned(&plan, "custom.q-集合打龙").hint,
        Some(HintAt::Bubble)
    );
}

#[test]
fn the_first_one_keeps_a_shared_key_and_esc_is_never_taken() {
    let mut settings = Settings {
        automation_stop_hotkey: "Ctrl+Backquote".into(),
        ..Default::default()
    };
    // （第 9c 期以前先拿到 CapsLock 的是测试插件的按住命令，插件的 `[[commands]]` 删了，换成排在前面的一条快捷指令）
    settings.assistant.companion.quick_messages =
        vec![quick("CapsLock", "先来的"), quick("CapsLock", "集合")];
    // 撞 Esc 的（以前用“启动 / 停止本地语音识别”的键举例，ADR 063 第 2 期删了它，换成一条以前加的调工具）
    settings.hotkeys.bindings.push(Binding(
        serde_json::json!({"key": "Ctrl+Escape", "tool": "x.y", "id": "esc"}),
    ));
    let plan = plan_of(&settings);
    assert!(
        planned(&plan, HK_ASSISTANT).error.is_none(),
        "表里靠前的先拿到"
    );
    assert_eq!(
        planned(&plan, HK_AUTOMATION_STOP).error.as_deref(),
        Some("和「呼叫键」用的是同一个键，没生效")
    );
    assert_eq!(
        planned(&plan, "custom.esc").error.as_deref(),
        Some(ESC_REASON)
    );
    assert!(planned(&plan, "custom.q-先来的").error.is_none());
    assert_eq!(
        planned(&plan, "custom.q-集合").error.as_deref(),
        Some("和「快捷指令「先来的」」用的是同一个键，没生效")
    );
    // 和游戏聊天键一样的照旧登记（表里标红；写入时才拦）
    let mut enter = Settings::default();
    enter.set_binding(crate::hotkey_bindings::CMD_STOP, "Enter");
    assert!(planned(&plan_of(&enter), HK_AUTOMATION_STOP)
        .error
        .is_none());
}

/// 这个版本找不到的命令（第 9c 期以前这里还查“插件关着：插件的键不登记”，插件的 `[[commands]]` ADR 068 收尾删了，那一半
/// 跟着删）：不登记、写原因，表里列成“找不到”、条目原样留着。以前插件登记的命令（英雄联盟的 `lol.shout-*`）也照这样：
/// 能搬的升级时已经搬成运行自动化（`plugins/lol.rs` 的 `move_shout_hotkeys`），没搬走的就是这里的“找不到”。
#[test]
fn unknown_commands_in_the_plan() {
    let mut settings = Settings::default();
    settings
        .hotkeys
        .bindings
        .push(Binding::command("F7", "someone.new-thing"));
    settings
        .hotkeys
        .bindings
        .push(Binding::command("F5", "test-plugin.talk"));
    settings.hotkeys.bindings.push(Binding(
        serde_json::json!({"key": "F6", "tool": "lol.tier"}),
    ));
    let plan = registration_plan(&Sources {
        settings: &settings,
        games: &[],
        custom: None,
    });
    let unknown: Vec<&Planned> = plan
        .iter()
        .filter(|p| p.id.starts_with("binding."))
        .collect();
    assert_eq!(unknown.len(), 2);
    assert!(unknown
        .iter()
        .all(|p| p.error.as_deref() == Some(UNKNOWN_COMMAND)));
    // 以前加的调工具是自己加的（第 3 期）：还没补 id 的行 id 是 `custom.#<下标>`（以前这里举的是“打开页面”，ADR 063 第 2 期删了）
    assert!(plan
        .iter()
        .any(|p| p.id.starts_with("custom.#") && p.combo == "F6"));
    // 表里也列出来（标“找不到”），条目原样留着
    let table = table_of(&settings);
    for name in ["someone.new-thing", "test-plugin.talk"] {
        assert!(table
            .bindings
            .iter()
            .any(|b| b.source == KeySource::Unknown && b.label == name && !b.enabled));
    }
}

fn sources<'a>(settings: &'a Settings, games: &'a [GameChatKeys]) -> Sources<'a> {
    Sources {
        settings,
        games,
        custom: None,
    }
}

#[test]
fn saving_a_new_conflict_is_refused_with_what_to_do_next() {
    let profiles = profiles();
    let before = Settings::default();
    let changed = |change: &dyn Fn(&mut Settings)| {
        let mut after = before.clone();
        change(&mut after);
        after.reconcile_hotkeys(&before);
        new_conflict_error(&sources(&before, &profiles), &sources(&after, &profiles))
    };
    // 和别的热键撞（第 9c 期以前撞的是测试插件的按住命令，插件的 `[[commands]]` 删了，换成呼叫键）
    assert_eq!(
        changed(&|s| s.automation_stop_hotkey = "Ctrl+Backquote".into()).as_deref(),
        Some(
            "「Ctrl+Backquote」已经是「呼叫键」的热键：先在「设置 → 热键」把它换掉，或者换一个键。"
        )
    );
    // 和 Esc 撞
    assert_eq!(
        changed(&|s| s.automation_stop_hotkey = "Shift+Escape".into()).as_deref(),
        Some("「Shift+Escape」：Esc 留给停下她和取消收音，换一个键。")
    );
    // 和游戏的聊天键撞
    assert_eq!(
        changed(&|s| s.assistant.hotkey = "Enter".into()).as_deref(),
        Some("「Enter」是《League of Legends》的打开聊天框键，设成热键以后在游戏里按它会被 Kotone 拿走，换一个键。")
    );
    // 不冲突、只改别的设置：放行
    assert_eq!(
        changed(&|s| s.automation_stop_hotkey = "Alt+C".into()),
        None
    );
    assert_eq!(changed(&|s| s.language = "en".into()), None);
}

#[test]
fn an_existing_conflict_does_not_block_other_edits() {
    let profiles = profiles();
    // 老配置里本来就冲突着（停下热键 = 呼叫键）
    let mut before = Settings::default();
    before.set_binding(crate::hotkey_bindings::CMD_STOP, "Ctrl+Backquote");
    before
        .hotkeys
        .bindings
        .push(crate::hotkey_custom::binding_of(&quick("F8", "集合")));
    before.sync_hotkey_mirrors();
    let mut after = before.clone();
    after.language = "en".into();
    // 前面插一条快捷指令：别的条目挪了位置，键没变，不算新冲突（每条有自己的 id）
    let at = after.hotkeys.bindings.len() - 1;
    after
        .hotkeys
        .bindings
        .insert(at, crate::hotkey_custom::binding_of(&quick("", "新的一条")));
    after.sync_hotkey_mirrors();
    assert_eq!(
        new_conflict_error(&sources(&before, &profiles), &sources(&after, &profiles)),
        None
    );
    // 改一条快捷指令的键：不冲突，放行（老冲突不挡；第 9c 期以前改的是测试插件的命令）
    after.hotkeys.bindings[at]
        .0
        .as_object_mut()
        .unwrap()
        .insert("key".into(), "F9".into());
    after.sync_hotkey_mirrors();
    assert_eq!(
        new_conflict_error(&sources(&before, &profiles), &sources(&after, &profiles)),
        None
    );
}

/// 表里的行 id 是命令的完整名（第 2 期第 3 步）；登记计划和 `hotkeys.status` 照旧用第 1 期的 id。
/// 改键前查冲突时，`except` 写命令名、表里的 id、第 1 期的 id 都认（外部 Agent 照旧文档写 `assistant`）。
#[test]
fn rows_are_named_by_command_and_old_ids_still_work() {
    use crate::hotkey_bindings::{CMD_CALL, CMD_STOP};
    let settings = Settings::default();
    let profiles = profiles();
    let src = Sources {
        settings: &settings,
        games: &profiles,
        custom: None,
    };
    let rows = bindings(&src);
    let ids: Vec<&str> = rows.iter().take(3).map(|r| r.id.as_str()).collect();
    // ADR 063 第 2 期：本体只剩呼叫键和停下，后面是 Esc
    assert_eq!(ids, vec![CMD_CALL, CMD_STOP, KEY_ESCAPE]);
    // （第 9c 期以前这里还查测试插件的命令：不带默认键、改键时 `except` 写它的命令名；插件的 `[[commands]]` 删了）
    let call = rows.iter().find(|r| r.id == CMD_CALL).unwrap();
    assert_eq!(
        (call.page.as_str(), call.default_key.as_str()),
        (HOTKEYS_PAGE, "Ctrl+Backquote")
    );
    for except in [CMD_CALL, HK_ASSISTANT] {
        assert!(
            check(&src, "Ctrl+Backquote", Some(except))
                .conflicts
                .is_empty(),
            "{except}"
        );
    }
    let plan = registration_plan(&src);
    assert_eq!(
        planned(&plan, HK_ASSISTANT).command.as_deref(),
        Some(CMD_CALL)
    );
}

/// 以前插件登记的调工具的命令（第 3 期，英雄联盟的一键喊话 `lol.shout-*`）：插件的 `[[commands]]` ADR 068 收尾（第 9c 期）
/// 删了，喊话第 4 步 8b-3 起是英雄联盟自带的自动化，绑在上面的键升级时搬过去（`plugins/lol.rs` 的 `move_shout_hotkeys`，外壳
/// 的测试查 rc.17 的配置）。没搬走的（这里直接写进表、不经升级）：列成“找不到”、不登记、写原因、条目原样留着；不问宿主。
/// 直接绑工具 `lol.shout` 的旧热键（0.2.0 以前加的“调一个工具”）照旧是自己加的那一行（`custom_rows_follow_what_the_host_says`）。
#[test]
fn old_plugin_tool_commands_are_not_found_and_not_registered() {
    let mut settings = Settings::default();
    settings.hotkeys.bindings.extend([
        Binding::command("F7", "lol.shout-flash"),
        Binding::command("F8", "lol.shout-records"),
        Binding::command("F9", "lol.shout-premade"),
    ]);
    settings.sync_hotkey_mirrors();
    let before = settings.hotkeys.bindings.clone();
    let host = |b: &Binding| -> CustomState { panic!("找不到的命令不问宿主：{b:?}") };
    let src = Sources {
        settings: &settings,
        games: &[],
        custom: Some(&host),
    };
    let rows = bindings(&src);
    let shouts: Vec<&KeyUse> = rows
        .iter()
        .filter(|r| {
            r.command
                .as_deref()
                .is_some_and(|c| c.starts_with("lol.shout-"))
        })
        .collect();
    assert_eq!(shouts.len(), 3);
    assert!(shouts
        .iter()
        .all(|r| r.source == KeySource::Unknown && !r.enabled && r.action.is_none()));
    assert_eq!(
        shouts.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
        ["F7", "F8", "F9"]
    );
    let plan = registration_plan(&src);
    for key in ["F7", "F8", "F9"] {
        let p = plan.iter().find(|p| p.combo == key).unwrap();
        assert_eq!(p.error.as_deref(), Some(UNKNOWN_COMMAND), "{key}");
    }
    assert_eq!(settings.hotkeys.bindings, before, "条目原样留着");
}

/// 运行自动化选了按住（ADR 063 第 1 期）：登记成按住（钩子报松开）、不用听（“听”没就绪也照样按）；表里给界面
/// `press`（按一下的是 `tap`），别的种类没有。要确认的照旧不登记（按住不放行任何东西）。
#[test]
fn a_held_automation_hotkey_registers_press_and_release() {
    let mut settings = Settings::default();
    for (id, key, press) in [("h", "F8", Some("hold")), ("t", "F7", None)] {
        let mut entry = serde_json::json!({"key": key, "automation": "a1", "id": id});
        if let Some(press) = press {
            entry["press"] = press.into();
        }
        settings.hotkeys.bindings.push(Binding(entry));
    }
    settings.hotkeys.bindings.push(Binding(
        serde_json::json!({"key": "F6", "command": "kotone.call", "say": "一句", "id": "s"}),
    ));
    settings.sync_hotkey_mirrors();
    let plan = plan_of(&settings);
    let held = planned(&plan, "custom.h");
    assert!(held.hold && held.always && held.hint.is_none() && held.error.is_none());
    let tapped = planned(&plan, "custom.t");
    assert!(!tapped.hold && tapped.always);
    assert!(!planned(&plan, "custom.s").hold);
    let rows = bindings(&Sources {
        settings: &settings,
        games: &[],
        custom: None,
    });
    let press_of = |id: &str| rows.iter().find(|r| r.id == id).unwrap().press;
    assert_eq!(press_of("custom.h"), Some("hold"));
    assert_eq!(press_of("custom.t"), Some("tap"));
    assert_eq!(press_of("custom.s"), None);
    let json = serde_json::to_value(rows.iter().find(|r| r.id == "custom.h").unwrap()).unwrap();
    assert_eq!(json["press"], "hold");
    // 要确认的照旧不登记
    let confirm = |_: &Binding| CustomState::NeedsConfirm("会操作".into());
    let plan = registration_plan(&Sources {
        settings: &settings,
        games: &[],
        custom: Some(&confirm),
    });
    assert!(planned(&plan, "custom.h").error.is_some());
}

/// 固定的系统键（ADR 063）：停止热键和 Esc 标“固定”（`fixed`，界面照它标），别的不标；停止热键照旧能改键。
#[test]
fn the_stop_hotkey_and_esc_are_fixed() {
    let mut settings = Settings::default();
    settings.hotkeys.bindings.push(Binding(
        serde_json::json!({"key": "F8", "automation": "a", "id": "a"}),
    ));
    settings.sync_hotkey_mirrors();
    let table = table_of(&settings);
    let fixed: Vec<&str> = table
        .bindings
        .iter()
        .filter(|r| r.fixed)
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(fixed, vec![HK_AUTOMATION_STOP, KEY_ESCAPE]);
    let stop = row(&table, HK_AUTOMATION_STOP);
    assert_eq!(
        (stop.page.as_str(), stop.source),
        (HOTKEYS_PAGE, KeySource::Core),
        "能改键"
    );
    let json = serde_json::to_value(stop).unwrap();
    assert_eq!(json["fixed"], true);
    assert!(serde_json::to_value(row(&table, "custom.a"))
        .unwrap()
        .get("fixed")
        .is_none());
}

#[test]
fn radial_menu_hotkey_plans_as_always_hold_when_configured() {
    let mut settings = Settings::default();
    let default_plan = registration_plan(&Sources {
        settings: &settings,
        games: &[],
        custom: None,
    });
    assert!(
        default_plan
            .iter()
            .all(|p| p.id != crate::hotkey::HK_RADIAL_MENU),
        "未配置轮盘热键时不进入登记计划"
    );

    settings.radial_menu.hotkey = "Alt+R".into();
    let table = table_of(&settings);
    let radial = row(&table, "kotone.radial");
    assert_eq!(radial.status_id, crate::hotkey::HK_RADIAL_MENU);
    assert_eq!(radial.field, "radialMenu.hotkey");
    assert_eq!(radial.source, KeySource::Core);
    assert!(radial.hold);
    assert!(!radial.listens);

    let plan = registration_plan(&Sources {
        settings: &settings,
        games: &[],
        custom: None,
    });
    let planned = plan
        .iter()
        .find(|p| p.id == crate::hotkey::HK_RADIAL_MENU)
        .expect("配置轮盘热键后应进入登记计划");
    assert_eq!(planned.combo, "Alt+R");
    assert!(planned.always);
    assert!(planned.hold);
    assert!(planned.error.is_none());
    assert!(planned.hint.is_none());

    // 与轮盘热键冲突
    assert_eq!(
        check_ids(&settings, "Alt+R", Some(HK_ASSISTANT)),
        vec!["kotone.radial"]
    );
    assert!(check_ids(&settings, "Alt+R", Some("kotone.radial")).is_empty());
    assert!(check_ids(&settings, "Alt+R", Some(crate::hotkey::HK_RADIAL_MENU)).is_empty());
}

/// 测试样例：以前内置游戏配置里的聊天键（ADR 069 第 4 期删了内置的游戏配置，数据在游戏库插件；这里只当测试数据）。
fn sample_cs2() -> crate::output::game_chat::ChatTarget {
    {
        let mut g = crate::output::game_chat::ChatTarget::two_channels(
            "cs2",
            "Counter-Strike 2",
            &["cs2.exe"],
        );
        g.open_chat_key = "U".into();
        g.channels[1].open_chat_key = Some("Y".into());
        g
    }
}
fn sample_dota2() -> crate::output::game_chat::ChatTarget {
    crate::output::game_chat::ChatTarget::two_channels("dota2", "Dota 2", &["dota2.exe"])
}
fn sample_generic() -> crate::output::game_chat::ChatTarget {
    crate::output::game_chat::ChatTarget::plain("generic", "通用（任意前台窗口）", &[])
}
fn sample_lol() -> crate::output::game_chat::ChatTarget {
    crate::output::game_chat::ChatTarget::two_channels(
        "lol",
        "League of Legends",
        &["League of Legends.exe"],
    )
}
