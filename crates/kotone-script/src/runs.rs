//! 执行记录（ADR 045；ADR 067 第 1 期从 `kotone-core` 的自动化模块搬来）：一次执行 = 一条 [`Run`]，动作只有程序
//! （[`ProgramAction`]）。提醒是“晚一会儿开始、只说一句”的程序（[`reminder_source`]）；程序里调工具拿到的结果按“数据不是指令”挑
//! （[`program_view`]）。存盘、到点、取消这些调度的事在 [`crate::schedule`]。

use serde_json::{Map, Value};

use kotone_core::assistant::{Reminder, ReminderStatus};
use kotone_core::bus::Event;
use kotone_core::catalog::Caller;
use kotone_core::output::DeliveryKind;

use crate::library;
use crate::schedule::{MAX_ARGS_BYTES, MAX_NAME_CHARS, MAX_SOURCE_CHARS};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStatus {
    Pending,
    Running,
    Finished,
    Failed,
    Cancelled,
    Missed,
}

impl RunStatus {
    pub fn is_open(self) -> bool {
        matches!(self, RunStatus::Pending | RunStatus::Running)
    }
}

/// 热键上一次的那条执行算不算“还没跑完”（ADR 063 第 1 期，`kotone_core::hotkey_hold::KeyRuns` 问的就是这个）：只有正在跑的算。
/// 带延迟、还在等着开始的（`Pending`）不算——不然按一下后整个等待期（最长 7 天）再按都没反应；结束了的、找不到的也不算。
/// ADR 067 第 1 期从 `kotone_core::hotkey_hold` 搬来（它看的是执行记录的状态）。
pub fn still_running(status: Option<RunStatus>) -> bool {
    status == Some(RunStatus::Running)
}

/// 旧写法（rc.13 及以前）的“播报”：只为读旧定义、旧执行记录，读进来就转成程序（ADR 045 D1、D3），不再写。
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SpeakAction {
    pub text: String,
    pub delivery: Vec<DeliveryKind>,
}

/// 提醒的三段固定程序（ADR 045 D3）：只要语音、只要弹幕、两者都要。她的提醒工具、0.1 升级上来的旧助手、
/// 0.1 提醒导入、旧执行记录里的播报都生成这三段之一，`args.text` 是要说的话；[`Run::as_reminder`] 按它认提醒。
const REMIND_VOICE: &str = "say(args.text)";
const REMIND_DANMAKU: &str = "danmaku(args.text)";
const REMIND_BOTH: &str = "say(args.text, { danmaku = true })";

/// 按回答方式选提醒的程序（空的当语音）。
pub fn reminder_source(delivery: &[DeliveryKind]) -> &'static str {
    match (
        delivery.contains(&DeliveryKind::Voice),
        delivery.contains(&DeliveryKind::Danmaku),
    ) {
        (true, true) => REMIND_BOTH,
        (false, true) => REMIND_DANMAKU,
        _ => REMIND_VOICE,
    }
}

/// 反过来：是提醒的三段程序之一就给出回答方式。
fn reminder_delivery(source: &str) -> Option<Vec<DeliveryKind>> {
    match source.trim() {
        REMIND_VOICE => Some(vec![DeliveryKind::Voice]),
        REMIND_DANMAKU => Some(vec![DeliveryKind::Danmaku]),
        REMIND_BOTH => Some(vec![DeliveryKind::Voice, DeliveryKind::Danmaku]),
        _ => None,
    }
}

/// 一条提醒的程序（不绑窗口；名字取正文前几个字）。
pub(crate) fn reminder_action(text: &str, delivery: &[DeliveryKind]) -> ProgramAction {
    let text = text.trim();
    let mut args = Map::new();
    args.insert("text".into(), Value::from(text));
    ProgramAction {
        name: text.chars().take(MAX_NAME_CHARS).collect(),
        source: reminder_source(delivery).into(),
        automation_id: None,
        args,
        target: None,
        event: None,
        when: None,
        hotkey: None,
        started: StartedFrom::Other,
        initiators: Vec::new(),
    }
}

/// 程序要作用的游戏窗口：在**下指令时**记录，到期时窗口已关闭则失败，不改投当时的前台窗口。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunTarget {
    pub handle: u64,
    pub pid: u32,
    #[serde(default)]
    pub process_started_at: Option<u64>,
    /// 展示用：“标题 (进程名)”。
    pub label: String,
}

/// 程序：一段 Luau 源码（快照）与调用时固定的入参。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramAction {
    pub name: String,
    pub source: String,
    /// 来自哪个已保存的自动化；临时程序为 None。
    #[serde(default)]
    pub automation_id: Option<String>,
    #[serde(default)]
    pub args: Map<String, Value>,
    /// 绑定的游戏窗口：程序里用到游戏窗口（[`library::ProgramUses`]）才有；None = 不看前台、不占名额（ADR 045 D4）。
    #[serde(default)]
    pub target: Option<RunTarget>,
    /// 触发它的事件（按事件触发的才有，ADR 045 D8）：`ask()` 交给她时附上；对外只露 `type` 和 `game`。
    /// rc.13 读到这个字段会忽略；ADR 057 以前存的（`source` 是一串字）照样读得进来。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Event>,
    /// 触发它的状态条件（`on.when` 触发的才有，ADR 075 第 3 期）：运行记录里看得出是哪个命名空间的哪条条件。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<crate::triggers::WhenCause>,
    /// 热键触发的这一次带的“这个键”（ADR 063：`wait_release()` / `held()` / `pressed()`、“听一句”的
    /// `listen("release")`，ADR 056 第 4 期）；
    /// 别的为 None。只在内存里（不存盘、不对外），Kotone 重开以后等着的那一次就没有了。
    #[serde(skip)]
    pub hotkey: Option<kotone_core::hotkey_hold::ThisKey>,
    /// 这一次是怎么发起的（[`StartedFrom`]，第 4 步 6b 审查：只有玩家刚在插件页面上点了的那一次，Kotone 自带插件的 `ask()` 才替
    /// 玩家说）。只在内存里（不存盘、不对外），Kotone 重开以后等着的那一次算 `Other`。
    #[serde(skip)]
    pub started: StartedFrom,
    /// 发起方（收尾小修 11e，玩家 2026-12-05 定的 #3，锚点原则 7）：伙伴或外部 Agent 用 `automation.run`（她的 `saved.*` 也是）
    /// 跑的这一次是它；这次运行里再 `automation.run` 别的，一路带下去（嵌套洗不掉）。第二档输出（发到游戏聊天、说到游戏语音里、
    /// 叫伙伴）除了照作者那一行，还照这几行各判一次、取严。热键、事件、状态条件、定时、页面上点的、「自动化」页 ▶ 都是空的。
    /// **随执行记录存盘**（第二批审查后改，收尾小修：以前只在内存里，`delaySeconds` / `at` 晚一会儿跑的那一次 Kotone 重开以后
    /// 就没有发起方了，绕过了锚点原则 7）：空的不写；以前存的没有这个字段，读进来是空的（那时还没有发起方这回事）。不对外：
    /// 执行记录的对外形状（外壳的 `run_json`）里去掉。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub initiators: Vec<kotone_core::catalog::Caller>,
}

/// 一次运行是怎么发起的。宿主只在玩家刚（3 秒内）在这个插件的页面上点了、页面跑它自带的自动化那一次记 [`StartedFrom::PageClick`]；
/// 「自动化」页 ▶、热键、定时、事件 / 状态条件、她或外部 Agent 跑的都是 [`StartedFrom::Other`]。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StartedFrom {
    /// 玩家刚在插件页面上点了（`kotone.automation.run`，点击是新的）。
    PageClick,
    #[default]
    Other,
}

impl ProgramAction {
    pub(crate) fn validate(&self) -> Result<(), String> {
        let chars = self.source.trim().chars().count();
        if chars == 0 || chars > MAX_SOURCE_CHARS {
            return Err(format!("自动化内容为空或超过 {MAX_SOURCE_CHARS} 字"));
        }
        if self.name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("自动化名字最多 {MAX_NAME_CHARS} 字"));
        }
        let args = serde_json::to_vec(&self.args).map_err(|e| e.to_string())?;
        if args.len() > MAX_ARGS_BYTES {
            return Err("自动化入参过大".into());
        }
        Ok(())
    }

    /// 从触发事件填进入参的文字值：（参数名，值）。填法和 [`library::event_args`] 一样（参数名和事件 `data`
    /// 字段同名，或 camelCase 字段对 snake_case 参数）。
    pub fn event_filled_texts(&self) -> Vec<(&str, &str)> {
        let Some(event) = &self.event else {
            return Vec::new();
        };
        self.args
            .iter()
            .filter_map(|(name, value)| {
                let text = value.as_str().filter(|s| !s.trim().is_empty())?;
                let from_event = event
                    .fields()
                    .any(|(k, v)| (k == name || library::snake(k) == *name) && v == value);
                from_event.then_some((name.as_str(), text))
            })
            .collect()
    }

    /// `ask()` 的护栏（ADR 045 D2）：宿主（桌面端 `DesktopHost::ask`）把话交给她**之前**调用，报错就原样
    /// 交回脚本（脚本引擎只查长度）：
    /// - 只在保存的自动化里能用：临时程序（`automation_id = None`）没人看过，不能花 AI 调用、不能指使她；
    /// - 话里不能带从游戏事件填进来的入参值（别人起的名字不能进指令的位置）；
    /// - 话里不能带本次运行中模型 / 外部工具生成的文字（`extra_tainted`）。
    pub fn check_ask(&self, text: &str) -> Result<(), String> {
        self.check_ask_with(text, &[])
    }

    /// [`Self::check_ask`]，额外检查本次运行期间生成的受污染文本（`extra_tainted`）。
    pub fn check_ask_with(&self, text: &str, extra_tainted: &[String]) -> Result<(), String> {
        if self.automation_id.is_none() {
            return Err("ask() 只能在保存的自动化里用：先把这段程序保存成自动化".into());
        }
        if let Some((name, _)) = self
            .event_filled_texts()
            .into_iter()
            .find(|(_, value)| text.contains(value))
        {
            return Err(format!(
                "ask() 的话里带了游戏事件填进来的参数 {name}：别人起的名字不能进交给她的话里，\
                 触发它的事件会一起交给她"
            ));
        }
        let trimmed_text = text.trim();
        for entry in extra_tainted {
            let t = entry.trim();
            if t.is_empty() {
                continue;
            }
            let hit = if t.chars().count() >= 2 {
                text.contains(t)
            } else {
                trimmed_text == t
            };
            if hit {
                return Err(
                    "ask() 的话里带了不可直接转交给她的外部或模型生成内容，不能进交给她的话里"
                        .into(),
                );
            }
        }
        Ok(())
    }
}

/// 程序拿到的工具结果（ADR 046 D4“数据不是指令”）。结果不可信的工具（里面有玩家名、歌名、网页、第三方插件的内容）
/// 程序只拿到 `{status}`：结果里的 `status` 是小写英文词（`need_login`、`not_in_game`）就带上，否则 `"ok"`；可信的
/// 原样给。和 `ocr()` 只能问“有没有这段字”是同一条规矩，程序没法把别人写的字拼进 `say` / `line` / `card` / `ask`。
/// `value` 是宿主挑好的那份：有结构化结果（structuredContent）用它，没有用给她的那份内容（是 JSON 文字也认得出
/// `status`）。宿主（桌面端 `DesktopHost::tool`）交给脚本引擎之前调用。
pub fn program_view(value: &Value, untrusted: bool) -> Value {
    if !untrusted {
        return value.clone();
    }
    let parsed;
    let object = match value {
        Value::String(text) => {
            parsed = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
            &parsed
        }
        value => value,
    };
    let status = object
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| is_status_word(s))
        .unwrap_or("ok");
    serde_json::json!({ "status": status })
}

/// 别人写的字拿掉（ADR 046 D4，ADR 075 第 2 期审查）：字符串一律换成 null（程序里是 nil），数字、布尔、null 和对象、数组的
/// 结构照旧。程序能拿第三方插件写的状态做判断（`gold >= 3000`、`alive`），但拿不到它写的字，没法把字拼进 `say` / `line` /
/// `card` / `ask`。对象的键照旧（结构的一部分）。`state.schema` 读到第三方插件命名空间时用（[`state_program_view`]）；
/// `state.get` 的值还要去掉没声明的键（[`untrusted_state`]）。
pub fn without_text(value: &Value) -> Value {
    match value {
        Value::String(_) => Value::Null,
        Value::Array(items) => Value::Array(items.iter().map(without_text).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), without_text(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// 第三方插件命名空间里给程序的那一份（ADR 075 第 3 期，第 2 期审查留下的“键名也能带字”）：字符串换成 null（[`without_text`]
/// 的规矩），**对象只留 `[state]` Schema 声明过的键**（`properties` 里有的；数组照 `items` 往下走），没声明的键整个丢掉——第三方
/// 插件就没法把字写进键名、让程序用 `pairs` 拿到。`schema` 是这一块对应的 Schema（[`schema_at`]）；没有 Schema（插件没写
/// `[state]`、或这一块的 Schema 没写 `properties`）就一个键都不留。`additionalProperties` / `patternProperties` 不算声明（键名是
/// 插件运行时起的，正是要堵的那种）。观察项的结果在 `watches` 下，宿主按清单的观察项生成了 Schema，照样能读。
pub fn untrusted_state(value: &Value, schema: Option<&Value>) -> Value {
    match value {
        Value::String(_) => Value::Null,
        Value::Array(items) => {
            let item = schema
                .and_then(|s| s.get("items"))
                .filter(|i| i.is_object());
            Value::Array(items.iter().map(|v| untrusted_state(v, item)).collect())
        }
        Value::Object(map) => {
            let declared = schema
                .and_then(|s| s.get("properties"))
                .and_then(Value::as_object);
            Value::Object(
                map.iter()
                    .filter_map(|(k, v)| {
                        let sub = declared?.get(k)?;
                        Some((k.clone(), untrusted_state(v, Some(sub))))
                    })
                    .collect(),
            )
        }
        other => other.clone(),
    }
}

/// 命名空间的 Schema 里，路径（[`kotone_core::state::parse_path`] 拆出来的段）那一块的 Schema：对象按 `properties` 往下走，
/// 数组（段是下标）按 `items`。走不下去是 None（[`untrusted_state`] 就一个键都不留）。
pub fn schema_at<'a>(schema: &'a Value, segments: &[String]) -> Option<&'a Value> {
    let mut at = schema;
    for segment in segments {
        at = match at.get("properties").and_then(|p| p.get(segment)) {
            Some(sub) => sub,
            None if segment.bytes().all(|b| b.is_ascii_digit()) => at.get("items")?,
            None => return None,
        };
    }
    Some(at)
}

/// 程序拿到的 `state.get` / `state.schema` 结果（ADR 075 第 2 期审查，第 3 期补键名）。这一次结果标了 `untrusted`（读到第三方插件的
/// 命名空间）时，别人写的字拿掉：`state.get` 的 `value` 走 [`untrusted_state`]（字换成 null，只留 Schema 声明过的键；
/// `schema_of` 给命名空间登记的 Schema）；`state.schema` 拿掉说明（`label`、Schema、字段表里的字，[`without_text`]；键是 Schema
/// 自己的结构），命名空间名和 `owner`（地基查过格式的 id）照给。没标的（`kotone`、Kotone 自己带的插件）原样给；没写
/// `untrusted` 的当不可信。`result` 是工具服务的结果（对象；是 JSON 文字也认）。自动化里的 `state(path)` 也走这一个
/// （[`state_for_program`]）。
pub fn state_program_view(result: &Value, schema_of: &dyn Fn(&str) -> Option<Value>) -> Value {
    let parsed;
    let result = match result {
        Value::String(text) => {
            parsed = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
            &parsed
        }
        other => other,
    };
    if result.get("untrusted") == Some(&Value::Bool(false)) {
        return result.clone();
    }
    // state.get：只有 value 是插件写的
    if result.get("value").is_some() {
        let schema = result
            .get("namespace")
            .and_then(Value::as_str)
            .and_then(schema_of);
        let segments = result
            .get("path")
            .and_then(Value::as_str)
            .map(kotone_core::state::parse_path);
        let at = match (&schema, segments) {
            (Some(schema), None) => Some(schema),
            (Some(schema), Some(Ok(segments))) => schema_at(schema, &segments),
            _ => None,
        };
        let mut out = result.clone();
        if let Some(value) = out.get_mut("value") {
            *value = untrusted_state(value, at);
        }
        return out;
    }
    // state.schema：除了 id 都拿掉字
    let keep_ids = |stripped: &mut Value, original: &Value| {
        for key in ["namespace", "owner"] {
            if let (Some(slot), Some(id)) = (stripped.get_mut(key), original.get(key)) {
                *slot = id.clone();
            }
        }
    };
    let mut out = without_text(result);
    keep_ids(&mut out, result);
    if let (Some(Value::Array(items)), Some(Value::Array(originals))) =
        (out.get_mut("namespaces"), result.get("namespaces"))
    {
        for (item, original) in items.iter_mut().zip(originals) {
            keep_ids(item, original);
        }
    }
    out
}

/// 自动化里的 `state(path)`（ADR 075 第 3 期）：`state("farm.me.gold")`、`state("farm")`、`state('farm.watches["farm.ripe"].status')`。
/// 和工具 `state.get` 同一份数据、同一套规矩：路径第一段是命名空间，后面照 `state.get` 的 `path`（同一个解析，方括号带引号的段也认）；
/// 结果照 `state.get` 做（[`kotone_core::catalog::state::get_with`]，`builtin` 认 Kotone 自己带的插件），再走程序拿 `state.get` 结果的
/// 同一个函数（[`state_program_view`]：第三方插件命名空间的字换成 nil、只留 Schema 声明过的键），返回其中的值（拷贝，程序改不了表）。
/// 没有这个命名空间、路径上没有东西是 null（程序里 nil）；路径写错是错。权限（和 `state.get` 一样要不要确认）由宿主在调这个之前查。
pub fn state_for_program(
    store: &kotone_core::state::StateStore,
    path: &str,
    builtin: impl Fn(&str) -> bool,
) -> Result<Value, String> {
    let (namespace, _) = kotone_core::state::split_path(path).map_err(|e| e.to_string())?;
    let rest = path.trim()[namespace.len()..].trim_start_matches('.');
    let args = kotone_core::catalog::state::GetArgs {
        namespace,
        path: Some(rest.to_string()).filter(|p| !p.is_empty()),
    };
    let result =
        kotone_core::catalog::state::get_with(store, &args, builtin).map_err(|e| e.to_string())?;
    let view = state_program_view(&result, &|ns: &str| store.schema(ns).map(|s| s.schema));
    Ok(view.get("value").cloned().unwrap_or(Value::Null))
}

/// 不可信的工具没成时程序拿到的原因：只有“没成”，具体原因（可能带着别人写的字）只记进日志（D4）。
pub const UNTRUSTED_FAILURE: &str = "没成";

/// 工具没成时交给程序的原因（[`program_view`] 的另一半）：可信的照原因给，不可信的只有 [`UNTRUSTED_FAILURE`]。
pub fn program_failure(reason: &str, untrusted: bool) -> String {
    if untrusted {
        UNTRUSTED_FAILURE.into()
    } else {
        reason.to_string()
    }
}

/// 读游戏聊天读到的一条消息（ADR 061 第 4 期审查后）。宿主只把它交给脚本引擎做成不透明的句柄（`kotone_script` 的
/// `GameChatText`）：程序只拿到条数、新消息条数，和 `:has(字)` / `:count(字)` / `:find(字)` 这些布尔、数字的判断，拿不到
/// 字——和 `ocr()` 同一条规矩（D4“数据不是指令”）：别人写的字没法拼进 `chat` / `type_text` / `say` / `card` / `ask`……
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub text: String,
    /// 这次读才第一次看到。
    pub new: bool,
}

/// 从 `game_chat.read` 的结果（给她那份 JSON，或者它的文字）里取聊天跟踪看得到的消息。
pub fn game_chat_read_messages(value: &Value) -> Vec<ChatMessage> {
    let parsed;
    let object = match value {
        Value::String(text) => {
            parsed = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
            &parsed
        }
        value => value,
    };
    object["chatTracking"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            Some(ChatMessage {
                text: m["text"].as_str()?.to_string(),
                new: m["newThisRead"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

/// 程序里 `tool("game.act")` 做成了拿到的（ADR 060 第 3 期审查后）：只有 `{status, sent, total, stopReason?}`——几步发出去了、
/// 一共几步、为什么停（小写英文词）。结尾那一眼（截图、屏幕上的字 `elements`）、新的 `observationId`、提示一律不给：屏幕上
/// 的字是别人写的（D4），observationId 也不能让程序自己拿到。
pub fn game_act_program_view(value: &Value) -> Value {
    let parsed;
    let object = match value {
        Value::String(text) => {
            parsed = serde_json::from_str::<Value>(text).unwrap_or(Value::Null);
            &parsed
        }
        value => value,
    };
    let mut out = serde_json::json!({ "status": "ok" });
    for key in ["sent", "total"] {
        if let Some(n) = object.get(key).and_then(Value::as_u64) {
            out[key] = n.into();
        }
    }
    if let Some(reason) = object
        .get("stopReason")
        .and_then(Value::as_str)
        .filter(|s| is_status_word(s))
    {
        out["stopReason"] = reason.into();
    }
    out
}

/// 程序里 `tool("game.act")` 没成时拿到的原因：只有不带 observationId、不带屏幕内容的固定说法（真的原因只记进日志）。
pub fn game_act_program_failure(reason: &str) -> String {
    let said = if reason.contains("不是最近一次 game.look") {
        "没成：observationId 不对"
    } else if reason.contains("还没有看过画面") {
        "没成：还没有看过画面"
    } else if reason == kotone_core::input_lock::PROGRAM_RUNNING {
        kotone_core::input_lock::PROGRAM_RUNNING
    } else if reason.contains("游戏窗口已经关闭") {
        "没成：游戏窗口已经关闭"
    } else if reason.contains("还没轮到") {
        "没成：键盘正被占着"
    } else if reason.contains("设置为不许操作") || reason.contains("不允许自动化输入")
    {
        "没成：这个游戏不许操作（去「设置 → 权限」里改）"
    } else if reason.contains("「自动化」页点“允许”") {
        "没成：要先在「自动化」页允许"
    } else {
        UNTRUSTED_FAILURE
    };
    said.to_string()
}

/// `status` 只认小写英文词：字母开头，只有小写字母和 `_`，最多 32 个字符。
fn is_status_word(status: &str) -> bool {
    status.len() <= 32
        && status.starts_with(|c: char| c.is_ascii_lowercase())
        && status.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RunAction {
    Program(ProgramAction),
}

/// 旧执行记录里的动作（只为读，[`crate::schedule::AutomationScheduler::open`] 读到就换掉并存盘）：播报换成提醒的程序；
/// rc.13 及以前替玩家发到游戏聊天的一句话（`kind: "chat"`，那不是自动化，2026-11-27 玩家）去掉。
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum StoredAction {
    Speak(SpeakAction),
    Program(Box<ProgramAction>),
    Chat(serde::de::IgnoredAny),
}

/// 程序执行的结果摘要。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramReport {
    /// `finished` / `stopped` / `limit` / `error`
    pub outcome: String,
    pub keys: u32,
    pub duration_ms: u64,
    #[serde(default)]
    pub log: Vec<String>,
}

/// 一次执行（执行记录）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", from = "RunWire")]
pub struct Run {
    pub id: String,
    /// 谁发起的（玩家、伙伴、外部 Agent，或者地基到点 / 事件来了启动的，ADR 057；以前是 `sessionId` 一串字）。
    pub caller: Caller,
    /// 她发起的：是哪段对话 / 哪次请求（旧助手的提醒视图 [`Reminder::session_id`] 带回这个）；别人发起的为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    pub action: RunAction,
    pub created_at_ms: u64,
    pub due_at_ms: u64,
    pub status: RunStatus,
    /// 失败、停止或错过的原因。
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub started_at_ms: Option<u64>,
    #[serde(default)]
    pub finished_at_ms: Option<u64>,
    #[serde(default)]
    pub report: Option<ProgramReport>,
}

/// 谁发起的、哪段对话：现在写 `caller` 和 `conversation`，ADR 057 以前只有一串 `sessionId`
/// （[`Caller::from_legacy_session`]；认成伙伴的，那串字就是她的对话）。
fn origin_of(
    caller: Option<Caller>,
    conversation: Option<String>,
    session_id: Option<String>,
) -> (Caller, Option<String>) {
    match caller {
        Some(caller) => (caller, conversation),
        None => {
            let session = session_id.unwrap_or_default();
            let caller = Caller::from_legacy_session(&session);
            let conversation = matches!(caller, Caller::Companion { .. }).then_some(session);
            (caller, conversation)
        }
    }
}

/// 读进来的执行记录：发起方可能还是旧的 `sessionId`。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunWire {
    id: String,
    #[serde(default)]
    caller: Option<Caller>,
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    action: RunAction,
    created_at_ms: u64,
    due_at_ms: u64,
    status: RunStatus,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    started_at_ms: Option<u64>,
    #[serde(default)]
    finished_at_ms: Option<u64>,
    #[serde(default)]
    report: Option<ProgramReport>,
}

impl From<RunWire> for Run {
    fn from(w: RunWire) -> Self {
        let (caller, conversation) = origin_of(w.caller, w.conversation, w.session_id);
        Self {
            id: w.id,
            caller,
            conversation,
            action: w.action,
            created_at_ms: w.created_at_ms,
            due_at_ms: w.due_at_ms,
            status: w.status,
            message: w.message,
            started_at_ms: w.started_at_ms,
            finished_at_ms: w.finished_at_ms,
            report: w.report,
        }
    }
}

/// 存盘时的执行记录：和 [`Run`] 一样，只是动作还可能是旧写法、发起方还可能是旧的 `sessionId`。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredRun {
    id: String,
    #[serde(default)]
    caller: Option<Caller>,
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
    action: StoredAction,
    created_at_ms: u64,
    due_at_ms: u64,
    status: RunStatus,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    started_at_ms: Option<u64>,
    #[serde(default)]
    finished_at_ms: Option<u64>,
    #[serde(default)]
    report: Option<ProgramReport>,
}

impl StoredRun {
    /// 换成现在的样子；旧的发到游戏聊天去掉（None）。第二项：是不是换过。
    pub(crate) fn upgrade(self) -> (Option<Run>, bool) {
        let (action, changed) = match self.action {
            // 程序里改了名的函数照对照表改写（ADR 061 第 2 期、ADR 072）：提醒的那三段、排着的、历史都改
            StoredAction::Program(mut program) => {
                match crate::upgrade::program_source(&program.source) {
                    Some(source) => {
                        program.source = source;
                        (*program, true)
                    }
                    None => (*program, false),
                }
            }
            StoredAction::Speak(speak) => (reminder_action(&speak.text, &speak.delivery), true),
            StoredAction::Chat(_) => return (None, true),
        };
        let (caller, conversation) = origin_of(self.caller, self.conversation, self.session_id);
        let run = Run {
            id: self.id,
            caller,
            conversation,
            action: RunAction::Program(action),
            created_at_ms: self.created_at_ms,
            due_at_ms: self.due_at_ms,
            status: self.status,
            message: self.message,
            started_at_ms: self.started_at_ms,
            finished_at_ms: self.finished_at_ms,
            report: self.report,
        };
        (Some(run), changed)
    }
}

impl Run {
    pub fn program(&self) -> &ProgramAction {
        let RunAction::Program(program) = &self.action;
        program
    }

    /// 绑了游戏窗口（占名额、停下时连等待中的一起取消，ADR 045 D5、D6）。
    pub fn bound_to_window(&self) -> bool {
        self.program().target.is_some()
    }

    /// 展示名：提醒取正文，别的取名字。
    pub fn title(&self) -> &str {
        let program = self.program();
        match self.reminder_text() {
            Some(text) => text,
            None => &program.name,
        }
    }

    /// 提醒形状的程序（三段固定源码之一，`args.text` 是文字）的正文和回答方式。
    fn reminder_parts(&self) -> Option<(&str, Vec<DeliveryKind>)> {
        let program = self.program();
        let delivery = reminder_delivery(&program.source)?;
        let text = program.args.get("text")?.as_str()?;
        Some((text, delivery))
    }

    fn reminder_text(&self) -> Option<&str> {
        self.reminder_parts().map(|(text, _)| text)
    }

    /// 提醒界面与旧助手接口沿用的视图（只对提醒形状的程序有意义）。
    pub fn as_reminder(&self) -> Option<Reminder> {
        let (text, delivery) = self.reminder_parts()?;
        Some(Reminder {
            id: self.id.clone(),
            session_id: self
                .conversation
                .clone()
                .unwrap_or_else(|| self.caller.label()),
            text: text.to_string(),
            delivery,
            created_at_ms: self.created_at_ms,
            due_at_ms: self.due_at_ms,
            status: match self.status {
                RunStatus::Pending => ReminderStatus::Pending,
                RunStatus::Running => ReminderStatus::Delivering,
                RunStatus::Finished => ReminderStatus::Delivered,
                RunStatus::Failed => ReminderStatus::Failed,
                RunStatus::Cancelled => ReminderStatus::Cancelled,
                RunStatus::Missed => ReminderStatus::Missed,
            },
            error: self.message.clone(),
        })
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        self.program().validate()
    }
}

#[cfg(test)]
mod tests;
