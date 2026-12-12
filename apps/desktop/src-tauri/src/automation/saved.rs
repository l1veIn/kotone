//! 已保存自动化的读写、模板图片存储、工具确认、配置同步与插件卸载清理。

use kotone_script::library::{
    self, Automation, AutomationBody, AutomationDraft, AutomationLibrary, CreatedBy, ParamKind,
};
use kotone_script::triggers::TriggerNotes;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use super::dispatch::check_source;
use super::tool_rules::{ToolLine, ToolRules, ToolState};
use super::{library, on_when, AutomationManager};

/// 模板图片目录（内容寻址：`<sha256>.png`）。
pub(super) fn images_dir() -> std::path::PathBuf {
    kotone_core::settings::kotone_dir().join("automation-images")
}

/// 模板图片上限：边长与文件大小。
pub(super) const MAX_IMAGE_SIDE: u32 = 512;
const MAX_IMAGE_BYTES: usize = 512 * 1024;

/// 把提交的 `{png: base64}` 存成内容寻址文件，换成 `{image: <sha256>}`；已是引用的原样返回。
fn store_image(value: &Value) -> Result<Value, String> {
    let Some(b64) = value.get("png").and_then(Value::as_str) else {
        return Ok(value.clone());
    };
    if value.as_object().is_some_and(|o| o.len() != 1) {
        return Err("图片只能写成 {png: base64}".into());
    }
    let bytes = kotone_tools::image::decode_base64(b64.trim())
        .map_err(|e| format!("图片不是合法的 base64：{e}"))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!("图片超过 {} KB", MAX_IMAGE_BYTES / 1024));
    }
    kotone_tools::image::decode_png(&bytes, MAX_IMAGE_SIDE)?;
    let id = kotone_tools::image::sha256_hex(&bytes);
    let path = images_dir().join(format!("{id}.png"));
    if !path.exists() {
        std::fs::create_dir_all(images_dir()).map_err(|e| format!("创建图片目录失败：{e}"))?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, &bytes).map_err(|e| format!("保存图片失败：{e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("保存图片失败：{e}"))?;
    }
    Ok(json!({"image": id}))
}

/// 草稿里 image 参数的缺省值、或运行入参里的图片：`{png}` → 引用。
fn store_draft_images(draft: &mut AutomationDraft) -> Result<(), String> {
    for spec in &mut draft.params {
        if spec.kind == ParamKind::Image {
            if let Some(default) = &spec.default {
                spec.default = Some(store_image(default)?);
            }
        }
    }
    Ok(())
}

pub(super) fn store_arg_images(
    params: &[kotone_script::library::ParamSpec],
    args: &serde_json::Map<String, Value>,
) -> Result<serde_json::Map<String, Value>, String> {
    let mut out = args.clone();
    for spec in params.iter().filter(|p| p.kind == ParamKind::Image) {
        if let Some(value) = args.get(&spec.name) {
            out.insert(spec.name.clone(), store_image(value)?);
        }
    }
    Ok(out)
}

/// 已保存的自动化（按名字排序；库不可用时为空）。
pub fn saved_list(app: &AppHandle) -> Vec<Automation> {
    library(app).map(|l| l.list()).unwrap_or_default()
}

/// 定义的对外形状；`with_source = false`（列表）时省略程序源码。后端按源码算好的 `usesWindow`（用到游戏窗口：
/// ▶ 先倒数、要切到游戏）和 `asks`（会叫她，每次花一次 AI 调用）一起给（ADR 045 D9）。确认的原文（`confirmed`）不往外给
/// （ADR 046：外部 Agent 原样抄回 `automation.save` 会被拒），每个工具现在怎么样见 [`describe`] 加的 `tools[]`。
pub fn automation_json(automation: &Automation, with_source: bool) -> Value {
    let uses = automation.action.uses();
    let mut value = serde_json::to_value(automation).unwrap_or(Value::Null);
    if let Some(object) = value.as_object_mut() {
        if !with_source {
            if let Some(action) = object.get_mut("action").and_then(Value::as_object_mut) {
                action.remove("source");
            }
            // 插件带的自动化的整个文件（说明 + 程序）也只在看一条时给
            if let Some(instance) = object.get_mut("instance").and_then(Value::as_object_mut) {
                instance.remove("file");
            }
        }
        object.remove("confirmed");
        // 插件带的自动化（实例）：谁带来的看 `instance`，不给 `createdBy`（ADR 067 第 2 期审查）
        if automation.instance.is_some() {
            object.remove("createdBy");
            object.insert(
                "requiresEvent".into(),
                json!(super::hotkeys::requires_event(automation)),
            );
        }
        object.insert("usesWindow".into(), json!(uses.window));
        object.insert("asks".into(), json!(uses.asks));
    }
    value
}

/// [`automation_json`] 加上程序里调的工具（ADR 046 D9）：`tools: [{name, title, state, reason}]`（`state` 是
/// `ready` / `confirm` / `off` / `blocked`，按程序里出现的先后），`needsConfirm`（有要玩家在「自动化」页点“允许”的）。
/// 界面、工具 `automation.get` / `list` / `save` 都是这个形状。
pub(super) fn describe(automation: &Automation, with_source: bool, rules: &ToolRules) -> Value {
    let mut value = automation_json(automation, with_source);
    if let Some(object) = value.as_object_mut() {
        add_tools(object, &rules.lines(automation));
    }
    value
}

/// `tools[]` 和 `needsConfirm`（[`describe`]、编辑器的 [`super::automation_tools`] 同一个形状）。
fn add_tools(object: &mut serde_json::Map<String, Value>, lines: &[ToolLine]) {
    object.insert(
        "tools".into(),
        json!(lines.iter().map(ToolLine::json).collect::<Vec<_>>()),
    );
    object.insert(
        "needsConfirm".into(),
        json!(lines
            .iter()
            .any(|l| matches!(l.state, ToolState::Confirm(_)))),
    );
}

/// 编辑器里“会调用：…”那一行（ADR 046 D9）：照编辑器里现在这份程序（还没存）算，`{tools, needsConfirm, error}`，存的
/// 按钮照 `needsConfirm` 写“保存”还是“允许并保存”。`confirmed` 是正在改的那个自动化存着的确认：程序和存着的一样才算数
/// （存的时候程序一变，确认就作废）。工具名不是直接写的：`tools` 为空，`error` 说清楚（这样存不进来）。
pub(super) fn preview(source: &str, stored: Option<&Automation>, rules: &ToolRules) -> Value {
    let confirmed = stored
        .filter(|a| a.action.source().trim() == source.trim())
        .map(|a| a.confirmed.clone())
        .unwrap_or_default();
    let (lines, error) = match rules.lines_of(source, &confirmed) {
        Ok(lines) => (lines, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let mut object = serde_json::Map::new();
    add_tools(&mut object, &lines);
    object.insert("error".into(), json!(error));
    Value::Object(object)
}

/// 保存（新建或按 id 覆盖）；程序先检查语法。游戏事件触发按合并后的事件目录校验（插件登记的也认得）；
/// 触发里的事现在不会发生时（例如英雄联盟插件关着）照常保存，结果里多一项 `triggerNotes` 说清楚（原则 21）；
/// 开了一局一次或冷却、程序又读了事件填的参数时也在 `triggerNotes` 里提醒一句（[`library::trigger_hints`]，不拦）。
/// 程序里调了要确认的工具时，结果的 `needsConfirm` 是 true（她存的：告诉玩家去「自动化」页点“允许”，ADR 046 D9）。
pub fn save(app: &AppHandle, draft: AutomationDraft, by: CreatedBy) -> Result<Value, String> {
    let (saved, notes) = store(app, draft, by)?;
    Ok(saved_json(&saved, &notes, &ToolRules::now(app)))
}

/// 保存结果的形状：[`describe`]（带源码），有关于触发的提醒时加 `triggerNotes`（现在不会发生的事、条件写在程序里
/// 会白白用掉次数和冷却）。
pub(super) fn saved_json(saved: &Automation, notes: &[String], rules: &ToolRules) -> Value {
    let mut value = describe(saved, true, rules);
    if let (false, Some(object)) = (notes.is_empty(), value.as_object_mut()) {
        object.insert("triggerNotes".into(), json!(notes));
    }
    value
}

/// 存下草稿（[`save`] 和「自动化」页的保存共用）：返回存好的定义和关于触发的提醒（[`saved_json`] 的 `triggerNotes`）。
pub(super) fn store(
    app: &AppHandle,
    mut draft: AutomationDraft,
    by: CreatedBy,
) -> Result<(Automation, Vec<String>), String> {
    let AutomationBody::Program(program) = &mut draft.action;
    program.source = check_source(&program.source)?.to_string();
    store_draft_images(&mut draft)?;
    let events = {
        let settings = app
            .state::<crate::SharedState>()
            .settings
            .read()
            .unwrap()
            .clone();
        crate::foundation::bus::event_catalog(&settings)
    };
    let saved = library(app)?.save(draft, by, &events)?;
    // 「自动化」页订阅总线上的 `automation.saved` 刷新（ADR 057 第 3 期；以前另发 `kotone://automations-updated`）
    crate::foundation::bus::publish_kotone(
        "automation.saved",
        json!({"id": saved.id, "name": saved.name}),
    );
    let mut notes = match &saved.on {
        Some(kotone_script::triggers::Trigger::Event(on)) => events.notes(on),
        // 状态条件触发（ADR 075 第 3 期审查）：照保存这一刻的快照求一次，交给 on.when 的线程当初始状态（保存以后、装上以前
        // 变真的照样触发），求不出来、已经成立的各提醒一句；然后马上叫醒线程对表
        Some(kotone_script::triggers::Trigger::State(_)) => {
            on_when::saved(&saved, kotone_core::state::global())
        }
        None => Vec::new(),
    };
    notes.extend(library::trigger_hints(&saved, &events));
    on_when::wake();
    hotkeys_follow(app);
    switches_follow(app);
    Ok((saved, notes))
}

/// 自动化存了、删了、允许了、确认作废了：运行它的热键按了做得成做不成可能变了（`hotkeys::automation_state`，ADR 063
/// 第 2 期审查后：做不成的不登记、键照常给游戏），重新算一遍谁登记。表里没有运行自动化的热键什么都不做。
pub(super) fn hotkeys_follow(app: &AppHandle) {
    let Some(state) = app.try_state::<crate::SharedState>() else {
        return;
    };
    let settings = state.settings.read().unwrap().clone();
    let runs_automations = settings.hotkeys.bindings.iter().any(|b| {
        matches!(
            b.action(),
            Some(kotone_core::hotkey_custom::Action::Automation { .. })
        )
    });
    if !runs_automations {
        return;
    }
    if let Some(manager) = app.try_state::<crate::foundation::hotkey::HotkeyManager>() {
        manager.apply_app_hotkeys(&settings);
    }
}

/// 自带自动化开关通知（收尾小修 11f，锚点原则 5）：自动化库每次变了（「自动化」页开关、`config.set` 和它的撤销、`automation.delete`
/// 关掉实例、改源码复制、升级时重新交一遍、卸掉插件）以后，把每个插件带的每条自动化在不在用交给插件宿主
/// （[`follow_switches`]），宿主和上一次比，变了才通知那个插件。和 [`hotkeys_follow`] 一起调。
pub(super) fn switches_follow(app: &AppHandle) {
    let Some(host) = crate::plugins::host::host() else {
        return;
    };
    let Some(library) = app
        .try_state::<AutomationManager>()
        .and_then(|m| m.library.clone().ok())
    else {
        return;
    };
    follow_switches(host, &library);
}

/// [`switches_follow`] 的那一半（不要 `AppHandle`，测试直接调）：库里现在装着的插件，每个交一份全量
/// （[`AutomationLibrary::plugin_switches`]）。宿主里有、库里没有它带的自动化的插件不交（宿主没说过，插件当都开着）。
pub(crate) fn follow_switches(host: &kotone_plugin::host::PluginHost, library: &AutomationLibrary) {
    let all = library.plugin_switches();
    for id in host.ids() {
        if let Some(switches) = all.get(&id) {
            host.set_automation_switches(&id, switches.clone());
        }
    }
}

/// 配置目录用（ADR 073 第 3 期）：自动化库里现在装着的插件带的自动化的参数（目录项）和每个实例改过的值。库还没打开（测试、
/// 打开失败）时是空的。
pub(crate) fn config_parts(
    app: &AppHandle,
) -> (
    Vec<kotone_core::config::registry::Entry>,
    serde_json::Map<String, Value>,
) {
    match app
        .try_state::<AutomationManager>()
        .and_then(|m| m.library.clone().ok())
    {
        Some(library) => (library.config_entries(), library.changed_params()),
        None => Default::default(),
    }
}

/// 配置目录用（收尾小修 11c）：现在装着的插件带的每条自动化开不开（实例 id → true/false）。库还没打开时是空的（开关照默认读）。
pub(crate) fn config_switches(app: &AppHandle) -> serde_json::Map<String, Value> {
    app.try_state::<AutomationManager>()
        .and_then(|m| m.library.clone().ok())
        .map(|library| library.switches())
        .unwrap_or_default()
}

pub fn get(app: &AppHandle, id: &str) -> Result<Value, String> {
    let rules = ToolRules::now(app);
    library(app)?
        .get(id)
        .map(|a| describe(&a, true, &rules))
        .ok_or_else(|| format!("找不到自动化 {id}"))
}

pub fn list_saved(app: &AppHandle) -> Result<Value, String> {
    let list = library(app)?.list();
    let now = kotone_core::clock::now_ms();
    let rules = ToolRules::now(app);
    Ok(json!({
        "automations": list.iter().map(|a| {
            let mut value = describe(a, false, &rules);
            // 定时的下一次（界面显示“下次 08:00”）
            let next = a.schedule.as_ref().filter(|s| s.enabled)
                .and_then(|s| kotone_script::schedule::cron::Cron::parse(&s.cron).ok())
                .and_then(|cron| kotone_script::schedule::cron::next_run_ms(&cron, now));
            if let (Some(next), Some(object)) = (next, value.as_object_mut()) {
                object.insert("nextRunAtMs".into(), json!(next));
            }
            value
        }).collect::<Vec<_>>(),
        "max": kotone_script::library::MAX_AUTOMATIONS,
    }))
}

/// 删掉一条普通自动化。插件带的自动化（实例，ADR 067 第 2 期）删不掉：**删就是关**，返回 false。
pub fn delete(app: &AppHandle, id: &str) -> Result<bool, String> {
    let library = library(app)?;
    if library.is_instance(id) {
        set_instance(app, id, Some(false), None)?;
        return Ok(false);
    }
    let deleted = library.delete(id)?;
    if deleted {
        // 「自动化」页订阅总线上的 `automation.deleted` 刷新
        crate::foundation::bus::publish_kotone("automation.deleted", json!({"id": id}));
        hotkeys_follow(app);
        switches_follow(app);
    }
    Ok(deleted)
}

/// 开关插件带的自动化、改它的参数（ADR 067 第 2 期；「自动化」页、插件页、工具 `automation.set_params`）。返回改好的样子（[`describe`]，
/// 带源码）。
pub fn set_instance(
    app: &AppHandle,
    id: &str,
    enabled: Option<bool>,
    params: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let updated = library(app)?.set_instance(id, enabled, params)?;
    let _ = app.emit("kotone://automations-updated", ());
    hotkeys_follow(app);
    switches_follow(app);
    Ok(describe(&updated, true, &ToolRules::now(app)))
}

/// 记下这段程序可以调现在要确认的工具（[`ToolRules::to_confirm`]；核对的是 `automation` 这份程序，期间被改了就不认）。
/// 没有要确认的什么都不写。
pub(super) fn confirm_tools(
    app: &AppHandle,
    automation: &Automation,
    rules: &ToolRules,
) -> Result<Automation, String> {
    let map = rules.to_confirm(automation.action.source());
    if map.is_empty() {
        return Ok(automation.clone());
    }
    let confirmed = library(app)?.confirm(&automation.id, automation.action.source(), map)?;
    let _ = app.emit("kotone://automations-updated", ());
    hotkeys_follow(app);
    switches_follow(app);
    kotone_core::log::log(&format!(
        "automation {}: 玩家允许了 {}",
        confirmed.id,
        confirmed
            .confirmed
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join("、")
    ));
    Ok(confirmed)
}

/// 第三方插件的配置变了、删掉了（`plugins::host::third_party::forget_rules`）：自动化上对它的工具的确认也作废（ADR 046 D3，
/// 和热键一样）。`prefix` 带点（`demo.`）。
pub fn forget_confirmations(app: &AppHandle, prefix: &str) {
    let Some(manager) = app.try_state::<AutomationManager>() else {
        return;
    };
    let Ok(library) = &manager.library else {
        return;
    };
    match library.forget_confirmations(prefix) {
        Ok(true) => {
            kotone_core::log::log(&format!("automation: 清掉了对 {prefix}* 的确认"));
            let _ = app.emit("kotone://automations-updated", ());
            hotkeys_follow(app);
            switches_follow(app);
        }
        Ok(false) => {}
        Err(error) => {
            kotone_core::log::log(&format!("automation: 对 {prefix}* 的确认没清掉：{error}"))
        }
    }
}

/// 卸载插件以后（ADR 067 第 2 期）：它的实例全部去掉；`keep_copies` 是 false（玩家选了不留）时连复制出来的普通自动化也删。
pub(crate) fn plugin_removed(app: &AppHandle, plugin: &str, keep_copies: bool) {
    match library(app).and_then(|library| library.remove_plugin(plugin, !keep_copies)) {
        Ok(dropped) => {
            for id in dropped {
                crate::foundation::bus::publish_kotone("automation.deleted", json!({"id": id}));
            }
            let _ = app.emit("kotone://automations-updated", ());
            hotkeys_follow(app);
            switches_follow(app);
        }
        Err(why) => kotone_core::log::log(&format!("卸载插件 {plugin} 时自动化没清干净：{why}")),
    }
}
