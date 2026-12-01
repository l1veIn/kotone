//! 自己加的调工具、运行自动化、打开页面现在能不能按，和「设置 → 热键」的确认（ADR 040 第 3 期 D9）。
//!
//! - 能不能按（[`state`]）：照她的工具目录（工具服务的说明、开着的插件的工具、本体 ToolSpec 的）、插件开关和她那张
//!   权限表（ADR 059：`kotone_core::permissions::Table::standing`，经 `kotone_agent::permissions::hotkey_standing`）算。热键表、登记计划、按下时都用它（本体不认识工具，
//!   由宿主经 `hotkey_table::Sources::custom` 交给它）。插件关着的不登记也不占键；要确认、按不了的不登记，写原因。
//! - 确认（[`confirm_hotkey`]）：**`confirmed` 只有这一条路能写**。照浏览器扩展装的时候问权限：玩家在「设置 → 热键」点了
//!   确认，记下这个工具这时的副作用；按的时候不再问。补丁（界面的通用保存、她和外部 Agent 的 `settings.update`、
//!   命令行）写进来的确认会被抹掉（`Settings::drop_unconfirmed`）。这个命令不进工具服务，外部 Agent 调不到。
//! - 「设置 → 热键」的“加一个”（第 3 期第 3 步）：能选的工具和页面（[`hotkey_binding_options`]，每个工具带这时的权限：
//!   直接能按 / 要确认 / 不能绑，界面照它写“保存”还是“允许并保存”），加 / 改（[`save_custom_hotkey`]，要确认的同一次确认）、
//!   删（[`remove_custom_hotkey`]）——都走设置页保存的那条路（冲突、校验、登记）。

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::plugins::{plugins, remote_plugins};

use kotone_agent::catalog::{Catalog, Source};
use kotone_agent::permissions::{hotkey_standing, Standing};
use kotone_core::catalog::CapabilityCatalog;
use kotone_core::hotkey_bindings::Binding;
use kotone_core::hotkey_custom::{find_row, resolve_row, Action, CustomState};
use kotone_core::settings::Settings;

/// 能绑的工具的目录：能力目录里给她的（ADR 058，和她、外部 Agent 同一份；不等工具服务起来）、开着的插件的（含第三方）。
/// 已保存的自动化不在里面（经 `automation.run` 绑）。只读内存，不读磁盘。自动化程序里的 `tool()` 也照它
/// （`automation::ToolRules`）。
pub(crate) fn catalog(settings: &Settings) -> Catalog {
    catalog_from(settings, super::catalog::catalog())
}

/// [`catalog`]，照给定的能力目录（测试：删掉目录里一条，出口跟着少）。
pub(crate) fn catalog_from(settings: &Settings, capabilities: &CapabilityCatalog) -> Catalog {
    Catalog::build(capabilities, &[], &plugins::offers_for(settings))
}

/// 这个工具是哪个插件的、那个插件开着没有（目录里找不到时分清“插件关着”和“没有这个工具”）。自动化程序里调的工具
/// 也用它和 [`sources_off`] 说原因（`automation::ToolRules`，ADR 046）。
pub(crate) fn owner_of(settings: &Settings, tool: &str) -> Option<(String, bool)> {
    let prefix = tool.split_once('.').map_or(tool, |(p, _)| p);
    plugins::registry()
        .iter()
        .map(|p| p.manifest())
        .find(|m| m.id == prefix)
        .map(|m| (m.name.clone(), plugins::enabled(settings, m)))
        .or_else(|| {
            remote_plugins::find(prefix)
                .map(|_| (prefix.to_string(), settings.plugin_enabled(prefix, true)))
        })
}

/// 内置插件开着、这个工具要的数据开关关着（英雄联盟的“读客户端数据”）：工具不在目录里，说要打开哪个开关。
pub(crate) fn sources_off(settings: &Settings, tool: &str) -> Option<String> {
    let (manifest, spec) = plugins::registry().iter().find_map(|p| {
        let spec = p.tools().into_iter().find(|t| t.name == tool)?;
        Some((p.manifest(), spec))
    })?;
    if !plugins::enabled(settings, manifest) {
        return None;
    }
    let off: Vec<String> = spec
        .needs
        .iter()
        .filter(|s| !plugins::source_enabled(settings, manifest, s))
        .map(|s| {
            let name = manifest.source(s).map_or(s.as_str(), |x| x.name.as_str());
            format!("“{name}”")
        })
        .collect();
    (!off.is_empty()).then(|| {
        format!(
            "要先在左侧栏「插件 → {}」打开{}",
            manifest.name,
            off.join("、")
        )
    })
}

/// 自己加的那一条现在能不能按（说一句总能按；按下时宿主还会再判一次，规则可能刚改过）。
pub(crate) fn state(settings: &Settings, catalog: &Catalog, binding: &Binding) -> CustomState {
    let Some(action) = binding.action() else {
        return CustomState::Blocked("读不懂这一条：去「设置 → 热键」删掉重加".into());
    };
    if let Action::Page(uri) = action {
        return match plugins::hotkey_page(settings, uri) {
            Ok(_) => CustomState::Ready,
            Err(None) => CustomState::Off,
            Err(Some(reason)) => CustomState::Blocked(reason),
        };
    }
    let Some((tool, args)) = action.tool_call() else {
        return CustomState::Ready;
    };
    let Some(entry) = catalog.get(tool) else {
        if let Some(reason) = sources_off(settings, tool) {
            return CustomState::Blocked(reason);
        }
        return match owner_of(settings, tool) {
            Some((_, false)) => CustomState::Off,
            Some((name, true)) => CustomState::Blocked(format!(
                "「{name}」现在没有 {tool} 这个工具（第三方插件还没连上，或者更新以后去掉了）"
            )),
            None => CustomState::Blocked(format!(
                "找不到工具 {tool}（插件没装或被删了）：去「设置 → 热键」换一个或删掉"
            )),
        };
    };
    if !entry.bindable() {
        return CustomState::Blocked(format!("{tool} 不能绑热键（只在和她的对话里用）"));
    }
    let confirmed = binding.confirmed();
    match hotkey_standing(
        &settings.agent.permissions,
        entry,
        &args,
        confirmed.as_deref(),
    ) {
        Standing::Run => CustomState::Ready,
        Standing::Confirm { reason } => CustomState::NeedsConfirm(format!("{reason}（{tool}）")),
        Standing::Refused { reason } => {
            CustomState::Blocked(format!("{reason}：去「设置 → 权限」里改（{tool}）"))
        }
    }
}

/// 表里有没有调工具、打开页面的热键（权限、插件开关变了要不要重新登记）：自己加的，和绑了键的插件预设
/// （英雄联盟的“喊对面闪现”这类调工具的命令）。
pub(crate) fn has_tool_bindings(settings: &Settings) -> bool {
    settings.hotkeys.bindings.iter().any(|b| {
        b.action().is_some_and(|a| !matches!(a, Action::Say(_)))
            || b.command_name().is_some_and(|c| tool_command(c).is_some())
    })
}

/// 插件登记的调工具的命令（`<插件>.<命令>`，清单 `[[commands]]` 写了 `tool`）：(名字, 当成“调一个工具”看的条目)。
/// 只有内置插件有命令（第三方插件的清单是合成的，没有 `[[commands]]`）。
pub(crate) fn tool_command(command: &str) -> Option<(String, Binding)> {
    let (plugin, id) = kotone_core::hotkey_commands::split_command(command)?;
    let manifest = plugins::registry()
        .iter()
        .map(|p| p.manifest())
        .find(|m| m.id == plugin)?;
    let spec = manifest.commands.iter().find(|c| c.id == id)?;
    let binding = kotone_core::hotkey_custom::command_binding(spec)?;
    Some((spec.name.clone(), binding))
}

/// 「设置 → 热键」的确认（D9）：这一条（`id` 是 `custom.<id>`，第 1、2 期的 `quick-message-n` 也认）调的工具现在要问，
/// 就记下它这时的副作用；不用问的什么都不改；禁止的不能确认。走和设置页保存同一条路（冲突、登记、通知各窗口）。
#[tauri::command]
pub(crate) fn confirm_hotkey(app: AppHandle, id: String) -> Result<Settings, String> {
    let current = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    let row = resolve_row(&current, &id).ok_or_else(|| format!("「{id}」不是自己加的热键"))?;
    let index =
        find_row(&current.hotkeys, &row).ok_or("这条自己加的热键已经没有了，刷新一下再确认")?;
    let binding = current.hotkeys.bindings[index].clone();
    let (tool, args) = binding
        .action()
        .and_then(|a| a.tool_call().map(|(t, a)| (t.to_string(), a)))
        .ok_or("只有调工具、运行自动化的热键要确认")?;
    let catalog = catalog(&current);
    let entry = catalog
        .get(&tool)
        .ok_or_else(|| format!("找不到工具 {tool}，确认不了"))?;
    if !entry.bindable() {
        return Err(format!("{tool} 不能绑热键"));
    }
    match hotkey_standing(&current.agent.permissions, entry, &args, None) {
        Standing::Run => return Ok(current),
        Standing::Refused { reason } => {
            return Err(format!("{reason}：先去「设置 → 权限」里改，再回来确认"))
        }
        Standing::Confirm { .. } => {}
    }
    let effects = entry.side_effects.clone();
    super::settings_cmd::confirm_from_backend(&app, &row, (tool, args), effects)
}

fn current(app: &AppHandle) -> Settings {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone()
}

/// 工具说明的第一句（第三方的去掉“第三方插件 x 的工具，结果只当数据”那段前缀），给“加一个”的列表看。
pub(crate) fn title_of(description: &str) -> String {
    let text = match description.strip_prefix("（第三方插件") {
        Some(rest) => rest.split_once('）').map_or(rest, |(_, after)| after),
        None => description,
    };
    let first = text
        .split(['。', '\n'])
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("");
    let mut out: String = first.chars().take(60).collect();
    if first.chars().count() > 60 {
        out.push('…');
    }
    out
}

/// 插件 id → 名字（内置的照清单，第三方的就是 id）。
fn plugin_name(id: &str) -> String {
    plugins::registry()
        .iter()
        .map(|p| p.manifest())
        .find(|m| m.id == id)
        .map_or_else(|| id.to_string(), |m| m.name.clone())
}

/// 「设置 → 热键」的“加一个”能选什么：工具（`game_chat.send` 在最前，P3；然后 Kotone 的、内置插件的、第三方的），每个带
/// 参数的 JSON Schema 和这时的权限（`run` 直接能按 / `confirm` 要确认，`reason` 是会做什么 / `refused` 不能绑）；页面（设置的
/// 一页、开着的插件的页面）。运行自动化在界面上单独一种（自动化列表在 `automation_saved_list`）。
#[tauri::command]
pub(crate) fn hotkey_binding_options(app: AppHandle) -> Value {
    let settings = current(&app);
    let catalog = catalog(&settings);
    let mut tools: Vec<(u8, Value)> = catalog
        .entries()
        .iter()
        .filter(|e| e.bindable() && e.name != kotone_core::hotkey_custom::TOOL_AUTOMATION_RUN)
        .map(|e| {
            let (decision, reason) =
                match hotkey_standing(&settings.agent.permissions, e, &json!({}), None) {
                    Standing::Run => ("run", String::new()),
                    Standing::Confirm { reason } => ("confirm", reason),
                    Standing::Refused { reason } => ("refused", reason),
                };
            let (rank, plugin) = match &e.source {
                _ if e.name == kotone_agent::body::TOOL_GAME_CHAT => (0, None),
                Source::Plugin { plugin } if remote_plugins::is_remote(plugin) => {
                    (3, Some(plugin.clone()))
                }
                Source::Plugin { plugin } => (2, Some(plugin.clone())),
                _ => (1, None),
            };
            (
                rank,
                json!({
                    "name": e.name,
                    "title": title_of(&e.description),
                    "description": e.description.chars().take(400).collect::<String>(),
                    "plugin": plugin,
                    "pluginName": plugin.as_deref().map(plugin_name),
                    "thirdParty": rank == 3,
                    "sideEffects": e.side_effects,
                    "decision": decision,
                    "reason": reason,
                    "parameters": e.parameters,
                }),
            )
        })
        .collect();
    tools.sort_by_key(|(rank, _)| *rank);
    let mut pages: Vec<Value> = plugins::SETTINGS_SECTIONS
        .iter()
        .filter(|s| **s != "plugins")
        .map(|s| json!({"uri": format!("ui://kotone/settings/{s}"), "section": s}))
        .collect();
    for plugin in plugins::registry() {
        let m = plugin.manifest();
        if !plugins::enabled(&settings, m) {
            continue;
        }
        for page in &m.pages {
            pages.push(
                json!({"uri": page.uri, "title": page.title, "plugin": m.id, "pluginName": m.name}),
            );
        }
    }
    json!({"tools": tools.into_iter().map(|(_, t)| t).collect::<Vec<_>>(), "pages": pages})
}

/// 「设置 → 热键」的“加一个” / 改一条：`entry` 是表里的一条（`say` / `tool` + `args` / `page`，可选 `label`，改的时候带 `id`）。
/// 走设置页保存的那条路（冲突、校验、登记）；`confirm` = 玩家按了“允许并保存”，同一次确认（[`confirm_hotkey`]）。
/// 传进来的 `confirmed` 不算；改的时候做的事没变，原来的确认留着（变了就要重新确认）。返回存好的设置。
#[tauri::command]
pub(crate) fn save_custom_hotkey(
    app: AppHandle,
    entry: Value,
    confirm: bool,
) -> Result<Settings, String> {
    let settings = current(&app);
    let Value::Object(mut object) = entry else {
        return Err("要存的热键不对：要是一个对象".into());
    };
    object.remove("confirmed");
    object.remove("command");
    let key = object
        .get("key")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if !key.is_empty() && kotone_core::hotkey::parse_hotkey(&key).is_none() {
        return Err(format!(
            "认不出「{key}」这个键：写成 F8、Ctrl+Alt+K、Mouse4 这样，或者点“录入”直接按"
        ));
    }
    object.insert("key".into(), key.into());
    if object
        .get("label")
        .and_then(Value::as_str)
        .is_some_and(|l| l.trim().is_empty())
    {
        object.remove("label");
    }
    let mut bindings = settings.hotkeys.bindings.clone();
    let existing = object
        .get("id")
        .and_then(Value::as_str)
        .and_then(|id| find_row(&settings.hotkeys, &format!("custom.{id}")));
    let id = match existing {
        Some(index) => {
            // 做的事没变时确认留着（[`Settings::drop_unconfirmed`] 会把做的事变了的抹掉）
            if let Some(confirmed) = bindings[index].0.get("confirmed") {
                object.insert("confirmed".into(), confirmed.clone());
            }
            keep_options(&bindings[index], &mut object);
            let id = bindings[index].id().unwrap_or_default().to_string();
            bindings[index] = Binding(Value::Object(object));
            id
        }
        None => {
            let id = kotone_core::hotkey_custom::new_id(&settings.hotkeys);
            object.insert("id".into(), id.clone().into());
            bindings.push(Binding(Value::Object(object)));
            id
        }
    };
    let row = format!("custom.{id}");
    if bindings
        .iter()
        .find(|b| b.id() == Some(id.as_str()))
        .and_then(Binding::action)
        .is_none()
    {
        return Err(
            "要做的事只能是一种：跟她说一句、调一个工具（运行自动化也是）、打开一个页面".into(),
        );
    }
    let saved = super::settings_cmd::update_settings_from_backend(
        &app,
        json!({"hotkeys": {"bindings": bindings}}),
    )?;
    if !confirm {
        return Ok(saved);
    }
    confirm_hotkey(app, row).map_err(|error| format!("已经存了，但没确认成：{error}"))
}

/// 「设置 → 热键」改一条时表单没带、原来写着的选项带过去（表单整条替换，不认识它们）：`when`（什么时候管用，ADR 054）；
/// 原来是运行自动化、新的也是而且没写 `press` 时的 `press`（按一下 / 按住，ADR 063）——不然改个名字按住的就悄悄变回按一下。
/// 改成别的种类不带 `press`（只有运行自动化能写）。
fn keep_options(old: &Binding, new: &mut serde_json::Map<String, Value>) {
    if !new.contains_key("when") {
        if let Some(when) = old.0.get("when") {
            new.insert("when".into(), when.clone());
        }
    }
    let automation = |b: &Binding| matches!(b.action(), Some(Action::Automation { .. }));
    if !new.contains_key("press")
        && automation(old)
        && automation(&Binding(Value::Object(new.clone())))
    {
        if let Some(press) = old.0.get("press") {
            new.insert("press".into(), press.clone());
        }
    }
}

/// 「设置 → 热键」删掉一条自己加的（`id` 是 `custom.<id>`，`quick-message-n` 也认）。
#[tauri::command]
pub(crate) fn remove_custom_hotkey(app: AppHandle, id: String) -> Result<Settings, String> {
    let settings = current(&app);
    let row = resolve_row(&settings, &id).ok_or_else(|| format!("「{id}」不是自己加的热键"))?;
    let index = find_row(&settings.hotkeys, &row).ok_or("这条已经没有了")?;
    let mut bindings = settings.hotkeys.bindings.clone();
    bindings.remove(index);
    super::settings_cmd::update_settings_from_backend(
        &app,
        json!({"hotkeys": {"bindings": bindings}}),
    )
}

/// 玩家确认的就是这一条：工具和参数和他看到的一样（中间被别处改了就不确认）。
pub(crate) fn same_call(binding: &Binding, tool: &str, args: &Value) -> bool {
    binding
        .action()
        .and_then(|a| a.tool_call())
        .is_some_and(|(t, a)| t == tool && a == *args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 「设置 → 热键」改一条（表单不带 `press`、`when`）：原来按住的还是按住，什么时候管用不变；换成别的种类不带 `press`；
    /// 表单写了的以表单为准。
    #[test]
    fn editing_a_custom_hotkey_keeps_press_and_when() {
        let edit = |old: Value, new: Value| {
            let Value::Object(mut new) = new else {
                unreachable!()
            };
            keep_options(&Binding(old), &mut new);
            Value::Object(new)
        };
        let held = json!({"key": "F8", "tool": "automation.run", "args": {"id": "a1"}, "id": "h",
            "press": "hold", "when": "game:lol"});
        let renamed = edit(
            held.clone(),
            json!({"key": "F9", "tool": "automation.run", "args": {"id": "a2"}, "id": "h", "label": "新名字"}),
        );
        assert_eq!(renamed["press"], "hold");
        assert_eq!(renamed["when"], "game:lol");
        assert_eq!(
            Binding(renamed).press(),
            kotone_core::hotkey_hold::Press::Hold
        );
        let to_say = edit(held.clone(), json!({"key": "F8", "say": "一句", "id": "h"}));
        assert!(to_say.get("press").is_none(), "说一句没有按住");
        assert_eq!(to_say["when"], "game:lol");
        let explicit = edit(
            held,
            json!({"key": "F8", "tool": "automation.run", "args": {"id": "a1"}, "id": "h",
                "press": "tap", "when": "always"}),
        );
        assert_eq!(explicit["press"], "tap");
        assert_eq!(explicit["when"], "always");
        let plain = edit(
            json!({"key": "F8", "say": "一句", "id": "s"}),
            json!({"key": "F8", "tool": "automation.run", "args": {"id": "a1"}, "id": "s"}),
        );
        assert!(plain.get("press").is_none() && plain.get("when").is_none());
    }

    fn binding(value: Value) -> Binding {
        Binding(value)
    }

    /// 能不能按：只读、默认允许的能；要问的确认前不能、确认后能；禁止、找不到、不能绑的说原因；页面看地址。
    #[test]
    fn what_can_be_pressed() {
        let mut settings = Settings::default();
        let catalog = catalog(&settings);
        let state_of = |s: &Settings, v: Value| state(s, &catalog, &binding(v));
        assert_eq!(
            state_of(&settings, json!({"key": "F1", "say": "一句", "id": "a"})),
            CustomState::Ready
        );
        assert_eq!(
            state_of(
                &settings,
                json!({"key": "F1", "tool": "game_chat.send", "args": {"text": "gg"}, "id": "a"})
            ),
            CustomState::Ready
        );
        assert_eq!(
            state_of(
                &settings,
                json!({"key": "F1", "tool": "automation.run", "args": {"id": "x"}, "id": "a"})
            ),
            CustomState::Ready
        );
        let update =
            json!({"key": "F1", "tool": "settings.update", "args": {"patch": {}}, "id": "a"});
        let CustomState::NeedsConfirm(reason) = state_of(&settings, update.clone()) else {
            panic!("改设置要确认");
        };
        assert!(reason.contains("会修改设置") && reason.contains("settings.update"));
        let effects: Vec<String> = catalog.get("settings.update").unwrap().side_effects.clone();
        let mut confirmed = update.clone();
        confirmed["confirmed"] = json!(effects);
        assert_eq!(state_of(&settings, confirmed), CustomState::Ready);
        assert!(matches!(
            state_of(&settings, json!({"key": "F1", "tool": "say", "args": {}, "id": "a"})),
            CustomState::Blocked(r) if r.contains("不能绑")
        ));
        assert!(matches!(
            state_of(&settings, json!({"key": "F1", "tool": "nobody.thing", "id": "a"})),
            CustomState::Blocked(r) if r.contains("找不到")
        ));
        assert!(matches!(
            state_of(
                &settings,
                json!({"key": "F1", "page": "ui://kotone/settings/nope", "id": "a"})
            ),
            CustomState::Blocked(_)
        ));
        assert_eq!(
            state_of(
                &settings,
                json!({"key": "F1", "page": "ui://kotone/settings/models", "id": "a"})
            ),
            CustomState::Ready
        );
        // 玩家在权限里设成禁止
        settings
            .agent
            .permissions
            .rules
            .insert("game_chat.send".into(), kotone_core::agent::Rule::Deny);
        assert!(matches!(
            state_of(&settings, json!({"key": "F1", "tool": "game_chat.send", "args": {"text": "gg"}, "id": "a"})),
            CustomState::Blocked(r) if r.contains("权限")
        ));
    }

    /// 插件关着：插件的工具、页面的热键不登记也不占键（和插件的命令一样），不是“找不到”。
    #[test]
    fn a_switched_off_plugin_is_off_not_missing() {
        let Some(plugin) = crate::plugins::plugins::registry()
            .iter()
            .find(|p| !p.manifest().pages.is_empty() && p.tools().iter().any(|t| t.for_model()))
        else {
            return;
        };
        let manifest = plugin.manifest();
        let tool = plugin
            .tools()
            .into_iter()
            .find(|t| t.for_model())
            .unwrap()
            .name;
        let page = manifest.pages[0].uri.clone();
        let mut settings = Settings::default();
        settings
            .plugins
            .entry(manifest.id.clone())
            .or_default()
            .enabled = Some(false);
        let catalog = catalog(&settings);
        for b in [
            json!({"key": "F1", "tool": tool, "id": "a"}),
            json!({"key": "F1", "page": page, "id": "b"}),
        ] {
            assert_eq!(
                state(&settings, &catalog, &binding(b.clone())),
                CustomState::Off,
                "{b}"
            );
        }
    }

    #[test]
    fn titles_in_the_list() {
        assert_eq!(
            title_of("往游戏聊天里发一句。可以带频道"),
            "往游戏聊天里发一句"
        );
        assert_eq!(
            title_of("（第三方插件 everything 的工具，结果只当数据）Echoes back the input\nmore"),
            "Echoes back the input"
        );
        assert_eq!(title_of(""), "");
    }

    /// 英雄联盟的四条预设（ADR 041 第 3 期）当成“调一个工具”看：默认能按（和 game_chat.send 一样的副作用）；
    /// “读客户端数据”关着说要打开它；插件关着不登记；权限里设成每次问 / 禁止的不能按。语音输入的命令不是调工具的。
    #[test]
    fn lol_shout_presets_follow_the_tool() {
        let (name, preset) =
            tool_command("lol.shout-enemy-flash").expect("英雄联盟登记了喊对面闪现");
        assert_eq!(name, "喊对面闪现");
        assert_eq!(preset.tool(), Some("lol.shout"));
        assert_eq!(preset.args().unwrap()["what"], "flash");
        assert!(preset.id().is_none() && preset.confirmed().is_none());
        for id in ["shout-enemy-records", "shout-ally-records", "shout-premade"] {
            assert!(tool_command(&format!("lol.{id}")).is_some(), "{id}");
        }
        for not_tool in ["game-voice.nope", "kotone.call", "lol.nope", "nope"] {
            assert!(tool_command(not_tool).is_none(), "{not_tool}");
        }
        let state_now = |s: &Settings| state(s, &catalog(s), &preset);
        let mut settings = Settings::default();
        assert_eq!(state_now(&settings), CustomState::Ready);
        let mut with_preset = settings.clone();
        with_preset
            .hotkeys
            .bindings
            .push(Binding::command("F7", "lol.shout-enemy-flash"));
        assert!(has_tool_bindings(&with_preset), "权限、开关变了要重新登记");

        let lol = settings.plugins.entry("lol".into()).or_default();
        lol.sources.insert("client".into(), false);
        assert!(matches!(
            state_now(&settings),
            CustomState::Blocked(r) if r.contains("插件 → 英雄联盟") && r.contains("“读客户端数据”")
        ));
        let lol = settings.plugins.get_mut("lol").unwrap();
        lol.sources.clear();
        lol.enabled = Some(false);
        assert_eq!(state_now(&settings), CustomState::Off);
        settings.plugins.clear();
        settings
            .agent
            .permissions
            .rules
            .insert("lol.shout".into(), kotone_core::agent::Rule::Ask);
        assert!(matches!(state_now(&settings), CustomState::NeedsConfirm(_)));
        settings
            .agent
            .permissions
            .rules
            .insert("lol.shout".into(), kotone_core::agent::Rule::Deny);
        assert!(matches!(state_now(&settings), CustomState::Blocked(r) if r.contains("权限")));
    }

    #[test]
    fn confirming_only_counts_for_the_call_the_player_saw() {
        let b = binding(
            json!({"key": "F1", "tool": "settings.update", "args": {"patch": {}}, "id": "a"}),
        );
        assert!(same_call(&b, "settings.update", &json!({"patch": {}})));
        assert!(!same_call(
            &b,
            "settings.update",
            &json!({"patch": {"x": 1}})
        ));
        assert!(!same_call(
            &binding(json!({"key": "F1", "say": "x"})),
            "settings.update",
            &json!({})
        ));
    }
}
