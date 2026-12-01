//! 升级到 0.2.0（ADR 072）时和自动化有关的那几步。ADR 067 第 1 期随自动化从 `kotone_core::upgrade` 搬来：它们要用自动化库的
//! 类型（[`crate::library::Automation`]）和改写程序的分词（[`crate::library::rename_functions`]）。对照表（改了名的函数、工具、
//! 挪了位置的设置）、热键的新写法、写 Luau 字面量这些不碰自动化的照旧在 `kotone_core::upgrade`。
//!
//! - **自动化程序里的函数名**（[`program_source`]）：照 `kotone_core::upgrade::RENAMED_LUA_FUNCTIONS` / `RENAMED_LUA_OPTIONS`
//!   改写玩家存下的自动化（`automations.json`）和执行记录里的程序。
//! - **热键只剩两种**（[`two_kinds_of_hotkeys`]，ADR 063 第 2 期）：“打开一个页面”“调一个工具”的热键变成一条玩家写的自动化。

use kotone_core::upgrade::{
    custom_hotkey_form, lua_round_trips, tool_program, ToolInProgram, HOTKEY_AUTOMATION_PREFIX,
    RENAMED_LUA_FUNCTIONS, RENAMED_LUA_OPTIONS,
};

/// 一段存下来的程序按 [`RENAMED_LUA_FUNCTIONS`] / [`RENAMED_LUA_OPTIONS`] 改写（注释、字符串、字段、自己定义的同名东西不动，
/// [`crate::library::rename_functions`]）。没有旧名字返回 None。
pub fn program_source(source: &str) -> Option<String> {
    crate::library::rename_functions(source, RENAMED_LUA_FUNCTIONS, RENAMED_LUA_OPTIONS)
}

/// 升级以后热键表的样子、要新建的自动化、给 ADR 072“0.2.0 变了什么”那一页记的几笔（[`two_kinds_of_hotkeys`]）。
#[derive(Debug, Clone, PartialEq)]
pub struct HotkeyUpgrade {
    pub bindings: Vec<kotone_core::hotkey_bindings::Binding>,
    /// 要新建的玩家写的自动化（`hotkey-<条目 id>`）：宿主存进自动化库（已经有这个 id 的不再建）。
    pub automations: Vec<crate::library::Automation>,
    pub notes: Vec<String>,
    /// 改指向生成的自动化的热键原来的样子：（自动化 id，原来那一条）。自动化没存进库的，宿主把热键换回原来的，下次启动再搬。
    pub originals: Vec<(String, kotone_core::hotkey_bindings::Binding)>,
}

/// 热键只剩两种（ADR 063 第 2 期；ADR 072 搬迁表“`tool + args`、`page` 热键”“启停本地识别的热键”两行的第一版）。宿主在启动时
/// 调一次（自动化库、工具目录都在宿主），改写过就存回去：
/// - `{say}`、`{tool: "automation.run"}` 的旧写法改成新写法（[`custom_hotkey_form`]，读配置时已经做过一遍）；
/// - **打开一个页面** `{page}` → 生成一条玩家写的自动化 `tool("ui.open", {page = "<页>"})`，热键改指向它（键、名字、`when`
///   照留）；
/// - **调一个工具** `{tool, args}`：程序里能调（`program(工具)` 是 `Runs` / `NeedsAllow`）、参数能原样写进程序
///   （[`lua_round_trips`]）的同样生成 `tool("<工具>", <参数>)`。**生成的自动化不继承热键上的确认**（那份确认只对玩家按这个键
///   有效；挂到保存的自动化上，她的 `saved.<id>`、外部 Agent 的 `automation.run` 也能不问就跑——要不要继承待玩家定）：要问的
///   记一笔“去「自动化」页点允许”。程序里调不了的（`Refused`，发到游戏聊天、喊话、结果是别人写的字的查询……）和参数写不进
///   程序的，照旧留着能按（去掉热键上的确认），记一笔；这一次目录里没有的（`Unknown`）原样留着（连确认），下次启动再看；
/// - **`kotone.speech-toggle`**（启动 / 停止本地语音识别）丢掉，记一笔；别的条目上的 `confirmed` 去掉。
///
/// 生成的自动化 id 是 `hotkey-<条目 id>`：`exists(id)` 说自动化库里已经有了（上一次搬到一半）就不再建，热键照样指向它。
/// 没有要改的返回 None（再启动一次什么都不做）。
pub fn two_kinds_of_hotkeys(
    hotkeys: &kotone_core::hotkey_bindings::HotkeysConfig,
    program: &dyn Fn(&str) -> ToolInProgram,
    exists: &dyn Fn(&str) -> bool,
    now_ms: u64,
) -> Option<HotkeyUpgrade> {
    use crate::library::{Automation, AutomationBody, CreatedBy, ProgramBody};
    use kotone_core::hotkey_bindings::{Binding, CMD_SPEECH_TOGGLE};
    use kotone_core::hotkey_custom::AUTOMATION_FIELD;
    use serde_json::{Map, Value};
    let mut bindings = Vec::new();
    let mut automations: Vec<Automation> = Vec::new();
    let mut notes = Vec::new();
    let mut originals = Vec::new();
    let mut changed = false;
    let key_of = |b: &Binding| match b.key().trim() {
        "" => "没设键".to_string(),
        key => key.to_string(),
    };
    for (index, binding) in hotkeys.bindings.iter().enumerate() {
        let Some(object) = binding.0.as_object() else {
            bindings.push(binding.clone());
            continue;
        };
        if binding.command_name() == Some(CMD_SPEECH_TOGGLE) {
            changed = true;
            notes.push(format!(
                "“启动 / 停止本地语音识别”的热键（{}）去掉了：加载 / 卸下本地识别在托盘和「设置 → 模型」里点",
                key_of(binding)
            ));
            continue;
        }
        if let Some(new) = custom_hotkey_form(binding) {
            changed = true;
            bindings.push(new);
            continue;
        }
        let page = object
            .get("page")
            .and_then(Value::as_str)
            .filter(|_| !object.contains_key("command") && !object.contains_key("tool"));
        let tool = object
            .get("tool")
            .and_then(Value::as_str)
            .filter(|_| !object.contains_key("command") && !object.contains_key("page"));
        // 留着不变成自动化：去掉热键上的确认（它在热键上不再算），记一笔
        let mut keep = |why: &str| {
            if object.contains_key("confirmed") {
                let mut kept = object.clone();
                kept.remove("confirmed");
                bindings.push(Binding(Value::Object(kept)));
                changed = true;
                notes.push(format!(
                    "热键「{}」{why}，照旧能按；以前在「设置 → 热键」的确认去掉了（权限里设成每次问的现在按不了，去「设置 → 权限」改成允许）",
                    key_of(binding)
                ));
            } else {
                bindings.push(binding.clone());
            }
        };
        let (call_tool, args, what) = match (page, tool) {
            (Some(page), None) => (
                kotone_core::catalog::host::foundation::TOOL_UI_OPEN.to_string(),
                Some(serde_json::json!({ "page": page })),
                format!("打开页面 {page}"),
            ),
            (None, Some(tool)) => match program(tool) {
                // 这一次说不准：原样留着（连确认），下次启动再看
                ToolInProgram::Unknown => {
                    bindings.push(binding.clone());
                    continue;
                }
                ToolInProgram::Refused => {
                    keep(&format!("调用 {tool}：程序里调不了"));
                    continue;
                }
                ToolInProgram::Runs | ToolInProgram::NeedsAllow => {
                    let args = object
                        .get("args")
                        .cloned()
                        .unwrap_or_else(|| Value::Object(Map::new()));
                    if !lua_round_trips(&args) && !args.as_object().is_some_and(Map::is_empty) {
                        keep(&format!("调用 {tool}：参数没法原样写进程序"));
                        continue;
                    }
                    (tool.to_string(), Some(args), format!("调用 {tool}"))
                }
            },
            _ => {
                bindings.push(binding.clone());
                continue;
            }
        };
        changed = true;
        let entry_id = binding
            .id()
            .map(str::to_string)
            .unwrap_or_else(|| format!("{index}"));
        let id = format!("{HOTKEY_AUTOMATION_PREFIX}{entry_id}");
        let label = binding.label().trim();
        let name: String = format!(
            "热键：{}",
            if label.is_empty() {
                what.as_str()
            } else {
                label
            }
        )
        .chars()
        .take(crate::schedule::MAX_NAME_CHARS)
        .collect();
        let source = tool_program(&call_tool, args.as_ref());
        if !exists(&id) && !automations.iter().any(|a| a.id == id) {
            automations.push(Automation {
                id: id.clone(),
                name: name.clone(),
                description: format!(
                    "0.2.0 升级时由热键「{}」（{what}）改写：热键只剩叫她和运行自动化两种",
                    key_of(binding)
                )
                .chars()
                .take(200)
                .collect(),
                params: Vec::new(),
                action: AutomationBody::Program(ProgramBody { source }),
                created_by: CreatedBy::User,
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
                schedule: None,
                on: None,
                // 不继承热键上的确认（见上）
                confirmed: std::collections::BTreeMap::new(),
                renamed_in: None,
                forked_from: None,
                instance: None,
            });
        }
        let mut new = Map::new();
        for field in ["key", "id", "label", "when"] {
            if let Some(value) = object.get(field) {
                new.insert(field.into(), value.clone());
            }
        }
        if !new.contains_key("id") {
            new.insert("id".into(), entry_id.into());
        }
        new.insert(AUTOMATION_FIELD.into(), id.clone().into());
        bindings.push(Binding(Value::Object(new)));
        originals.push((id.clone(), binding.clone()));
        notes.push(format!(
            "热键「{}」（{what}）变成了一条自动化「{name}」，键不变，在「自动化」页能看到",
            key_of(binding)
        ));
        if program(&call_tool) == ToolInProgram::NeedsAllow {
            notes.push(format!(
                "自动化「{name}」调用 {call_tool} 要先在「自动化」页点“允许”；允许之前按热键「{}」不运行，键照常给游戏",
                key_of(binding)
            ));
        }
    }
    changed.then_some(HotkeyUpgrade {
        bindings,
        automations,
        notes,
        originals,
    })
}

#[cfg(test)]
mod tests;
