//! 热键表的命令（ADR 040）：「设置 → 热键」那一页、各页面改键前的冲突提示、`settings.update` 拒绝新冲突、
//! 宿主登记热键（`hotkey.rs`）、`hotkeys.status` / `hotkeys.conflicts` 工具都经这里读
//! [`kotone_core::hotkey_table`]——表、冲突、谁先登记都只在那里算一次，前端只显示结果。自己加的调工具、打开页面现在
//! 能不能按（工具目录、插件开关、权限）由 [`super::hotkey_bind::state`] 交给它（ADR 040 第 3 期 D9）。

use kotone_core::hotkey_bindings::legacy_by_id;
use kotone_core::hotkey_options::{split_nth, KeyWhen, VoiceKeyMode};
use kotone_core::hotkey_table::{self, GameChatKeys, HotkeyCheck, HotkeyTable, Planned, Sources};
use kotone_core::settings::Settings;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::SharedState;

fn with_sources<T>(
    settings: &Settings,
    games: &[GameChatKeys],
    f: impl FnOnce(&Sources<'_>) -> T,
) -> T {
    let catalog = super::hotkey_bind::catalog(settings);
    let custom = |binding: &kotone_core::hotkey_bindings::Binding| {
        super::hotkey_bind::state(settings, &catalog, binding)
    };
    f(&Sources {
        settings,
        games,
        custom: Some(&custom),
    })
}

/// 往游戏里按的键（ADR 063 / 阶段 3C）：不再依赖 `game-library` 方法表，改从语音输入插件的游戏输入方案读取
/// （内置预设 + 玩家在插件数据目录保存的覆盖），现在在玩的游戏排最前。
pub(crate) fn game_chat_keys() -> Vec<GameChatKeys> {
    let dir = crate::startup::upgrade::voice_input_dir(&kotone_core::settings::kotone_dir());
    let profiles = kotone_plugin_voice_input::profiles::list_in(&dir);
    let first = kotone_core::known_games::current();
    game_chat_keys_from_profiles(&profiles, first.as_deref())
}

/// [`game_chat_keys`]，照给定的语音输入方案列表和当前在玩的游戏（升级链测试和运行时共用）。
pub(crate) fn game_chat_keys_from_profiles(
    profiles: &[kotone_plugin_voice_input::profiles::InputProfile],
    first: Option<&str>,
) -> Vec<GameChatKeys> {
    use kotone_core::known_games::{NO_GAME_ID, NO_GAME_NAME};
    use kotone_core::output::game_chat::ChannelSpec;
    use kotone_core::output::method::ChatKeys;
    use kotone_plugin_voice_input::profiles::GENERIC_ID;

    let mut out: Vec<GameChatKeys> = profiles
        .iter()
        .map(|p| {
            let game = if p.id == GENERIC_ID {
                NO_GAME_ID.to_string()
            } else {
                p.id.clone()
            };
            let name = if p.id == GENERIC_ID {
                NO_GAME_NAME.to_string()
            } else {
                p.name.clone()
            };
            GameChatKeys {
                game,
                name,
                keys: ChatKeys {
                    open: p.open_key.clone(),
                    send: p.send_key.clone(),
                    pre_open_ms: p.pre_open_ms,
                    pre_paste_ms: p.pre_paste_ms,
                    pre_send_ms: p.pre_send_ms,
                    paste: p.prefer_clipboard_paste,
                    channels: p
                        .channels
                        .iter()
                        .map(|c| ChannelSpec {
                            id: c.id.clone(),
                            display_name: c.label.clone(),
                            open_chat_key: c.open_key.clone(),
                            text_prefix: c.text_prefix.clone(),
                            default: c.default,
                            console_command: None,
                        })
                        .collect(),
                    console: None,
                },
            }
        })
        .collect();
    out.sort_by(|a, b| a.game.cmp(&b.game));
    out.sort_by_key(|g| Some(g.game.as_str()) != first);
    out
}

/// 照当前设置和往游戏里按的键查。锁里只复制设置，方法登记在锁外取。
fn with_current<T>(app: &AppHandle, f: impl FnOnce(&Sources<'_>) -> T) -> T {
    let settings = app.state::<SharedState>().settings.read().unwrap().clone();
    let games = game_chat_keys();
    with_sources(&settings, &games, f)
}

/// 整张表；自己加的那几行带最近一次按下的结果（`lastRun`，[`super::hotkey_run`]）。
pub(crate) fn table(app: &AppHandle) -> HotkeyTable {
    let mut table = with_current(app, hotkey_table::table);
    for row in &mut table.bindings {
        row.last_run = super::hotkey_run::last_run(&row.id);
    }
    table
}

/// 改一个键之前查一次；这个键只在 `when` 的时候管用（ADR 054，一直 = `KeyWhen::Always`）。
pub(crate) fn check_at(
    app: &AppHandle,
    key: &str,
    when: &KeyWhen,
    except: Option<&str>,
) -> HotkeyCheck {
    with_current(app, |src| hotkey_table::check_at(src, key, when, except))
}

/// 登记计划（谁先拿到键、哪些识别没跑也登记、哪些只看不吞）。登记不看游戏配置，不读磁盘，可以在设置事务里调
/// （自己加的能不能按只读内存里的工具目录和设置）。
pub(crate) fn registration_plan(settings: &Settings) -> Vec<Planned> {
    with_sources(settings, &[], hotkey_table::registration_plan)
}

/// 一次修改新造成的冲突（不让存；已经冲突着、这次没动的不拦）。`games`（[`game_chat_keys`]）在设置事务外取好。
pub(crate) fn new_conflict(
    before: &Settings,
    after: &Settings,
    games: &[GameChatKeys],
) -> Option<String> {
    hotkey_table::new_conflict_error(
        &Sources {
            settings: before,
            games,
            custom: None,
        },
        &Sources {
            settings: after,
            games,
            custom: None,
        },
    )
}

/// 「设置 → 热键」：全部热键（本体的、插件的、自己加的、Esc），每一项带冲突和在哪改。
#[tauri::command]
pub(crate) async fn get_hotkey_table(app: AppHandle) -> Result<HotkeyTable, String> {
    tauri::async_runtime::spawn_blocking(move || table(&app))
        .await
        .map_err(|e| format!("读热键表失败：{e}"))
}

/// 把 `except` 这一项改成 `key` 之前查一次：和谁冲突、这个键游戏里常不常用。
/// `when`：这个键什么时候管用（`always` / `game` / `game:<id>`，不传 = 一直，ADR 054）。
#[tauri::command]
pub(crate) async fn check_hotkey(
    app: AppHandle,
    key: String,
    except: Option<String>,
    when: Option<String>,
) -> Result<HotkeyCheck, String> {
    tauri::async_runtime::spawn_blocking(move || {
        check_at(
            &app,
            &key,
            &KeyWhen::parse(when.as_deref()),
            except.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("查热键冲突失败：{e}"))
}

/// 「设置 → 热键」里改呼叫键 / 说话某一个键的方式和什么时候管用（ADR 054）。`id` 是表里那一行的 id
/// （命令名，第 2 个起 `<命令>~<n>`）；`mode` / `when` 不传 = 不改。第一个键的方式写进她的「唤醒」页 / 语音输入页
/// 那个全局字段（说话的“自动”写在那一条上）。
#[tauri::command]
pub(crate) fn set_hotkey_options(
    app: AppHandle,
    id: String,
    mode: Option<String>,
    when: Option<String>,
) -> Result<Settings, String> {
    let current = app.state::<SharedState>().settings.read().unwrap().clone();
    let patch = options_patch(&current, &id, mode.as_deref(), when.as_deref())?;
    super::settings_cmd::update_settings_from_backend(&app, patch)
}

/// 给一个命令再加一个键（ADR 054：同一个命令可以有几个键，比如侧键按住只在游戏里、Ctrl+~ 点一下一直管用）。
#[tauri::command]
pub(crate) fn add_hotkey(
    app: AppHandle,
    command: String,
    key: String,
    mode: Option<String>,
    when: Option<String>,
) -> Result<Settings, String> {
    let current = app.state::<SharedState>().settings.read().unwrap().clone();
    let patch = add_patch(&current, &command, &key, mode.as_deref(), when.as_deref())?;
    super::settings_cmd::update_settings_from_backend(&app, patch)
}

fn parse_mode(mode: &str) -> Result<VoiceKeyMode, String> {
    VoiceKeyMode::parse(mode).ok_or_else(|| {
        format!("不认识的方式「{mode}」：auto / hold / one-shot / dictation / continuous")
    })
}

/// 行 id → (命令名, 第几个键)。命令名是 `<来源>.<命令>` 的写法（本体的两条）。旧配置里绑着的、这个版本找不到的命令
/// （以前插件 `[[commands]]` 登记的）在表里只显示、不登记、不能改：界面不给它们改键和删除（行 id 是 `binding.<下标>`，
/// 也到不了这里）。
fn command_of_row(id: &str) -> Result<(String, usize), String> {
    let (base, nth) = split_nth(id);
    let command = legacy_by_id(base).map_or(base, |legacy| legacy.command);
    let named = command
        .split_once('.')
        .is_some_and(|(source, id)| !source.is_empty() && !id.is_empty());
    if !named {
        return Err(format!("「{id}」在这里改不了"));
    }
    Ok((command.to_string(), nth))
}

fn options_patch(
    current: &Settings,
    id: &str,
    mode: Option<&str>,
    when: Option<&str>,
) -> Result<Value, String> {
    let (command, nth) = command_of_row(id)?;
    let mut next = current.clone();
    if let Some(mode) = mode {
        next.set_voice_key_mode(&command, nth, parse_mode(mode)?)?;
    }
    if let Some(when) = when {
        next.set_binding_when(&command, nth, &KeyWhen::parse(Some(when)))?;
    }
    Ok(json!({
        "hotkeys": {"bindings": next.hotkeys.bindings},
        "assistant": {"callMode": next.assistant.call_mode, "callIdleSeconds": next.assistant.call_idle_seconds},
    }))
}

fn add_patch(
    current: &Settings,
    command: &str,
    key: &str,
    mode: Option<&str>,
    when: Option<&str>,
) -> Result<Value, String> {
    let key = key.trim();
    if kotone_core::hotkey::parse_hotkey(key).is_none() {
        return Err(format!(
            "认不出「{key}」这个键：写成 F8、Ctrl+Alt+K、Mouse4 这样，或者点“录入”直接按"
        ));
    }
    let (command, _) = command_of_row(command)?;
    let mode = mode.map(parse_mode).transpose()?;
    let mut next = current.clone();
    next.add_command_binding(&command, key, mode, &KeyWhen::parse(when));
    Ok(json!({"hotkeys": {"bindings": next.hotkeys.bindings}}))
}

/// 「设置 → 热键」里改一个键（ADR 040 D3：热键只在这一页改；新手引导第一次设呼叫键也走这里）。
/// `id` 是表里那一行的 id（命令名、自己加的 `custom.<id>`；第 1 期的 id、`quick-message-n` 也认），`key` 空 = 清掉。
/// 走和设置页保存同一条路：新造成的冲突不让存，说清楚和谁撞了；存了马上重新登记。
#[tauri::command]
pub(crate) fn set_hotkey(app: AppHandle, id: String, key: String) -> Result<Settings, String> {
    let current = app.state::<SharedState>().settings.read().unwrap().clone();
    let patch = hotkey_patch(&current, &id, key.trim())?;
    super::settings_cmd::update_settings_from_backend(&app, patch)
}

/// 改一个键的设置补丁：写热键表（整组替换，别的条目原样）。命令改它的第一条；自己加的（快捷指令、运行自动化，
/// 第 3 期搬进了表）改那一条的键，条目留着。
fn hotkey_patch(current: &Settings, id: &str, key: &str) -> Result<Value, String> {
    if !key.is_empty() && kotone_core::hotkey::parse_hotkey(key).is_none() {
        return Err(format!(
            "认不出「{key}」这个键：写成 F8、Ctrl+Alt+K、Mouse4 这样，或者点“录入”直接按"
        ));
    }
    if kotone_core::hotkey_custom::resolve_row(current, id).is_some() {
        let mut next = current.clone();
        next.set_custom_key(id, key)?;
        return Ok(json!({"hotkeys": {"bindings": next.hotkeys.bindings}}));
    }
    if id == hotkey_table::KEY_ESCAPE {
        return Err("Esc 是固定的，不能改".to_string());
    }
    if id == "kotone.radial" || id == kotone_core::hotkey::HK_RADIAL_MENU {
        return Ok(json!({"radialMenu": {"hotkey": key}}));
    }
    // 第 2 个键起（`<命令>~<n>`，ADR 054）：改那一条的键，清空 = 删掉那一条
    let (command, nth) = command_of_row(id)?;
    let mut next = current.clone();
    let count = next.command_binding_indexes(&command).len();
    if nth >= 2 || (key.is_empty() && count > 1) {
        // 有几个键时清掉第一个只删它自己，后面的往前挪
        if key.is_empty() {
            next.remove_command_binding(&command, nth)?;
        } else {
            next.set_command_key(&command, nth, key)?;
        }
    } else {
        next.set_binding(&command, key);
    }
    Ok(json!({"hotkeys": {"bindings": next.hotkeys.bindings}}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::hotkey_bindings::{CMD_CALL, CMD_SPEECH_TOGGLE, CMD_STOP};

    #[test]
    fn a_hotkey_change_is_a_settings_patch() {
        let mut settings = Settings::default();
        settings
            .hotkeys
            .bindings
            .push(kotone_core::hotkey_custom::binding_of(
                &kotone_core::assistant::QuickMessage {
                    id: "q1".into(),
                    text: "集合".into(),
                    ..Default::default()
                },
            ));
        settings.sync_hotkey_mirrors();
        // 命令：整组替换热键表，别的条目原样
        let patch = hotkey_patch(&settings, CMD_SPEECH_TOGGLE, "Alt+C").unwrap();
        let bindings = &patch["hotkeys"]["bindings"];
        assert_eq!(bindings.as_array().unwrap().len(), 4);
        assert_eq!(
            bindings[3],
            json!({"key": "Alt+C", "command": CMD_SPEECH_TOGGLE})
        );
        // 第 1 期的 id 也认；空 = 清掉
        let patch = hotkey_patch(&settings, "automation-stop", "").unwrap();
        assert!(patch["hotkeys"]["bindings"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["command"] != CMD_STOP));
        assert_eq!(
            hotkey_patch(&settings, CMD_CALL, "F9").unwrap()["hotkeys"]["bindings"][0]["key"],
            "F9"
        );
        // 自己加的（快捷指令搬进了表）：改那一条的键，话不动；第 1、2 期的 `quick-message-n` 也认
        for id in ["custom.q1", "quick-message-1"] {
            let patch = hotkey_patch(&settings, id, "F8").unwrap();
            assert_eq!(
                patch["hotkeys"]["bindings"][2],
                json!({"key": "F8", "command": CMD_CALL, "say": "集合", "id": "q1"}),
                "{id}"
            );
        }
        assert!(hotkey_patch(&settings, "quick-message-2", "F8").is_err());
        assert!(hotkey_patch(&settings, "custom.gone", "F8").is_err());
        // 改不了的、认不出的键
        assert!(hotkey_patch(&settings, "escape", "F8").is_err());
        // 0.1.x 提醒助手的键退掉了（ADR 052）：这个 id 也改不了
        assert!(hotkey_patch(&settings, "legacy-reminder", "F8").is_err());
        assert!(hotkey_patch(&settings, CMD_STOP, "NotAKey").is_err());
    }

    /// ADR 054：加第二个键、改方式和什么时候管用、删第二个键都是热键表的补丁；第一个呼叫键的方式写进 callMode。
    #[test]
    fn second_keys_ways_and_when_are_settings_patches() {
        let mut settings = Settings::default();
        let patch = add_patch(&settings, CMD_CALL, "Mouse5", Some("hold"), Some("game")).unwrap();
        let bindings = patch["hotkeys"]["bindings"].as_array().unwrap();
        assert_eq!(
            bindings.last().unwrap(),
            &json!({"key": "Mouse5", "command": CMD_CALL, "mode": "hold", "when": "game"})
        );
        assert!(add_patch(&settings, CMD_CALL, "NotAKey", None, None).is_err());
        assert!(add_patch(&settings, CMD_CALL, "F6", Some("walkie"), None).is_err());
        settings.hotkeys.bindings =
            serde_json::from_value(patch["hotkeys"]["bindings"].clone()).unwrap();

        // 第一个呼叫键的方式：写进 assistant.callMode，那一条上不写
        let patch = options_patch(&settings, CMD_CALL, Some("dictation"), None).unwrap();
        assert_eq!(patch["assistant"]["callMode"], "dictation");
        assert!(patch["hotkeys"]["bindings"][0].get("mode").is_none());
        // 第二个：写在那一条上；什么时候管用改成只在英雄联盟里
        let patch =
            options_patch(&settings, "kotone.call~2", Some("auto"), Some("game:lol")).unwrap();
        let second = patch["hotkeys"]["bindings"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(second["mode"], "auto");
        assert_eq!(second["when"], "game:lol");
        // 登记 id 也认
        assert!(options_patch(&settings, "assistant~2", None, Some("always")).is_ok());
        // 别的命令没有方式
        assert!(options_patch(&settings, "kotone.stop", Some("hold"), None).is_err());

        // 改第二个键的键、清空 = 删掉它；有两个时清掉第一个只删它自己
        let patch = hotkey_patch(&settings, "kotone.call~2", "Mouse4").unwrap();
        assert_eq!(
            patch["hotkeys"]["bindings"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()["key"],
            "Mouse4"
        );
        let patch = hotkey_patch(&settings, "kotone.call~2", "").unwrap();
        let calls = |patch: &Value| {
            patch["hotkeys"]["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|b| b["command"] == CMD_CALL)
                .count()
        };
        assert_eq!(calls(&patch), 1);
        let patch = hotkey_patch(&settings, CMD_CALL, "").unwrap();
        assert_eq!(calls(&patch), 1, "第二个往前挪");
        assert_eq!(
            patch["hotkeys"]["bindings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["command"] == CMD_CALL)
                .unwrap()["key"],
            "Mouse5"
        );
    }
}
