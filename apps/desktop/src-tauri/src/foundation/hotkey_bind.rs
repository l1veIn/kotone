//! 自己加的热键现在能不能按，和「设置 → 热键」的“加一个热键”（ADR 040 第 3 期；ADR 063：只剩两种）。
//!
//! - 能不能按（[`state`]）：叫她带一句话总能按；运行一条自动化照她那张权限表里 `automation.run` 的规则（ADR 059：
//!   `kotone_core::permissions::Table::standing`，经 `kotone_agent::permissions::hotkey_standing`）——允许的能按，每次问、禁止的
//!   按不了（热键上没法问；ADR 063 删了绑的时候确认，自动化调的工具在「自动化」页确认）；以前加的“调一个工具”和插件登记的
//!   调工具的命令照这个工具的规则判，同样要问的按不了。热键表、登记计划、按下时都用它（本体不认识工具，由宿主经
//!   `hotkey_table::Sources::custom` 交给它）。插件关着的不登记也不占键；按不了的不登记，写原因。
//! - “加一个热键” / 改一条（[`save_custom_hotkey`]：叫她带一句话、运行一条自动化，按一下 / 按住）、删（[`remove_custom_hotkey`]）
//!   ——都走设置页保存的那条路（冲突、校验、登记）。

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::plugins::plugins;

use kotone_agent::catalog::Catalog;
use kotone_agent::permissions::{hotkey_standing, Standing};
use kotone_core::catalog::CapabilityCatalog;
use kotone_core::hotkey_bindings::Binding;
use kotone_core::hotkey_custom::{find_row, resolve_row, Action, CustomState};
use kotone_core::settings::Settings;
use kotone_core::upgrade::ToolInProgram;

/// 能绑的工具的目录：能力目录里给她的（ADR 058，和她、外部 Agent 同一份；不等工具服务起来）和只给自动化的
/// （`Catalog::for_programs`，`companion.activity`）、开着的插件给自动化的（含第三方；
/// 走插件桥的内置插件照清单 `visible_to` 里的 `automation`，`plugins::automation_offers_for`）。
/// 已保存的自动化不在里面（经 `automation.run` 绑）。只读内存，不读磁盘。自动化程序里的 `tool()` 也照它
/// （`automation::ToolRules`）。
pub(crate) fn catalog(settings: &Settings) -> Catalog {
    catalog_from(settings, super::catalog::catalog())
}

/// [`catalog`]，照给定的能力目录（测试：删掉目录里一条，出口跟着少）。
pub(crate) fn catalog_from(settings: &Settings, capabilities: &CapabilityCatalog) -> Catalog {
    Catalog::for_programs(capabilities, &plugins::automation_offers_for(settings))
}

/// 这个工具是哪个插件的、那个插件开着没有（目录里找不到时分清“插件关着”和“没有这个工具”）。自动化程序里调的工具
/// 也用它和 [`sources_off`] 说原因（`automation::ToolRules`，ADR 046）。
pub(crate) fn owner_of(settings: &Settings, tool: &str) -> Option<(String, bool)> {
    let prefix = tool.split_once('.').map_or(tool, |(p, _)| p);
    plugins::builtins()
        .map(|p| p.manifest())
        .find(|m| m.id == prefix)
        .map(|m| (m.name.clone(), plugins::enabled(settings, m)))
        .or_else(|| {
            crate::plugins::host::third_party::find(prefix)
                .map(|_| (prefix.to_string(), settings.plugin_enabled(prefix, true)))
        })
}

/// 内置插件开着、这个工具要的数据开关关着（英雄联盟的“读客户端数据”）：工具不在目录里，说要打开哪个开关。走插件桥的内置插件
/// 也看（第 4 步 8d-2b 英雄联盟搬上桥：老工具说明的 `needs` 照 `Builtin::needs` 带着）。
pub(crate) fn sources_off(settings: &Settings, tool: &str) -> Option<String> {
    let (manifest, spec) = plugins::builtins().find_map(|p| {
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

/// 自己加的那一条现在能不能按（叫她带一句话总能按；按下时宿主还会再判一次，规则可能刚改过）。
pub(crate) fn state(settings: &Settings, catalog: &Catalog, binding: &Binding) -> CustomState {
    let Some(action) = binding.action() else {
        return CustomState::Blocked("读不懂这一条：去「设置 → 热键」删掉重加".into());
    };
    let Some((tool, args)) = action.tool_call() else {
        return CustomState::Ready;
    };
    let Some(entry) = catalog.get(tool) else {
        // 删掉了、不会再回来的（ADR 069 第 4 期的 game.* / profiles.*）：热键留在表里、不登记，写原因（不当成插件关着）
        if let Some(note) = kotone_core::upgrade::removed_tool_note(tool) {
            return CustomState::Blocked(format!("{note}：去「设置 → 热键」换一个或删掉"));
        }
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
    if entry.not_for_programs {
        return CustomState::Blocked(kotone_core::permissions::not_for_programs(tool));
    }
    if !entry.bindable() {
        return CustomState::Blocked(format!("{tool} 不能绑热键（只在和她的对话里用）"));
    }
    // 热键上不再单独确认（ADR 063）：要问的就是按不了（[`CustomState::NeedsConfirm`]，表里写去「设置 → 权限」改）
    match hotkey_standing(&settings.agent.permissions, entry, &args, None) {
        // 运行一条自动化：再看它的程序里调的工具现在调得了调不了（按了做不成的不登记、键照常给游戏）
        Standing::Run if matches!(action, Action::Automation { .. }) => {
            let Action::Automation { id, .. } = action else {
                unreachable!()
            };
            crate::automation::saved_hotkey_state(settings, catalog, id)
                .unwrap_or(CustomState::Ready)
        }
        Standing::Run => CustomState::Ready,
        Standing::Confirm { reason } => CustomState::NeedsConfirm(format!("{reason}（{tool}）")),
        Standing::Refused { reason } => {
            CustomState::Blocked(format!("{reason}：去「设置 → 权限」里改（{tool}）"))
        }
    }
}

/// 表里有没有要看权限的热键（权限、插件开关变了要不要重新登记）：运行自动化、以前加的调工具，和绑了键的插件预设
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

/// 这个工具在保存的自动化的程序里调得了调不了（ADR 063 第 2 期升级时，以前的“调一个工具”热键能不能变成一条自动化）：
/// 工具目录里没有的（第三方插件还没连上、插件关着）说不准（`Unknown`，原样留着，下次启动再看）；不能绑、`program_callable`
/// 过不了的调不了（`Refused`）；能调的照她那一行的权限看要不要在「自动化」页允许（`NeedsAllow`，没确认过的保存的自动化）。
/// 权限里禁止的也算能调（变成自动化以后照样被拒，和原来的热键一样）。
pub(crate) fn program_kind(settings: &Settings, catalog: &Catalog, tool: &str) -> ToolInProgram {
    let Some(entry) = catalog.get(tool) else {
        return ToolInProgram::Unknown;
    };
    if !entry.bindable() || kotone_agent::permissions::program_callable(entry).is_err() {
        return ToolInProgram::Refused;
    }
    match kotone_agent::permissions::program_standing(
        &settings.agent.permissions,
        entry,
        None,
        true,
    ) {
        Standing::Confirm { .. } => ToolInProgram::NeedsAllow,
        Standing::Run | Standing::Refused { .. } => ToolInProgram::Runs,
    }
}

/// 启动时（ADR 063 第 2 期，ADR 072 搬迁表的第一版）：热键只剩两种——以前的“调一个工具”“打开一个页面”热键各生成一条玩家写的
/// 自动化、键指向它，“启动 / 停止本地语音识别”的热键丢掉。改写、先存自动化在外壳的自动化这一块（`crate::automation::hotkeys_to_automations`：
/// 自动化库没收的那几条（过不了存的规矩）热键换回原来的、记一笔，下次启动再搬），这里再存热键表。给 ADR 072“0.2.0 变了什么”那一页记的
/// 几笔写进日志和 `<KOTONE_HOME>/upgrade-notes.json`。没什么要改的什么都不做。
pub(crate) fn upgrade_on_start(app: &AppHandle) {
    let settings = current(app);
    let catalog = catalog(&settings);
    let program = |tool: &str| program_kind(&settings, &catalog, tool);
    let Some((bindings, notes)) =
        crate::automation::hotkeys_to_automations(app, &settings.hotkeys, &program)
    else {
        return;
    };
    let before = settings.hotkeys.clone();
    let updated = app
        .state::<crate::SharedState>()
        .settings_repository
        .update(|next| {
            // 读的那一刻以后热键表又被改过：这次不搬，下次启动再看
            if next.hotkeys != before {
                return Err("热键表刚被改过".into());
            }
            next.hotkeys.bindings = bindings;
            next.sync_hotkey_mirrors();
            Ok(())
        });
    if let Err(error) = updated {
        kotone_core::log::log(&format!("热键升级：热键表没存上，下次启动再搬：{error}"));
        return;
    }
    for note in &notes {
        kotone_core::log::log(&format!("热键升级（ADR 063）：{note}"));
    }
    remember_upgrade_notes(&notes);
}

/// 给 ADR 072“0.2.0 变了什么”那一页记下来（`<KOTONE_HOME>/upgrade-notes.json`：`[{atMs, what}]`，接着往后加）。热键升级、以前
/// 内置的自动化（`crate::automation::retire_builtins`，ADR 067 第 5 期）都记在这一个文件里。
pub(crate) fn remember_upgrade_notes(notes: &[String]) {
    if notes.is_empty() {
        return;
    }
    let path = kotone_core::settings::kotone_dir().join("upgrade-notes.json");
    let mut all: Vec<Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let at = kotone_core::clock::now_ms();
    all.extend(notes.iter().map(|what| json!({"atMs": at, "what": what})));
    if let Err(error) = serde_json::to_vec_pretty(&all)
        .map_err(|e| e.to_string())
        .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
    {
        kotone_core::log::log(&format!("升级：没记下“变了什么”：{error}"));
    }
}

/// [`remember_upgrade_notes`]，已经记过的同一句不再记（每次启动都会再试的那几笔，例如没搬成的原因）。
pub(crate) fn remember_upgrade_notes_once(notes: &[String]) {
    let path = kotone_core::settings::kotone_dir().join("upgrade-notes.json");
    remember_upgrade_notes(&new_upgrade_notes(&path, notes));
}

/// `notes` 里 `path`（`upgrade-notes.json`）还没记过的几句（同一次里重复的也只留一句）。
pub(crate) fn new_upgrade_notes(path: &std::path::Path, notes: &[String]) -> Vec<String> {
    let known: Vec<Value> = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let mut fresh: Vec<String> = Vec::new();
    for note in notes {
        let seen = known
            .iter()
            .any(|n| n.get("what").and_then(Value::as_str) == Some(note.as_str()));
        if !seen && !fresh.contains(note) {
            fresh.push(note.clone());
        }
    }
    fresh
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

/// 「设置 → 热键」的“加一个热键” / 改一条（ADR 063：只剩两种）：`entry` 是表里的一条——叫她带一句话
/// `{key, say, label?}`（存成 `command: "kotone.call"` + `say`）或运行一条自动化 `{key, automation, args?, press?, label?}`，
/// 改的时候带 `id`。走设置页保存的那条路（冲突、校验、登记）。“调一个工具”“打开一个页面”不收。返回存好的设置。
#[tauri::command]
pub(crate) fn save_custom_hotkey(app: AppHandle, entry: Value) -> Result<Settings, String> {
    let settings = current(&app);
    let Value::Object(mut object) = entry else {
        return Err("要存的热键不对：要是一个对象".into());
    };
    object.remove("confirmed");
    object.remove("command");
    if object.contains_key("tool") || object.contains_key("page") {
        return Err("热键只能叫她或者运行一条自动化：要做的事先写成一条自动化，再给它绑键".into());
    }
    // 叫她带一句话就是呼叫键带 `say`（ADR 063）
    if object.contains_key("say") {
        object.insert(
            "command".into(),
            kotone_core::hotkey_bindings::CMD_CALL.into(),
        );
    }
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
    if bindings
        .iter()
        .find(|b| b.id() == Some(id.as_str()))
        .and_then(Binding::action)
        .is_none()
    {
        return Err("要做的事只能是一种：叫她带一句话，或者运行一条自动化".into());
    }
    super::settings_cmd::update_settings_from_backend(
        &app,
        json!({"hotkeys": {"bindings": bindings}}),
    )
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
        let held = json!({"key": "F8", "automation": "a1", "id": "h",
            "press": "hold", "when": "game:lol"});
        let renamed = edit(
            held.clone(),
            json!({"key": "F9", "automation": "a2", "id": "h", "label": "新名字"}),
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
            json!({"key": "F8", "automation": "a1", "id": "h",
                "press": "tap", "when": "always"}),
        );
        assert_eq!(explicit["press"], "tap");
        assert_eq!(explicit["when"], "always");
        let plain = edit(
            json!({"key": "F8", "say": "一句", "id": "s"}),
            json!({"key": "F8", "automation": "a1", "id": "s"}),
        );
        assert!(plain.get("press").is_none() && plain.get("when").is_none());
    }

    fn binding(value: Value) -> Binding {
        Binding(value)
    }

    /// 能不能按：只读、默认允许的能；要问的不能（热键上不再单独确认，ADR 063：带着以前的 `confirmed` 也不算）；禁止、找不到、
    /// 不能绑的说原因。运行自动化照 `automation.run` 判。
    #[test]
    fn what_can_be_pressed() {
        let mut settings = Settings::default();
        let catalog = catalog(&settings);
        let state_of = |s: &Settings, v: Value| state(s, &catalog, &binding(v));
        assert_eq!(
            state_of(
                &settings,
                json!({"key": "F1", "command": "kotone.call", "say": "一句", "id": "a"})
            ),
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
                json!({"key": "F1", "automation": "x", "id": "a"})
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
        assert!(
            matches!(state_of(&settings, confirmed), CustomState::NeedsConfirm(_)),
            "热键上的确认 ADR 063 删了：带着也不算"
        );
        assert!(matches!(
            state_of(&settings, json!({"key": "F1", "tool": "say", "args": {}, "id": "a"})),
            CustomState::Blocked(r) if r.contains("不能绑")
        ));
        assert!(matches!(
            state_of(&settings, json!({"key": "F1", "tool": "nobody.thing", "id": "a"})),
            CustomState::Blocked(r) if r.contains("找不到")
        ));
        // ADR 069 第 4 期删掉的工具（审查 5）：按不了（不登记），原因是“这个工具没了”，不是插件关着
        assert!(matches!(
            state_of(&settings, json!({"key": "F1", "tool": "game.focus", "id": "a"})),
            CustomState::Blocked(r) if r.contains("game.focus 这个工具没了") && r.contains("game-library.focus")
        ));
        // 运行自动化：权限里 automation.run 设成每次问的按不了（热键上没法问）
        let mut asked = settings.clone();
        asked
            .agent
            .permissions
            .rules
            .insert("automation.run".into(), kotone_core::agent::Rule::Ask);
        assert!(matches!(
            state(
                &asked,
                &catalog,
                &binding(json!({"key": "F1", "automation": "x", "id": "a"}))
            ),
            CustomState::NeedsConfirm(_)
        ));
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

    /// 插件关着：以前加的调插件工具的热键不登记也不占键（和插件的命令一样），不是“找不到”。（以前这里还有一条“打开插件的页面”，
    /// ADR 063 第 2 期删了这一种。）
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
        let mut settings = Settings::default();
        settings
            .plugins
            .entry(manifest.id.clone())
            .or_default()
            .enabled = Some(false);
        let catalog = catalog(&settings);
        let b = json!({"key": "F1", "tool": tool, "id": "a"});
        assert_eq!(
            state(&settings, &catalog, &binding(b.clone())),
            CustomState::Off,
            "{b}"
        );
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

    /// 英雄联盟的四条预设（ADR 041 第 3 期）第 4 步 8b-3 成了自带的自动化（ADR 068）：插件不再登记 `[[commands]]`，以前的命令名
    /// 认不得了（绑在上面的键升级时改绑到同名实例，`plugins::lol::move_shout_hotkeys`）；程序里拿几行的 `lol.shout_text` 能调
    /// （只读，照权限直接跑），会打字的 `lol.shout` 照旧调不了（第 4 步 8d-2b 搬上插件桥以后清单不给自动化，照旧留在这个目录里，
    /// `plugins::host::builtin::KEPT_FOR_OLD_HOTKEYS`，审查后改回来）。插件关着、“读客户端数据”关着时 lol.shout_text 和以前的预设一样
    /// 说清原因。语音输入的命令不是调工具的。
    #[test]
    fn lol_shout_presets_are_automations_now() {
        for id in [
            "shout-enemy-flash",
            "shout-enemy-records",
            "shout-ally-records",
            "shout-premade",
        ] {
            assert!(tool_command(&format!("lol.{id}")).is_none(), "{id}");
        }
        for not_tool in ["game-voice.nope", "kotone.call", "lol.nope", "nope"] {
            assert!(tool_command(not_tool).is_none(), "{not_tool}");
        }
        let mut settings = Settings::default();
        let mut old = settings.clone();
        old.hotkeys
            .bindings
            .push(Binding::command("F7", "lol.shout-enemy-flash"));
        assert!(!has_tool_bindings(&old), "旧命令不再是调工具");
        let catalog_now = |s: &Settings| catalog(s);
        assert_eq!(
            program_kind(&settings, &catalog_now(&settings), "lol.shout_text"),
            ToolInProgram::Runs
        );
        assert_eq!(
            program_kind(&settings, &catalog_now(&settings), "lol.shout"),
            ToolInProgram::Refused
        );
        let text = Binding(serde_json::json!({
            "key": "F7", "tool": "lol.shout_text", "args": {"what": "flash", "side": "enemy"}
        }));
        let state_now = |s: &Settings| state(s, &catalog(s), &text);
        assert_eq!(state_now(&settings), CustomState::Ready);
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
    }

    /// ADR 063 第 2 期：以前的“调一个工具”热键升级时只有程序里能调的变成自动化——工具目录里有、能绑、`program_callable` 过得了
    /// （要不要在「自动化」页允许照权限）；发到游戏聊天、喊话、结果是别人写的字的、自动化自己的工具、不能绑的调不了；这一次目录
    /// 里没有的说不准（下次启动再看）。
    #[test]
    fn only_tools_a_program_can_call_become_automations() {
        let settings = Settings::default();
        let catalog = catalog(&settings);
        let kind = |tool: &str| program_kind(&settings, &catalog, tool);
        // 第 4 步 4a：网易云的放歌工具改叫 music.player
        for tool in ["ui.open", "music.player"] {
            assert_eq!(kind(tool), ToolInProgram::Runs, "{tool}");
        }
        assert_eq!(kind("settings.update"), ToolInProgram::NeedsAllow);
        for tool in [
            "game_chat.send",
            "lol.shout",
            "lol.scout",
            "automation.run",
            "ocr.recognize",
            "say",
        ] {
            assert_eq!(kind(tool), ToolInProgram::Refused, "{tool}");
        }
        assert_eq!(kind("nobody.thing"), ToolInProgram::Unknown);
    }
}
