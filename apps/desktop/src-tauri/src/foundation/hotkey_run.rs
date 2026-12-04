//! 按下自己加的热键（ADR 040 第 3 期；ADR 063：只剩两种）：热键表里写着“要做什么”的条目（[`kotone_core::hotkey_custom`]）。
//!
//! - 叫她带一句话（快捷指令）：交给她并接通通话（[`crate::companion::companion::say`]）。要语音识别：一直登记着（ADR 056），
//!   “听”没就绪时只看不吞、按了气泡提示，所以经 `dispatch_runtime_hotkey`（“听”的入场票）到这里。
//! - 运行一条自动化：不用听，“听”没就绪也照样吞、照样按（P4），在 `route_named_hotkey` / `route_named_hold` 里直接到这里。
//!   按的时候不问，照现在的权限、插件开关判一次 `automation.run`（[`super::hotkey_bind::state`]：允许的跑，每次问、禁止的
//!   按不了——热键上没法问，ADR 063 删了绑的时候确认），然后跑那个已保存的自动化（发起方是玩家，`Caller::Player`；它调的
//!   工具照「自动化」页的确认）。成了不出声也不弹（播报、弹幕、发到聊天都是程序里的函数，2026-11-27 玩家），只记下结果；
//!   没成说一句原因（原则 21：程序根本没跑起来，它没法自己说）。
//!   可以选按一下或按住（`press`）：按住的钩子报按下和松开（`HookEvent::NamedHold`），按下时开始跑、松开时给它发“松开”
//!   信号（[`release`]）；热键触发的那一次带着“这个键”（[`ThisKey`]，程序里 `wait_release()` / `held()` / `pressed()`）。
//!   **同一个键同一时间只跑一次**：上一次还在跑（带延迟还在等着开始的不算）又按下，这一下不跑，只记成“再按了一次”、
//!   写一行日志（[`KeyRuns`]）。按住期间程序被停（停下、权限被拒）：松开信号直接丢掉，不报错。
//!   0.2.0 以前的“打开页面”热键升级成了自动化 `tool("ui.open", {page = …})`：热键触发的这一次打开页面照以前玩家自己按的
//!   样子（窗口拿到前面，[`open_page_for_player`]，`automation::program` 里转过来）。
//! - 调一个工具：0.2.0 以前加的、程序里调不了的（升级时留着，`kotone-script` 的 `upgrade::two_kinds_of_hotkeys`），和插件登记的
//!   调工具的命令（英雄联盟的一键喊话，[`press_command`]，ADR 068 改成插件自带的自动化）：照这个工具现在的权限再判一次
//!   （要问的按不了），和自动化程序里的 `tool()` 走同一份（`Caller::hotkey()`），成了弹幕一行工具回的结果、不出声（P2），
//!   没成说原因；同一条上一次还没做完时再按，这次不做（不排队、不补发，ADR 032）。
//!
//! 每条最近一次的结果记在内存里（[`last_run`]），`hotkeys.status` 的 `bindings[].lastRun` 给她和外部 Agent 看。

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

use crate::companion::companion;
use crate::plugins::plugins;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use kotone_core::hotkey_bindings::Binding;
use kotone_core::hotkey_custom::{find_row, Action, CustomState, ROW_PREFIX};
use kotone_core::hotkey_hold::{KeyRuns, Press, ThisKey};
use kotone_core::hotkey_table::LastRun;
use kotone_core::output::DeliveryKind;
use kotone_core::settings::Settings;

fn settings(app: &AppHandle) -> Settings {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone()
}

/// 正在跑的（同一条再按不叠加）。
fn running() -> &'static Mutex<HashSet<String>> {
    static RUNNING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    RUNNING.get_or_init(Default::default)
}

/// 运行自动化的热键正在跑的那一次（同一个键同一时间只跑一次、松开信号交给它，ADR 063）。
fn key_runs() -> &'static KeyRuns {
    static RUNS: OnceLock<KeyRuns> = OnceLock::new();
    RUNS.get_or_init(KeyRuns::default)
}

fn last_runs() -> &'static Mutex<HashMap<String, LastRun>> {
    static LAST: OnceLock<Mutex<HashMap<String, LastRun>>> = OnceLock::new();
    LAST.get_or_init(Default::default)
}

/// 这一条（行 id `custom.<id>`，插件预设是命令名）最近一次按下的结果；这次启动以后没按过为 None。
pub(crate) fn last_run(id: &str) -> Option<LastRun> {
    last_runs().lock().unwrap().get(id).cloned()
}

fn record(id: &str, ok: bool, message: &str) {
    last_runs().lock().unwrap().insert(
        id.to_string(),
        LastRun {
            at_ms: kotone_core::clock::now_ms(),
            ok,
            message: message.to_string(),
        },
    );
}

/// 登记 id 是不是自己加的那一条（`custom.<id>`）。
pub(crate) fn is_custom(id: &str) -> bool {
    id.starts_with(ROW_PREFIX)
}

/// 这一条要不要语音识别（跟她说一句要；别的不要）。表里找不到的当不要（按下时说清楚）。
pub(crate) fn needs_listening(app: &AppHandle, id: &str) -> bool {
    let s = settings(app);
    find_row(&s.hotkeys, id).and_then(|index| s.hotkeys.bindings[index].action().map(|a| a.kind()))
        == Some("say")
}

/// 这一条叫什么（说给玩家听的话里用）：玩家起的名字，没起就用键。
fn name_of(label: &str, key: &str) -> String {
    match (label.trim(), key.trim()) {
        ("", "") => "自己加的热键".to_string(),
        ("", key) => format!("热键 {key} "),
        (label, _) => format!("「{label}」"),
    }
}

/// 工具回的东西里给玩家看的一句：字就是它的第一行，对象找 `text` / `note` / `message` / `summary`；最多 60 字。
fn summary(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(text) => text.as_str(),
        Value::Object(object) => ["text", "note", "message", "summary", "receipt"]
            .iter()
            .find_map(|k| object.get(*k).and_then(Value::as_str))?,
        _ => return None,
    };
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    let mut out: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        out.push('…');
    }
    Some(out)
}

/// 按下了自己加的 `id` 那一条。`press` 是钩子报的样子：按住的（`NamedHold`）会再报松开，按一下的不报。
pub(crate) fn press(app: &AppHandle, id: &str, press: Press) {
    let s = settings(app);
    let Some(index) = find_row(&s.hotkeys, id) else {
        kotone_core::log::log(&format!("hotkey {id}: 表里已经没有这一条了"));
        return;
    };
    let binding = s.hotkeys.bindings[index].clone();
    let name = name_of(binding.label(), binding.key());
    match binding.action() {
        Some(Action::Say(text)) => companion::say(app, text.to_string()),
        Some(Action::Automation { .. }) => run_automation(app, id, name, binding, press),
        Some(Action::Tool { .. }) => run_tool(app, id, name, binding),
        None => kotone_core::log::log(&format!("hotkey {id}: 读不懂这一条")),
    }
}

/// 松开了自己加的 `id` 那一条（按住的运行自动化）：给正在跑的那一次发“松开”；它已经停了 / 跑完了就丢掉，不报错。
pub(crate) fn release(id: &str) {
    key_runs().release(id);
}

/// 运行自动化（ADR 063）：同一个键上一次还在跑就只记成“再按了一次”（只写日志，不提示）；不然后台查权限、安排这一次（带着“这个键”），
/// 没跑起来说原因、放开这个键。成了不出声也不弹（要不要通知由那个程序自己决定）。
fn run_automation(app: &AppHandle, id: &str, name: String, binding: Binding, press: Press) {
    let open = |run: &str| crate::automation::run_running(app, run);
    let Some(key) = key_runs().press(id, press, open) else {
        kotone_core::log::log(&format!(
            "hotkey {id}: 上一次还没跑完，这一下不另跑（记成又按了一次）"
        ));
        return;
    };
    let app = app.clone();
    let id = id.to_string();
    tauri::async_runtime::spawn(async move {
        match start_automation(&app, &binding, key.clone()) {
            Ok((line, run)) => {
                match &run {
                    Some(run) => key_runs().started(&id, &key, run),
                    None => key_runs().not_started(&id, &key),
                }
                kotone_core::log::log(&format!("hotkey {id}: ok: {line}"));
                record(&id, true, &line);
            }
            Err(error) => {
                key_runs().not_started(&id, &key);
                fail(&app, &id, &name, &error);
            }
        }
    });
}

/// 照现在的权限、插件开关再判一次，然后运行这一条的自动化（带着“这个键”）。返回给玩家看的一句和执行记录 id。
fn start_automation(
    app: &AppHandle,
    binding: &Binding,
    key: ThisKey,
) -> Result<(String, Option<String>), String> {
    let settings = settings(app);
    let Some(Action::Automation { id, args }) = binding.action() else {
        return Err("这一条不是运行自动化".into());
    };
    let catalog = super::hotkey_bind::catalog(&settings);
    allowed(&settings, &catalog, binding)?;
    let args = args.cloned().unwrap_or_default();
    let value = crate::automation::run_saved_by_hotkey(
        app,
        &kotone_core::catalog::Caller::Player,
        id,
        &args,
        kotone_core::clock::now_ms(),
        key,
    )?;
    let run = value.get("id").and_then(Value::as_str).map(str::to_string);
    Ok((
        summary(&value).unwrap_or_else(|| format!("开始运行自动化 {id}")),
        run,
    ))
}

/// 按下了插件登记的调工具的命令（`<插件>.<命令>`，ADR 041 第 3 期，清单 `[[commands]]`）：和自己加的“调一个工具”
/// 同一条路（照这个工具现在的权限再判一次、不叠加、成了弹幕一行、没成说原因）。不是这种命令返回 false。第 4 步 8b-3 起没有
/// 插件登记这种命令了（英雄联盟的四条一键喊话成了自带的自动化，ADR 068）；通用的这一路留到 `[[commands]]` 整个删掉的那一期。
pub(crate) fn press_command(app: &AppHandle, command: &str) -> bool {
    let Some((name, binding)) = super::hotkey_bind::tool_command(command) else {
        return false;
    };
    run_tool(app, command, format!("「{name}」"), binding);
    true
}

/// 调工具（以前加的、插件登记的预设）：后台跑，上一次没做完不叠加，做完记结果；成了弹一行结果，没成说原因。
fn run_tool(app: &AppHandle, id: &str, name: String, binding: Binding) {
    if !running().lock().unwrap().insert(id.to_string()) {
        kotone_core::log::log(&format!("hotkey {id}: 上一次还没做完，这次不做"));
        return;
    }
    let app = app.clone();
    let id = id.to_string();
    tauri::async_runtime::spawn(async move {
        let result = call(&app, &binding).await;
        running().lock().unwrap().remove(&id);
        match result {
            Ok(line) => {
                kotone_core::log::log(&format!("hotkey {id}: ok: {line}"));
                record(&id, true, &line);
                // 调工具：弹幕一行、不出声（P2），那是工具回的结果，查询类的没有它就什么都看不到
                let _ = super::output::deliver::deliver(
                    &app,
                    format!("{}：{line}", name.trim_end()),
                    vec![DeliveryKind::Danmaku],
                    super::output::deliver::By::kotone(),
                )
                .await;
            }
            Err(error) => fail(&app, &id, &name, &error),
        }
    });
}

/// 没成：记下、照快捷指令以前的做法说一句（原因和下一步）。
fn fail(app: &AppHandle, id: &str, name: &str, error: &str) {
    kotone_core::log::log(&format!("hotkey {id}: failed: {error}"));
    record(id, false, error);
    companion::tell(app, format!("{name}没成：{error}"));
}

/// 调这一条的工具（以前加的、插件登记的预设），返回给玩家看的一句。先照现在的权限、插件开关再判一次（按的时候不问）。
async fn call(app: &AppHandle, binding: &Binding) -> Result<String, String> {
    let settings = settings(app);
    let action = binding.action().ok_or("读不懂这一条")?;
    let (tool, args) = action.tool_call().ok_or("这一条不是调工具")?;
    let catalog = super::hotkey_bind::catalog(&settings);
    allowed(&settings, &catalog, binding)?;
    let entry = catalog
        .get(tool)
        .ok_or_else(|| format!("找不到工具 {tool}"))?;
    // 经哪条路调和自动化程序里的 tool() 是同一份（ADR 046）
    let reply = super::catalog::call(app, entry, args, super::catalog::By::Hotkey).await?;
    Ok(summary(&reply.content).unwrap_or_else(|| format!("{tool} 做完了")))
}

/// 按的时候不问：照现在的权限、插件开关判这一条能不能按，不能的给原因。
fn allowed(
    settings: &Settings,
    catalog: &kotone_agent::catalog::Catalog,
    binding: &Binding,
) -> Result<(), String> {
    match super::hotkey_bind::state(settings, catalog, binding) {
        CustomState::Ready => Ok(()),
        CustomState::Off => Err("它用的插件关着（在左侧栏的「插件」里可以打开）".into()),
        // 热键上没法每次问（ADR 063 删了绑的时候确认）
        CustomState::NeedsConfirm(reason) => Err(format!(
            "{reason}：热键上没法每次问，去「设置 → 权限」里改成允许"
        )),
        CustomState::Blocked(reason) | CustomState::NeedsAllow(reason) => Err(reason),
    }
}

/// 热键触发的自动化里 `tool("ui.open", {page, params?})`（0.2.0 以前的“打开页面”热键升级成的，ADR 063）：照以前玩家自己按的
/// 样子打开（P1）——窗口拿到前面（游戏独占全屏时不拿，用语音说一句），页面交给界面、标着是玩家自己要看的；第三方插件的
/// 页面打开左侧栏「插件」里那个插件的页面。权限由程序的 `tool()` 先判过。返回给程序的结果（`ui.open` 的样子）。
pub(crate) fn open_page_for_player(app: &AppHandle, args: &Value) -> Result<Value, String> {
    let uri = args
        .get("page")
        .and_then(Value::as_str)
        .ok_or("ui.open 要写 page")?;
    let params = args.get("params").cloned().unwrap_or(Value::Null);
    let page = match plugins::hotkey_page(&settings(app), uri) {
        Ok(page) => page,
        Err(None) => return Err("它的插件关着（在左侧栏的「插件」里可以打开）".into()),
        Err(Some(reason)) => return Err(reason),
    };
    let payload = match &page {
        plugins::HotkeyPage::Kotone { uri, title, plugin } => {
            json!({"uri": uri, "params": params, "title": title, "plugin": plugin, "byPlayer": true})
        }
        plugins::HotkeyPage::ThirdParty { plugin } => {
            json!({"uri": uri, "plugin": plugin, "thirdParty": true, "byPlayer": true})
        }
    };
    let front = app
        .get_webview_window("main")
        .map(|window| super::attention::show_for_player(&window));
    let _ = app.emit(plugins::UI_OPEN_EVENT, payload);
    if front == Some(false) {
        let hint = "页面在 Kotone 窗口里打开了；游戏是独占全屏，没把窗口拿到前面（游戏改成无边框窗口就能直接看到）";
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let _ = super::output::deliver::deliver(
                &app,
                hint.to_string(),
                vec![DeliveryKind::Voice],
                super::output::deliver::By::kotone(),
            )
            .await;
        });
        return Ok(json!({"opened": true, "status": "shown", "uri": uri, "note": hint}));
    }
    Ok(json!({"opened": true, "status": "shown", "uri": uri}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_in_what_she_says() {
        assert_eq!(name_of("连发", "F8"), "「连发」");
        assert_eq!(format!("{}没成", name_of(" ", "F8")), "热键 F8 没成");
        assert_eq!(name_of("", ""), "自己加的热键");
        assert!(
            is_custom("custom.q1") && !is_custom("kotone.call") && !is_custom("quick-message-1")
        );
    }

    /// 调工具的热键弹幕里那一句（也是 lastRun 的 message）：工具回的第一行；对象里找 text / note / message；太长截掉。
    #[test]
    fn the_line_the_player_sees() {
        assert_eq!(
            summary(&json!("已发到队伍频道\n第二行")).as_deref(),
            Some("已发到队伍频道")
        );
        assert_eq!(
            summary(&json!({"status": "started", "note": "开始了"})).as_deref(),
            Some("开始了")
        );
        assert_eq!(summary(&json!({"status": "started"})), None);
        assert_eq!(
            summary(&json!("字".repeat(70))).unwrap().chars().count(),
            61
        );
    }

    /// 同一条上一次没做完：这次不做。
    #[test]
    fn a_second_press_while_running_is_dropped() {
        assert!(running()
            .lock()
            .unwrap()
            .insert("custom.test-running".into()));
        assert!(!running()
            .lock()
            .unwrap()
            .insert("custom.test-running".into()));
        running().lock().unwrap().remove("custom.test-running");
        record("custom.test-last", false, "原因");
        let last = last_run("custom.test-last").unwrap();
        assert!(!last.ok && last.message == "原因");
    }
}
