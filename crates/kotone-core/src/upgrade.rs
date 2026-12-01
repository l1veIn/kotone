//! 升级到 0.2.0（ADR 072）：0.2.0 是一次性断点，改了名的不留旧名，升级时按对照表把玩家存下的东西改写成新名字。
//!
//! 这一版只有对照表（ADR 058 第 2 期：能力合并、改名；ADR 061 第 2 期：自动化程序里的输出函数改名），和用到它的几处改写；
//! ADR 072 实现整个升级入口时（`upgrade::to_0_2`、`configVersion`、备份、“变了什么”那一页）接着往这里加。
//!
//! - **她的工具名**（[`RENAMED_TOOLS`]）：伙伴的 `speak` 改名 `say`；`companion.read_chat` 改名 `game_chat.read`（ADR 061 第 4 期：
//!   读游戏聊天成了地基输出的入口，外部 Agent 也用新名字）。（外部 Agent 的 `agent.reply` 也并进了 `say`，但它只在
//!   工具服务里、玩家这边没存过它，不用改写）。存下来的对话里她以前的 `speak` 调用（界面照它画“她说出口的话”、模型照它
//!   接着聊）、她的权限表里玩家给 `speak` 设的规则（[`settings`]，072 之前不能让规则失效），读的时候改成新名字。
//! - **自动化程序里的函数名**（[`RENAMED_LUA_FUNCTIONS`]，ADR 061 第 2 期）：`toast` → `danmaku`、`push` → `line`；`say` 的选项
//!   `toast = true`（语音和弹幕同时出现）跟着叫 `danmaku = true`（[`RENAMED_LUA_OPTIONS`]）。`push(text)` 以前只收一句话，
//!   `line(text)` 也是，参数的样子没变（`card{…}` 是新加的）。玩家存下的自动化（`automations.json`）和执行记录里的程序
//!   （提醒、排着的、历史）读的时候改写（[`program_source`]），改写过的存回去；调的工具不变，玩家的确认照留。“那条标‘已按新
//!   名字改写’”是 072 那一页的事。
//!
//! - **挪了位置的设置**（[`MOVED_SETTINGS`]，ADR 061 第 5 期）：输出的设置（回答方式、弹幕的样子、悬浮窗）从 `assistant.*`
//!   挪到 `output.*`。读配置时照旧位置的值迁过来（[`move_output_settings`]，玩家看到的不变），旧位置的去掉；新位置已经有的
//!   照新位置。只为旧版本能读留着的 `assistant.danmakuDurationMs`（滚动早就按距离和速度算）不再要，读的时候丢掉
//!   （[`DROPPED_SETTINGS`]）。她和外部 Agent 的 `settings.update` 写旧路径时不收，告诉新路径（[`moved_setting_in_patch`]）。
//!
//! **留给 ADR 072 的备忘**：ADR 072 的搬迁表说输出的样子、气泡、弹幕这几项升级到 0.2.0 时恢复默认。ADR 061 第 5 期没做 072，
//! 先照旧位置的值迁过来（[`move_output_settings`]）；072 实现升级入口时在这里决定：要恢复默认就在升级那一次不迁（把
//! [`MOVED_SETTINGS`] 里的旧值直接丢掉），并在“变了什么”那一页列出来。
//!
//! **又一条给 ADR 072 的备忘**：玩家存的自动化 / 热键里 `tool("settings.update", {patch={assistant={…}}})` 写了旧输出路径
//! （[`MOVED_SETTINGS`]）或不再用的路径（[`DROPPED_SETTINGS`]）的，现在运行时被拒（报错里有新路径，[`stale_setting_in_patch`]）；
//! 072 改写玩家源码时要不要顺手把这些路径改成新的，到时候定。

/// 挪了位置的设置（ADR 061 第 5 期）：（旧路径，新路径），点分、camelCase（和 `settings_guide` 一样）。
pub const MOVED_SETTINGS: &[(&str, &str)] = &[
    ("assistant.defaultDelivery", "output.defaultDelivery"),
    (
        "assistant.danmakuSpeedPxPerSec",
        "output.danmaku.speedPxPerSec",
    ),
    ("assistant.danmakuFontSize", "output.danmaku.fontSize"),
    ("assistant.danmakuTopOffsetPx", "output.danmaku.topOffsetPx"),
    ("assistant.danmakuColor", "output.danmaku.color"),
    ("assistant.danmakuEmote", "output.danmaku.emote"),
    ("assistant.bubble", "output.bubble"),
];

/// 不再要的设置（读的时候丢掉）。
pub const DROPPED_SETTINGS: &[&str] = &["assistant.danmakuDurationMs"];

/// 读配置（`settings::load_from`，合并默认值以前）：[`MOVED_SETTINGS`] 旧位置的值迁到新位置（新位置已经有的照新位置），
/// 旧位置的去掉；[`DROPPED_SETTINGS`] 去掉。
pub fn move_output_settings(user: &mut serde_json::Value) {
    for (old, new) in MOVED_SETTINGS {
        if let Some(value) = take_path(user, old) {
            if get_path(user, new).is_none() {
                set_path(user, new, value);
            }
        }
    }
    for old in DROPPED_SETTINGS {
        take_path(user, old);
    }
}

/// `settings.update` 的补丁写了挪走的旧路径或不再用的路径：拒绝的说法（挪走的告诉新路径，不再用的说已不再使用）。都没写是
/// None。
pub fn stale_setting_in_patch(patch: &serde_json::Value) -> Option<String> {
    if let Some((old, new)) = moved_setting_in_patch(patch) {
        return Some(format!("{old} 已挪到 {new}（Kotone 0.2.0），请改写 {new}"));
    }
    DROPPED_SETTINGS
        .iter()
        .find(|old| get_path(patch, old).is_some())
        .map(|old| format!("{old} 已不再使用（Kotone 0.2.0），请去掉这一项"))
}

/// `settings.update` 的补丁写了挪走的旧路径：（旧路径，新路径）。没写是 None。
pub fn moved_setting_in_patch(patch: &serde_json::Value) -> Option<(&'static str, &'static str)> {
    MOVED_SETTINGS
        .iter()
        .find(|(old, _)| get_path(patch, old).is_some())
        .copied()
}

fn get_path<'a>(value: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    path.split('.').try_fold(value, |v, key| v.get(key))
}

fn take_path(value: &mut serde_json::Value, path: &str) -> Option<serde_json::Value> {
    let (parent, last) = match path.rsplit_once('.') {
        Some((parent, last)) => (
            parent.split('.').try_fold(value, |v, key| v.get_mut(key))?,
            last,
        ),
        None => (value, path),
    };
    parent.as_object_mut()?.remove(last)
}

fn set_path(value: &mut serde_json::Value, path: &str, new: serde_json::Value) {
    let mut keys = path.split('.').peekable();
    let mut at = value;
    while let Some(key) = keys.next() {
        let Some(object) = at.as_object_mut() else {
            return;
        };
        if keys.peek().is_none() {
            object.insert(key.to_string(), new);
            return;
        }
        at = object
            .entry(key.to_string())
            .or_insert_with(|| serde_json::json!({}));
    }
}

/// 她改了名的工具：（旧名，新名）。
pub const RENAMED_TOOLS: &[(&str, &str)] = &[
    ("speak", "say"),
    // ADR 061 第 4 期：读游戏聊天成了地基输出的入口
    ("companion.read_chat", "game_chat.read"),
];

/// 改了名的自动化 Lua 函数：（旧名，新名）。ADR 061 第 2 期：弹幕、一行字和能力目录用同一个名字。
pub const RENAMED_LUA_FUNCTIONS: &[(&str, &str)] = &[("toast", "danmaku"), ("push", "line")];

/// 这一次改写记成哪个版本（存下的自动化的 `renamedIn`，ADR 072 那一页照它标“已按新名字改写”）。
pub const RENAMED_IN: &str = "0.2.0";

/// 改了名的 Lua 函数选项：（函数，旧键，新键）。`say(x, { toast = true })` → `say(x, { danmaku = true })`。
pub const RENAMED_LUA_OPTIONS: &[(&str, &str, &str)] = &[("say", "toast", "danmaku")];

/// 一段存下来的程序按 [`RENAMED_LUA_FUNCTIONS`] / [`RENAMED_LUA_OPTIONS`] 改写（注释、字符串、字段、自己定义的同名东西不动，
/// `crate::automation::library::rename_functions`）。没有旧名字返回 None。
pub fn program_source(source: &str) -> Option<String> {
    crate::automation::library::rename_functions(source, RENAMED_LUA_FUNCTIONS, RENAMED_LUA_OPTIONS)
}

/// 外部调用方（工具服务、MCP、命令行）还认的旧名字（ADR 061 第 4 期审查后）：（旧名，新名）。照旧能调，解析到新名字，结果里
/// 带一句已经改名（[`deprecation_note`]）；标了已废弃，ADR 072 那一页写明，以后去掉。
pub const DEPRECATED_EXTERNAL_NAMES: &[(&str, &str)] = &[("companion.read_chat", "game_chat.read")];

/// 外部调用方用的这个旧名字现在叫什么（不是旧名字的是 None）。
pub fn deprecated_external(name: &str) -> Option<&'static str> {
    DEPRECATED_EXTERNAL_NAMES
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, new)| *new)
}

/// 用旧名字调了时结果里带的那句话。
pub fn deprecation_note(old: &str, new: &str) -> String {
    format!("{old} 已改名 {new}（Kotone 0.2.0），旧名字已废弃、以后会去掉：请改用 {new}")
}

/// 这个工具名改成了什么（没改名的是 None）。
pub fn renamed_tool(name: &str) -> Option<&'static str> {
    RENAMED_TOOLS
        .iter()
        .find(|(old, _)| *old == name)
        .map(|(_, new)| *new)
}

/// 读设置时的改写（这一期唯一的入口，`settings::load_from` 调它）：她的权限表里旧名字的规则跟到新名字上。
pub fn settings(settings: &mut crate::settings::Settings) {
    rename_tool_rules(&mut settings.agent.permissions.rules);
    rename_hotkey_tools(&mut settings.hotkeys.bindings);
    // ADR 063 第 2 期：快捷指令、运行自动化改成新写法；调工具、打开页面要看工具目录，宿主启动时搬（[`two_kinds_of_hotkeys`]）
    custom_hotkey_forms(&mut settings.hotkeys.bindings);
}

/// 热键表里玩家自己加的“调一个工具”（`{"key", "tool", "args"}`）用了旧名字的，改成新名字（ADR 061 第 4 期：`companion.read_chat`
/// 以前热键能绑）。返回改了几条。
fn rename_hotkey_tools(bindings: &mut [crate::hotkey_bindings::Binding]) -> usize {
    let mut renamed = 0;
    for binding in bindings {
        let Some(object) = binding.0.as_object_mut() else {
            continue;
        };
        if let Some(new) = object
            .get("tool")
            .and_then(serde_json::Value::as_str)
            .and_then(renamed_tool)
        {
            object.insert("tool".into(), serde_json::Value::String(new.into()));
            renamed += 1;
        }
    }
    renamed
}

/// 权限规则（`agent.permissions.rules`，工具名 → 允许 / 询问 / 禁止）里旧名字的规则改成新名字；新名字已经有规则的，
/// 照新名字的（玩家后来设的）。返回改了几条。
fn rename_tool_rules<V>(rules: &mut std::collections::BTreeMap<String, V>) -> usize {
    let mut renamed = 0;
    for (old, new) in RENAMED_TOOLS {
        if let Some(rule) = rules.remove(*old) {
            renamed += 1;
            rules.entry((*new).to_string()).or_insert(rule);
        }
    }
    renamed
}

// ---------- 热键只剩两种（ADR 063 第 2 期；ADR 072 搬迁表的第一版） ----------

/// 升级以后热键表的样子、要新建的自动化、给 ADR 072“0.2.0 变了什么”那一页记的几笔（[`two_kinds_of_hotkeys`]）。
#[derive(Debug, Clone, PartialEq)]
pub struct HotkeyUpgrade {
    pub bindings: Vec<crate::hotkey_bindings::Binding>,
    /// 要新建的玩家写的自动化（`hotkey-<条目 id>`）：宿主存进自动化库（已经有这个 id 的不再建）。
    pub automations: Vec<crate::automation::library::Automation>,
    pub notes: Vec<String>,
    /// 改指向生成的自动化的热键原来的样子：（自动化 id，原来那一条）。自动化没存进库的，宿主把热键换回原来的，下次启动再搬。
    pub originals: Vec<(String, crate::hotkey_bindings::Binding)>,
}

/// 升级生成的自动化的 id 前缀：`hotkey-<热键条目 id>`。
pub const HOTKEY_AUTOMATION_PREFIX: &str = "hotkey-";

/// 旧写法的自己加的热键 → 0.2.0 的写法，不用生成自动化的那两种（ADR 063）：`{say}`（不带 `command`）→ 叫伙伴带一句话
/// `{command: "kotone.call", say}`；`{tool: "automation.run", args: {id, args?}}` → 运行一条自动化 `{automation: id, args?}`。
/// 热键那一行的 `confirmed` 去掉（ADR 063：热键不再单独确认）。别的（已经是新写法的、命令、调工具、打开页面）为 None。
pub fn custom_hotkey_form(
    binding: &crate::hotkey_bindings::Binding,
) -> Option<crate::hotkey_bindings::Binding> {
    use crate::hotkey_custom::{AUTOMATION_FIELD, TOOL_AUTOMATION_RUN};
    use serde_json::Value;
    let object = binding.0.as_object()?;
    let mut out = object.clone();
    if object.contains_key("say") && !object.contains_key("command") {
        out.insert("command".into(), crate::hotkey_bindings::CMD_CALL.into());
    } else if object.get("tool").and_then(Value::as_str) == Some(TOOL_AUTOMATION_RUN)
        && !object.contains_key("command")
    {
        let call = object.get("args").and_then(Value::as_object);
        let id = call
            .and_then(|c| c.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())?;
        if call.is_some_and(|c| c.keys().any(|k| k != "id" && k != "args")) {
            return None;
        }
        let inner = call.and_then(|c| c.get("args")).cloned();
        out.remove("tool");
        out.remove("args");
        out.insert(AUTOMATION_FIELD.into(), id.into());
        if let Some(inner) = inner {
            out.insert("args".into(), inner);
        }
    } else if !object.contains_key("confirmed")
        || object.contains_key("page")
        || (object.contains_key("tool") && !object.contains_key("command"))
    {
        return None;
    }
    out.remove("confirmed");
    Some(crate::hotkey_bindings::Binding(Value::Object(out)))
}

/// 读配置时（[`settings`]）和每次修改（`Settings::reconcile_hotkeys`：她和外部 Agent 照旧写法写进来的）：旧写法的快捷指令、
/// 运行自动化改成新写法（[`custom_hotkey_form`]）。返回改了几条。
pub(crate) fn custom_hotkey_forms(bindings: &mut [crate::hotkey_bindings::Binding]) -> usize {
    let mut changed = 0;
    for binding in bindings {
        if let Some(new) = custom_hotkey_form(binding) {
            *binding = new;
            changed += 1;
        }
    }
    changed
}

/// 一个 JSON 值写成 Luau 的字面量（生成的程序里 `tool()` 的参数）：对象是 `{key = 值}`（键不是名字的写 `["键"] = 值`），
/// 数组是 `{值, …}`，`null` 是 `nil`（对象里的直接不写）。字符串里的引号、反斜杠、换行、控制字符都转义。
pub fn lua_literal(value: &serde_json::Value) -> String {
    use serde_json::Value;
    match value {
        Value::Null => "nil".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(text) => lua_string(text),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(lua_literal).collect();
            format!("{{{}}}", items.join(", "))
        }
        Value::Object(map) => {
            let fields: Vec<String> = map
                .iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| {
                    if is_lua_name(k) {
                        format!("{k} = {}", lua_literal(v))
                    } else {
                        format!("[{}] = {}", lua_string(k), lua_literal(v))
                    }
                })
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
    }
}

fn lua_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\{:03}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn is_lua_name(key: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "and", "break", "continue", "do", "else", "elseif", "end", "false", "for", "function",
        "if", "in", "local", "nil", "not", "or", "repeat", "return", "then", "true", "until",
        "while",
    ];
    let mut chars = key.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&key)
}

/// 调一个工具的程序：`tool("<工具>", <参数>)`（参数是空对象或没有时不写）。
pub fn tool_program(tool: &str, args: Option<&serde_json::Value>) -> String {
    match args.filter(|a| a.as_object().map_or(true, |m| !m.is_empty()) && !a.is_null()) {
        Some(args) => format!("tool({}, {})", lua_string(tool), lua_literal(args)),
        None => format!("tool({})", lua_string(tool)),
    }
}

/// 一个工具在保存的自动化的程序里调得了调不了（宿主照工具目录、`program_callable`、权限算；[`two_kinds_of_hotkeys`] 用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolInProgram {
    /// 这一次启动工具目录里没有（插件关着、第三方插件还没连上……）：说不准，热键原样留着（连确认），下次启动再看。
    Unknown,
    /// 程序里不能调（往游戏里打字按键的、结果是别人写的字的、自动化自己的……）。
    Refused,
    /// 能调，不用问。
    Runs,
    /// 能调，要玩家在「自动化」页点“允许”。
    NeedsAllow,
}

/// 这个参数写成 Luau（[`lua_literal`]）再经 `tool()` 交给工具时，能不能原样回来（kotone-script 的 `tool_args`：空表变 `{}`、
/// 数组里不能有 `nil`、整数超过 9e15 丢精度、`1.0` 回来是 `1`、最多 8 层、4 KB 以内）。不能原样回来的不生成程序。
pub fn lua_round_trips(args: &serde_json::Value) -> bool {
    fn ok(value: &serde_json::Value, depth: usize) -> bool {
        use serde_json::Value;
        match value {
            Value::Null => false,
            Value::Bool(_) | Value::String(_) => true,
            Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
                (Some(i), _, _) => i.unsigned_abs() < 9_000_000_000_000_000,
                (None, Some(_), _) => false,
                (None, None, Some(f)) => f.is_finite() && f.fract() != 0.0,
                _ => false,
            },
            Value::Array(items) => {
                depth < 8 && !items.is_empty() && items.iter().all(|v| ok(v, depth + 1))
            }
            Value::Object(map) => depth < 8 && map.values().all(|v| ok(v, depth + 1)),
        }
    }
    args.is_object() && ok(args, 1) && serde_json::to_vec(args).is_ok_and(|b| b.len() <= 4_096)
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
    hotkeys: &crate::hotkey_bindings::HotkeysConfig,
    program: &dyn Fn(&str) -> ToolInProgram,
    exists: &dyn Fn(&str) -> bool,
    now_ms: u64,
) -> Option<HotkeyUpgrade> {
    use crate::automation::library::{Automation, AutomationBody, CreatedBy, ProgramBody};
    use crate::hotkey_bindings::{Binding, CMD_SPEECH_TOGGLE};
    use crate::hotkey_custom::AUTOMATION_FIELD;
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
                crate::catalog::host::foundation::TOOL_UI_OPEN.to_string(),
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
        .take(crate::automation::MAX_NAME_CHARS)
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
mod tests {
    use super::*;

    /// ADR 061 第 5 期：输出设置从 `assistant.*` 挪到 `output.*`，旧位置的值迁过来（玩家看到的不变），旧位置去掉；
    /// 新位置已经有的照新位置；只为旧版本留着的弹幕显示时间丢掉；别的设置不动。
    #[test]
    fn output_settings_move_from_assistant_and_keep_their_values() {
        let mut user = serde_json::json!({
            "assistant": {
                "hotkey": "F9",
                "voiceId": "v",
                "defaultDelivery": ["danmaku"],
                "danmakuDurationMs": 5000,
                "danmakuSpeedPxPerSec": 240,
                "danmakuFontSize": 40,
                "danmakuTopOffsetPx": 345,
                "danmakuColor": "#00E5FF",
                "danmakuEmote": "cheering",
                "bubble": {"enabled": false, "corner": "top-left", "miniWidth": 480}
            }
        });
        move_output_settings(&mut user);
        assert_eq!(
            user,
            serde_json::json!({
                "assistant": {"hotkey": "F9", "voiceId": "v"},
                "output": {
                    "defaultDelivery": ["danmaku"],
                    "danmaku": {"speedPxPerSec": 240, "fontSize": 40, "topOffsetPx": 345, "color": "#00E5FF", "emote": "cheering"},
                    "bubble": {"enabled": false, "corner": "top-left", "miniWidth": 480}
                }
            })
        );
        // 读进设置：值都在新位置
        let mut merged = serde_json::to_value(crate::settings::Settings::default()).unwrap();
        crate::settings::merge_json(&mut merged, &user);
        let settings: crate::settings::Settings = serde_json::from_value(merged).unwrap();
        assert_eq!(
            settings.output.default_delivery,
            vec![crate::reminders::DeliveryKind::Danmaku]
        );
        assert_eq!(settings.output.danmaku.top_offset_px, 345);
        assert!(!settings.output.bubble.enabled);
        assert_eq!(settings.output.bubble.mini_width, 480);
        assert_eq!(settings.output.bubble.mini_seconds, 5, "没写的照默认");
        settings.output.validate().unwrap();
        // 新位置已经有的照新位置（装回旧版本又写了旧位置）；再读一遍不再变
        let mut both = serde_json::json!({
            "assistant": {"danmakuColor": "#FF0000", "bubble": {"enabled": false}},
            "output": {"danmaku": {"color": "#00FF00"}, "bubble": {"enabled": true}}
        });
        move_output_settings(&mut both);
        assert_eq!(
            both,
            serde_json::json!({
                "assistant": {},
                "output": {"danmaku": {"color": "#00FF00"}, "bubble": {"enabled": true}}
            })
        );
        let again = both.clone();
        move_output_settings(&mut both);
        assert_eq!(both, again);
        // 没有 assistant 的（新装）不动
        let mut fresh = serde_json::json!({"output": {"defaultDelivery": ["voice"]}});
        move_output_settings(&mut fresh);
        assert_eq!(
            fresh,
            serde_json::json!({"output": {"defaultDelivery": ["voice"]}})
        );
    }

    /// `settings.update` 写挪走的旧路径不收、告诉新路径；写不再用的弹幕显示时间不收、说已不再使用；新路径照收。
    #[test]
    fn a_patch_on_a_stale_path_is_refused_with_a_reason() {
        let moved = stale_setting_in_patch(
            &serde_json::json!({"assistant": {"bubble": {"enabled": false}}}),
        )
        .unwrap();
        assert!(
            moved.contains("assistant.bubble 已挪到 output.bubble"),
            "{moved}"
        );
        let dropped =
            stale_setting_in_patch(&serde_json::json!({"assistant": {"danmakuDurationMs": 5000}}))
                .unwrap();
        assert!(
            dropped.contains("assistant.danmakuDurationMs") && dropped.contains("已不再使用"),
            "{dropped}"
        );
        for fine in [
            serde_json::json!({"output": {"danmaku": {"fontSize": 40}}}),
            serde_json::json!({"assistant": {"speechVolume": 50}}),
        ] {
            assert_eq!(stale_setting_in_patch(&fine), None, "{fine}");
        }
    }

    /// `settings.update` 写旧路径：认出来（不收、告诉新路径由调用方做）。
    #[test]
    fn a_patch_on_a_moved_path_is_recognised() {
        assert_eq!(
            moved_setting_in_patch(
                &serde_json::json!({"assistant": {"bubble": {"enabled": false}}})
            ),
            Some(("assistant.bubble", "output.bubble"))
        );
        assert_eq!(
            moved_setting_in_patch(
                &serde_json::json!({"assistant": {"defaultDelivery": ["voice"]}})
            ),
            Some(("assistant.defaultDelivery", "output.defaultDelivery"))
        );
        assert_eq!(
            moved_setting_in_patch(&serde_json::json!({"assistant": {"speechVolume": 50}})),
            None
        );
        assert_eq!(
            moved_setting_in_patch(&serde_json::json!({"output": {"bubble": {"enabled": false}}})),
            None
        );
    }

    /// ADR 061 第 4 期：玩家给 `companion.read_chat` 绑过的热键跟到新名字上；别的条目不动。
    #[test]
    fn hotkeys_bound_to_a_renamed_tool_follow_it() {
        use crate::hotkey_bindings::Binding;
        let mut bindings = vec![
            Binding(serde_json::json!({"key": "F7", "tool": "companion.read_chat"})),
            Binding(serde_json::json!({"key": "F8", "tool": "music", "args": {"action": "pause"}})),
            Binding::command("F9", "call"),
        ];
        let before = bindings.clone();
        assert_eq!(rename_hotkey_tools(&mut bindings), 1);
        assert_eq!(
            bindings[0].0,
            serde_json::json!({"key": "F7", "tool": "game_chat.read"})
        );
        assert_eq!(&bindings[1..], &before[1..]);
    }

    /// 外部调用方的旧名字解析到新名字，带一句已改名；别的名字不动。
    #[test]
    fn external_callers_old_names_resolve_to_the_new_ones() {
        assert_eq!(
            deprecated_external("companion.read_chat"),
            Some("game_chat.read")
        );
        assert_eq!(deprecated_external("game_chat.read"), None);
        assert_eq!(
            deprecated_external("speak"),
            None,
            "外部调用方从来没有 speak"
        );
        let note = deprecation_note("companion.read_chat", "game_chat.read");
        assert!(note.contains("已改名 game_chat.read") && note.contains("废弃"));
    }

    #[test]
    fn old_tool_names_map_to_the_merged_one() {
        assert_eq!(renamed_tool("speak"), Some("say"));
        assert_eq!(renamed_tool("companion.read_chat"), Some("game_chat.read"));
        // 外部 Agent 的 agent.reply 只在工具服务里，玩家这边没存过它：不改写，也不套进她的权限表
        assert_eq!(renamed_tool("agent.reply"), None);
        assert_eq!(renamed_tool("say"), None);
        assert_eq!(renamed_tool("game.state"), None);
        assert_eq!(
            RENAMED_LUA_FUNCTIONS,
            [("toast", "danmaku"), ("push", "line")]
        );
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

    #[test]
    fn permission_rules_follow_the_new_name() {
        let mut rules = std::collections::BTreeMap::from([
            ("speak".to_string(), "deny"),
            ("web.search".to_string(), "ask"),
        ]);
        assert_eq!(rename_tool_rules(&mut rules), 1);
        assert_eq!(rules.get("say"), Some(&"deny"));
        assert!(!rules.contains_key("speak"));
        assert_eq!(rules.get("web.search"), Some(&"ask"));
        // 新名字已经有的照新的
        let mut both = std::collections::BTreeMap::from([
            ("speak".to_string(), "deny"),
            ("say".to_string(), "allow"),
        ]);
        rename_tool_rules(&mut both);
        assert_eq!(
            both,
            std::collections::BTreeMap::from([("say".to_string(), "allow")])
        );
    }
}

#[cfg(test)]
#[path = "upgrade_hotkey_tests.rs"]
mod hotkey_tests;
