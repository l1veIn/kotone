//! 升级到 0.2.0（ADR 072）时和自动化有关的那几步。ADR 067 第 1 期随自动化从 `kotone_core::upgrade` 搬来：它们要用自动化库的
//! 类型（[`crate::library::Automation`]）和改写程序的分词（[`crate::library::rename_functions`]）。对照表（改了名的函数、工具、
//! 挪了位置的设置）、热键的新写法、写 Luau 字面量这些不碰自动化的照旧在 `kotone_core::upgrade`。
//!
//! - **自动化程序里的函数名**（[`program_source`]）：照 `kotone_core::upgrade::RENAMED_LUA_FUNCTIONS` / `RENAMED_LUA_OPTIONS`
//!   改写玩家存下的自动化（`automations.json`）和执行记录里的程序；`tool("旧名", …)` 里改了名的工具照 `RENAMED_TOOLS` 一起改。
//! - **热键只剩两种**（[`two_kinds_of_hotkeys`]，ADR 063 第 2 期）：“打开一个页面”“调一个工具”的热键变成一条玩家写的自动化。
//! - **本体不内置任何自动化**（[`retire_builtin`]，ADR 067 第 5 期）：以前装进玩家库里的本体 / 内置插件自带的自动化，改过参数或开着的
//!   变成玩家写的自动化，没碰过的去掉，现在由内置插件带的搬到它的实例上。

use kotone_core::upgrade::notes::Said;
use kotone_core::upgrade::{
    custom_hotkey_form, lua_round_trips, tool_program, ToolInProgram, HOTKEY_AUTOMATION_PREFIX,
    RENAMED_LUA_FUNCTIONS, RENAMED_LUA_OPTIONS, RENAMED_TOOLS,
};

/// 一段存下来的程序按 [`RENAMED_LUA_FUNCTIONS`] / [`RENAMED_LUA_OPTIONS`] 改写（注释、字符串、字段、自己定义的同名东西不动，
/// [`crate::library::rename_functions`]），`tool("旧名", …)` 里改了名的工具按 [`RENAMED_TOOLS`] 改写（第 4 步 3b：游戏语音的
/// `voice_chat.*`，[`crate::library::rename_tools`]）。没有旧名字返回 None。
pub fn program_source(source: &str) -> Option<String> {
    let functions =
        crate::library::rename_functions(source, RENAMED_LUA_FUNCTIONS, RENAMED_LUA_OPTIONS);
    let at = functions.as_deref().unwrap_or(source);
    crate::library::rename_tools(at, RENAMED_TOOLS).or(functions)
}

/// 升级以后热键表的样子、要新建的自动化、给 ADR 072“0.2.0 变了什么”那一页记的几笔（[`two_kinds_of_hotkeys`]）。
#[derive(Debug, Clone, PartialEq)]
pub struct HotkeyUpgrade {
    pub bindings: Vec<kotone_core::hotkey_bindings::Binding>,
    /// 要新建的玩家写的自动化（`hotkey-<条目 id>`）：宿主存进自动化库（已经有这个 id 的不再建）。
    pub automations: Vec<crate::library::Automation>,
    /// 每一句在这里就说它算哪一类（`kotone_core::upgrade::notes::Said`）。
    pub notes: Vec<kotone_core::upgrade::notes::Said>,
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
///   调的是删掉了、不会再回来的工具（[`kotone_core::upgrade::REMOVED_TOOLS`]，ADR 069 第 4 期的 `game.*` / `profiles.*`）的
///   原样留着（不删、不变成自动化）：热键表里照旧在，宿主不登记、热键页写原因“这个工具没了”（`hotkey_bind::state`）；
///   升级时记的那一笔在宿主改写自动化触发的那一次（[`kotone_core::upgrade::removed_tool_hotkey_notes`]，只记一次）；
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
            notes.push(Said::reset(format!(
                "“启动 / 停止本地语音识别”的热键（{}）去掉了：加载 / 卸下本地识别在托盘和「设置 → 模型」里点",
                key_of(binding)
            )));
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
                // 算“变化”：键照旧能按，但热键上的确认不算了，权限里设成每次问的要玩家去「设置 → 权限」改一下才照旧
                notes.push(Said::changed(format!(
                    "热键「{}」{why}，照旧能按；以前在「设置 → 热键」的确认去掉了（权限里设成每次问的现在按不了，去「设置 → 权限」改成允许）",
                    key_of(binding)
                )));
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
            (None, Some(tool)) if kotone_core::upgrade::removed_tool(tool).is_some() => {
                bindings.push(binding.clone());
                continue;
            }
            (None, Some(tool)) => match program(tool) {
                // 这一次说不准：原样留着（连确认），下次启动再看
                ToolInProgram::Unknown => {
                    bindings.push(binding.clone());
                    continue;
                }
                ToolInProgram::Refused => {
                    keep(&format!("调用 {tool}：程序里调不了"));
                    notes.extend(stale_settings(
                        tool,
                        object.get("args"),
                        &format!("热键「{}」", key_of(binding)),
                        kotone_core::upgrade::STALE_FIX_IN_HOTKEY,
                    ));
                    continue;
                }
                ToolInProgram::Runs | ToolInProgram::NeedsAllow => {
                    let args = object
                        .get("args")
                        .cloned()
                        .unwrap_or_else(|| Value::Object(Map::new()));
                    if !lua_round_trips(&args) && !args.as_object().is_some_and(Map::is_empty) {
                        keep(&format!("调用 {tool}：参数没法原样写进程序"));
                        notes.extend(stale_settings(
                            tool,
                            Some(&args),
                            &format!("热键「{}」", key_of(binding)),
                            kotone_core::upgrade::STALE_FIX_IN_HOTKEY,
                        ));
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
        // 照搬：键不变、照旧能按（搬到了自动化里）；要先点“允许”的另记一笔“变化”
        notes.push(Said::carried(format!(
            "热键「{}」（{what}）变成了一条自动化「{name}」，键不变，在「自动化」页能看到",
            key_of(binding)
        )));
        // 第 4 步 10c：参数里用 settings.update 写了 0.2.0 不认的设置的，程序照原样生成（不改写），记一笔该怎么改
        notes.extend(stale_settings(
            &call_tool,
            args.as_ref(),
            &format!("自动化「{name}」（热键「{}」搬来的）", key_of(binding)),
            kotone_core::upgrade::STALE_FIX_IN_AUTOMATION,
        ));
        if program(&call_tool) == ToolInProgram::NeedsAllow {
            notes.push(Said::changed(format!(
                "自动化「{name}」调用 {call_tool} 要先在「自动化」页点“允许”；允许之前按热键「{}」不运行，键照常给游戏",
                key_of(binding)
            )));
        }
    }
    changed.then_some(HotkeyUpgrade {
        bindings,
        automations,
        notes,
        originals,
    })
}

/// 热键调的是 `settings.update`、补丁里写了 0.2.0 不认的设置（`kotone_core::upgrade::stale_settings_in_patch`）：那一笔（第 4 步 10c）。
fn stale_settings(
    tool: &str,
    args: Option<&serde_json::Value>,
    owner: &str,
    fix: &str,
) -> Option<Said> {
    if tool != kotone_core::upgrade::SETTINGS_UPDATE {
        return None;
    }
    let fixes = kotone_core::upgrade::stale_settings_in_patch(args?.get("patch")?);
    (!fixes.is_empty()).then(|| kotone_core::upgrade::stale_settings_note(owner, &fixes, fix))
}

// ---------------------------------------------------------------- 本体不再内置自动化（ADR 067 第 5 期）

/// 0.2.0 以前本体装进玩家库里的自动化的 id 都以它开头（内置插件清单 `[[automations]]` 装的是 `builtin-<插件 id>-…`）。
pub const OLD_BUILTIN_PREFIX: &str = "builtin-";
/// 以前本体装的“X 秒之后提醒我”（她的提醒工具从来不借它：她的提醒是一条“晚一会儿开始、只说一句”的程序，
/// `AutomationScheduler::schedule_reminder`）。现在是样子 `remind-later`。
pub const OLD_REMIND_ID: &str = "builtin-remind-later";
const OLD_CHAT_REPEAT_ID: &str = "builtin-chat-repeat";

/// 0.2.0-rc.8 及以前装的“定时喊话”：自己按“回车—打字—回车”，开聊天框的键写在参数 `open_key` 里（ADR 041 以前）。以前每次启动
/// 把没改过程序的这一份换成经入口发的那份（玩家改过的缺省值照留）；现在升级时换一次再看玩家碰没碰过（[`retire_builtin`]）。
pub const CHAT_REPEAT_SOURCE_BEFORE_ADR041: &str = r#"
for i = 1, args.times do
  key(args.open_key)
  wait(200)
  type_text(args.text)
  wait(100)
  key("Enter")
  if i < args.times then
    wait(args.interval_seconds * 1000)
  end
end
"#;

/// [`retire_builtin`] 要知道的：内置插件现在带的自动化（宿主交给自动化库的同一份 [`crate::bundled::PluginBundle`]）、有哪些内置
/// 插件（以前 `builtin-<插件 id>-…` 的那些要搬到它们那儿去），和热键表里有没有键指向某条自动化。
pub struct RetireContext<'a> {
    pub bundles: &'a [crate::bundled::PluginBundle],
    /// 内置插件的 id（不管这次读没读到它带的自动化）。
    pub plugins: &'a [&'a str],
    pub on_a_hotkey: &'a dyn Fn(&str) -> bool,
}

/// 0.2.0 以前最后发行的那份英雄联盟进加载界面播报突破口（本体装的 `builtin-lol-scout-on-loading`）交给她的那句话。
pub const OLD_LOL_SCOUT_ASK: &str =
    "这局进加载界面了。用 lol.scout 看看对面谁是突破口，用一句话告诉我原因（说成信息，不贴标签）。";

/// 0.2.0 以前最后发行的那份“英雄联盟这局打得特别好或特别差时她说几句”（英雄联盟清单 `[[automations]]` 装的
/// `builtin-lol-game-end-cheer`）的程序。
pub const OLD_LOL_GAME_END_SOURCE: &str = r#"
-- 这局打得特别好或特别差才叫她（args.* 由“这局结算了”自动填上）。下面的数字可以改
local LOSS_STREAK = 3 -- 今天连败到几局算“特别差”
local great = (args.win and args.damage_rank == 1) or args.penta_kill
local rough = args.today_loss_streak >= LOSS_STREAK
if not (great or rough) then
  return
end
ask("这局刚结束，这局总结的卡片上已经有一句预置的话了（给你的说明里写着）。这局的结果看附上的游戏事件。用你的口气说一两句给玩家情绪价值的话，可以接着卡片上那句说，别重复它。没什么特别想说的就不说：不调用 say、也不写字，直接结束。")
"#;

/// 那份“这局打得特别好或特别差”的参数（都由事件的同名字段填上；缺省值是事件没给时用的）。
const OLD_LOL_GAME_END_PARAMS: &str = r#"[
  {"name": "win", "label": "赢了没有", "description": "由“这局结算了”自动填上", "type": "boolean", "default": false},
  {"name": "damage_rank", "label": "伤害在我们队排第几", "description": "由“这局结算了”自动填上", "type": "number",
   "min": 0, "max": 100, "integer": true, "default": 0},
  {"name": "penta_kill", "label": "有没有五杀", "description": "由“这局结算了”自动填上", "type": "boolean", "default": false},
  {"name": "today_loss_streak", "label": "今天现在几连败", "description": "由“这局结算了”自动填上", "type": "number",
   "min": 0, "max": 1000, "integer": true, "default": 0}
]"#;

/// 以前装的、现在由内置插件带的那一条，最后发行时的样子（名字、说明、程序、参数）：玩家的那一条和它一样（触发只差开关）才算没改过。
struct Shipped {
    name: &'static str,
    description: &'static str,
    source: String,
    params: Vec<crate::library::ParamSpec>,
    /// 最后发行时的触发，和插件现在那条不一样时才写（JSON，`automations.json` 里的样子）：玩家的那条照它或者照插件现在那条
    /// （都只差开关）都算没改过。
    trigger: Option<&'static str>,
}

/// 0.2.0 以前最后发行的那份突破口的触发：游戏中心合成的“阶段变成加载”。ADR 069 第 4 期游戏中心删了，插件带的那条照 ADR 068
/// 推送表改成插件自己报的“进加载界面了”；没改过的照样整条搬到插件实例上（审查 1）。
const OLD_LOL_SCOUT_TRIGGER: &str = r#"{"event": ["game.phase_changed"], "game": "lol", "match": {"to": "loading"}, "oncePerMatch": true}"#;

fn shipped(id: &str) -> Option<Shipped> {
    match id {
        "builtin-lol-scout-on-loading" => Some(Shipped {
            name: "英雄联盟进加载界面播报突破口",
            description: "进加载界面时她查一下这局 10 个人的战绩，用一句话告诉你对面谁是突破口。每次花一次 AI 调用，默认关。",
            source: format!("ask({})", crate::library::lua_string(OLD_LOL_SCOUT_ASK)),
            params: Vec::new(),
            trigger: Some(OLD_LOL_SCOUT_TRIGGER),
        }),
        "builtin-lol-game-end-cheer" => Some(Shipped {
            name: "英雄联盟这局打得特别好或特别差时她说几句",
            description: "一局结束时，赢了而且伤害全队第一、拿了五杀，或者今天已经三连败，她接着这局总结卡片上那句再说一两句。只在这样的局才叫她，每次花一次 AI 调用；不想要就关掉。",
            source: OLD_LOL_GAME_END_SOURCE.to_string(),
            params: serde_json::from_str(OLD_LOL_GAME_END_PARAMS).expect("冻结的参数"),
            trigger: None,
        }),
        // 测试用的示例插件（`library` 的测试；本体不写插件的事件名，也就不拿英雄联盟那两条在这一层测）
        #[cfg(test)]
        "builtin-demo-cheer" => Some(Shipped {
            name: "示例跑完了她说一句",
            description: "示例插件的内置自动化",
            source: "if args.rank == 1 then
  ask(\"跑完了\")
end".into(),
            params: serde_json::from_value(serde_json::json!([{"name": "rank", "label": "第几",
                "description": "", "type": "number", "min": 0, "max": 10, "integer": true, "default": 0}]))
            .expect("示例的参数"),
            trigger: None,
        }),
        _ => None,
    }
}

/// 以前本体装的那一条现在对应的样子（[`crate::library::templates`]，`builtin-<样子 id>`）：没碰过就和它一字不差。“X 秒之后提醒我”
/// 的样子给“提醒什么”填了个缺省值（选了样子就能直接存），以前装的没有缺省值。
fn factory(id: &str) -> Option<crate::library::Template> {
    let stem = id.strip_prefix(OLD_BUILTIN_PREFIX)?;
    let mut template = crate::library::templates()
        .into_iter()
        .find(|t| t.id == stem && t.preset.is_none() && t.on.is_none())?;
    if id == OLD_REMIND_ID {
        for param in &mut template.params {
            if param.name == "text" {
                param.default = None;
            }
        }
    }
    Some(template)
}

/// 以前那一条现在是哪个内置插件带的哪条自动化：`builtin-<插件 id>-<自动化 id>` 对上宿主交来的插件和它的 `automations/<自动化 id>.luau`
/// （以前清单 `[[automations]]` 的 id 就是这样起的；英雄联盟进加载界面播报突破口以前写在本体里，id 也照这个规矩）。
fn moved_to<'a>(
    id: &str,
    bundles: &'a [crate::bundled::PluginBundle],
) -> Option<(
    &'a crate::bundled::PluginBundle,
    &'a crate::bundled::Bundled,
)> {
    let rest = id.strip_prefix(OLD_BUILTIN_PREFIX)?;
    bundles.iter().find_map(|bundle| {
        let name = rest.strip_prefix(&bundle.plugin)?.strip_prefix('-')?;
        bundle
            .automations
            .iter()
            .find(|a| a.id == name)
            .map(|a| (bundle, a))
    })
}

/// 以前那一条该搬到哪个内置插件（`builtin-<内置插件 id>-…`），不管这次读没读到它带的自动化。
fn belongs_to_a_builtin_plugin(id: &str, context: &RetireContext) -> bool {
    let Some(rest) = id.strip_prefix(OLD_BUILTIN_PREFIX) else {
        return false;
    };
    context
        .plugins
        .iter()
        .copied()
        .chain(context.bundles.iter().map(|b| b.plugin.as_str()))
        .any(|plugin| {
            rest.strip_prefix(plugin)
                .is_some_and(|name| name.starts_with('-'))
        })
}

/// 以前装进玩家库里的一条本体 / 内置插件自带的自动化升级时怎么办（ADR 067“本体不内置任何自动化”、ADR 072 搬迁表那一行，
/// 玩家 2026-11-29 定的）。`before` 是玩家库里现在的样子（玩家删过的是 None）。
///
/// - **现在是内置插件带的**（[`moved_to`]）：玩家没改过（程序、名字、说明和最后发行的那份一样，触发除了开关都一样，没加定时，
///   改过缺省值的参数插件那条都有，没有热键指向它）——原条目去掉，玩家的开关（触发开没开）、改过的参数带到那个插件实例上。
///   改过的、有热键指向的：原样留着当玩家自己的（[`Retire::KeepBeside`]），插件带的那条记成关着（免得同一件事叫她两次）。
///   玩家删过的：实例记成关着（以前删了就是不要了，不因为换了地方又开起来）。该搬去的内置插件这次没读到这一条：这次不动，
///   下次启动再来（[`Retire::Later`]）。
/// - **本体自己的**（提醒、七条按键连点类）：玩家改过参数、名字、说明、程序，加了定时或触发，点过“允许”，或者有热键指向它
///   （“开着的”）——都算碰过，原样留着，它已经是玩家写的自动化（`createdBy` 一直是玩家），只是以后不再算内置；没碰过的去掉
///   （要用的在新建时选样子）。rc.8 以前那份“定时喊话”先换成现在的写法（玩家改过的缺省值照留）再看碰没碰过。
/// - 认不出来的（以后没有对应的样子、也不是哪个内置插件带的）：留着（宁可多留，不删玩家的东西）。
pub fn retire_builtin(
    id: &str,
    before: Option<&crate::library::Automation>,
    context: &RetireContext,
) -> crate::library::Retire {
    use crate::library::Retire;
    if let Some((bundle, bundled)) = moved_to(id, context.bundles) {
        let mut instance = crate::bundled::Instance::new(&bundle.plugin, &bundle.version, bundled);
        let Some(old) = before else {
            instance.enabled = false;
            return Retire::Move(Box::new(instance));
        };
        if (context.on_a_hotkey)(id) || !moves_as_is(id, old, bundled) {
            instance.enabled = false;
            let mut kept = old.clone();
            kept.created_by = crate::library::CreatedBy::User;
            return Retire::KeepBeside(Box::new(kept), Box::new(instance));
        }
        instance.enabled = old
            .on
            .as_ref()
            .map_or(bundled.default_enabled, |on| on.enabled());
        if let Some(shipped) = shipped(id) {
            for param in &old.params {
                let unchanged = shipped
                    .params
                    .iter()
                    .any(|p| p.name == param.name && p.default == param.default);
                let (Some(value), false) = (&param.default, unchanged) else {
                    continue;
                };
                let one: serde_json::Map<String, serde_json::Value> =
                    [(param.name.clone(), value.clone())].into_iter().collect();
                // 放得进才带（[`moves_as_is`] 已经查过同名的参数插件那条有）
                let _ = instance.set_params(bundled, &one);
            }
        }
        return Retire::Move(Box::new(instance));
    }
    if belongs_to_a_builtin_plugin(id, context) {
        return Retire::Later;
    }
    let Some(old) = before else {
        return Retire::Keep;
    };
    let Some(factory) = factory(id) else {
        return Retire::Keep;
    };
    let mut current = old.clone();
    let refreshed = id == OLD_CHAT_REPEAT_ID
        && old.action.source().trim() == CHAT_REPEAT_SOURCE_BEFORE_ADR041.trim();
    if refreshed {
        current.params = factory
            .params
            .iter()
            .map(|p| {
                let mut p = p.clone();
                if let Some(kept) = old.params.iter().find(|o| o.name == p.name) {
                    p.default = kept.default.clone();
                }
                p
            })
            .collect();
        current.description = factory.description.clone();
        current.action = crate::library::AutomationBody::Program(crate::library::ProgramBody {
            source: factory.source.clone(),
        });
        // 程序换了：确认作废（ADR 046 D3）
        current.confirmed.clear();
    }
    let touched = (context.on_a_hotkey)(id)
        || !current.confirmed.is_empty()
        || current.schedule.is_some()
        || current.on.is_some()
        || current.name != factory.name
        || current.description != factory.description
        || current.params != factory.params
        || current.action.source().trim() != factory.source.trim();
    match (touched, refreshed) {
        (false, _) => Retire::Drop,
        (true, true) => Retire::KeepAs(Box::new(current)),
        (true, false) => Retire::Keep,
    }
}

/// 以前那一条玩家没改过、能整条搬到插件实例上：程序、名字、说明和最后发行的那份一样（[`shipped`]；不认得的一律算改过），没加
/// 定时，触发除了开关和插件现在那条一样（玩家删掉触发也算改过），参数的名字、说明、类型没动，改过缺省值的参数插件那条有同名的
/// （带得过去）。
fn moves_as_is(
    id: &str,
    old: &crate::library::Automation,
    bundled: &crate::bundled::Bundled,
) -> bool {
    let Some(shipped) = shipped(id) else {
        return false;
    };
    let was: Option<crate::triggers::Trigger> = shipped
        .trigger
        .map(|json| serde_json::from_str(json).expect("冻结的触发"));
    let same_trigger = match (&old.on, &bundled.on) {
        (Some(mine), Some(now)) => {
            let mut mine = mine.clone();
            mine.set_enabled(now.enabled());
            &mine == now
                || was.is_some_and(|mut was| {
                    was.set_enabled(now.enabled());
                    mine == was
                })
        }
        (None, None) => true,
        _ => false,
    };
    let same_params = old.params.len() == shipped.params.len()
        && old.params.iter().zip(&shipped.params).all(|(mine, was)| {
            let mut shape = mine.clone();
            shape.default = was.default.clone();
            shape == *was
                && (mine.default == was.default
                    || bundled.params.iter().any(|f| f.short() == was.name))
        });
    old.schedule.is_none()
        && old.name == shipped.name
        && old.description == shipped.description
        && old.action.source().trim() == shipped.source.trim()
        && same_trigger
        && same_params
}

/// 给 ADR 072“0.2.0 变了什么”那一页记的几笔（和热键升级同一个 `upgrade-notes.json`）。玩家删过、又没搬到哪儿的不记。
pub fn retire_notes(
    retired: &[crate::library::Retired],
    bundles: &[crate::bundled::PluginBundle],
) -> Vec<Said> {
    use crate::library::Retire;
    let mut notes = Vec::new();
    for done in retired {
        let name = done.before.as_ref().map(|a| a.name.as_str());
        match (&done.what, name) {
            // 认不出来的（没有对应的样子）：只是原样留着，说不上玩家改没改过
            (Retire::Keep, Some(name)) if factory(&done.id).is_none() => notes.push(Said::carried(format!(
                "以前 Kotone 自带的自动化「{name}」原样留着，现在算你自己的自动化"
            ))),
            (Retire::Keep, Some(name)) => notes.push(Said::carried(format!(
                "以前 Kotone 自带的自动化「{name}」你改过或在用，升级后变成你自己的自动化，照旧能用"
            ))),
            (Retire::KeepBeside(_, instance), Some(name)) => {
                let (plugin, _) = plugin_names(bundles, instance);
                // 变化：你的照留，插件带的那条要你去打开
                notes.push(Said::changed(format!(
                    "以前 Kotone 自带的自动化「{name}」你改过，留成你自己的；「{plugin}」插件带的那条先关着，要用的话在「自动化」页或插件页打开"
                )))
            }
            // 变化：程序改了写法
            (Retire::KeepAs(_), Some(name)) => notes.push(Said::changed(format!(
                "以前 Kotone 自带的自动化「{name}」你改过或在用，升级后变成你自己的自动化，程序换成了现在的写法，你改过的缺省值照留"
            ))),
            (Retire::Drop, Some(name)) => notes.push(Said::reset(format!(
                "以前 Kotone 自带的自动化「{name}」你没改过，升级后不再出现在「自动化」列表里；要用的话新建自动化时选这个样子"
            ))),
            (Retire::Move(instance), name) => {
                let (plugin, what) = plugin_names(bundles, instance);
                // 照搬：开关照你的（删过的记成关着）
                notes.push(Said::carried(match name {
                    None => format!(
                        "你删过的「{what}」现在是「{plugin}」插件带的自动化，记成关着；要用的话在「自动化」页或插件页打开"
                    ),
                    Some(_) => format!(
                        "「{what}」现在是「{plugin}」插件带的自动化（{}），在「自动化」页和插件页能开关、调参数",
                        if instance.enabled { "开着" } else { "关着" }
                    ),
                }));
            }
            _ => {}
        }
    }
    notes
}

/// 实例所在插件的名字、那条自动化的名字（读不到就用 id）。
fn plugin_names<'a>(
    bundles: &'a [crate::bundled::PluginBundle],
    instance: &'a crate::bundled::Instance,
) -> (&'a str, &'a str) {
    let bundle = bundles.iter().find(|b| b.plugin == instance.plugin);
    let plugin = bundle.map_or(instance.plugin.as_str(), |b| b.name.as_str());
    let what = bundle
        .and_then(|b| b.automations.iter().find(|a| a.id == instance.automation))
        .map_or(instance.automation.as_str(), |a| a.name.as_str());
    (plugin, what)
}

#[cfg(test)]
mod tests;
