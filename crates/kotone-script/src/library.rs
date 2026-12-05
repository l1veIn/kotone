//! 已保存的自动化（定义，ADR 013 §2）：名字、说明、入参声明、程序、创建者。存在
//! `~/.kotone/automations.json`。运行时先按声明校验入参（[`validate_args`]），再由调度器生成
//! 执行记录；执行记录保存源码快照，之后修改或删除定义不影响已安排的执行。
//!
//! 动作只有程序（ADR 045 D1）：说一句、弹幕、推送、交给她都是程序里的函数。旧写法（“播报”“让她做”）
//! 由私有类型读进来、转成等价的程序（[`AutomationLibrary::open`] 转完存盘；工具 `automation.save`
//! 收到的旧写法在解析 [`AutomationDraft`] 时就转好）。
//!
//! ADR 067 第 1 期从 `kotone-core` 搬来。第 5 期起本体不再内置任何自动化：以前装进玩家库里的那几条升级时由
//! [`AutomationLibrary::retire_builtins`] 处理一次（规矩在 [`crate::upgrade::retire_builtin`]），按键连点这类常用程序变成新建时选的
//! 样子（[`templates`]，`templates/*.luau`）。

use std::{collections::BTreeMap, path::PathBuf, sync::Mutex};

use serde_json::{Map, Value};

use kotone_core::assistant::validate_content;
use kotone_core::bus::Event;
use kotone_core::catalog::EventCatalog;
use kotone_core::clock::now_ms;
use kotone_core::output::DeliveryKind;

use crate::bundled::{param_spec, Bundled, ForkedFrom, Instance, InstanceView, PluginBundle};
use crate::runs::{reminder_source, SpeakAction};
use crate::schedule::{write_atomic, MAX_NAME_CHARS, MAX_SOURCE_CHARS};
use crate::triggers::{validate_on, EventTrigger, Trigger, TriggerNotes};

pub const MAX_AUTOMATIONS: usize = 200;
pub const MAX_PARAMS: usize = 16;
const MAX_DESCRIPTION_CHARS: usize = 200;
const MAX_LABEL_CHARS: usize = 40;
const MAX_TEXT_PARAM_CHARS: u32 = 200;
const MAX_CHOICES: usize = 16;
const STORE_VERSION: u32 = 1;
/// 旧写法“让她做”那句话最多多少字（和脚本引擎里 `ask()` 的上限一样）。
const MAX_PROMPT_CHARS: usize = 500;

/// 入参类型。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ParamKind {
    /// 数字；`integer` 时必须是整数。
    Number {
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
        #[serde(default)]
        integer: bool,
    },
    /// 文字（不能有换行）。
    Text {
        #[serde(default = "default_text_max")]
        max_length: u32,
    },
    Boolean,
    /// 几个固定选项之一。
    Choice {
        options: Vec<String>,
    },
    /// 按键名，如 `Q`、`Enter`、`Ctrl+Q`。
    Key,
    /// 窗口客户区比例区域 `{x, y, w, h}`。
    Region,
    /// 颜色 `{r, g, b}`。
    Color,
    /// 模板图片（`find_image` 用）：`{image: "<sha256>"}`，指向 `~/.kotone/automation-images/`
    /// 里的 PNG。提交时可以给 `{png: "<base64>"}`，由桌面端存成文件后换成引用。
    Image,
}

/// 图片引用是否合法（64 位小写十六进制 sha256）。
pub fn is_image_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn default_text_max() -> u32 {
    MAX_TEXT_PARAM_CHARS
}

/// 一个入参的声明。没有 `default` 的参数调用时必须给。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamSpec {
    /// 程序里的名字（`args.<name>`）：小写字母、数字、下划线，字母开头。
    pub name: String,
    /// 界面上的名字；缺省同 `name`。
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(flatten)]
    pub kind: ParamKind,
    #[serde(default)]
    pub default: Option<Value>,
}

/// 定义里的动作（不含执行时才有的目标窗口与入参）：只有程序（ADR 045 D1）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AutomationBody {
    Program(ProgramBody),
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramBody {
    pub source: String,
}

impl AutomationBody {
    pub fn source(&self) -> &str {
        let AutomationBody::Program(program) = self;
        &program.source
    }

    /// 程序里用到了什么（用不用游戏窗口、会不会叫她）。
    pub fn uses(&self) -> ProgramUses {
        ProgramUses::of(self.source())
    }
}

/// 旧写法（rc.13 及以前）的“让她做”（ADR 036 D8）：只为读进来转成 `ask("…")`。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptBody {
    text: String,
}

/// 读进来的动作：现在的程序，或旧写法（转成程序，ADR 045 D1）。
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum StoredBody {
    Program(ProgramBody),
    Speak(SpeakAction),
    Prompt(PromptBody),
}

impl StoredBody {
    /// 工具 / 界面交来的旧写法先照旧规矩查一遍（话不能为空、回答方式不能重复、`{参数}` 要有对应的参数），
    /// 免得转出一段跑不起来的程序。存盘里的旧定义当初查过，不再查。
    fn check(&self, params: &[ParamSpec]) -> Result<(), String> {
        match self {
            StoredBody::Program(_) => Ok(()),
            StoredBody::Speak(speak) => {
                validate_content(&speak.text, &speak.delivery)?;
                for name in placeholders(&speak.text) {
                    if !params.iter().any(|p| p.name == name) {
                        return Err(format!("播报里的 {{{name}}} 没有对应的参数"));
                    }
                }
                Ok(())
            }
            StoredBody::Prompt(prompt) => {
                let chars = prompt.text.trim().chars().count();
                if chars == 0 || chars > MAX_PROMPT_CHARS {
                    return Err(format!(
                        "“让她做”的那句话不能为空，最多 {MAX_PROMPT_CHARS} 字"
                    ));
                }
                Ok(())
            }
        }
    }

    /// 转成程序；第二项：是不是旧写法。
    fn upgrade(self, params: &[ParamSpec]) -> (AutomationBody, bool) {
        let source = match self {
            StoredBody::Program(program) => return (AutomationBody::Program(program), false),
            StoredBody::Speak(speak) => speak_source(params, speak.text.trim(), &speak.delivery),
            StoredBody::Prompt(prompt) => format!("ask({})", lua_string(prompt.text.trim())),
        };
        (AutomationBody::Program(ProgramBody { source }), true)
    }
}

/// Luau 字符串字面量（双引号；反斜杠、引号、换行和控制字符转义）。
pub(crate) fn lua_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// 旧播报文字里的 `{参数名}`。
fn placeholders(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else { break };
        let name = &after[..end];
        if is_identifier(name) {
            out.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    out
}

/// 旧播报 → 一句 `say` / `danmaku`（ADR 045 D1；ADR 061 起 `toast` 叫 `danmaku`）：`"该{text}了"` → `say("该" .. args.text .. "了")`。
/// 显示和以前的 `{参数}` 替换一样：文字原样，数字 `tostring`，开关“是 / 否”。只要语音 `say(X)`，只要弹幕
/// `danmaku(X)`，两者都要 `say(X, { danmaku = true })`（一次投递，语音和弹幕同时出现）。
fn speak_source(params: &[ParamSpec], text: &str, delivery: &[DeliveryKind]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut literal = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        literal.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let param = after.find('}').and_then(|end| {
            let name = &after[..end];
            params.iter().find(|p| p.name == name).map(|p| (p, end))
        });
        match param {
            Some((spec, end)) => {
                if !literal.is_empty() {
                    parts.push(lua_string(&std::mem::take(&mut literal)));
                }
                let arg = format!("args.{}", spec.name);
                parts.push(match spec.kind {
                    ParamKind::Text { .. } | ParamKind::Choice { .. } | ParamKind::Key => arg,
                    ParamKind::Boolean => format!("({arg} and \"是\" or \"否\")"),
                    _ => format!("tostring({arg})"),
                });
                rest = &after[end + 1..];
            }
            None => {
                literal.push('{');
                rest = after;
            }
        }
    }
    literal.push_str(rest);
    if !literal.is_empty() || parts.is_empty() {
        parts.push(lua_string(&literal));
    }
    let said = parts.join(" .. ");
    // 和提醒同一个规矩：选的是哪段固定程序，就照它的样子写（`args.text` 换成这里拼出来的话）。
    reminder_source(delivery).replace("args.text", &said)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CreatedBy {
    User,
    Companion,
    Agent,
}

impl CreatedBy {
    /// 在调用方里算谁写的（ADR 057）：外部 Agent 还分不出是哪一个，记成工具服务。
    pub fn author(self) -> kotone_core::catalog::Author {
        use kotone_core::catalog::{Author, TOOL_SERVICE};
        match self {
            Self::User => Author::Player,
            Self::Companion => Author::Companion,
            Self::Agent => Author::ExternalAgent {
                name: TOOL_SERVICE.into(),
            },
        }
    }
}

/// 定时（类似 crontab，本地时间）：到点用 `args` 运行一次。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    /// 五段 `分 时 日 月 周`，或 `@daily` 等（见 [`crate::schedule::cron`]）。
    pub cron: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    /// 到点运行时用的入参（没给的用参数默认值）。
    #[serde(default)]
    pub args: Map<String, Value>,
}

fn enabled_by_default() -> bool {
    true
}

/// 表示“几秒后再开始”的参数名（ADR 045 D7：任何自动化声明了这个数字参数都生效，见 [`delay_ms`]）。
pub const DELAY_PARAM: &str = "delay_seconds";

/// 已保存的自动化。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", from = "StoredAutomation")]
pub struct Automation {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub params: Vec<ParamSpec>,
    pub action: AutomationBody,
    pub created_by: CreatedBy,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    /// 定时运行；None = 只手动 / 由琴音运行。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Schedule>,
    /// 游戏事件触发（ADR 036 D6）或状态条件触发（`on.when`，ADR 075 第 3 期）；None = 不按事件、状态运行。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<Trigger>,
    /// 玩家确认过这段程序可以调的工具（ADR 046 D3）：工具 → 确认时它的副作用。只有 Kotone 窗口能写
    /// （[`AutomationLibrary::confirm`]）；提交的草稿带它直接拒；程序一改就清掉（谁改的都算），只改名字、参数、
    /// 触发不动它。rc.13 读到这个字段会忽略。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub confirmed: BTreeMap<String, Vec<String>>,
    /// 升级时按对照表改写过程序里的旧函数名（ADR 061 第 2 期：`toast` → `danmaku`、`push` → `line`）就记下是哪个版本改的
    /// （[`kotone_core::upgrade::RENAMED_IN`]），给 ADR 072 的“0.2.0 变了什么”那一页标“已按新名字改写”。程序一改（玩家或她再存
    /// 一次，程序就是新写的了）就清掉。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renamed_in: Option<String>,
    /// 从插件自带的哪条自动化复制来的（ADR 067 第 2 期：玩家或伙伴改了实例的源码，就复制成这样一条普通自动化，界面写“不再跟着插件
    /// 更新”）。rc 版读到这个字段会忽略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forked_from: Option<ForkedFrom>,
    /// 插件自带自动化的实例（ADR 067 第 2 期）：库按插件现在的文件现算出来的（[`AutomationLibrary::list`] / [`AutomationLibrary::get`]），
    /// **不存盘**（实例在存盘文件的 `instances` 里，只记参数和开关）。普通自动化是 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<InstanceView>,
}

impl Automation {
    /// 是插件自带自动化的实例（不是玩家库里的普通自动化）。
    pub fn is_instance(&self) -> bool {
        self.instance.is_some()
    }
}

/// 存盘里的自动化：和 [`Automation`] 一样，只是动作还可能是旧写法。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredAutomation {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    params: Vec<ParamSpec>,
    action: StoredBody,
    created_by: CreatedBy,
    created_at_ms: u64,
    updated_at_ms: u64,
    #[serde(default)]
    schedule: Option<Schedule>,
    #[serde(default)]
    on: Option<Trigger>,
    #[serde(default)]
    confirmed: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    renamed_in: Option<String>,
    #[serde(default)]
    forked_from: Option<ForkedFrom>,
}

impl StoredAutomation {
    /// 第二项：动作是不是旧写法（转过了要存盘）。
    fn upgrade(self) -> (Automation, bool) {
        let (mut action, upgraded) = self.action.upgrade(&self.params);
        // 程序里改了名的函数（ADR 061：`toast` → `danmaku`、`push` → `line`）按对照表改写（ADR 072）。只改名、调的工具不变，
        // 玩家的确认照留
        let AutomationBody::Program(program) = &mut action;
        let renamed = match crate::upgrade::program_source(&program.source) {
            Some(source) => {
                program.source = source;
                true
            }
            None => false,
        };
        // 程序里调的工具改了名（第 4 步 3b：`voice_chat.*`，参数前后一样）：玩家给旧名字的确认跟到新名字上（照她的权限规则的
        // 改写，`kotone_core::upgrade::settings`；新名字已经有确认的照新名字的）
        let mut confirmed = self.confirmed;
        if renamed {
            for (old, new) in kotone_core::upgrade::RENAMED_TOOLS {
                if let Some(effects) = confirmed.remove(*old) {
                    confirmed.entry((*new).to_string()).or_insert(effects);
                }
            }
        }
        let automation = Automation {
            id: self.id,
            name: self.name,
            description: self.description,
            params: self.params,
            action,
            created_by: self.created_by,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            schedule: self.schedule,
            on: self.on,
            // 旧写法转出来的程序不调工具，没有确认可留
            confirmed: if upgraded { BTreeMap::new() } else { confirmed },
            renamed_in: if renamed {
                Some(kotone_core::upgrade::RENAMED_IN.to_string())
            } else {
                self.renamed_in
            },
            forked_from: self.forked_from,
            instance: None,
        };
        (automation, upgraded || renamed)
    }
}

impl From<StoredAutomation> for Automation {
    fn from(stored: StoredAutomation) -> Self {
        stored.upgrade().0
    }
}

/// 新建或覆盖时提交的内容（`id` 为空 = 新建）。`action` 收旧写法（工具 `automation.save` 已发布的
/// `speak` / `prompt`），解析时就转成等价的程序（ADR 045 D1）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", try_from = "DraftFields")]
pub struct AutomationDraft {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub params: Vec<ParamSpec>,
    pub action: AutomationBody,
    #[serde(default)]
    pub schedule: Option<Schedule>,
    #[serde(default)]
    pub on: Option<Trigger>,
}

/// 提交上来的样子（不认识的字段直接拒，打错字不会悄悄失效）。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DraftFields {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    params: Vec<ParamSpec>,
    action: StoredBody,
    #[serde(default)]
    schedule: Option<Schedule>,
    #[serde(default)]
    on: Option<Trigger>,
    /// 只为认出来、说清楚再拒（ADR 046 D3）：确认只有玩家在 Kotone 窗口里能做。
    #[serde(default)]
    confirmed: Option<serde::de::IgnoredAny>,
}

impl TryFrom<DraftFields> for AutomationDraft {
    type Error = String;

    fn try_from(fields: DraftFields) -> Result<Self, String> {
        if fields.confirmed.is_some() {
            return Err(
                "保存时不能带 confirmed：要调的工具由玩家在「自动化」页点“允许”确认".into(),
            );
        }
        fields.action.check(&fields.params)?;
        let (action, _) = fields.action.upgrade(&fields.params);
        Ok(Self {
            id: fields.id,
            name: fields.name,
            description: fields.description,
            params: fields.params,
            action,
            schedule: fields.schedule,
            on: fields.on,
        })
    }
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// 与脚本引擎同一规则：字母、数字、空格、`+`，最多 32 个字符（宿主再精确解析）。
fn is_key_name(key: &str) -> bool {
    !key.trim().is_empty()
        && key.len() <= 32
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == ' ')
}

fn unit(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
}

fn check_value(spec: &ParamSpec, value: &Value) -> Result<Value, String> {
    let name = &spec.name;
    match &spec.kind {
        ParamKind::Number { min, max, integer } => {
            let n = value
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| format!("参数 {name} 要是数字"))?;
            if *integer && n.fract() != 0.0 {
                return Err(format!("参数 {name} 要是整数"));
            }
            if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
                return Err(format!(
                    "参数 {name} 超出范围（{} 到 {}）",
                    min.map_or("-∞".into(), |m| m.to_string()),
                    max.map_or("∞".into(), |m| m.to_string())
                ));
            }
            Ok(value.clone())
        }
        ParamKind::Text { max_length } => {
            let s = value
                .as_str()
                .ok_or_else(|| format!("参数 {name} 要是文字"))?;
            if s.chars().count() > *max_length as usize || s.chars().any(char::is_control) {
                return Err(format!(
                    "参数 {name} 超过 {max_length} 字或含有换行等控制字符"
                ));
            }
            Ok(value.clone())
        }
        ParamKind::Boolean => value
            .as_bool()
            .map(Value::Bool)
            .ok_or_else(|| format!("参数 {name} 要是 true 或 false")),
        ParamKind::Choice { options } => {
            let s = value
                .as_str()
                .ok_or_else(|| format!("参数 {name} 要是文字"))?;
            if options.iter().any(|o| o == s) {
                Ok(value.clone())
            } else {
                Err(format!("参数 {name} 只能是：{}", options.join(" / ")))
            }
        }
        ParamKind::Key => match value.as_str() {
            Some(key) if is_key_name(key) => Ok(Value::String(key.trim().into())),
            _ => Err(format!("参数 {name} 要是按键名，如 Q、Enter、Ctrl+Q")),
        },
        ParamKind::Region => {
            let get = |k: &str| unit(value.get(k).and_then(Value::as_f64));
            let (Some(x), Some(y), Some(w), Some(h)) = (get("x"), get("y"), get("w"), get("h"))
            else {
                return Err(format!(
                    "参数 {name} 要是区域 {{x, y, w, h}}（窗口比例 0 到 1）"
                ));
            };
            let extra = value.as_object().is_some_and(|o| o.len() != 4);
            if extra || w <= 0.0 || h <= 0.0 || x + w > 1.0001 || y + h > 1.0001 {
                return Err(format!(
                    "参数 {name} 的区域不合法：只能有 x、y、w、h，且不能超出窗口"
                ));
            }
            Ok(serde_json::json!({"x": x, "y": y, "w": w, "h": h}))
        }
        ParamKind::Color => {
            let get = |k: &str| value.get(k).and_then(Value::as_u64).filter(|v| *v <= 255);
            match (
                get("r"),
                get("g"),
                get("b"),
                value.as_object().map(Map::len),
            ) {
                (Some(r), Some(g), Some(b), Some(3)) => {
                    Ok(serde_json::json!({"r": r, "g": g, "b": b}))
                }
                _ => Err(format!("参数 {name} 要是颜色 {{r, g, b}}（0 到 255）")),
            }
        }
        ParamKind::Image => match value
            .as_object()
            .filter(|o| o.len() == 1)
            .and_then(|o| o.get("image"))
            .and_then(Value::as_str)
        {
            Some(id) if is_image_id(id) => Ok(serde_json::json!({"image": id})),
            _ => Err(format!(
                "参数 {name} 要是图片（{{png: base64}}，保存后变成 {{image: <编号>}}）"
            )),
        },
    }
}

/// 按声明校验调用时的入参：不认识的参数、缺少必填参数、类型或范围不对都报错；
/// 返回补上缺省值、规范化之后的入参。
pub fn validate_args(
    params: &[ParamSpec],
    given: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    if let Some(unknown) = given.keys().find(|k| !params.iter().any(|p| &p.name == *k)) {
        return Err(format!("没有名为 {unknown} 的参数"));
    }
    let mut out = Map::new();
    for spec in params {
        let value = match given.get(&spec.name).filter(|v| !v.is_null()) {
            Some(value) => value,
            None => match &spec.default {
                Some(default) => default,
                None => return Err(format!("缺少参数 {}", spec.name)),
            },
        };
        out.insert(spec.name.clone(), check_value(spec, value)?);
    }
    Ok(out)
}

/// 几秒后再开始（ADR 045 D7，毫秒）：声明了数字参数 `delay_seconds` 的自动化，运行时就晚这么多秒开始
/// （以前只对播报有效）。和工具的 `delaySeconds` 相加，合计不超过 7 天由调度器查。
pub fn delay_ms(params: &[ParamSpec], args: &Map<String, Value>) -> u64 {
    let declared = params
        .iter()
        .any(|p| p.name == DELAY_PARAM && matches!(p.kind, ParamKind::Number { .. }));
    if !declared {
        return 0;
    }
    args.get(DELAY_PARAM)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| (v * 1000.0) as u64)
        .unwrap_or(0)
}

/// `elapsedSeconds` → `elapsed_seconds`（参数名只能是小写字母、数字、下划线）。
pub(crate) fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// 游戏事件触发时的入参（ADR 036 D6，事件是函数的输入）：和事件 `data` 字段同名的参数自动填上
/// （camelCase 字段对 snake_case 参数）。[`crate::runs::ProgramAction::check_ask`] 按同一个规矩认“从事件填进来的值”。
pub fn event_args(params: &[ParamSpec], event: &Event) -> Map<String, Value> {
    params
        .iter()
        .filter_map(|p| {
            event
                .fields()
                .find(|(k, _)| **k == p.name || snake(k) == p.name)
                .map(|(_, v)| (p.name.clone(), v.clone()))
        })
        .collect()
}

/// 插件带的自动化（实例，ADR 067 第 2 期）由事件触发时程序拿到的 `args`：声明过的参数（玩家调的值，没调过的是默认值），加上
/// 事件 `data` 的**全部**字段（camelCase 字段写成 snake_case，和 [`event_args`] 同一个规矩）；和参数同名的以参数为准（玩家调的
/// 不会被事件盖掉）。照 ADR 067 的示例：`args.side`、`args.champion` 是事件的，`args.whose` 是参数。事件里别人起的名字照样
/// 进不了 `ask()` 的话（[`crate::runs::ProgramAction::check_ask`] 看的是所有等于事件字段的值）。
pub fn instance_event_args(
    params: &[ParamSpec],
    event: &Event,
) -> Result<Map<String, Value>, String> {
    let mut args = validate_args(params, &Map::new())?;
    for (key, value) in event.fields() {
        args.entry(snake(key)).or_insert_with(|| value.clone());
    }
    Ok(args)
}

// ---------- 程序里用到了什么（ADR 045 D4） ----------

/// 用到游戏窗口的函数：按键、打字、发到游戏聊天、鼠标、看屏幕、`game_focused`。程序里出现其中之一就绑窗口：
/// 安排时前台要是允许自动化输入的游戏、游戏不在前台就暂停、窗口关了就结束、占名额、挡她操作游戏。
pub const WINDOW_FUNCTIONS: &[&str] = &[
    "key",
    "key_down",
    "key_up",
    "type_text",
    "chat",
    "click",
    "mouse_move",
    "mouse_down",
    "mouse_up",
    "scroll",
    "brightness",
    "color_at",
    "ocr",
    "find_text",
    "find_color",
    "find_image",
    "game_focused",
];

/// 不用游戏窗口的函数：时钟、等待、说话、弹幕、卡片 / 一行字、交给她、问玩家、调工具、日志（ADR 061：输出的名字和能力目录
/// 一样，`kotone_core::catalog::output`）。脚本引擎的测试保证白名单里每个函数都在
/// 这两张表之一里。`tool` 本身不算用到游戏窗口（ADR 046 D1）：往游戏里打字、按键的工具程序里调不了（D2）——只有
/// `tool("game.act")` 例外（ADR 060 第 3 期），写了它的程序按用到游戏窗口算（[`ProgramUses::of`]）；读游戏聊天
/// `tool("game_chat.read")` 截的是前台窗口，也按用到游戏窗口算（ADR 061 第 4 期审查后）。
pub const PLAIN_FUNCTIONS: &[&str] = &[
    "wait",
    "now",
    "every",
    "wait_until",
    // 热键的“这个键”（ADR 063）：等到松开、还按着没有、又按过没有
    "wait_release",
    "held",
    "pressed",
    // 听一句（ADR 056 第 4 期）：读麦克风，不碰游戏窗口
    "listen",
    "region",
    "say",
    "danmaku",
    "line",
    "card",
    "ask",
    "ask_player",
    // 屏幕标注（ADR 074 第 2 期：`overlay.draw` / `overlay.clear` 的简写）：画在覆盖层的穿透层上，不碰游戏窗口
    "draw",
    "clear",
    "tool",
    // 读共享世界状态（ADR 075 第 3 期：`state.get` 的简写，零延迟、只读，[`STATE_FUNCTION`]）
    "state",
    "log",
    "stop",
];

/// 程序里的 `state(path)`（ADR 075 第 3 期）：读状态表，等于调 `state.get`——权限、确认都按 `state.get` 算（[`tools_called`]
/// 把它记成调了 `state.get`）。
pub const STATE_FUNCTION: &str = "state";

/// 说出或显示文字的函数（她开口说、弹幕、卡片 / 一行字、问玩家、画标注）：她运行这样的自动化，副作用是“显示或说出文字”（ADR 046 D5）。
const SPEAK_FUNCTIONS: &[&str] = &["say", "danmaku", "line", "card", "ask_player", "draw"];

/// 程序里用到了什么：按源码保守判断，宁可多算（注释和字符串里的不算；`args.key`、`t:find`、`{ key = 1 }`
/// 不算；反引号字符串里出现的名字都算）。算漏了也不出事：窗口函数在没绑窗口的执行里一调用就报错。
/// 会调哪些工具另算（[`tools_called`]：名字要直接写，否则存不进来）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgramUses {
    /// 用到游戏窗口（[`WINDOW_FUNCTIONS`]，或者调 `tool("game.act")` / `tool("game_chat.read")`）。
    pub window: bool,
    /// 会叫她（`ask`）：每次花一次 AI 调用；会叫她的自动化不当 `saved.*` 工具给她。
    pub asks: bool,
    /// 会说出或显示文字（`say` / `danmaku` / `line` / `card` / `ask_player` / `draw`）。
    pub speaks: bool,
}

impl ProgramUses {
    pub fn of(source: &str) -> Self {
        let mut uses = Self::default();
        for name in used_names(source) {
            uses.window |= WINDOW_FUNCTIONS.contains(&name);
            uses.asks |= name == "ask";
            uses.speaks |= SPEAK_FUNCTIONS.contains(&name);
        }
        // ADR 060 第 3 期：调 `game.act` 就是操作游戏——和按键一样绑窗口（安排时前台要是允许自动化输入的游戏、“停下”连等待中的
        // 一起取消、占名额、在锁上登记“在跑”）。工具名不是直接写的程序存不进来（`tools_called` 报错），这里不用管
        // ADR 061 第 4 期审查后：读游戏聊天截的是前台窗口——和看屏幕一样绑窗口（安排时前台要是游戏、读的就是那个窗口，
        // “停下”连等待中的一起取消）
        uses.window |= window_tools(source);
        uses
    }

    /// 用到游戏窗口的只有 `chat()`（没有别的窗口函数、不调 `game.act` / `game_chat.read`）。玩家按热键触发的、Kotone 自带
    /// 插件带的自动化这样的不绑窗口：`chat()` 照玩家自己的语音输入发（ADR 070 第 2 期）。
    pub fn window_only_for_chat(source: &str) -> bool {
        let mut chat = false;
        for name in used_names(source) {
            if name == "chat" {
                chat = true;
            } else if WINDOW_FUNCTIONS.contains(&name) {
                return false;
            }
        }
        chat && !window_tools(source)
    }
}

/// 调了要绑窗口的工具（`game.act`、`game_chat.read`）。
fn window_tools(source: &str) -> bool {
    tools_called(source).is_ok_and(|tools| {
        tools.iter().any(|t| {
            t == kotone_core::permissions::GAME_ACT
                || t == kotone_core::catalog::output::GAME_CHAT_READ
        })
    })
}

/// 程序自己往游戏里按键、打字、点鼠标的函数（[`kotone_core::permissions::PROGRAM_INPUT`]）。
pub const INPUT_FUNCTIONS: &[&str] = &[
    "key",
    "key_down",
    "key_up",
    "type_text",
    "click",
    "mouse_move",
    "mouse_down",
    "mouse_up",
    "scroll",
];

/// 程序里有没有自己按键、打字、点鼠标（[`INPUT_FUNCTIONS`]）：插件带的自动化要玩家确认这一条（ADR 067 第 3 期）。
pub fn presses_keys(source: &str) -> bool {
    used_names(source)
        .into_iter()
        .any(|name| INPUT_FUNCTIONS.contains(&name))
}

/// 程序里用到了哪些输出（ADR 061 的名字，`kotone_core::catalog::output`），按先后、不重复：`say`、`danmaku`、`card`（`card{}` /
/// `line()`）、`ask_player`、`overlay.draw`（`draw{}` / `clear()`）、`game_chat.send`（`chat()`）、`ask`。插件带的自动化的
/// 弹窗、权限表照它列“会用到”（ADR 067 第 3 期）。说到游戏语音里是调工具（入口 `tool("game_voice.say")`，第 4 步 3b 以前是插件的 `voice_chat.say`），宿主按工具认。
pub fn outputs_used(source: &str) -> Vec<&'static str> {
    use kotone_core::catalog::output as o;
    let mut out: Vec<&'static str> = Vec::new();
    for name in used_names(source) {
        let output = match name {
            "say" => o::SAY,
            "danmaku" => o::DANMAKU,
            "card" | "line" => o::CARD,
            "ask_player" => o::ASK_PLAYER,
            "draw" | "clear" => o::OVERLAY_DRAW,
            "chat" => o::GAME_CHAT,
            "ask" => o::ASK,
            _ => continue,
        };
        if !out.contains(&output) {
            out.push(output);
        }
    }
    out
}

// ---------- 程序里调哪些工具（ADR 046 D1） ----------

/// 工具名的格式：字母开头，只有字母、数字、`_`、`-`、`.`，最多 64 个字符，不以 `.` 结尾、没有连着的 `..`
/// （没有点的 `music`、第三方的大写和连字符都认）。和脚本引擎的 [`crate::is_tool_name`] 同一条规矩
/// （那边的测试对着查）。
pub fn is_tool_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !name.ends_with('.')
        && !name.contains("..")
}

const NOT_A_LITERAL: &str =
    "tool() 的第一个参数要直接写工具名，例如 tool(\"music.player\", { action = \"play\" })：\
     不能用变量或拼出来的名字，也别拿 tool 当变量名";

/// 程序里会调哪些工具（按出现的先后，不重复）。和“用到游戏窗口”用同一个记号器：注释、字符串里的不算，
/// `t.tool`、`{ tool = 1 }` 不算。`tool` 只能这样用：`tool("名字", …)` / `tool "名字"`（名字直接写成 `"…"` 或 `'…'`
/// 字符串）；别的用法（变量、拼出来的名字、`local f = tool`、写进反引号字符串）一律报错——存不进来、也不让跑。
/// 运行时宿主再查一遍名字在不在这张单子上（`_G["to" .. "ol"]` 这类绕过记号器的写法到那里就报错）。
pub fn tools_called(source: &str) -> Result<Vec<String>, String> {
    let tokens = tokens(source);
    let mut out: Vec<String> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        // `state(…)` 就是调 `state.get`（ADR 075 第 3 期）：用到全局 `state` 就算（保守：当值传来传去的也算）
        if matches!(*token, Token::Name(STATE_FUNCTION) if global_use(&tokens, i)) {
            let get = kotone_core::catalog::state::GET;
            if !out.iter().any(|n| n == get) {
                out.push(get.to_string());
            }
            continue;
        }
        let name = match *token {
            Token::Quoted("tool") | Token::Interpolated("tool") => return Err(NOT_A_LITERAL.into()),
            Token::Name("tool") if global_use(&tokens, i) => {
                match (tokens.get(i + 1), tokens.get(i + 2), tokens.get(i + 3)) {
                    (
                        Some(Token::Open),
                        Some(Token::Str(name)),
                        Some(Token::Comma | Token::Close),
                    ) => *name,
                    (Some(Token::Str(name)), _, _) => *name,
                    _ => return Err(NOT_A_LITERAL.into()),
                }
            }
            _ => continue,
        };
        if !is_tool_name(name) {
            return Err(format!(
                "tool(\"{}\") 的工具名不对：工具名是 music、game-library.focus 这样的（字母开头，只有字母、数字、_ - .，\
                 最多 64 个字符）",
                name.chars().take(64).collect::<String>()
            ));
        }
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Token<'a> {
    Name(&'a str),
    /// 反引号字符串里字面那部分的名字：一律算用到（保守）。
    Quoted(&'a str),
    /// 反引号字符串里插值 `{…}` 里的名字（是代码）：一律算用到；升级改写时当代码改（[`rename_functions`]）。
    Interpolated(&'a str),
    /// `"…"` / `'…'` 字符串（引号里的原文，不解转义）。
    Str(&'a str),
    /// 单个 `.`（不是 `..`、`...`）。
    Dot,
    /// 单个 `:`（不是 `::`）。
    Colon,
    /// 单个 `=`（不是 `==`、`~=`、`<=`、`>=`）。
    Assign,
    /// `(`
    Open,
    /// `)`
    Close,
    /// `,`
    Comma,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    Other,
}

fn ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `[` 开始的长括号（`[[`、`[==[`）的等号个数；不是长括号为 None。
fn long_bracket(b: &[u8], at: usize) -> Option<usize> {
    let mut i = at + 1;
    while b.get(i) == Some(&b'=') {
        i += 1;
    }
    (b.get(i) == Some(&b'[')).then_some(i - at - 1)
}

/// 跳过长括号的内容，返回结束后的位置（没结束就到末尾）。
fn skip_long(b: &[u8], at: usize, level: usize) -> usize {
    let mut i = at + level + 2;
    while i < b.len() {
        if b[i] == b']' {
            let mut j = i + 1;
            while j < b.len() && b[j] == b'=' {
                j += 1;
            }
            if j - i - 1 == level && b.get(j) == Some(&b']') {
                return j + 1;
            }
        }
        i += 1;
    }
    b.len()
}

/// 粗切成记号：跳过注释、字符串、数字。
fn tokens(source: &str) -> Vec<Token<'_>> {
    let b = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') {
            i += 2;
            match (b.get(i) == Some(&b'['))
                .then(|| long_bracket(b, i))
                .flatten()
            {
                Some(level) => i = skip_long(b, i, level),
                None => {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                }
            }
        } else if c == b'"' || c == b'\'' {
            i += 1;
            let start = i;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            let end = i.min(b.len());
            i += 1;
            out.push(Token::Str(source.get(start..end).unwrap_or("")));
        } else if c == b'`' {
            let start = i + 1;
            i += 1;
            while i < b.len() && b[i] != b'`' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            let end = i.min(b.len());
            let mut j = start;
            // 插值 `{…}` 的深度（`\{` 是转义，不算）
            let mut depth = 0usize;
            while j < end {
                if b[j] == b'\\' {
                    j += 2;
                } else if b[j] == b'{' {
                    depth += 1;
                    j += 1;
                } else if b[j] == b'}' {
                    depth = depth.saturating_sub(1);
                    j += 1;
                } else if ident_start(b[j]) && (j == start || !ident_char(b[j - 1])) {
                    let k = (j..end).find(|&k| !ident_char(b[k])).unwrap_or(end);
                    out.push(if depth > 0 {
                        Token::Interpolated(&source[j..k])
                    } else {
                        Token::Quoted(&source[j..k])
                    });
                    j = k;
                } else {
                    j += 1;
                }
            }
            i += 1;
            out.push(Token::Other);
        } else if c == b'[' && long_bracket(b, i).is_some() {
            i = skip_long(b, i, long_bracket(b, i).unwrap_or(0));
            out.push(Token::Other);
        } else if ident_start(c) {
            let start = i;
            while i < b.len() && ident_char(b[i]) {
                i += 1;
            }
            out.push(Token::Name(&source[start..i]));
        } else if c.is_ascii_digit() {
            while i < b.len() && (ident_char(b[i]) || b[i] == b'.') {
                let exponent = matches!(b[i], b'e' | b'E');
                i += 1;
                if exponent && matches!(b.get(i), Some(b'+' | b'-')) {
                    i += 1;
                }
            }
            out.push(Token::Other);
        } else {
            let next = b.get(i + 1).copied();
            let token = match c {
                b'.' if next == Some(b'.') => {
                    while i < b.len() && b[i] == b'.' {
                        i += 1;
                    }
                    out.push(Token::Other);
                    continue;
                }
                b'.' => Token::Dot,
                b':' if next == Some(b':') => {
                    i += 1;
                    Token::Other
                }
                b':' => Token::Colon,
                b'=' if next == Some(b'=') => {
                    i += 1;
                    Token::Other
                }
                b'=' => Token::Assign,
                b'~' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%' | b'^'
                    if next == Some(b'=') =>
                {
                    i += 1;
                    Token::Other
                }
                b'(' => Token::Open,
                b')' => Token::Close,
                b',' => Token::Comma,
                b'{' => Token::LBrace,
                b'}' => Token::RBrace,
                _ => Token::Other,
            };
            i += 1;
            out.push(token);
        }
    }
    out
}

/// 程序里调了这个全局函数没有（照源码判，注释和字符串里的不算；收尾小修 11e：安排前看用不用第二档输出）。
pub fn calls(source: &str, function: &str) -> bool {
    used_names(source).contains(&function)
}

/// 程序里当全局名字用到的名字（保守：字段 `a.b`、方法 `a:b`、表键 / 赋值目标 `b = …` 不算，`_G.b` 算）。
fn used_names(source: &str) -> Vec<&str> {
    let tokens = tokens(source);
    let mut out = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        match *token {
            Token::Quoted(name) | Token::Interpolated(name) => out.push(name),
            Token::Name(name) if global_use(&tokens, i) => out.push(name),
            _ => {}
        }
    }
    out
}

/// Luau 的关键字（后面跟括号的 `function (…)`、`not (…)` 不是调函数）。
const KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local",
    "nil", "not", "or", "repeat", "return", "then", "true", "until", "while", "continue",
];

/// 当全局函数调的名字（`f(…)`、`f{…}`、`f"…"`，按出现的先后、不重复）：字段、方法（`a.f()`、`a:f()`）、关键字、程序自己定义的
/// （`local function f`、参数……）不算。`on.when` 的条件保存时查（ADR 075 第 3 期，[`crate::when`]）：条件里只能调纯函数。
pub(crate) fn called_globals(source: &str) -> Vec<&str> {
    let tokens = tokens(source);
    let bound = bound_names(&tokens);
    let mut out: Vec<&str> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let Token::Name(name) = *token else {
            continue;
        };
        let called = matches!(
            tokens.get(i + 1),
            Some(Token::Open | Token::Str(_) | Token::LBrace)
        );
        let field = matches!(
            i.checked_sub(1).map(|j| tokens[j]),
            Some(Token::Dot | Token::Colon)
        );
        if called
            && !field
            && !KEYWORDS.contains(&name)
            && !bound.contains(&name)
            && !out.contains(&name)
        {
            out.push(name);
        }
    }
    out
}

/// 程序自己定义的名字：`local a, b`、`local function f`、`function f(…)`（全局函数）、`for a, b in` / `for i =`、函数的参数、
/// 语句里的全局赋值 `a = …` / `a, b = …` / `_G.a = …`（表构造 `{ a = 1 }` 里的键不算）。保守：认多了只是少改写一个名字。
fn bound_names<'a>(tokens: &[Token<'a>]) -> Vec<&'a str> {
    let name = |i: usize| match tokens.get(i) {
        Some(Token::Name(n)) => Some(*n),
        _ => None,
    };
    // `a, b, c` 从 i 起的名字列表
    let list = |mut i: usize, out: &mut Vec<&'a str>| {
        while let Some(n) = name(i) {
            out.push(n);
            if tokens.get(i + 1) != Some(&Token::Comma) {
                break;
            }
            i += 2;
        }
    };
    let mut out = Vec::new();
    let mut braces = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        match *token {
            Token::LBrace => braces += 1,
            Token::RBrace => braces = braces.saturating_sub(1),
            Token::Name("local") if name(i + 1) == Some("function") => list(i + 2, &mut out),
            Token::Name("local") | Token::Name("for") => list(i + 1, &mut out),
            Token::Name("function") => {
                // 函数名（`function f`；`function a.b` / `a:b` 不定义 a）
                let mut j = i + 1;
                if let Some(n) = name(j) {
                    if tokens.get(j + 1) == Some(&Token::Open) {
                        out.push(n);
                    }
                    j += 1;
                    while matches!(tokens.get(j), Some(Token::Dot | Token::Colon))
                        && name(j + 1).is_some()
                    {
                        j += 2;
                    }
                }
                // 参数
                if tokens.get(j) == Some(&Token::Open) {
                    list(j + 1, &mut out);
                }
            }
            // 语句里的赋值：`a = …`、`a, b = …`（表构造里的键不算；字段 `t.a = …` 不算，`_G.a = …` 算）
            Token::Name(n) if braces == 0 => {
                let field = match i.checked_sub(1).map(|j| tokens[j]) {
                    Some(Token::Dot) => {
                        i.checked_sub(2).map(|j| tokens[j]) != Some(Token::Name("_G"))
                    }
                    Some(Token::Colon) => true,
                    _ => false,
                };
                if field {
                    continue;
                }
                let mut j = i + 1;
                let mut names = vec![n];
                while tokens.get(j) == Some(&Token::Comma) {
                    match name(j + 1) {
                        Some(next) => {
                            names.push(next);
                            j += 2;
                        }
                        None => break,
                    }
                }
                if tokens.get(j) == Some(&Token::Assign) {
                    out.extend(names);
                }
            }
            _ => {}
        }
    }
    out
}

/// 程序里改了名的全局函数照对照表改写（ADR 072 的升级改写，对照表在 `crate::upgrade`）：当全局名字用的 `old`（调用、
/// `_G.old`、`local f = old`、反引号字符串插值 `{…}` 里的）换成 `new`；`options` 里写的“某个函数的选项表里的键”
/// （`say(x, { toast = true })` 的 `toast`）也换。注释、字符串、反引号字符串的字面部分、字段 `t.old`、表键 `{ old = 1 }`
/// （不在那个函数的选项表里）不动。
///
/// - 程序自己定义了旧名字（`local old`、`function old`、`old = function … end`、循环变量、参数，见 [`bound_names`]）：那是
///   玩家自己的东西，这个名字不改；
/// - 程序自己定义了新名字（例如 `for _, line in ipairs(t) do push(line) end`）：改成 `_G.new`（沙盒里 `_G` 是本体的全局表，
///   玩家的同名变量 / 函数挡不住它）。
///
/// 没有要改的返回 None。
pub fn rename_functions(
    source: &str,
    renames: &[(&str, &str)],
    options: &[(&str, &str, &str)],
) -> Option<String> {
    let tokens = tokens(source);
    let bound = bound_names(&tokens);
    let offset = |name: &str| name.as_ptr() as usize - source.as_ptr() as usize;
    // 括号的栈：哪一层是 `函数(` 的参数、哪一层是那个函数参数里的 `{`
    #[derive(Clone, Copy, PartialEq)]
    enum Open<'a> {
        Call(&'a str),
        Paren,
        Options(&'a str),
        Brace,
    }
    let mut stack: Vec<Open> = Vec::new();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    // `i` 处的旧名字换成什么：新名字被程序自己占了、前面又没写 `_G.` 的，写成 `_G.新名字`
    let replacement = |i: usize, new: &str| -> String {
        let after_g = i >= 2 && tokens[i - 1] == Token::Dot && tokens[i - 2] == Token::Name("_G");
        if bound.contains(&new) && !after_g {
            format!("_G.{new}")
        } else {
            new.to_string()
        }
    };
    for (i, token) in tokens.iter().enumerate() {
        match *token {
            Token::Open => {
                let callee = match i.checked_sub(1).map(|j| tokens[j]) {
                    Some(Token::Name(name)) if global_use(&tokens, i - 1) => Some(name),
                    _ => None,
                };
                stack.push(callee.map_or(Open::Paren, Open::Call));
            }
            Token::Close => {
                stack.pop();
            }
            Token::LBrace => {
                let inside = match stack.last() {
                    Some(Open::Call(callee)) => Open::Options(callee),
                    _ => Open::Brace,
                };
                stack.push(inside);
            }
            Token::RBrace => {
                stack.pop();
            }
            Token::Name(name) | Token::Interpolated(name) if bound.contains(&name) => {}
            Token::Interpolated(name) => {
                if let Some((_, new)) = renames.iter().find(|(old, _)| *old == name) {
                    edits.push((offset(name), name.len(), replacement(i, new)));
                }
            }
            Token::Name(name) if global_use(&tokens, i) => {
                if let Some((_, new)) = renames.iter().find(|(old, _)| *old == name) {
                    edits.push((offset(name), name.len(), replacement(i, new)));
                }
            }
            Token::Name(name) if tokens.get(i + 1) == Some(&Token::Assign) => {
                if let Some(Open::Options(callee)) = stack.last() {
                    if let Some((_, _, new)) = options
                        .iter()
                        .find(|(f, old, _)| f == callee && *old == name)
                    {
                        edits.push((offset(name), name.len(), new.to_string()));
                    }
                }
            }
            _ => {}
        }
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|(start, _, _)| *start);
    let mut out = String::with_capacity(source.len() + edits.len() * 4);
    let mut at = 0;
    for (start, len, new) in edits {
        out.push_str(&source[at..start]);
        out.push_str(&new);
        at = start + len;
    }
    out.push_str(&source[at..]);
    Some(out)
}

/// 程序里调的改了名的工具照对照表改写（ADR 072 的升级改写，对照表是 `kotone_core::upgrade::RENAMED_TOOLS`）：只改
/// `tool("旧名", …)` / `tool "旧名"` 里写的工具名（引号照原样），别的字符串、注释、字段 `t.tool`、程序自己定义的 `tool` 不动。
/// 没有要改的返回 None。
pub fn rename_tools(source: &str, renames: &[(&str, &str)]) -> Option<String> {
    let tokens = tokens(source);
    if bound_names(&tokens).contains(&"tool") {
        return None;
    }
    let offset = |name: &str| name.as_ptr() as usize - source.as_ptr() as usize;
    let mut edits: Vec<(usize, usize, &str)> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if !matches!(*token, Token::Name("tool") if global_use(&tokens, i)) {
            continue;
        }
        let name = match (tokens.get(i + 1), tokens.get(i + 2), tokens.get(i + 3)) {
            (Some(Token::Open), Some(Token::Str(name)), Some(Token::Comma | Token::Close)) => *name,
            (Some(Token::Str(name)), _, _) => *name,
            _ => continue,
        };
        if let Some((_, new)) = renames.iter().find(|(old, _)| *old == name) {
            edits.push((offset(name), name.len(), new));
        }
    }
    if edits.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(source.len() + edits.len() * 4);
    let mut at = 0;
    for (start, len, new) in edits {
        out.push_str(&source[at..start]);
        out.push_str(new);
        at = start + len;
    }
    out.push_str(&source[at..]);
    Some(out)
}

/// 第 `i` 个记号（一个名字）是不是当全局名字用：不是字段 `a.b`（`_G.b` 算）、方法 `a:b`、表键 / 赋值目标 `b = …`。
fn global_use(tokens: &[Token<'_>], i: usize) -> bool {
    let before = |n: usize| i.checked_sub(n).map(|j| tokens[j]);
    let field = match before(1) {
        Some(Token::Dot) => before(2) != Some(Token::Name("_G")),
        Some(Token::Colon) => true,
        _ => false,
    };
    let assigned = tokens.get(i + 1) == Some(&Token::Assign);
    !field && !assigned
}

// ---------- 保存时的提醒：条件写在程序里，次数和冷却照样用掉（ADR 046 的 2026-11-27 修订） ----------

/// 程序里读的入参名字（`args.<名字>`，按出现的先后、不重复）。和“用到游戏窗口”同一个记号器：注释、字符串里的不算，
/// `t.args.x` 不算；`args["x"]`、`local a = args` 这类读法认不出（只用来提醒，认漏了不出事）。
fn args_read(source: &str) -> Vec<&str> {
    let tokens = tokens(source);
    let mut out: Vec<&str> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if *token != Token::Name("args") || !global_use(&tokens, i) {
            continue;
        }
        if let (Some(Token::Dot), Some(Token::Name(name))) = (tokens.get(i + 1), tokens.get(i + 2))
        {
            if !out.contains(name) {
                out.push(name);
            }
        }
    }
    out
}

/// 保存时给她的提醒（不拦）：按事件触发、开了“一局一次”或冷却，程序里又读了由事件自动填的参数（[`event_args`] 的规矩：
/// 参数名对上触发里那几种事的 `data` 字段，camelCase 字段对 snake_case 参数；已经写进 `on.match` 的字段不算）。
/// 程序拿它判断、不满足就 `return` 的那一次也算触发，会占掉次数和冷却，真到该触发的时候可能就不触发了——玩家
/// 2026-11-27 让她写的“队友都倒了放首歌”就是这样：触发只写了 `team: ally`，第一个倒下的队友就用掉了一局一次。
/// 读事件的值只拿来说话（`say(args.champion .. "倒了")`）的也会提醒，所以话说成让她自己判断，不当错误。
/// 触发关着、没开次数和冷却、没读事件填的参数时为空。桌面端放进保存结果的 `triggerNotes`。
pub fn trigger_hints(automation: &Automation, events: &EventCatalog) -> Vec<String> {
    let Some(on) = automation
        .on
        .as_ref()
        .and_then(Trigger::as_event)
        .filter(|on| on.enabled)
    else {
        return Vec::new();
    };
    if !on.once_per_match && on.cooldown_seconds == 0 {
        return Vec::new();
    }
    let fields = events.data_fields(on);
    let read = args_read(automation.action.source());
    let filled: Vec<String> = automation
        .params
        .iter()
        .filter(|p| read.contains(&p.name.as_str()))
        .filter_map(|p| {
            let field = fields
                .iter()
                .find(|f| **f == p.name || snake(f) == p.name)?;
            (!on.matches.contains_key(*field)).then(|| {
                if *field == p.name {
                    format!("args.{}", p.name)
                } else {
                    format!("args.{}（{field}）", p.name)
                }
            })
        })
        .collect();
    if filled.is_empty() {
        return Vec::new();
    }
    let limits = match (on.once_per_match, on.cooldown_seconds) {
        (true, 0) => "一局一次".to_string(),
        (true, s) => format!("一局一次和冷却（{s} 秒）"),
        (false, s) => format!("冷却（{s} 秒）"),
    };
    vec![format!(
        "这个触发开了{limits}，程序里又读了事件填进来的 {}：要是程序拿它判断、不满足就 return，那一次也算触发，\
         会占掉{limits}，真该触发时可能就不触发了。能写进 on.match 的条件写进去（对事件 data 的子集匹配，数组表示“或”）；\
         只是拿来说话的不用改。",
        filled.join("、")
    )]
}

// ---------- 模板（ADR 045 D9） ----------

/// 新建自动化时选的模板（界面上叫“样子”）。选了才生成一条玩家写的自动化，模板本身不装进库、不在列表里（ADR 067 第 5 期）。
/// 由测试保证能编译、只填缺省值就能跑；界面按 `id` 取文案。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub name: String,
    pub description: String,
    pub params: Vec<ParamSpec>,
    pub source: String,
    /// 带好的游戏事件触发（没有 = 不带，新建时玩家自己选）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<EventTrigger>,
    /// 要哪个第三方插件（ADR 047 第 2 期）：Kotone 预设的 id（`zzz-onedragon`）。触发里的事件名以 `<它>.` 开头；
    /// 第三方插件的 id 是玩家起的，界面换成用着这份预设的那个插件的 id，没有这样的插件时不列这个模板。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

/// 绝区零一条龙的预设建议的插件 id（`kotone-plugin` 的 `presets/zzz-onedragon.json`，Kotone 带的适配清单）。
pub const ONEDRAGON_PRESET: &str = "zzz-onedragon";

/// “一条龙跑完放一行字”的程序（ADR 045：通知是函数，写了才有）。`args.to` 由事件填（事件 `data.to`：`success` / `failed`）。
/// 不把它说的原话拼进推送：别人的服务器给的字可能很长、带换行，推送最多 40 字，超了这一次就推不出去。
const ONEDRAGON_SOURCE: &str = r#"
-- 绝区零一条龙跑完 / 出错时放一行字（args.to 由事件自动填上：success 或 failed）
if args.to == "failed" then
  line("绝区零一条龙出错了，去看看")
else
  line("绝区零一条龙跑完了")
end
"#;

/// `templates/*.luau`：以前本体装进玩家库里的“X 秒之后提醒我”和七条按键连点类程序（ADR 067 第 5 期改成样子；按键连点类的名字、
/// 说明、参数、程序和以前装的一字不差，[`crate::upgrade`] 照它认“没碰过”）。编译进来，按这个先后列在“空白程序”后面。
const TEMPLATE_FILES: &[(&str, &str)] = &[
    (
        "remind-later",
        include_str!("../templates/remind-later.luau"),
    ),
    ("key-repeat", include_str!("../templates/key-repeat.luau")),
    ("auto-click", include_str!("../templates/auto-click.luau")),
    ("hold-key", include_str!("../templates/hold-key.luau")),
    (
        "key-sequence",
        include_str!("../templates/key-sequence.luau"),
    ),
    ("chat-repeat", include_str!("../templates/chat-repeat.luau")),
    (
        "text-then-key",
        include_str!("../templates/text-then-key.luau"),
    ),
    (
        "color-then-key",
        include_str!("../templates/color-then-key.luau"),
    ),
];

/// 样子文件开头的说明（`--[[kotone … ]]`，和插件自带的自动化同一种写法，[`crate::bundled::split`]）：参数照玩家库里的入参声明
/// （[`ParamSpec`]：按键、区域、颜色这些插件参数没有的类型样子要用）。
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateHeader {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    params: Vec<ParamSpec>,
}

/// 读一个样子文件（`stem` 是文件名）。写错了说为什么（测试抓）。
pub fn template_file(stem: &str, text: &str) -> Result<Template, String> {
    let (header, body) = crate::bundled::split(text)?;
    let header: toml::Value =
        toml::from_str(&header).map_err(|e| format!("样子 {stem} 的说明不是合法的 TOML：{e}"))?;
    let header: TemplateHeader = serde_json::to_value(header)
        .and_then(serde_json::from_value)
        .map_err(|e| format!("样子 {stem} 的说明写法不对：{e}"))?;
    if header.id != stem {
        return Err(format!("样子 {stem} 的 id 要和文件名同名"));
    }
    if body.trim().is_empty() {
        return Err(format!("样子 {stem} 说明后面没有程序"));
    }
    Ok(Template {
        id: header.id,
        name: header.name,
        description: header.description,
        params: header.params,
        source: body.trim().to_string() + "\n",
        on: None,
        preset: None,
    })
}

/// 模板：说一句、放一行字（以前叫“推送一条”，第 9b 期改名）、让她做、空白程序，`templates/*.luau` 里的提醒和按键连点类（[`TEMPLATE_FILES`]），和“一条龙跑完放一行字”
/// （要先加绝区零一条龙插件）。“说一句”用 `args.text`，不再支持 `{参数}` 写法；要用事件里的字，让她写或改程序。
pub fn templates() -> Vec<Template> {
    let text = |name: &str, label: &str, max_length: u32, default: &str| ParamSpec {
        name: name.into(),
        label: label.into(),
        description: String::new(),
        kind: ParamKind::Text { max_length },
        default: Some(Value::from(default)),
    };
    let template = |id: &str, name: &str, description: &str, params, source: &str| Template {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        params,
        source: source.trim().to_string() + "\n",
        on: None,
        preset: None,
    };
    vec![
        template(
            "say",
            "说一句",
            "她开口说一句话。想同时弹幕就写 say(args.text, { danmaku = true })。",
            vec![text("text", "说什么", 200, "该看小地图了")],
            "say(args.text)",
        ),
        template(
            "push",
            "放一行字",
            "在 Kotone 聊天里记一条、悬浮窗显示一行；不出声，不调用 AI。最多 40 字。",
            vec![text("text", "显示什么", 40, "记得买真眼")],
            "line(args.text)",
        ),
        template(
            "ask",
            "让她做",
            "把一句话交给她，她看着办（查战绩、说话、调工具都行）。每次花一次 AI 调用；按游戏事件触发时每局最多 3 次。",
            vec![text(
                "request",
                "让她做什么",
                200,
                "看看现在的情况，用一句话告诉我该注意什么",
            )],
            "ask(args.request)",
        ),
        template(
            "blank",
            "空白程序",
            "自己写一段程序。要通知就写 say / danmaku / line，不写就安静；按键、连点这类可以先选对应的样子再改。",
            vec![],
            "-- 在这里写程序，例如：\n-- say(\"该买眼了\")",
        ),
    ]
    .into_iter()
    .chain(TEMPLATE_FILES.iter().map(|(stem, text)| {
        template_file(stem, text).unwrap_or_else(|e| panic!("templates/{stem}.luau：{e}"))
    }))
    .chain([Template {
        on: Some(EventTrigger {
                event: vec![
                    format!("{ONEDRAGON_PRESET}.run_finished"),
                    format!("{ONEDRAGON_PRESET}.run_failed"),
                ],
                game: Some("zzz".into()),
                matches: Map::new(),
                for_seconds: 0,
                mode: crate::triggers::RunMode::Single,
                once_per_match: false,
                cooldown_seconds: 0,
                enabled: true,
            }),
            preset: Some(ONEDRAGON_PRESET.into()),
            ..template(
                "onedragon-push",
                "一条龙跑完放一行字",
                "绝区零一条龙跑完或出错时，在 Kotone 聊天里记一行、悬浮窗显示一行；不出声，不调用 AI。要先加绝区零一条龙插件，并在它的「设置 → 事件」里打开“跑完了”“出错了”。",
                vec![text("to", "现在的状态（事件自动填）", 20, "success")],
                ONEDRAGON_SOURCE,
            )
        }])
    .collect()
}

fn validate_params(params: &mut [ParamSpec]) -> Result<(), String> {
    if params.len() > MAX_PARAMS {
        return Err(format!("最多 {MAX_PARAMS} 个参数"));
    }
    for spec in params.iter_mut() {
        if !is_identifier(&spec.name) {
            return Err(format!(
                "参数名 {} 不合法：用小写字母开头，只含小写字母、数字、下划线",
                spec.name
            ));
        }
        spec.label = spec.label.trim().to_string();
        if spec.label.is_empty() {
            spec.label = spec.name.clone();
        }
        spec.description = spec.description.trim().to_string();
        if spec.label.chars().count() > MAX_LABEL_CHARS
            || spec.description.chars().count() > MAX_DESCRIPTION_CHARS
        {
            return Err(format!("参数 {} 的名字或说明太长", spec.name));
        }
        match &spec.kind {
            ParamKind::Number {
                min: Some(a),
                max: Some(b),
                ..
            } if a > b => {
                return Err(format!("参数 {} 的最小值大于最大值", spec.name));
            }
            ParamKind::Text { max_length }
                if *max_length == 0 || *max_length > MAX_TEXT_PARAM_CHARS =>
            {
                return Err(format!(
                    "参数 {} 的长度上限要在 1 到 {MAX_TEXT_PARAM_CHARS} 之间",
                    spec.name
                ));
            }
            ParamKind::Choice { options }
                if options.is_empty()
                    || options.len() > MAX_CHOICES
                    || options
                        .iter()
                        .any(|o| o.trim().is_empty() || o.chars().count() > MAX_LABEL_CHARS) =>
            {
                return Err(format!(
                    "参数 {} 要有 1 到 {MAX_CHOICES} 个选项，每个不超过 {MAX_LABEL_CHARS} 字",
                    spec.name
                ));
            }
            _ => {}
        }
        if let Some(default) = spec.default.clone().filter(|v| !v.is_null()) {
            spec.default = Some(check_value(spec, &default).map_err(|e| format!("缺省值：{e}"))?);
        } else {
            spec.default = None;
        }
    }
    let mut names: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    if names.windows(2).any(|w| w[0] == w[1]) {
        return Err("参数名重复".into());
    }
    Ok(())
}

impl AutomationDraft {
    /// 检查并整理。游戏事件触发按合并后的事件目录 `events` 认名字（本体的 `game.*` 加插件登记的）。
    /// 旧写法在解析时已经转成程序；程序的语法由桌面端（脚本引擎）查。
    fn normalized(mut self, events: &EventCatalog) -> Result<Self, String> {
        self.name = self.name.trim().to_string();
        self.description = self.description.trim().to_string();
        if self.name.is_empty() || self.name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("自动化名字不能为空，最多 {MAX_NAME_CHARS} 字"));
        }
        if self.description.chars().count() > MAX_DESCRIPTION_CHARS {
            return Err(format!("说明最多 {MAX_DESCRIPTION_CHARS} 字"));
        }
        validate_params(&mut self.params)?;
        if let Some(schedule) = &mut self.schedule {
            schedule.cron = schedule.cron.trim().to_string();
            crate::schedule::cron::Cron::parse(&schedule.cron)?;
            validate_args(&self.params, &schedule.args)?;
        }
        if let Some(on) = &self.on {
            self.on = Some(validate_on(
                on,
                events,
                &crate::when::LuauConditions::default(),
            )?);
        }
        let AutomationBody::Program(program) = &mut self.action;
        program.source = program.source.trim().to_string();
        let chars = program.source.chars().count();
        if chars == 0 || chars > MAX_SOURCE_CHARS {
            return Err(format!("自动化内容为空或超过 {MAX_SOURCE_CHARS} 字"));
        }
        for tool in tools_called(&program.source)? {
            if is_automation_tool(&tool) {
                return Err(format!(
                    "程序里不能调自动化自己的工具（{tool}）：会绕圈，也能绕过确认"
                ));
            }
        }
        Ok(self)
    }
}

/// [`AutomationLibrary::rename_events`] 改了什么：按新名字改写了的（自动化的名字，[(旧名字, 新名字)]）、写着不会再发生的事件
/// 没改的（自动化的名字，[事件]）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EventRenames {
    pub renamed: Vec<(String, Vec<(String, String)>)>,
    pub gone: Vec<(String, Vec<String>)>,
    /// 程序里调了删掉的工具的（自动化的名字，[工具]，[`kotone_core::upgrade::REMOVED_TOOLS`]）：程序没改，记一笔。
    pub tools_gone: Vec<(String, Vec<String>)>,
    /// 程序里读了 `elapsedSeconds`（参数 `elapsed_seconds`）的自动化的名字：游戏库的“游戏关了”叫 `playedSeconds`，
    /// 兼容带着 `elapsedSeconds`；一局结束（`game.match_ended`）的那个不会再有。程序没改，记一笔。
    pub reads_elapsed: Vec<String>,
    /// 触发写着通配、这一次起会多匹配到新事件的（自动化的名字，[通配]，例如第 4 步 6c 同传的通配现在会匹配
    /// 它新的“听到一句”，名字由宿主从同传插件取）：触发没改，记一笔。
    pub widened: Vec<(String, Vec<String>)>,
}

/// 升级时的一次搬迁（[`AutomationLibrary::migrate`]）：哪一次、改名对照表、不会再发生的、写着通配会多匹配到新事件的。
pub struct Migration<'a> {
    pub id: &'a str,
    pub renames: &'a [(&'a str, &'a str)],
    pub gone: &'a dyn Fn(&str) -> bool,
    pub widened: &'a dyn Fn(&str) -> bool,
}

/// [`AutomationLibrary::scan_once`] 的结果：说了话的那几条（自动化的名字，说的几项）。
pub type Scanned = Vec<(String, Vec<String>)>;

/// [`AutomationLibrary::adopt_upgraded`] 的结果：（收了的 id，跳过的 (id, 原因)）。
pub type Adopted = (Vec<String>, Vec<(String, String)>);

/// 以前装进玩家库里的一条本体 / 内置插件自带的自动化，升级时怎么办（[`AutomationLibrary::retire_builtins`]，ADR 067 第 5 期）。
#[derive(Debug, Clone, PartialEq)]
pub enum Retire {
    /// 原样留着：它已经是玩家写的自动化（玩家改过参数、开着、绑了热键……）；玩家删过的也是这个（什么都不做）。
    Keep,
    /// 留着，但换成这一份（同一个 id：0.2.0-rc.8 以前装的“定时喊话”换成经入口发的那份，玩家改过的缺省值照留，ADR 041）。
    KeepAs(Box<Automation>),
    /// 没碰过：去掉（要用的在新建时选样子）。
    Drop,
    /// 现在是插件自带的自动化：原条目去掉，玩家的开关、改过的参数记在这个实例上（玩家删过的记成关着）。
    Move(Box<Instance>),
    /// 现在是插件自带的自动化，但玩家改过（程序、名字、说明、触发、定时）或有热键指向它：换成这一份留着（它是玩家的了，
    /// `createdBy` 是玩家），插件带的那条实例记成关着（免得同一件事叫她两次）。
    KeepBeside(Box<Automation>, Box<Instance>),
    /// 现在应该由某个内置插件带，但这次没读到那个插件的这一条（读不进来、插件没交来）：这次不动，`builtin` 里留着，下次启动再来。
    Later,
}

/// [`AutomationLibrary::retire_builtins`] 处理过的一条：id、原来的样子（玩家删过的是 None）、怎么办的。
#[derive(Debug, Clone, PartialEq)]
pub struct Retired {
    pub id: String,
    pub before: Option<Automation>,
    pub what: Retire,
}

/// 自动化自己的工具（运行、改、停自动化，`saved.<id>` 也是运行自动化）：程序里不能调（ADR 046 D2）。名字的规矩是能力目录的，
/// 留在地基（[`kotone_core::catalog::capability::program_refusal`] 也用它）。
pub use kotone_core::catalog::capability::is_automation_tool;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StoredAutomations {
    version: u32,
    next_id: u64,
    automations: Vec<Automation>,
    /// 0.2.0 以前装过的本体 / 内置插件自带的自动化（删了也记着）。ADR 067 第 5 期起不再装：升级时
    /// [`AutomationLibrary::retire_builtins`] 处理一次就清空，之后不再写。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    builtin: Vec<String>,
    /// 插件自带自动化的实例（ADR 067 第 2 期）：只记参数和开关，源码运行时从插件取。没有时不写（没装带自动化的插件的玩家，
    /// 文件和以前逐字节一样）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    instances: Vec<Instance>,
    /// 升级时改写过触发里改了名的事件（[`AutomationLibrary::rename_events`]，ADR 069 第 4 期 / ADR 072）：记的是哪个版本做的。
    /// 第 4 步 6c 起每一次搬迁各记一个标识（[`Self::migrations`]），这个照旧写（069 那一次做过），读的时候当作做过 069 那一次。
    /// 没做过时不写（文件和以前逐字节一样）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    events_renamed_in: Option<String>,
    /// 做过的升级搬迁（[`AutomationLibrary::migrate`]，`kotone_core::upgrade::MIGRATION_*`），各做一次。没做过时不写。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    migrations: Vec<String>,
}

/// 存盘文件（读）：自动化可能还是旧写法。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredAutomationsFile {
    version: u32,
    next_id: u64,
    automations: Vec<StoredAutomation>,
    #[serde(default)]
    builtin: Vec<String>,
    #[serde(default)]
    instances: Vec<Instance>,
    #[serde(default)]
    events_renamed_in: Option<String>,
    #[serde(default)]
    migrations: Vec<String>,
}

impl Default for StoredAutomations {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            next_id: 1,
            automations: vec![],
            builtin: vec![],
            instances: vec![],
            events_renamed_in: None,
            migrations: vec![],
        }
    }
}

/// 已保存自动化的存储（原子写入；每次修改整份落盘）。
pub struct AutomationLibrary {
    path: PathBuf,
    state: Mutex<StoredAutomations>,
    /// 宿主交来的、现在装着的插件带的自动化（[`AutomationLibrary::set_bundles`]；不存盘）。锁的先后：先 `state` 再它。
    bundles: Mutex<Vec<PluginBundle>>,
}

impl AutomationLibrary {
    /// 打开。旧写法（播报、让她做）在这里转成程序并存盘（ADR 045 D1）；`version` 还是 1（rc.13 认得
    /// `program`，读新文件不出错）。存盘失败只记日志：内存里已经转好，下次保存时一起写。
    pub fn open(path: PathBuf) -> Result<Self, String> {
        let (stored, upgraded) = match std::fs::read(&path) {
            Ok(bytes) => {
                if bytes.len() > 8 * 1024 * 1024 {
                    return Err("自动化文件超过大小上限".into());
                }
                let file: StoredAutomationsFile = serde_json::from_slice(&bytes)
                    .map_err(|e| format!("自动化文件无法读取，已保留原文件：{e}"))?;
                if file.version != STORE_VERSION {
                    return Err("自动化文件版本暂不支持，已保留原文件".into());
                }
                let mut upgraded = false;
                let automations = file
                    .automations
                    .into_iter()
                    .map(|stored| {
                        let (automation, changed) = stored.upgrade();
                        upgraded |= changed;
                        automation
                    })
                    .collect();
                let stored = StoredAutomations {
                    version: file.version,
                    next_id: file.next_id,
                    automations,
                    builtin: file.builtin,
                    instances: file.instances,
                    // 以前只记“改写过一次”：那就是 069 那一次（读成做过它，后面的照样补）
                    migrations: {
                        let mut done = file.migrations;
                        let done_069 = kotone_core::upgrade::MIGRATION_069_4;
                        if file.events_renamed_in.is_some() && !done.iter().any(|m| m == done_069) {
                            done.insert(0, done_069.to_string());
                        }
                        done
                    },
                    events_renamed_in: file.events_renamed_in,
                };
                (stored, upgraded)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (StoredAutomations::default(), false)
            }
            Err(e) => return Err(format!("读取自动化文件失败：{e}")),
        };
        let library = Self {
            path,
            state: Mutex::new(stored),
            bundles: Mutex::new(Vec::new()),
        };
        if upgraded {
            if let Err(e) = library.persist(&library.state.lock().unwrap()) {
                kotone_core::log::log(&format!("automation library: upgraded but not saved: {e}"));
            }
        }
        Ok(library)
    }

    /// 全部定义，按名字排序：玩家库里的普通自动化，加上现在装着的插件带的自动化的实例（[`Automation::instance`]，ADR 067
    /// 第 2 期；实例关着、插件关着、要等授权的，触发和定时的 `enabled` 是 false）。
    pub fn list(&self) -> Vec<Automation> {
        let state = self.state.lock().unwrap();
        let mut list = state.automations.clone();
        let bundles = self.bundles.lock().unwrap();
        list.extend(materialize_all(&state, &bundles));
        list.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        list
    }

    pub fn get(&self, id: &str) -> Option<Automation> {
        let state = self.state.lock().unwrap();
        if let Some(found) = state.automations.iter().find(|a| a.id == id) {
            return Some(found.clone());
        }
        let bundles = self.bundles.lock().unwrap();
        let (bundle, bundled) = find_bundled(&bundles, id)?;
        let instance = instance_in(&state, &bundle.plugin, &bundled.id)?;
        Some(materialize(bundle, bundled, instance))
    }

    /// 这个 id 是不是现在装着的插件带的自动化的实例。
    pub fn is_instance(&self, id: &str) -> bool {
        let state = self.state.lock().unwrap();
        !state.automations.iter().any(|a| a.id == id)
            && find_bundled(&self.bundles.lock().unwrap(), id).is_some()
    }

    /// 上一次交来的插件带的自动化（[`Self::set_bundles`]）：宿主这会儿不在时，外壳只换内置插件那部分、别的照这一份留着。
    pub fn bundles(&self) -> Vec<PluginBundle> {
        self.bundles.lock().unwrap().clone()
    }

    /// 宿主交来现在装着的插件带的自动化（ADR 067 第 2 期：启动时、插件装上 / 卸掉 / 开关 / 升级以后）。每条对上一个实例：没有的
    /// 新建（参数全是默认值，开不开照说明的 `default_enabled`）；有的按名字迁移参数（[`Instance::migrate`]：类型变了的重置并记一行
    /// 字）。没交来的插件的实例照留着（插件只是这会儿没装上，参数不丢；卸载时 [`AutomationLibrary::remove_plugin`] 才清掉），但
    /// 它们不出现在列表里、不跑。返回实例有没有变（变了已经存盘）。
    pub fn set_bundles(&self, bundles: Vec<PluginBundle>) -> Result<bool, String> {
        self.set_bundles_created(bundles)
            .map(|(changed, _)| changed)
    }

    /// 同 [`Self::set_bundles`]，另外交回这一次新建的实例 id（`<插件>.<自动化>`）：宿主给其中写了 `hotkey.default_key` 的绑默认键
    /// （ADR 070 第 2 期：只在第一次装上、实例新建时绑，玩家删了不再绑回来）。
    pub fn set_bundles_created(
        &self,
        bundles: Vec<PluginBundle>,
    ) -> Result<(bool, Vec<String>), String> {
        let mut created = Vec::new();
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let mut changed = false;
        for bundle in &bundles {
            for bundled in &bundle.automations {
                match next
                    .instances
                    .iter_mut()
                    .find(|i| i.plugin == bundle.plugin && i.automation == bundled.id)
                {
                    Some(instance) => changed |= instance.migrate(&bundle.version, bundled),
                    None => {
                        let instance = Instance::new(&bundle.plugin, &bundle.version, bundled);
                        created.push(instance.id());
                        next.instances.push(instance);
                        changed = true;
                    }
                }
            }
        }
        *self.bundles.lock().unwrap() = bundles;
        if changed {
            self.persist(&next)?;
            *state = next;
        }
        Ok((changed, created))
    }

    /// 开关一个实例、改它的参数（`params`：短名 → 值，null = 恢复默认；放不进的整份不改）。玩家在「自动化」页、插件页，伙伴经
    /// `automation.set_params`。返回改好的样子。
    pub fn set_instance(
        &self,
        id: &str,
        enabled: Option<bool>,
        params: Option<&Map<String, Value>>,
    ) -> Result<Automation, String> {
        let mut state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        let (bundle, bundled) = instance_target(&state, &bundles, id)?;
        let mut next = state.clone();
        let at = match next
            .instances
            .iter()
            .position(|i| i.plugin == bundle.plugin && i.automation == bundled.id)
        {
            Some(at) => at,
            None => {
                next.instances
                    .push(Instance::new(&bundle.plugin, &bundle.version, bundled));
                next.instances.len() - 1
            }
        };
        let instance = &mut next.instances[at];
        if let Some(params) = params {
            instance.set_params(bundled, params)?;
        }
        if let Some(enabled) = enabled {
            instance.enabled = enabled;
        }
        let view = materialize(bundle, bundled, instance);
        self.persist(&next)?;
        *state = next;
        Ok(view)
    }

    /// 这个 id 是不是现在装着的插件带的自动化（能调参数、能开关）：不是的说为什么（和 [`Self::set_instance`] 一样的话）。
    pub fn check_instance(&self, id: &str) -> Result<(), String> {
        let state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        instance_target(&state, &bundles, id).map(|_| ())
    }

    /// 配置目录里自动化的参数（ADR 073 第 3 期）：现在装着的插件带的每条自动化的每个参数一项
    /// （[`crate::bundled::config_entries`]）。插件装上 / 卸载 / 升级（[`Self::set_bundles`]、[`Self::remove_plugin`]）以后跟着变。
    pub fn config_entries(&self) -> Vec<kotone_core::config::registry::Entry> {
        crate::bundled::config_entries(&self.bundles.lock().unwrap())
    }

    /// 现在装着的插件带的每个实例改过的参数（实例 id → 短名 → 值；没改过的不在里面）：配置目录读“现在的值”用
    /// （`kotone_core::config::registry::PARAMS` 那一块）。
    pub fn changed_params(&self) -> Map<String, Value> {
        let state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        let mut out = Map::new();
        for bundle in bundles.iter() {
            for bundled in &bundle.automations {
                if let Some(instance) = instance_in(&state, &bundle.plugin, &bundled.id) {
                    if !instance.params.is_empty() {
                        out.insert(instance.id(), Value::Object(instance.params.clone()));
                    }
                }
            }
        }
        out
    }

    /// 现在装着的插件带的每条自动化开不开（实例 id → true/false；还没有实例的照说明的 `default_enabled`）：配置目录读开关
    /// “现在的值”用（收尾小修 11c，`kotone_core::config::registry::SWITCHES` 那一块）。
    pub fn switches(&self) -> Map<String, Value> {
        let state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        let mut out = Map::new();
        for bundle in bundles.iter() {
            for bundled in &bundle.automations {
                let enabled = instance_in(&state, &bundle.plugin, &bundled.id)
                    .map_or(bundled.default_enabled, |i| i.enabled);
                out.insert(
                    crate::bundled::instance_id(&bundle.plugin, &bundled.id),
                    Value::Bool(enabled),
                );
            }
        }
        out
    }

    /// 每个现在装着的插件带的每条自动化“在不在用”（插件 id → 文件名 → 开着；收尾小修 11f，插件桥的自带自动化开关通知）：
    /// 实例开着（还没有实例的照说明的 `default_enabled`，和 [`Self::switches`] 一样），**或者**玩家从它复制出来的普通自动化
    /// 还开着（触发或定时开着；两样都没有的——只靠热键、▶ 跑的——也算开着：拿不准就照旧采集）。没装着的插件不在里面。
    pub fn plugin_switches(&self) -> BTreeMap<String, BTreeMap<String, bool>> {
        let state = self.state.lock().unwrap();
        let bundles = self.bundles.lock().unwrap();
        let mut out: BTreeMap<String, BTreeMap<String, bool>> = BTreeMap::new();
        for bundle in bundles.iter() {
            let own = out.entry(bundle.plugin.clone()).or_default();
            for bundled in &bundle.automations {
                let instance = instance_in(&state, &bundle.plugin, &bundled.id)
                    .map_or(bundled.default_enabled, |i| i.enabled);
                let copy = state.automations.iter().any(|a| {
                    a.forked_from
                        .as_ref()
                        .is_some_and(|f| f.plugin == bundle.plugin && f.automation == bundled.id)
                        && copy_in_use(a)
                });
                own.insert(bundled.id.clone(), instance || copy);
            }
        }
        out
    }

    /// 卸载插件（ADR 067 第 2 期）：它的实例全部去掉（不再跑；参数不留）。`drop_copies`：玩家选了“不留”时，连从它的实例复制出来的
    /// 普通自动化也删（默认留：它们已经是玩家自己的了）。返回删掉的复制品 id。
    pub fn remove_plugin(&self, plugin: &str, drop_copies: bool) -> Result<Vec<String>, String> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        next.instances.retain(|i| i.plugin != plugin);
        let mut dropped = Vec::new();
        if drop_copies {
            next.automations.retain(|a| {
                let copy = a.forked_from.as_ref().is_some_and(|f| f.plugin == plugin);
                if copy {
                    dropped.push(a.id.clone());
                }
                !copy
            });
        }
        self.bundles.lock().unwrap().retain(|b| b.plugin != plugin);
        if next.instances.len() != state.instances.len() || !dropped.is_empty() {
            self.persist(&next)?;
            *state = next;
        }
        Ok(dropped)
    }

    /// 从这个插件的实例复制出来的普通自动化（卸载时问玩家留不留）。
    pub fn copies_of(&self, plugin: &str) -> Vec<Automation> {
        self.state
            .lock()
            .unwrap()
            .automations
            .iter()
            .filter(|a| a.forked_from.as_ref().is_some_and(|f| f.plugin == plugin))
            .cloned()
            .collect()
    }

    /// 新建（`draft.id` 为空）或覆盖已有定义。覆盖时保留创建者与创建时间；程序变了，玩家对它调工具的确认清掉
    /// （ADR 046 D3：谁改的都算；只改名字、参数、触发不动它）。程序里的工具名要直接写、不能调自动化自己的工具。
    /// `events`：合并后的事件目录（宿主按插件开关算好），游戏事件触发按它校验。
    pub fn save(
        &self,
        draft: AutomationDraft,
        by: CreatedBy,
        events: &EventCatalog,
    ) -> Result<Automation, String> {
        let draft = draft.normalized(events)?;
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let now = now_ms();
        let id = draft.id.as_deref().filter(|id| !id.is_empty());
        // 插件带的自动化的实例（ADR 067 第 2 期）：一改源码就复制成一条普通自动化（作者是改的那一方），原来的实例关掉
        if let Some(id) = id.filter(|id| !next.automations.iter().any(|a| a.id == *id)) {
            let bundles = self.bundles.lock().unwrap();
            if let Some((bundle, bundled)) = find_bundled(&bundles, id) {
                if draft.action.source().trim() == bundled.body.trim() {
                    return Err(format!(
                        "「{}」是插件带的自动化：开关、调参数在「自动化」页或用 automation.set_params；改了程序才会复制成一条自己的自动化（不再跟着插件更新）",
                        bundled.name
                    ));
                }
                if next.automations.len() >= MAX_AUTOMATIONS {
                    return Err(format!("最多保存 {MAX_AUTOMATIONS} 个自动化，请先删除一些"));
                }
                let copy_id = format!("auto-{}", next.next_id);
                next.next_id = next.next_id.checked_add(1).ok_or("自动化编号超出范围")?;
                // 复制出来的触发、定时开不开照实例自己开没开（插件关着、要等权限这些“挡住”的状态不带过去）
                let was_enabled = instance_in(&next, &bundle.plugin, &bundled.id)
                    .map_or(bundled.default_enabled, |i| i.enabled);
                let copy = Automation {
                    id: copy_id,
                    name: draft.name,
                    description: draft.description,
                    params: draft.params,
                    action: draft.action,
                    created_by: by,
                    created_at_ms: now,
                    updated_at_ms: now,
                    schedule: draft.schedule.map(|mut schedule| {
                        schedule.enabled = was_enabled;
                        schedule
                    }),
                    on: draft.on.map(|mut on| {
                        on.set_enabled(was_enabled);
                        on
                    }),
                    confirmed: BTreeMap::new(),
                    renamed_in: None,
                    forked_from: Some(ForkedFrom {
                        plugin: bundle.plugin.clone(),
                        automation: bundled.id.clone(),
                        plugin_version: bundle.version.clone(),
                    }),
                    instance: None,
                };
                match next
                    .instances
                    .iter_mut()
                    .find(|i| i.plugin == bundle.plugin && i.automation == bundled.id)
                {
                    Some(instance) => instance.enabled = false,
                    None => {
                        let mut instance = Instance::new(&bundle.plugin, &bundle.version, bundled);
                        instance.enabled = false;
                        next.instances.push(instance);
                    }
                }
                next.automations.push(copy.clone());
                drop(bundles);
                self.persist(&next)?;
                *state = next;
                return Ok(copy);
            }
        }
        let saved = match id {
            Some(id) => {
                let existing = next
                    .automations
                    .iter_mut()
                    .find(|a| a.id == id)
                    .ok_or_else(|| format!("找不到自动化 {id}"))?;
                if existing.action.source().trim() != draft.action.source() {
                    existing.confirmed.clear();
                    existing.renamed_in = None;
                }
                existing.name = draft.name;
                existing.description = draft.description;
                existing.params = draft.params;
                existing.action = draft.action;
                existing.schedule = draft.schedule;
                existing.on = draft.on;
                existing.updated_at_ms = now;
                existing.clone()
            }
            None => {
                if next.automations.len() >= MAX_AUTOMATIONS {
                    return Err(format!("最多保存 {MAX_AUTOMATIONS} 个自动化，请先删除一些"));
                }
                let id = format!("auto-{}", next.next_id);
                next.next_id = next.next_id.checked_add(1).ok_or("自动化编号超出范围")?;
                let automation = Automation {
                    id,
                    name: draft.name,
                    description: draft.description,
                    params: draft.params,
                    action: draft.action,
                    created_by: by,
                    created_at_ms: now,
                    updated_at_ms: now,
                    schedule: draft.schedule,
                    on: draft.on,
                    confirmed: BTreeMap::new(),
                    renamed_in: None,
                    forked_from: None,
                    instance: None,
                };
                next.automations.push(automation.clone());
                automation
            }
        };
        self.persist(&next)?;
        *state = next;
        Ok(saved)
    }

    /// 以前装进玩家库里的本体 / 内置插件自带的自动化（存盘文件的 `builtin` 里记着的那几个 id，ADR 067 第 5 期：本体不再内置任何
    /// 自动化）一条一条交给 `decide` 定怎么办（[`Retire`]；规矩在 [`crate::upgrade::retire_builtin`]，ADR 072 搬迁表那一行），
    /// 玩家删过的（库里已经没有这一条）也问一次（`None`）。全部改完一起存盘，并清掉 `builtin` 那一列（[`Retire::Later`] 的留着，下次
    /// 启动再问；全是 `Later` 时什么都不写，返回 None）：**只做一次**，再调什么都不做
    /// （返回 None）。返回每一条（id，原来的样子，怎么办的）。只有存盘失败才是 Err（那就一条都没改，下次启动再来）。
    pub fn retire_builtins(
        &self,
        decide: &dyn Fn(&str, Option<&Automation>) -> Retire,
    ) -> Result<Option<Vec<Retired>>, String> {
        let mut state = self.state.lock().unwrap();
        if state.builtin.is_empty() {
            return Ok(None);
        }
        let mut next = state.clone();
        let mut done = Vec::new();
        for id in std::mem::take(&mut next.builtin) {
            let at = next.automations.iter().position(|a| a.id == id);
            let before = at.map(|i| next.automations[i].clone());
            let what = decide(&id, before.as_ref());
            match (&what, at) {
                (Retire::Later, _) => {
                    next.builtin.push(id);
                    continue;
                }
                (Retire::KeepBeside(kept, instance), at) => {
                    match at {
                        Some(i) => next.automations[i] = (**kept).clone(),
                        None => next.automations.push((**kept).clone()),
                    }
                    next.instances.retain(|x| {
                        !(x.plugin == instance.plugin && x.automation == instance.automation)
                    });
                    next.instances.push((**instance).clone());
                }
                (Retire::KeepAs(kept), Some(i)) => next.automations[i] = (**kept).clone(),
                (Retire::Drop, Some(i)) => {
                    next.automations.remove(i);
                }
                (Retire::Move(instance), at) => {
                    if let Some(i) = at {
                        next.automations.remove(i);
                    }
                    next.instances.retain(|x| {
                        !(x.plugin == instance.plugin && x.automation == instance.automation)
                    });
                    next.instances.push((**instance).clone());
                }
                _ => {}
            }
            done.push(Retired { id, before, what });
        }
        // 全都要等下次（插件这次没读到）：什么都没变，不写盘
        if done.is_empty() {
            return Ok(None);
        }
        self.persist(&next)?;
        *state = next;
        Ok(Some(done))
    }

    /// 升级时改写触发里改了名的事件（ADR 072；对照表由宿主给，本体不写插件的事件名——游戏中心的 `game.*` 换成游戏库的，ADR 069
    /// 第 4 期）。玩家库里每条自动化的事件触发（`on.event`）：写着 `renames` 里的旧名字的换成新名字，标 `renamedIn`（界面写“已按
    /// 新名字改写”）；写着 `gone` 认的（不会再发生、也没有一一对应的新名字）不改，列出来。插件带的自动化的实例不在玩家库里，不动。
    /// **只做一次**（做过记在存盘文件里，再调返回 None）；改过才存盘（只有存盘失败是 Err，那就一条都没改，下次启动再来）。
    /// 是 ADR 069 第 4 期那一次搬迁（[`Self::migrate`] 的 `kotone_core::upgrade::MIGRATION_069_4`）。
    pub fn rename_events(
        &self,
        renames: &[(&str, &str)],
        gone: &dyn Fn(&str) -> bool,
    ) -> Result<Option<EventRenames>, String> {
        self.migrate(&Migration {
            id: kotone_core::upgrade::MIGRATION_069_4,
            renames,
            gone,
            widened: &|_| false,
        })
    }

    /// 升级时的一次搬迁（ADR 072；`migration.id` 是 `kotone_core::upgrade::MIGRATION_*`）：玩家库里每条自动化的事件触发照
    /// [`Self::rename_events`] 的规矩改名、列出不会再发生的；还列出写着通配（例如 `interpreter.*`）、这一次起会多匹配到新事件的
    /// （`widened`，不改）；程序里调了这一次删掉的工具的（`kotone_core::upgrade::removed_in`）；069 那一次还列出读了
    /// `elapsedSeconds` 的。每一次各做一次（做过的标识记在存盘文件里），跑过前一次的库照样补后一次。
    pub fn migrate(&self, migration: &Migration) -> Result<Option<EventRenames>, String> {
        let id = migration.id;
        let first = id == kotone_core::upgrade::MIGRATION_069_4;
        let mut state = self.state.lock().unwrap();
        if state.migrations.iter().any(|m| m == id) {
            return Ok(None);
        }
        let mut next = state.clone();
        next.migrations.push(id.to_string());
        if first {
            next.events_renamed_in = Some(kotone_core::upgrade::RENAMED_IN.to_string());
        }
        let (renames, gone) = (migration.renames, migration.gone);
        let mut out = EventRenames::default();
        for automation in &mut next.automations {
            let source = automation.action.source();
            let removed: Vec<String> = tools_called(source)
                .unwrap_or_default()
                .into_iter()
                .filter(|t| kotone_core::upgrade::removed_in(t) == Some(id))
                .collect();
            if !removed.is_empty() {
                out.tools_gone.push((automation.name.clone(), removed));
            }
            if first && (source.contains("elapsedSeconds") || source.contains("elapsed_seconds")) {
                out.reads_elapsed.push(automation.name.clone());
            }
            let Some(crate::triggers::Trigger::Event(trigger)) = automation.on.as_mut() else {
                continue;
            };
            let mut renamed = Vec::new();
            let mut lost = Vec::new();
            let mut wider = Vec::new();
            for event in &mut trigger.event {
                if let Some((_, new)) = renames.iter().find(|(old, _)| old == event) {
                    renamed.push((event.clone(), new.to_string()));
                    *event = new.to_string();
                } else if gone(event) {
                    lost.push(event.clone());
                } else if (migration.widened)(event) {
                    wider.push(event.clone());
                }
            }
            if !wider.is_empty() {
                out.widened.push((automation.name.clone(), wider));
            }
            if !renamed.is_empty() {
                automation.renamed_in = Some(kotone_core::upgrade::RENAMED_IN.to_string());
                out.renamed.push((automation.name.clone(), renamed));
            }
            if !lost.is_empty() {
                out.gone.push((automation.name.clone(), lost));
            }
        }
        self.persist(&next)?;
        *state = next;
        Ok(Some(out))
    }

    /// 升级时只看不改的一次检查（ADR 072，第 4 步 10c；`id` 是 `kotone_core::upgrade::MIGRATION_*`，和 [`Self::migrate`] 记在同一张
    /// “做过了”的表里，只做一次）：玩家库里每条自动化的程序交给 `scan`，返回说了话的那几条（名字，`scan` 说的几项）。程序一个字
    /// 不改；插件带的自动化的实例不在玩家库里，不看。做过了返回 None；只有存盘失败是 Err（下次启动再来）。
    pub fn scan_once(
        &self,
        id: &str,
        scan: &dyn Fn(&str) -> Vec<String>,
    ) -> Result<Option<Scanned>, String> {
        let mut state = self.state.lock().unwrap();
        if state.migrations.iter().any(|m| m == id) {
            return Ok(None);
        }
        let mut next = state.clone();
        next.migrations.push(id.to_string());
        let found = next
            .automations
            .iter()
            .filter_map(|a| {
                let said = scan(a.action.source());
                (!said.is_empty()).then(|| (a.name.clone(), said))
            })
            .collect();
        self.persist(&next)?;
        *state = next;
        Ok(Some(found))
    }

    /// 玩家在「自动化」页点“允许”（编辑器里是“允许并保存”，ADR 046 D3）：记下这段程序可以调这些工具，`map` 是
    /// 工具 → 这时它的副作用（宿主先按权限算好哪些要确认）。**只给 Kotone 窗口的命令用**，工具服务里没有这条路。
    /// `source_seen` 是玩家看到的那份程序：和现在存的不一样（这期间被她、外部 Agent 或另一个窗口改了）就不认。
    /// 和以前的确认合在一起；程序里已经不调的工具去掉。不改 `updated_at_ms`（确认不是修改）。
    pub fn confirm(
        &self,
        id: &str,
        source_seen: &str,
        map: BTreeMap<String, Vec<String>>,
    ) -> Result<Automation, String> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let automation = next
            .automations
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or_else(|| format!("找不到自动化 {id}"))?;
        if automation.action.source().trim() != source_seen.trim() {
            return Err("这段程序刚被改过：刷新一下，看过现在的程序再允许".into());
        }
        let called = tools_called(automation.action.source())?;
        for (tool, mut effects) in map {
            if !called.contains(&tool) {
                return Err(format!("程序里没有调用 {tool}，不用允许"));
            }
            effects.sort();
            effects.dedup();
            automation.confirmed.insert(tool, effects);
        }
        automation.confirmed.retain(|tool, _| called.contains(tool));
        let confirmed = automation.clone();
        self.persist(&next)?;
        *state = next;
        Ok(confirmed)
    }

    /// 清掉以 `prefix` 开头的工具的确认（第三方插件的配置变了，确认的就不是现在这个服务器的工具了；照热键的
    /// `Settings::forget_confirmations`）。返回有没有清掉什么。
    pub fn forget_confirmations(&self, prefix: &str) -> Result<bool, String> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let mut changed = false;
        for automation in &mut next.automations {
            let before = automation.confirmed.len();
            automation
                .confirmed
                .retain(|tool, _| !tool.starts_with(prefix));
            changed |= automation.confirmed.len() != before;
        }
        if !changed {
            return Ok(false);
        }
        self.persist(&next)?;
        *state = next;
        Ok(true)
    }

    /// 删除；返回是否存在。已安排的执行保存了快照，不受影响。
    pub fn delete(&self, id: &str) -> Result<bool, String> {
        let mut state = self.state.lock().unwrap();
        if !state.automations.iter().any(|a| a.id == id) {
            return Ok(false);
        }
        let mut next = state.clone();
        next.automations.retain(|a| a.id != id);
        self.persist(&next)?;
        *state = next;
        Ok(true)
    }

    /// 升级时生成的玩家写的自动化（ADR 063 第 2 期：以前的“调一个工具”“打开一个页面”热键，`crate::upgrade::two_kinds_of_hotkeys`）
    /// 收进来——**只给升级用**。已经有这个 id 的不动（上一次搬到一半，算收了）。每一条照存的规矩查（名字、说明、程序的长度，
    /// 工具名要直接写、不能调自动化自己的工具，最多 [`MAX_AUTOMATIONS`] 个）：一条过不了只跳过那一条（交回 id 和原因），
    /// 其余照收。返回（收了的 id，跳过的 (id, 原因)）。只有存盘失败才是 Err（那就一条都没收）。
    pub fn adopt_upgraded(&self, automations: Vec<Automation>) -> Result<Adopted, String> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.clone();
        let mut adopted = Vec::new();
        let mut skipped = Vec::new();
        let mut added = false;
        for automation in automations {
            if next.automations.iter().any(|a| a.id == automation.id) {
                adopted.push(automation.id);
                continue;
            }
            let problem = if next.automations.len() >= MAX_AUTOMATIONS {
                Some(format!("最多保存 {MAX_AUTOMATIONS} 个自动化"))
            } else if automation.name.trim().is_empty()
                || automation.name.chars().count() > MAX_NAME_CHARS
            {
                Some(format!("名字要 1 到 {MAX_NAME_CHARS} 字"))
            } else if automation.description.chars().count() > MAX_DESCRIPTION_CHARS {
                Some(format!("说明最多 {MAX_DESCRIPTION_CHARS} 字"))
            } else {
                let chars = automation.action.source().trim().chars().count();
                if chars == 0 || chars > MAX_SOURCE_CHARS {
                    Some(format!("程序为空或超过 {MAX_SOURCE_CHARS} 字"))
                } else {
                    match tools_called(automation.action.source()) {
                        Err(why) => Some(why),
                        Ok(tools) => tools
                            .iter()
                            .find(|t| is_automation_tool(t))
                            .map(|tool| format!("程序里不能调自动化自己的工具（{tool}）")),
                    }
                }
            };
            if let Some(why) = problem {
                skipped.push((automation.id, why));
                continue;
            }
            adopted.push(automation.id.clone());
            next.automations.push(automation);
            added = true;
        }
        if added {
            self.persist(&next)?;
            *state = next;
        }
        Ok((adopted, skipped))
    }

    fn persist(&self, stored: &StoredAutomations) -> Result<(), String> {
        let bytes = serde_json::to_vec(stored).map_err(|e| e.to_string())?;
        write_atomic(&self.path, &bytes, "自动化")
    }
}

/// 复制出来的普通自动化还在不在用（[`AutomationLibrary::plugin_switches`]）：触发或定时有一个开着；两样都没有（只靠热键、▶）算在用。
fn copy_in_use(automation: &Automation) -> bool {
    match (&automation.on, &automation.schedule) {
        (None, None) => true,
        (on, schedule) => {
            on.as_ref().is_some_and(|t| t.enabled()) || schedule.as_ref().is_some_and(|s| s.enabled)
        }
    }
}

/// 实例 id 对上的那个插件和它的那条自动化（插件现在装着、那个文件读得进来）。
/// 能开关、调参数的实例（[`AutomationLibrary::set_instance`]、[`AutomationLibrary::check_instance`]）：普通自动化、没装上的插件的
/// 说为什么。
fn instance_target<'a>(
    state: &StoredAutomations,
    bundles: &'a [PluginBundle],
    id: &str,
) -> Result<(&'a PluginBundle, &'a Bundled), String> {
    if state.automations.iter().any(|a| a.id == id) {
        return Err(format!(
            "{id} 是普通自动化，不是插件带的：改它的参数用 automation.save"
        ));
    }
    find_bundled(bundles, id).ok_or_else(|| format!("找不到插件带的自动化 {id}（插件可能没装上）"))
}

fn find_bundled<'a>(
    bundles: &'a [PluginBundle],
    id: &str,
) -> Option<(&'a PluginBundle, &'a Bundled)> {
    let (plugin, automation) = crate::bundled::split_instance_id(id)?;
    let bundle = bundles.iter().find(|b| b.plugin == plugin)?;
    let bundled = bundle.automations.iter().find(|a| a.id == automation)?;
    Some((bundle, bundled))
}

fn instance_in<'a>(
    state: &'a StoredAutomations,
    plugin: &str,
    automation: &str,
) -> Option<&'a Instance> {
    state
        .instances
        .iter()
        .find(|i| i.plugin == plugin && i.automation == automation)
}

/// 现在装着的插件带的自动化，一条一个实例（和普通自动化同一个形状，[`materialize`]）。
fn materialize_all(state: &StoredAutomations, bundles: &[PluginBundle]) -> Vec<Automation> {
    let mut out = Vec::new();
    for bundle in bundles {
        for bundled in &bundle.automations {
            // 普通自动化里有同名的（不会：普通的 id 里没有点）就让给它
            let id = crate::bundled::instance_id(&bundle.plugin, &bundled.id);
            if state.automations.iter().any(|a| a.id == id) {
                continue;
            }
            if let Some(instance) = instance_in(state, &bundle.plugin, &bundled.id) {
                out.push(materialize(bundle, bundled, instance));
            }
        }
    }
    out
}

/// 一个实例照普通自动化的样子交出去：程序是插件文件里说明后面那段，参数的缺省值是这个实例现在的值（事件、定时、热键触发时程序
/// 拿到的就是它），触发和定时照说明，开不开看实例开没开、插件能不能跑（[`PluginBundle::blocked`]）。创建者记成玩家（这一期插件带的
/// 自动化在权限上和玩家写的一样借她那一行；运行时的调用方是插件，见桌面端的 `caller_of`；ADR 067 第 3 期按两档授权分开）。
fn materialize(bundle: &PluginBundle, bundled: &Bundled, instance: &Instance) -> Automation {
    let values = instance.values(bundled);
    let runs = instance.enabled && bundle.blocked.is_none();
    let mut changed: Vec<String> = instance.params.keys().cloned().collect();
    changed.sort();
    Automation {
        id: instance.id(),
        name: bundled.name.clone(),
        description: bundled.description.clone(),
        params: bundled
            .params
            .iter()
            .map(|f| param_spec(f, values.get(f.short())))
            .collect(),
        action: AutomationBody::Program(ProgramBody {
            source: bundled.body.clone(),
        }),
        created_by: CreatedBy::User,
        created_at_ms: 0,
        updated_at_ms: 0,
        schedule: bundled.schedule.as_ref().map(|cron| Schedule {
            cron: cron.clone(),
            enabled: runs,
            args: Map::new(),
        }),
        on: bundled.on.clone().map(|mut on| {
            on.set_enabled(runs);
            on
        }),
        confirmed: BTreeMap::new(),
        renamed_in: None,
        forked_from: None,
        instance: Some(InstanceView {
            plugin: bundle.plugin.clone(),
            plugin_name: bundle.name.clone(),
            automation: bundled.id.clone(),
            plugin_version: bundle.version.clone(),
            enabled: instance.enabled,
            blocked: bundle.blocked.clone(),
            fields: bundled.params.clone(),
            values,
            changed,
            notice: instance.notice.clone(),
            hotkey: bundled.hotkey.clone(),
            default_enabled: bundled.default_enabled,
            file: Some(bundled.file.clone()),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(value: Value) -> ParamSpec {
        serde_json::from_value(value).unwrap()
    }

    fn args(value: Value) -> Map<String, Value> {
        serde_json::from_value(value).unwrap()
    }

    fn draft(value: Value) -> AutomationDraft {
        serde_json::from_value(value).unwrap()
    }

    fn source(draft: &AutomationDraft) -> &str {
        draft.action.source()
    }

    /// 0.2.0 以前本体装的“X 秒之后提醒我”、英雄联盟进加载界面播报突破口的 id，和突破口交给她的那句话（以前写在本体里，ADR 067
    /// 第 5 期起是英雄联盟插件带的 `automations/scout-on-loading.luau`）。
    const OLD_REMIND: &str = crate::upgrade::OLD_REMIND_ID;
    const OLD_SCOUT: &str = "builtin-lol-scout-on-loading";
    const OLD_SCOUT_ASK: &str =
        "这局进加载界面了。用 lol.scout 看看对面谁是突破口，用一句话告诉我原因（说成信息，不贴标签）。";

    fn param(
        name: &str,
        label: &str,
        description: &str,
        kind: ParamKind,
        default: Value,
    ) -> ParamSpec {
        ParamSpec {
            name: name.into(),
            label: label.into(),
            description: description.into(),
            kind,
            default: Some(default),
        }
    }

    fn number(min: f64, max: f64) -> ParamKind {
        ParamKind::Number {
            min: Some(min),
            max: Some(max),
            integer: true,
        }
    }

    /// 以前本体装进玩家库里的样子（`builtin-…`，玩家写的，源码 `trim() + "\n"`）。
    fn installed(
        id: &str,
        name: &str,
        description: &str,
        params: Vec<ParamSpec>,
        source: &str,
    ) -> Automation {
        Automation {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            params,
            action: AutomationBody::Program(ProgramBody {
                source: source.trim().to_string() + "\n",
            }),
            created_by: CreatedBy::User,
            created_at_ms: 1,
            updated_at_ms: 1,
            schedule: None,
            on: None,
            confirmed: BTreeMap::new(),
            renamed_in: None,
            forked_from: None,
            instance: None,
        }
    }

    /// 照现在的一个样子（`templates/<id>.luau`）存下来的自动化（只用来查样子本身能存、能跑）。
    fn saved_from_template(id: &str) -> Automation {
        let t = templates().into_iter().find(|t| t.id == id).unwrap();
        installed(
            &format!("auto-{id}"),
            &t.name,
            &t.description,
            t.params,
            &t.source,
        )
    }

    /// 0.2.0 以前本体装进玩家库里的那 9 条，原样冻结（从 1872e99a 的父提交里本体装内置自动化用的那份定义（时间记成 0）序列化出来的
    /// `tests/fixtures/builtin-automations-0.1.json`）：老用户没碰过的就是这样。
    fn shipped_builtins() -> Vec<Automation> {
        serde_json::from_str(include_str!(
            "../tests/fixtures/builtin-automations-0.1.json"
        ))
        .unwrap()
    }

    /// 写一份老用户的 `automations.json`：这些自动化，`builtin` 记着这些 id。
    fn write_old_library(path: &std::path::Path, automations: Vec<Automation>, builtin: &[&str]) {
        let stored = StoredAutomations {
            version: 1,
            next_id: 1,
            automations,
            builtin: builtin.iter().map(|s| s.to_string()).collect(),
            instances: vec![],
            events_renamed_in: None,
            migrations: vec![],
        };
        std::fs::write(path, serde_json::to_vec(&stored).unwrap()).unwrap();
    }

    /// 升级时的规矩（[`crate::upgrade::retire_builtin`]），没有内置插件带的自动化、没有热键时。
    fn retire_plain(library: &AutomationLibrary) -> Option<Vec<Retired>> {
        let context = crate::upgrade::RetireContext {
            bundles: &[],
            plugins: &[],
            on_a_hotkey: &|_| false,
        };
        library
            .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
            .unwrap()
    }

    /// 按键连点类的七个样子（以前本体装的那七条）。
    const KEY_TEMPLATES: &[&str] = &[
        "key-repeat",
        "auto-click",
        "hold-key",
        "key-sequence",
        "chat-repeat",
        "text-then-key",
        "color-then-key",
    ];

    fn press_every() -> AutomationDraft {
        draft(json!({
            "name": "  连按某键 ",
            "description": "每隔一段时间按一次",
            "params": [
                {"name": "key", "label": "按键", "type": "key", "default": "Q"},
                {"name": "interval", "type": "number", "min": 50, "max": 10000, "integer": true, "default": 1000},
                {"name": "area", "type": "region"},
            ],
            "action": {"kind": "program", "source": "every(args.interval, function() key(args.key) end)"},
        }))
    }

    /// ADR 045 D1：旧播报转成拼接的 `say` / `danmaku`（ADR 061 以前叫 `toast`），显示和以前的 `{参数}` 替换一样。
    #[test]
    fn old_speak_drafts_become_programs_that_say_the_same_words() {
        let speak = |text: &str, delivery: Value, params: Value| {
            draft(json!({"name": "提醒", "params": params,
                "action": {"kind": "speak", "text": text, "delivery": delivery}}))
        };
        let text_and_delay = json!([
            {"name": "delay_seconds", "type": "number", "min": 1, "integer": true, "default": 5},
            {"name": "text", "type": "text"}]);
        let cases = [
            (
                speak("该{text}了", json!(["voice"]), text_and_delay.clone()),
                r#"say("该" .. args.text .. "了")"#,
            ),
            (
                speak(
                    "{text}",
                    json!(["voice", "danmaku"]),
                    text_and_delay.clone(),
                ),
                "say(args.text, { danmaku = true })",
            ),
            (
                speak(" 喝水 ", json!(["danmaku"]), json!([])),
                r#"danmaku("喝水")"#,
            ),
            (
                speak(
                    "{delay_seconds} 秒到了，{loud}{who}",
                    json!(["danmaku", "voice"]),
                    json!([
                        {"name": "delay_seconds", "type": "number", "default": 5},
                        {"name": "loud", "type": "boolean", "default": true},
                        {"name": "who", "type": "choice", "options": ["我", "你"], "default": "我"}]),
                ),
                r#"say(tostring(args.delay_seconds) .. " 秒到了，" .. (args.loud and "是" or "否") .. args.who, { danmaku = true })"#,
            ),
            (
                speak("说 \"{x\\n", json!(["voice"]), json!([])),
                r#"say("说 \"{x\\n")"#,
            ),
        ];
        for (draft, want) in cases {
            assert_eq!(source(&draft), want);
            // 转出来的定义照样能保存；延迟参数留着（对所有自动化都有效，D7）
            let ok = draft.normalized(&EventCatalog::generic()).unwrap();
            assert!(!ok.action.uses().window, "{want}");
        }
        let filled = validate_args(
            &speak("{text}", json!(["voice"]), text_and_delay.clone()).params,
            &args(json!({"text": "打小龙"})),
        )
        .unwrap();
        assert_eq!(
            delay_ms(
                &speak("{text}", json!(["voice"]), text_and_delay).params,
                &filled
            ),
            5_000
        );
        // 旧写法照旧规矩查：不认识的 {参数}、空话、重复的回答方式
        for (bad, want) in [
            (
                json!({"name": "x", "action": {"kind": "speak", "text": "{who}", "delivery": ["voice"]}}),
                "{who}",
            ),
            (
                json!({"name": "x", "action": {"kind": "speak", "text": " ", "delivery": ["voice"]}}),
                "1 到 300",
            ),
            (
                json!({"name": "x", "action": {"kind": "speak", "text": "x", "delivery": ["voice", "voice"]}}),
                "不能重复",
            ),
        ] {
            let error = serde_json::from_value::<AutomationDraft>(bad.clone())
                .unwrap_err()
                .to_string();
            assert!(error.contains(want), "{bad} → {error}");
        }
        // 不再限制参数类型（ADR 045“删掉的规矩”）
        let region = speak(
            "看这里",
            json!(["voice"]),
            json!([{"name": "area", "type": "region", "default": {"x": 0, "y": 0, "w": 1, "h": 1}}]),
        );
        assert!(region.normalized(&EventCatalog::generic()).is_ok());
    }

    /// “让她做”转 `ask("…")`：引号、反斜杠、换行转义正确；不再限制参数。
    #[test]
    fn old_prompt_drafts_become_ask_with_escaped_text() {
        let ok = draft(json!({
            "name": "进加载界面说突破口",
            "action": {"kind": "prompt", "text": "  看看\"对面\"谁是突破口\\\n说一句  "},
            "params": [{"name": "n", "type": "number", "default": 1}],
            "on": {"event": ["game.phase_changed"], "game": "lol", "match": {"to": "loading"}, "oncePerMatch": true}
        }))
        .normalized(&EventCatalog::generic())
        .unwrap();
        assert_eq!(source(&ok), r#"ask("看看\"对面\"谁是突破口\\\n说一句")"#);
        assert_eq!(
            ok.action.uses(),
            ProgramUses {
                window: false,
                asks: true,
                speaks: false
            }
        );
        assert!(ok.on.as_ref().unwrap().as_event().unwrap().once_per_match);
        for (bad, want) in [
            (
                json!({"name": "x", "action": {"kind": "prompt", "text": " "}}),
                "不能为空",
            ),
            (
                json!({"name": "x", "action": {"kind": "prompt", "text": "a".repeat(501)}}),
                "500",
            ),
            (
                json!({"name": "x", "action": {"kind": "prompt", "text": "说一句"}, "when": 1}),
                "when",
            ),
        ] {
            let error = serde_json::from_value::<AutomationDraft>(bad.clone())
                .unwrap_err()
                .to_string();
            assert!(error.contains(want), "{bad} → {error}");
        }
        let unknown_event = draft(json!({"name": "x",
            "action": {"kind": "speak", "text": "龙", "delivery": ["voice"]},
            "on": {"event": ["lol.dragon"]}}));
        let error = unknown_event
            .normalized(&EventCatalog::generic())
            .unwrap_err();
        assert!(error.contains("没有"), "{error}");
        assert_eq!(
            lua_string("a\tb\u{1}c"),
            r#""a\tb\u{1}c""#,
            "控制字符用 \\u{{…}}"
        );
    }

    /// 老用户的 `automations.json`：播报、让她做转成程序并存盘，版本还是 1，编号和内置记录不动。
    /// 第 4 步 10c：只看不改的那一次检查只做一次、程序一个字不改，只列说了话的那几条；做过的记在存盘文件里。
    #[test]
    fn scan_once_lists_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let old = json!({"version": 1, "nextId": 3, "automations": [
            {"id": "auto-1", "name": "调字号", "params": [],
             "action": {"kind": "program", "source": "tool('settings.update', {patch = {assistant = {danmakuFontSize = 24}}})"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1},
            {"id": "auto-2", "name": "说一句", "params": [],
             "action": {"kind": "program", "source": "say('x')"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1}
        ]});
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let scan = |source: &str| kotone_core::upgrade::stale_settings_in_source(source);
        let id = kotone_core::upgrade::MIGRATION_072_STALE_SETTINGS;
        let found = library.scan_once(id, &scan).unwrap().unwrap();
        assert_eq!(
            found,
            [(
                "调字号".to_string(),
                vec!["assistant.danmakuFontSize 改成 output.danmaku.fontSize".to_string()]
            )]
        );
        assert!(library.scan_once(id, &scan).unwrap().is_none(), "只做一次");
        drop(library);
        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(file["migrations"], json!([id]));
        for i in 0..2 {
            assert_eq!(
                file["automations"][i]["action"]["source"],
                old["automations"][i]["action"]["source"],
                "程序一个字不改"
            );
            assert!(file["automations"][i].get("renamedIn").is_none());
        }
        let again = AutomationLibrary::open(path).unwrap();
        assert!(again.scan_once(id, &scan).unwrap().is_none());
    }

    /// ADR 061 第 2 期 + ADR 072：玩家存下的程序里的旧函数名打开时按对照表改写、存回去，记下 `renamedIn`（072 那一页标“已按
    /// 新名字改写”）；只改名、调的工具不变，玩家的确认照留。没有旧名字的不动、不记。
    #[test]
    fn saved_programs_with_old_names_are_rewritten_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let old = json!({
            "version": 1, "nextId": 3, "builtin": [OLD_REMIND, OLD_SCOUT],
            "automations": [
                {"id": "auto-1", "name": "买眼", "params": [],
                 "action": {"kind": "program", "source": "push('买眼') tool('game-library.launch', { game = 'lol' }) say('好', { toast = true })"},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
                 "confirmed": {"game-library.launch": ["launches-program"]}},
                {"id": "auto-2", "name": "按 Q", "params": [],
                 "action": {"kind": "program", "source": "key('Q')"},
                 "createdBy": "agent", "createdAtMs": 1, "updatedAtMs": 1}
            ]
        });
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let renamed = library.get("auto-1").unwrap();
        assert_eq!(
            renamed.action.source(),
            "line('买眼') tool('game-library.launch', { game = 'lol' }) say('好', { danmaku = true })"
        );
        assert_eq!(renamed.renamed_in.as_deref(), Some("0.2.0"));
        assert_eq!(
            renamed.confirmed["game-library.launch"],
            ["launches-program"],
            "确认照留"
        );
        assert_eq!(library.get("auto-2").unwrap().renamed_in, None);
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let first = &saved["automations"][0];
        assert_eq!(first["renamedIn"], "0.2.0");
        assert!(first["action"]["source"]
            .as_str()
            .unwrap()
            .starts_with("line("));
        assert!(saved["automations"][1].get("renamedIn").is_none());
        // 再打开：已经是新名字，不再改写，标记还在
        drop(library);
        let again = AutomationLibrary::open(path).unwrap();
        assert_eq!(
            again.get("auto-1").unwrap().renamed_in.as_deref(),
            Some("0.2.0")
        );
    }

    /// 第 4 步 3b（ADR 068，审查 1）：玩家存下的程序里调的游戏语音旧工具名（`voice_chat.*`）打开时改成新名字、存回去，标
    /// `renamedIn`（072 那一页写“已按新名字改写”）；玩家给旧名字的确认跟到新名字上；升级时不再记“这个工具没了”。
    #[test]
    fn saved_programs_calling_voice_chat_tools_are_rewritten_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let old = json!({
            "version": 1, "nextId": 3, "builtin": [],
            "automations": [
                {"id": "auto-1", "name": "喊集合", "params": [],
                 "action": {"kind": "program", "source": "tool('voice_chat.say', { text = '集合' }) tool('game-library.launch')"},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
                 "confirmed": {"voice_chat.say": ["speaks-to-teammates"], "game-library.launch": ["launches-program"]}}
            ]
        });
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let renamed = library.get("auto-1").unwrap();
        assert_eq!(
            renamed.action.source(),
            "tool('game_voice.say', { text = '集合' }) tool('game-library.launch')"
        );
        assert_eq!(renamed.renamed_in.as_deref(), Some("0.2.0"));
        assert_eq!(
            renamed.confirmed,
            effects(&[
                ("game_voice.say", &["speaks-to-teammates"]),
                ("game-library.launch", &["launches-program"])
            ]),
            "确认跟到新名字上"
        );
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["automations"][0]["renamedIn"], "0.2.0");
        assert!(saved["automations"][0]["action"]["source"]
            .as_str()
            .unwrap()
            .starts_with("tool('game_voice.say'"));
        let notes = library.rename_events(&[], &|_| false).unwrap().unwrap();
        assert!(notes.tools_gone.is_empty(), "{:?}", notes.tools_gone);
    }

    /// ADR 069 第 4 期 + ADR 072：升级时触发里改了名的事件照对照表改写（一一对应的才改，标 `renamedIn`），不会再发生的不改、
    /// 列出来；别的事件、定时的、状态条件的不动；只做一次。事件名是测试用的（对照表由宿主给）。
    #[test]
    fn trigger_events_are_renamed_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let old = json!({
            "version": 1, "nextId": 4,
            "automations": [
                {"id": "auto-1", "name": "开了", "params": [],
                 "action": {"kind": "program", "source": "say('开了')"},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
                 "on": {"event": ["old.started", "old.match"], "game": "farm"}},
                {"id": "auto-2", "name": "一局", "params": [],
                 "action": {"kind": "program", "source": "say('一局')"},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
                 "on": {"event": ["old.match"]}},
                {"id": "auto-3", "name": "别的", "params": [],
                 "action": {"kind": "program", "source": "say('别的')"},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
                 "on": {"event": ["farm.harvest"]}}
            ]
        });
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let gone = |kind: &str| kind == "old.match";
        let done = library
            .rename_events(&[("old.started", "new.started")], &gone)
            .unwrap()
            .unwrap();
        assert_eq!(
            done.renamed,
            [(
                "开了".to_string(),
                vec![("old.started".to_string(), "new.started".to_string())]
            )]
        );
        assert_eq!(
            done.gone,
            [
                ("开了".to_string(), vec!["old.match".to_string()]),
                ("一局".to_string(), vec!["old.match".to_string()])
            ]
        );
        let first = library.get("auto-1").unwrap();
        let Some(crate::triggers::Trigger::Event(on)) = first.on else {
            panic!("还是事件触发");
        };
        assert_eq!(on.event, ["new.started", "old.match"]);
        assert_eq!(on.game.as_deref(), Some("farm"));
        assert_eq!(first.renamed_in.as_deref(), Some("0.2.0"));
        assert_eq!(library.get("auto-2").unwrap().renamed_in, None);
        assert_eq!(library.get("auto-3").unwrap().renamed_in, None);
        // 只做一次：再打开、再调什么都不做
        drop(library);
        let again = AutomationLibrary::open(path).unwrap();
        assert!(again
            .rename_events(&[("old.started", "new.started")], &gone)
            .unwrap()
            .is_none());
    }

    /// 第 4 步 6c（ADR 071 第 3 期）：每一次搬迁各做一次。跑过 069 那一次的库（文件里只有以前的 `eventsRenamedIn`）不再做 069，
    /// 照样补 071 这一次：不会再发生的事件、写着通配会多匹配到新事件的触发、程序里调了这一次删掉的工具的都列出来（069 删的
    /// `game.*` 不再列）；再跑一次两次都不做。新库两次接着做，各列各的、不重复。
    #[test]
    fn each_migration_runs_once_and_a_library_that_ran_069_still_gets_071() {
        use kotone_core::upgrade::{MIGRATION_069_4, MIGRATION_071_3};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let automations = json!([
            {"id": "auto-1", "name": "翻好就念", "params": [],
             "action": {"kind": "program", "source": "tool('interpreter.show', {text = 'x'}) tool('game.focus', {id = 'x'})"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["old.line", "farm.harvest"]}},
            {"id": "auto-2", "name": "同传的事", "params": [],
             "action": {"kind": "program", "source": "say('x')"},
             "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
             "on": {"event": ["old.*"]}}
        ]);
        let gone = |kind: &str| kind == "old.line";
        let widened = |kind: &str| kind == "old.*";
        let run_071 = |library: &AutomationLibrary| {
            library.migrate(&Migration {
                id: MIGRATION_071_3,
                renames: &[],
                gone: &gone,
                widened: &widened,
            })
        };
        // 跑过 069 的库
        let old = json!({"version": 1, "nextId": 3, "automations": automations, "eventsRenamedIn": "0.2.0"});
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let library = AutomationLibrary::open(path.clone()).unwrap();
        assert!(
            library.rename_events(&[], &|_| true).unwrap().is_none(),
            "069 做过了"
        );
        let done = run_071(&library).unwrap().unwrap();
        assert_eq!(
            done.gone,
            [("翻好就念".to_string(), vec!["old.line".to_string()])]
        );
        assert_eq!(
            done.widened,
            [("同传的事".to_string(), vec!["old.*".to_string()])]
        );
        assert_eq!(
            done.tools_gone,
            [("翻好就念".to_string(), vec!["interpreter.show".to_string()])],
            "只列这一次删的"
        );
        assert!(done.reads_elapsed.is_empty());
        drop(library);
        let again = AutomationLibrary::open(path.clone()).unwrap();
        assert!(run_071(&again).unwrap().is_none(), "071 只做一次");
        assert!(again.rename_events(&[], &|_| true).unwrap().is_none());
        let file: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            file["migrations"],
            json!([MIGRATION_069_4, MIGRATION_071_3])
        );
        drop(again);
        // 新库：两次接着做，各列各的
        let fresh = json!({"version": 1, "nextId": 3, "automations": automations});
        std::fs::write(&path, serde_json::to_vec(&fresh).unwrap()).unwrap();
        let library = AutomationLibrary::open(path).unwrap();
        let first = library.rename_events(&[], &|_| false).unwrap().unwrap();
        assert_eq!(
            first.tools_gone,
            [("翻好就念".to_string(), vec!["game.focus".to_string()])]
        );
        assert!(first.widened.is_empty());
        let second = run_071(&library).unwrap().unwrap();
        assert_eq!(
            second.tools_gone,
            [("翻好就念".to_string(), vec!["interpreter.show".to_string()])]
        );
        assert!(run_071(&library).unwrap().is_none());
    }

    /// ADR 069 第 4 期审查 5：升级时（同一次）还列出程序里调了删掉的工具（`game.*` / `profiles.*`）的、读了 `elapsedSeconds`
    /// 的自动化（程序不改，宿主记一笔）；还在的 `game.look`、别的工具不算。
    #[test]
    fn programs_using_removed_tools_or_elapsed_seconds_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let old = json!({
            "version": 1, "nextId": 4,
            "automations": [
                {"id": "auto-1", "name": "切过去", "params": [],
                 "action": {"kind": "program", "source": "tool('game.focus', {id = 'x'}) tool('game.look') tool(\"profiles.list\")"},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1},
                {"id": "auto-2", "name": "玩了多久", "params": [],
                 "action": {"kind": "program", "source": "say(tostring(args.elapsed_seconds))"},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
                 "on": {"event": ["old.stopped"]}},
                {"id": "auto-3", "name": "别的", "params": [],
                 "action": {"kind": "program", "source": "tool('game.look') say('x')"},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1}
            ]
        });
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let library = AutomationLibrary::open(path).unwrap();
        let done = library.rename_events(&[], &|_| false).unwrap().unwrap();
        assert_eq!(
            done.tools_gone,
            [(
                "切过去".to_string(),
                vec!["game.focus".to_string(), "profiles.list".to_string()]
            )]
        );
        assert_eq!(done.reads_elapsed, ["玩了多久"]);
        assert_eq!(
            library.get("auto-1").unwrap().action.source(),
            "tool('game.focus', {id = 'x'}) tool('game.look') tool(\"profiles.list\")",
            "程序不改"
        );
    }

    #[test]
    fn an_old_library_file_is_upgraded_and_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let old = json!({
            "version": 1, "nextId": 3, "builtin": [OLD_REMIND, OLD_SCOUT],
            "automations": [
                {"id": OLD_REMIND, "name": "X 秒之后提醒我", "params": [
                    {"name": "delay_seconds", "type": "number", "min": 1, "max": 86400, "integer": true, "default": 60},
                    {"name": "text", "type": "text", "maxLength": 100}],
                 "action": {"kind": "speak", "text": "{text}", "delivery": ["voice", "danmaku"]},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1},
                {"id": OLD_SCOUT, "name": "突破口", "params": [],
                 "action": {"kind": "prompt", "text": OLD_SCOUT_ASK},
                 "createdBy": "user", "createdAtMs": 1, "updatedAtMs": 1,
                 "on": {"event": ["game.phase_changed"], "enabled": false}},
                {"id": "auto-2", "name": "按 Q", "params": [],
                 "action": {"kind": "program", "source": "key('Q')"},
                 "createdBy": "agent", "createdAtMs": 1, "updatedAtMs": 1}
            ]
        });
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let library = AutomationLibrary::open(path.clone()).unwrap();
        // 老用户装过的内置项转成的程序和以前新装的一字不差（ADR 067 第 5 期起：提醒是样子 remind-later 的程序，突破口是英雄联盟
        // 插件带的 scout-on-loading 的程序，外壳的 tests/lol_automations.rs 对过那个文件）
        let remind = templates()
            .into_iter()
            .find(|t| t.id == "remind-later")
            .unwrap();
        assert_eq!(
            library.get(OLD_REMIND).unwrap().action.source(),
            remind.source.trim()
        );
        assert_eq!(
            library.get(OLD_SCOUT).unwrap().action.source(),
            format!("ask({})", lua_string(OLD_SCOUT_ASK))
        );
        assert_eq!(library.get("auto-2").unwrap().action.source(), "key('Q')");
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["version"], 1);
        assert_eq!(saved["nextId"], 3);
        assert!(saved["automations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["action"]["kind"] == "program" && a["action"].get("text").is_none()));
        // 已经是新写法：打开不再写盘
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        drop(library);
        std::thread::sleep(std::time::Duration::from_millis(20));
        let reopened = AutomationLibrary::open(path.clone()).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        assert_eq!(reopened.list().len(), 3);
        // `Automation` 本身也认得旧写法（别处存过的定义）
        let one: Automation = serde_json::from_value(old["automations"][0].clone()).unwrap();
        assert_eq!(one.action.source(), "say(args.text, { danmaku = true })");
    }

    #[test]
    fn schedules_are_validated_and_saved() {
        let mut draft = press_every();
        draft.params.retain(|p| p.name != "area");
        draft.schedule = Some(Schedule {
            cron: " 0 8 * * * ".into(),
            enabled: true,
            args: args(json!({"key": "E"})),
        });
        let ok = draft.clone().normalized(&EventCatalog::generic()).unwrap();
        assert_eq!(ok.schedule.as_ref().unwrap().cron, "0 8 * * *");
        draft.schedule = Some(Schedule {
            cron: "8 点".into(),
            enabled: true,
            args: Map::new(),
        });
        assert!(draft.clone().normalized(&EventCatalog::generic()).is_err());
        draft.schedule = Some(Schedule {
            cron: "@daily".into(),
            enabled: true,
            args: args(json!({"nope": 1})),
        });
        assert!(draft.normalized(&EventCatalog::generic()).is_err());
    }

    fn as_draft(a: &Automation) -> AutomationDraft {
        AutomationDraft {
            id: None,
            name: a.name.clone(),
            description: a.description.clone(),
            params: a.params.clone(),
            action: a.action.clone(),
            schedule: a.schedule.clone(),
            on: a.on.clone(),
        }
    }

    /// 以前本体装的“X 秒之后提醒我”现在是样子 `remind-later`（ADR 067 第 5 期）：还是提醒的程序（ADR 045 D1、D3），不用游戏窗口，
    /// 缺省 60 秒后，定义本身能通过校验；新打开的库里什么都不装（本体不内置任何自动化）。
    #[test]
    fn the_old_builtin_reminder_is_a_template_and_nothing_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        let library = AutomationLibrary::open(dir.path().join("automations.json")).unwrap();
        assert!(library.list().is_empty(), "本体不内置任何自动化");
        assert!(retire_plain(&library).is_none(), "新用户没有要升级的");
        let remind = templates()
            .into_iter()
            .find(|t| t.id == "remind-later")
            .unwrap();
        assert_eq!(remind.name, "X 秒之后提醒我");
        assert_eq!(remind.source, "say(args.text, { danmaku = true })\n");
        assert!(!ProgramUses::of(&remind.source).window);
        let filled = validate_args(&remind.params, &args(json!({"text": "打小龙"}))).unwrap();
        assert_eq!(delay_ms(&remind.params, &filled), 60_000);
        let draft = AutomationDraft {
            id: None,
            name: remind.name.clone(),
            description: remind.description.clone(),
            params: remind.params.clone(),
            action: AutomationBody::Program(ProgramBody {
                source: remind.source.clone(),
            }),
            schedule: None,
            on: None,
        };
        // 样子的定义自己也要能通过校验；选了它存下来就是玩家写的，库里只有这一条
        let saved = library
            .save(draft, CreatedBy::User, &EventCatalog::generic())
            .unwrap();
        assert_eq!(saved.created_by, CreatedBy::User);
        assert_eq!(library.list().len(), 1);
    }

    /// ADR 041：老用户手里那份“定时喊话”（自己按回车）没改过程序的换成经入口的 `chat()`，玩家改过的缺省值照留；改过程序的不动。
    /// ADR 067 第 5 期起这一步在升级时做一次（[`crate::upgrade::retire_builtin`]）：换完以后玩家改过缺省值的留下（它是玩家的了），
    /// 一个字都没碰过的去掉（要用的选样子）。
    #[test]
    fn an_unedited_old_chat_repeat_is_refreshed_and_an_edited_one_is_kept() {
        let old_params = |text: &str| {
            vec![
                param(
                    "text",
                    "发什么",
                    "",
                    ParamKind::Text { max_length: 100 },
                    json!(text),
                ),
                param(
                    "open_key",
                    "打开聊天框的键",
                    "",
                    ParamKind::Key,
                    json!("Enter"),
                ),
                param(
                    "interval_seconds",
                    "每隔几秒",
                    "",
                    number(5.0, 1_800.0),
                    json!(60),
                ),
                param("times", "发几次", "", number(1.0, 20.0), json!(3)),
            ]
        };
        const ID: &str = "builtin-chat-repeat";
        let old = |source: &str, text: &str| {
            installed(
                ID,
                "每隔几秒在聊天里发一句",
                "旧说明",
                old_params(text),
                source,
            )
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let before_adr041 = crate::upgrade::CHAT_REPEAT_SOURCE_BEFORE_ADR041;

        // 玩家改过缺省的话（来个辅助）
        write_old_library(&path, vec![old(before_adr041, "来个辅助")], &[ID]);
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let done = retire_plain(&library).expect("换了要写盘");
        assert!(matches!(done[0].what, Retire::KeepAs(_)), "{done:?}");
        let a = library.get(ID).unwrap();
        let source = a.action.source();
        assert!(source.contains("chat(args.text)") && !source.contains("key("));
        let names: Vec<&str> = a.params.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["text", "interval_seconds", "times"],
            "开聊天框的键归游戏配置"
        );
        assert_eq!(
            a.params[0].default,
            Some(json!("来个辅助")),
            "玩家改过的缺省值保留"
        );
        assert_eq!(a.created_by, CreatedBy::User, "它是玩家的了");
        assert!(retire_plain(&library).is_none(), "只换一次");
        let reopened = AutomationLibrary::open(path.clone()).unwrap();
        assert!(retire_plain(&reopened).is_none());
        assert_eq!(reopened.get(ID).unwrap().action.source(), source);

        // 程序改过：不动
        let edited = before_adr041.replace("wait(200)", "wait(300)");
        write_old_library(&path, vec![old(&edited, "组队来人")], &[ID]);
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let done = retire_plain(&library).unwrap();
        assert_eq!(done[0].what, Retire::Keep);
        let a = library.get(ID).unwrap();
        assert!(
            a.action.source().contains("wait(300)"),
            "玩家改过的程序不动"
        );

        // 一个字都没碰过（换成现在的写法以后和样子一字不差）：去掉
        write_old_library(&path, vec![old(before_adr041, "组队来人")], &[ID]);
        let library = AutomationLibrary::open(path).unwrap();
        let done = retire_plain(&library).unwrap();
        assert_eq!(done[0].what, Retire::Drop);
        assert!(library.get(ID).is_none());
    }

    /// ADR 067 第 5 期：以前本体装的七条按键连点类程序现在是样子——每个都能存成玩家写的自动化、只填缺省值就能跑、都用到游戏窗口。
    /// 老用户库里的这九条（冻结的 0.2.0 以前的样子，[`shipped_builtins`]；ADR 072 搬迁表那一行，玩家 2026-11-29 定的）：本体自己的
    /// 八条一个字都没碰过的去掉；改过参数的、开着的（加了定时）、绑了热键的、点过“允许”的原样留着（它已经是玩家写的自动化）；
    /// 玩家删过的不管；突破口现在该由英雄联盟插件带，这里没说有哪些内置插件，认不出来就留着（备注写“原样留着”，不说玩家改过）。
    /// 只做一次：再来、重开都不再动，存盘里不再有 `builtin`。
    #[test]
    fn untouched_builtins_are_dropped_and_touched_ones_become_the_players() {
        for id in KEY_TEMPLATES {
            let a = saved_from_template(id);
            let draft = as_draft(&a)
                .normalized(&EventCatalog::generic())
                .unwrap_or_else(|e| panic!("{id}: {e}"));
            // 缺省值本身能通过入参校验（什么都不填也能跑）
            validate_args(&draft.params, &Map::new()).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert!(a.action.uses().window, "按键程序都用到游戏窗口：{id}");
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let old = shipped_builtins();
        let own: Vec<String> = old
            .iter()
            .map(|a| a.id.clone())
            .filter(|id| id != OLD_SCOUT)
            .collect();
        assert_eq!(own.len(), 8, "本体自己的八条：提醒和七条按键连点类");
        assert!(own.iter().any(|id| id == OLD_REMIND));
        for id in KEY_TEMPLATES {
            assert!(own.contains(&format!("builtin-{id}")), "{id}");
        }
        let mut ids: Vec<String> = old.iter().map(|a| a.id.clone()).collect();
        ids.push("builtin-gone".into());
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();

        // 都没碰过：本体的八条去掉，认不出来的留着
        write_old_library(&path, old.clone(), &ids);
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let done = retire_plain(&library).unwrap();
        assert_eq!(done.len(), ids.len());
        for id in &own {
            let d = done.iter().find(|d| &d.id == id).unwrap();
            assert_eq!(d.what, Retire::Drop, "{id}");
        }
        let kept: Vec<String> = library.list().into_iter().map(|a| a.id).collect();
        assert_eq!(kept, [OLD_SCOUT]);
        assert!(done
            .iter()
            .any(|d| d.id == "builtin-gone" && d.before.is_none() && d.what == Retire::Keep));
        assert!(retire_plain(&library).is_none(), "只做一次");
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(saved.get("builtin").is_none(), "{saved}");
        assert!(retire_plain(&AutomationLibrary::open(path.clone()).unwrap()).is_none());
        let notes = crate::upgrade::retire_notes(&done, &[]);
        assert!(
            notes.iter().any(|n| n.contains("「连点鼠标」你没改过")),
            "{notes:?}"
        );
        assert!(
            notes
                .iter()
                .any(|n| n.contains("「英雄联盟进加载界面播报突破口」原样留着")),
            "{notes:?}"
        );
        assert!(
            !notes.iter().any(|n| n.contains("突破口」你改过")),
            "认不出来的不说玩家改过：{notes:?}"
        );

        // 碰过的：改了参数的缺省值、加了定时、点过“允许”、绑了热键、改了程序
        let mut touched = old.clone();
        let find = |list: &[Automation], id: &str| list.iter().position(|a| a.id == id).unwrap();
        let at = find(&touched, "builtin-key-repeat");
        touched[at].params[0].default = Some(json!("G"));
        let at = find(&touched, OLD_REMIND);
        touched[at].schedule = Some(Schedule {
            cron: "0 8 * * *".into(),
            enabled: false,
            args: args(json!({"text": "签到"})),
        });
        let at = find(&touched, "builtin-text-then-key");
        touched[at].confirmed.insert("game.act".into(), vec![]);
        let at = find(&touched, "builtin-hold-key");
        touched[at].action = AutomationBody::Program(ProgramBody {
            source: "key_down(args.key)\nwait(args.seconds * 500)\nkey_up(args.key)\n".into(),
        });
        write_old_library(&path, touched, &ids);
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let context = crate::upgrade::RetireContext {
            bundles: &[],
            plugins: &[],
            on_a_hotkey: &|id| id == "builtin-auto-click",
        };
        library
            .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
            .unwrap()
            .unwrap();
        let mut kept: Vec<String> = library.list().into_iter().map(|a| a.id).collect();
        kept.sort();
        assert_eq!(
            kept,
            [
                "builtin-auto-click",
                "builtin-hold-key",
                "builtin-key-repeat",
                OLD_SCOUT,
                OLD_REMIND,
                "builtin-text-then-key",
            ]
        );
        let a = library.get("builtin-key-repeat").unwrap();
        assert_eq!(a.created_by, CreatedBy::User, "已经是玩家写的自动化");
        assert_eq!(a.params[0].default, Some(json!("G")), "原样留着");
        assert!(library.get(OLD_REMIND).unwrap().schedule.is_some());
    }

    /// 审查第 3 条：以前那一条现在该由某个内置插件带（`builtin-<内置插件 id>-…`），但这次没读到那个插件的这一条（读不进来、插件
    /// 没交来）：这次不动——原条目照留、`builtin` 里还记着，什么都不写；下次读到了再搬（不会一边当玩家的留着、一边又多出一个开着的
    /// 实例，同一件事叫她两次）。
    #[test]
    fn a_builtin_whose_plugin_did_not_load_waits_for_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let old = shipped_builtins();
        let scout = old.iter().find(|a| a.id == OLD_SCOUT).unwrap().clone();
        let remind = old.iter().find(|a| a.id == OLD_REMIND).unwrap().clone();
        write_old_library(&path, vec![scout, remind], &[OLD_SCOUT, OLD_REMIND]);
        let library = AutomationLibrary::open(path.clone()).unwrap();
        // 英雄联盟是内置插件，但这次它带的自动化一条都没读到
        let empty = PluginBundle {
            plugin: "lol".into(),
            name: "英雄联盟".into(),
            version: "1".into(),
            blocked: None,
            automations: vec![],
        };
        for bundles in [vec![], vec![empty]] {
            let context = crate::upgrade::RetireContext {
                bundles: &bundles,
                plugins: &["lol"],
                on_a_hotkey: &|_| false,
            };
            let retire = |library: &AutomationLibrary| {
                library
                    .retire_builtins(&|id, before| {
                        crate::upgrade::retire_builtin(id, before, &context)
                    })
                    .unwrap()
            };
            let done = retire(&library);
            if let Some(done) = done {
                // 第一次：提醒照常去掉，突破口等下次
                assert!(done.iter().all(|d| d.id == OLD_REMIND), "{done:?}");
                assert!(crate::upgrade::retire_notes(&done, &bundles)
                    .iter()
                    .all(|n| !n.contains("突破口")));
            }
            assert!(library.get(OLD_SCOUT).is_some(), "原条目照留");
            assert!(library.get(OLD_REMIND).is_none());
            let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["builtin"], json!([OLD_SCOUT]), "下次启动再来");
            assert!(saved["instances"].as_array().map_or(true, Vec::is_empty));
            // 再来一次：还是没读到，什么都不做
            assert!(retire(&library).is_none());
        }
    }

    /// 老的自动化文件里没有 on：照兼容规则读成 None（以前在突破口那条测试里，ADR 067 第 5 期突破口搬进英雄联盟插件后拆出来）。
    #[test]
    fn an_automation_without_on_reads_as_none() {
        let old: Automation = serde_json::from_value(json!({
            "id": "auto-1", "name": "x", "action": {"kind": "program", "source": "key('Q')"},
            "createdBy": "user", "createdAtMs": 0, "updatedAtMs": 0
        }))
        .unwrap();
        assert!(old.on.is_none());
        assert!(!serde_json::to_string(&old).unwrap().contains("\"on\""));
    }

    #[test]
    fn args_are_checked_against_the_declaration_and_defaults_filled() {
        let params = press_every()
            .normalized(&EventCatalog::generic())
            .unwrap()
            .params;
        let area = json!({"x": 0.1, "y": 0.2, "w": 0.3, "h": 0.4});
        let ok = validate_args(&params, &args(json!({"area": area, "key": " E "}))).unwrap();
        assert_eq!(ok["key"], "E");
        assert_eq!(ok["interval"], 1000);
        assert_eq!(ok["area"]["w"], 0.3);
        for (bad, why) in [
            (json!({}), "缺少参数 area"),
            (json!({"area": area, "nope": 1}), "没有名为 nope"),
            (json!({"area": area, "interval": 10}), "超出范围"),
            (json!({"area": area, "interval": 100.5}), "整数"),
            (json!({"area": area, "key": "Q; rm"}), "按键名"),
            (
                json!({"area": {"x": 0.9, "y": 0, "w": 0.5, "h": 0.1}}),
                "超出窗口",
            ),
            (
                json!({"area": {"x": 0, "y": 0, "w": 0.5, "h": 0.1, "z": 1}}),
                "只能有",
            ),
            (json!({"area": [0, 0, 1, 1]}), "区域"),
        ] {
            let err = validate_args(&params, &args(bad.clone())).unwrap_err();
            assert!(err.contains(why), "{bad}: {err}");
        }
        let color = [spec(json!({"name": "c", "type": "color"}))];
        assert!(validate_args(&color, &args(json!({"c": {"r": 1, "g": 2, "b": 3}}))).is_ok());
        assert!(validate_args(&color, &args(json!({"c": {"r": 256, "g": 2, "b": 3}}))).is_err());
        let choice = [spec(
            json!({"name": "mode", "type": "choice", "options": ["快", "慢"]}),
        )];
        assert!(validate_args(&choice, &args(json!({"mode": "快"}))).is_ok());
        assert!(validate_args(&choice, &args(json!({"mode": "中"}))).is_err());
        let text = [spec(json!({"name": "msg", "type": "text", "maxLength": 4}))];
        assert!(validate_args(&text, &args(json!({"msg": "你好"}))).is_ok());
        assert!(validate_args(&text, &args(json!({"msg": "你好啊朋友"}))).is_err());
        assert!(validate_args(&text, &args(json!({"msg": "a\nb"}))).is_err());
        let image = [spec(json!({"name": "icon", "type": "image"}))];
        let id = "ab".repeat(32);
        assert!(validate_args(&image, &args(json!({"icon": {"image": id}}))).is_ok());
        assert!(validate_args(&image, &args(json!({"icon": {"image": "../x"}}))).is_err());
        assert!(validate_args(&image, &args(json!({"icon": {"png": "AAAA"}}))).is_err());
        let flag = [spec(
            json!({"name": "on", "type": "boolean", "default": false}),
        )];
        assert_eq!(validate_args(&flag, &Map::new()).unwrap()["on"], false);
    }

    #[test]
    fn bad_declarations_are_rejected_when_saving() {
        let mut bad_name = press_every();
        bad_name.params[0].name = "Key".into();
        let mut dup = press_every();
        dup.params[1].name = "key".into();
        let mut bad_default = press_every();
        bad_default.params[1].default = Some(json!(5));
        let mut empty = press_every();
        empty.action = AutomationBody::Program(ProgramBody {
            source: "  ".into(),
        });
        let mut too_long = press_every();
        too_long.action = AutomationBody::Program(ProgramBody {
            source: "x".repeat(MAX_SOURCE_CHARS + 1),
        });
        let mut no_name = press_every();
        no_name.name = " ".into();
        for (draft, why) in [
            (bad_name, "参数名"),
            (dup, "重复"),
            (bad_default, "缺省值"),
            (empty, "为空"),
            (too_long, "8000"),
            (no_name, "名字"),
        ] {
            let err = draft.normalized(&EventCatalog::generic()).unwrap_err();
            assert!(err.contains(why), "{err}");
        }
        assert!(serde_json::from_value::<ParamSpec>(json!({"name": "x", "type": "file"})).is_err());
    }

    #[test]
    fn library_creates_updates_deletes_and_persists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let saved = library
            .save(press_every(), CreatedBy::Agent, &EventCatalog::generic())
            .unwrap();
        assert_eq!(saved.id, "auto-1");
        assert_eq!(saved.name, "连按某键");
        assert_eq!(saved.params[1].label, "interval");
        let mut edit = press_every();
        edit.id = Some(saved.id.clone());
        edit.name = "连按".into();
        let updated = library
            .save(edit, CreatedBy::User, &EventCatalog::generic())
            .unwrap();
        assert_eq!(updated.created_by, CreatedBy::Agent, "覆盖保留创建者");
        assert_eq!(updated.created_at_ms, saved.created_at_ms);
        let mut missing = press_every();
        missing.id = Some("auto-99".into());
        assert!(library
            .save(missing, CreatedBy::User, &EventCatalog::generic())
            .is_err());
        drop(library);
        let library = AutomationLibrary::open(path.clone()).unwrap();
        assert_eq!(library.list().len(), 1);
        assert_eq!(library.get("auto-1").unwrap().name, "连按");
        let json: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["automations"][0]["params"][1]["type"], "number");
        assert_eq!(json["automations"][0]["action"]["kind"], "program");
        assert!(library.delete("auto-1").unwrap());
        assert!(!library.delete("auto-1").unwrap());
        assert!(library.list().is_empty());
        // 编号不复用
        assert_eq!(
            library
                .save(press_every(), CreatedBy::User, &EventCatalog::generic())
                .unwrap()
                .id,
            "auto-2"
        );
    }

    /// 内置插件带的自动化（ADR 050 第 6 条；ADR 067 第 5 期起不再是清单 `[[automations]]` 装进玩家库，而是插件的
    /// `automations/<名字>.luau`、玩家库里记成实例）：触发按合并后的事件目录校验（目录里没有这件事就不认）；默认开不开照说明的
    /// `default_enabled`。老用户库里以前装的那一条（`builtin-<插件>-<名字>`）升级时：除了开关和参数的缺省值都和最后发行的那份一样
    /// 的搬到实例上（玩家关了的照关、改过的参数带过去，原条目去掉）；玩家删过的实例记成关着；改过程序的留成玩家的、实例关着。
    /// 只做一次。事件用假的 `demo.finished`（本体不写插件的事件名）。
    #[test]
    fn plugin_builtin_automations_are_checked_installed_once_and_stay_deleted() {
        const CHEER: &str = "--[[kotone
id = \"cheer\"
name = \"示例跑完了她说一句\"
description = \"示例插件带的自动化\"
on = { event = [\"demo.finished\"], game = \"demo\" }
default_enabled = true

[[params]]
id = \"rank\"
type = \"number\"
label = \"第几\"
description = \"第几名才说\"
min = 0
max = 10
default = 0
]]
if args.rank == 1 then
  ask(\"跑完了\")
end
";
        let bundled = crate::bundled::parse("demo", "cheer", CHEER, false).unwrap();
        let gone = crate::bundled::parse(
            "demo",
            "gone",
            &CHEER.replace("\"cheer\"", "\"gone\""),
            false,
        )
        .unwrap();
        let mut catalog = EventCatalog::generic();
        // 事件目录里没有这件事：触发不认
        assert!(crate::triggers::validate_trigger(
            bundled.on.as_ref().unwrap().as_event().unwrap(),
            &catalog
        )
        .is_err());
        catalog
            .add(kotone_core::catalog::CatalogEntry {
                spec: kotone_core::catalog::EventSpec {
                    kind: "demo.finished".into(),
                    label: "跑完了".into(),
                    data: [("rank".to_string(), String::new())].into_iter().collect(),
                    needs: Vec::new(),
                    untrusted: false,
                    external: true,
                    starts_match: false,
                },
                adapter: "demo".into(),
                plugin: Some(("demo".into(), "示例".into())),
                games: vec!["demo".into()],
                // 插件关着：照样认（事不来就不触发）
                off: Some("示例插件关着".into()),
                version: kotone_core::catalog::FIRST_VERSION,
                external: true,
                triggers: true,
            })
            .unwrap();
        crate::triggers::validate_trigger(
            bundled.on.as_ref().unwrap().as_event().unwrap(),
            &catalog,
        )
        .unwrap();
        let bundle = PluginBundle {
            plugin: "demo".into(),
            name: "示例".into(),
            version: "1.0.0".into(),
            blocked: None,
            automations: vec![bundled.clone(), gone],
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");

        // 新用户：装上就是实例，默认开，程序是说明后面那段
        let library = AutomationLibrary::open(path.clone()).unwrap();
        library.set_bundles(vec![bundle.clone()]).unwrap();
        let a = library.get("demo.cheer").unwrap();
        assert_eq!(a.name, "示例跑完了她说一句");
        assert!(a.on.as_ref().unwrap().enabled(), "default_enabled = true");
        assert_eq!(
            a.action.source().trim(),
            "if args.rank == 1 then\n  ask(\"跑完了\")\nend"
        );
        assert!(a.action.uses().asks && !a.action.uses().window);
        validate_args(&a.params, &Map::new()).unwrap();
        // 删就是关：实例删不掉
        assert!(!library.delete("demo.cheer").unwrap());

        // 老用户：以前装的 builtin-demo-cheer 玩家关了、缺省的名次改成 2；builtin-demo-gone 玩家删了
        let mut old = installed(
            "builtin-demo-cheer",
            "示例跑完了她说一句",
            "示例插件的内置自动化",
            vec![param("rank", "第几", "", number(0.0, 10.0), json!(2))],
            "if args.rank == 1 then\n  ask(\"跑完了\")\nend",
        );
        old.on = Some(
            serde_json::from_value(
                json!({"event": ["demo.finished"], "game": "demo", "enabled": false}),
            )
            .unwrap(),
        );
        write_old_library(
            &path,
            vec![old],
            &["builtin-demo-cheer", "builtin-demo-gone"],
        );
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let bundles = [bundle.clone()];
        let context = crate::upgrade::RetireContext {
            bundles: &bundles,
            plugins: &["demo"],
            on_a_hotkey: &|_| false,
        };
        let done = library
            .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
            .unwrap()
            .unwrap();
        assert!(
            done.iter().all(|d| matches!(d.what, Retire::Move(_))),
            "{done:?}"
        );
        assert!(library.get("builtin-demo-cheer").is_none(), "原条目去掉");
        library.set_bundles(vec![bundle.clone()]).unwrap();
        let a = library.get("demo.cheer").unwrap();
        let instance = a.instance.as_ref().unwrap();
        assert!(!instance.enabled, "玩家关了的照关");
        assert_eq!(instance.values["rank"], json!(2), "改过的参数带过去");
        assert_eq!(instance.changed, ["rank"]);
        assert!(
            !library.get("demo.gone").unwrap().instance.unwrap().enabled,
            "删过的记成关着"
        );
        let notes = crate::upgrade::retire_notes(&done, &bundles);
        assert!(
            notes
                .iter()
                .any(|n| n.contains("「示例」插件带的自动化（关着）")),
            "{notes:?}"
        );
        assert!(notes.iter().any(|n| n.contains("你删过的")), "{notes:?}");
        // 只做一次：再来、重开都不动（玩家后来打开的不会被关回去）
        library
            .set_instance("demo.cheer", Some(true), None)
            .unwrap();
        assert!(library
            .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
            .unwrap()
            .is_none());
        let reopened = AutomationLibrary::open(path).unwrap();
        assert!(reopened
            .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
            .unwrap()
            .is_none());
        reopened.set_bundles(vec![bundle.clone()]).unwrap();
        assert!(
            reopened
                .get("demo.cheer")
                .unwrap()
                .instance
                .unwrap()
                .enabled
        );

        // 改过的（程序动过：最后发行的那份里没有这一段）：原样留着当玩家的，插件带的那条记成关着（免得叫她两次），并记一笔
        let mut edited = installed(
            "builtin-demo-cheer",
            "示例跑完了她说一句",
            "示例插件的内置自动化",
            vec![param("rank", "第几", "", number(0.0, 10.0), json!(0))],
            "if args.rank <= 2 then
  ask(\"跑完了\")
end",
        );
        edited.on = Some(
            serde_json::from_value(
                json!({"event": ["demo.finished"], "game": "demo", "enabled": true}),
            )
            .unwrap(),
        );
        let path = dir.path().join("edited.json");
        write_old_library(&path, vec![edited], &["builtin-demo-cheer"]);
        let library = AutomationLibrary::open(path).unwrap();
        let done = library
            .retire_builtins(&|id, before| crate::upgrade::retire_builtin(id, before, &context))
            .unwrap()
            .unwrap();
        assert!(matches!(done[0].what, Retire::KeepBeside(..)), "{done:?}");
        library.set_bundles(vec![bundle.clone()]).unwrap();
        let mine = library.get("builtin-demo-cheer").unwrap();
        assert_eq!(mine.created_by, CreatedBy::User);
        assert!(
            mine.action.source().contains("args.rank <= 2"),
            "改过的程序照留"
        );
        assert!(mine.on.as_ref().unwrap().enabled(), "玩家的那条照开");
        assert!(
            !library.get("demo.cheer").unwrap().instance.unwrap().enabled,
            "插件带的那条先关着"
        );
        let notes = crate::upgrade::retire_notes(&done, &bundles);
        assert!(
            notes
                .iter()
                .any(|n| n.contains("你改过，留成你自己的；「示例」插件带的那条先关着")),
            "{notes:?}"
        );
    }

    /// ADR 045 D4：按源码保守判断用不用游戏窗口、会不会叫她。
    #[test]
    fn the_scanner_finds_window_functions_conservatively() {
        let uses = |source: &str| ProgramUses::of(source);
        for (source, window) in [
            // ADR 060 第 3 期：只用 tool("game.act") 的也算用到游戏窗口；别的工具不算
            (
                "tool('game.act', { observationId = 'x', actions = {} })",
                true,
            ),
            ("tool(\"game.act\", {})", true),
            ("tool('game.state')", false),
            ("say('game.act')", false),
            ("key('Q')", true),
            ("  every(100, function() key_up(args.key) end)", true),
            ("local k = key", true),
            ("local f = _G.key f('Q')", true),
            ("if game_focused() then log('x') end", true),
            ("x = 1 .. key", true),
            ("x = `按 {key}`", true),
            ("x = `{ args.text }` say(x)", false),
            ("say(args.key)", false),
            ("say(t:find('key'))", false),
            (
                "local t = { key = 1, chat = 2 } say(tostring(t.key))",
                false,
            ),
            ("-- key('Q')\nsay('好')", false),
            ("--[[ key('Q')\nclick(0, 0) ]] say('好')", false),
            ("--[==[ key() ]] still comment ]==] danmaku('好')", false),
            ("say(\"key('Q')\") danmaku('chat(\\'x\\')')", false),
            ("local s = [[ key() ]] say(s)", false),
            ("local s = [=[ ]] key() ]=] say(s)", false),
            ("line('买眼') ask('看看')", false),
            ("wait(1.5e3) say('a') wait(0x10)", false),
            ("local keys = 1 local mykey = keys", false),
        ] {
            assert_eq!(uses(source).window, window, "{source}");
        }
        assert!(uses("ask('看看')").asks);
        assert!(uses("local f = ask f('x')").asks);
        assert!(!uses("say('ask')").asks);
        assert!(!uses("args.ask = 1").asks);
        // 说出或显示文字（ADR 046 D5：她运行它的副作用）
        for source in [
            "say('x')",
            "danmaku('x')",
            "line('x')",
            "card{ summary = 'x' }",
            "ask_player('x')",
            "local f = say f('x')",
        ] {
            assert!(uses(source).speaks, "{source}");
        }
        for source in [
            "log('say')",
            "tool('music')",
            "local t = { say = 1 }",
            "key('Q')",
        ] {
            assert!(!uses(source).speaks, "{source}");
        }
        // 调工具不算用到游戏窗口
        assert!(!uses("tool('music', { action = 'play' })").window);
        // 两张表没有重名
        for name in WINDOW_FUNCTIONS {
            assert!(!PLAIN_FUNCTIONS.contains(name), "{name}");
        }
    }

    /// D7：延迟只认声明成数字的 `delay_seconds`。
    #[test]
    fn delay_seconds_delays_any_automation_that_declares_it() {
        let declared = [spec(
            json!({"name": "delay_seconds", "type": "number", "default": 1.5}),
        )];
        assert_eq!(
            delay_ms(&declared, &args(json!({"delay_seconds": 1.5}))),
            1_500
        );
        assert_eq!(delay_ms(&declared, &args(json!({"delay_seconds": 0}))), 0);
        assert_eq!(delay_ms(&[], &args(json!({"delay_seconds": 5}))), 0);
        let text = [spec(json!({"name": "delay_seconds", "type": "text"}))];
        assert_eq!(delay_ms(&text, &args(json!({"delay_seconds": "5"}))), 0);
    }

    /// D9：模板能保存、只填缺省值就能通过入参校验（脚本引擎的测试另外真跑一遍）。
    #[test]
    fn templates_are_valid_drafts() {
        let all = templates();
        let ids: Vec<&str> = all.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "say",
                "push",
                "ask",
                "blank",
                "remind-later",
                "key-repeat",
                "auto-click",
                "hold-key",
                "key-sequence",
                "chat-repeat",
                "text-then-key",
                "color-then-key",
                "onedragon-push"
            ]
        );
        // 一条龙的事件由第三方插件登记（宿主按它的清单并进目录）：这里照预设的写法登记一份
        let mut events = EventCatalog::generic();
        for (name, label) in [
            ("run_finished", "一条龙跑完了"),
            ("run_failed", "一条龙出错了"),
        ] {
            events
                .add(kotone_core::catalog::CatalogEntry {
                    spec: kotone_core::catalog::EventSpec {
                        kind: format!("{ONEDRAGON_PRESET}.{name}"),
                        label: label.into(),
                        data: [("to".to_string(), "现在的状态".to_string())].into(),
                        needs: Vec::new(),
                        untrusted: false,
                        external: true,
                        starts_match: false,
                    },
                    adapter: ONEDRAGON_PRESET.into(),
                    plugin: Some((ONEDRAGON_PRESET.into(), ONEDRAGON_PRESET.into())),
                    games: vec!["zzz".into()],
                    off: None,
                    version: kotone_core::catalog::FIRST_VERSION,
                    external: true,
                    triggers: true,
                })
                .unwrap();
        }
        for t in &all {
            let draft = AutomationDraft {
                id: None,
                name: t.name.clone(),
                description: t.description.clone(),
                params: t.params.clone(),
                action: AutomationBody::Program(ProgramBody {
                    source: t.source.clone(),
                }),
                schedule: None,
                on: t.on.clone().map(Trigger::Event),
            }
            .normalized(&events)
            .unwrap_or_else(|e| panic!("{}: {e}", t.id));
            assert_eq!(t.on.is_some(), t.preset.is_some(), "{}", t.id);
            if let Some(on) = draft.on.as_ref().and_then(Trigger::as_event) {
                assert!(on.enabled, "选了模板就是要它：触发开着");
                let event = Event::new(
                    on.event[1].clone(),
                    kotone_core::catalog::Caller::plugin(ONEDRAGON_PRESET),
                )
                .in_game("zzz")
                .with_data(
                    [
                        ("from".to_string(), json!("running")),
                        ("to".to_string(), json!("failed")),
                    ]
                    .into_iter()
                    .collect(),
                );
                assert!(crate::triggers::trigger_matches(on, &event));
                let args = event_args(&draft.params, &event);
                assert_eq!(args["to"], "failed", "事件的 to 填进参数");
                validate_args(&draft.params, &args).unwrap();
            }
            validate_args(&draft.params, &Map::new()).unwrap_or_else(|e| panic!("{}: {e}", t.id));
            let uses = ProgramUses::of(&t.source);
            // 按键连点类（以前本体装的那七条，ADR 067 第 5 期）用到游戏窗口；别的都不用
            assert_eq!(
                uses.window,
                KEY_TEMPLATES.contains(&t.id.as_str()),
                "{}",
                t.id
            );
            assert_eq!(uses.asks, t.id == "ask", "{}", t.id);
        }
        assert!(!all[0].source.contains('{'), "“说一句”不用 {{参数}} 写法");
    }

    #[test]
    fn event_fields_fill_params_of_the_same_name() {
        let params = [
            spec(json!({"name": "killer_name", "type": "text"})),
            spec(json!({"name": "team", "type": "text"})),
            spec(json!({"name": "other", "type": "text", "default": "x"})),
        ];
        let event: Event = serde_json::from_value(json!({
            "id": "e", "type": "demo.ace", "game": "demo", "time": 1, "source": "x",
            "data": {"killerName": "某人", "team": "enemy", "extra": 1}
        }))
        .unwrap();
        assert_eq!(
            Value::Object(event_args(&params, &event)),
            json!({"killer_name": "某人", "team": "enemy"})
        );
    }

    // ---------- ADR 046：程序里调工具 ----------

    /// D1：会调哪些工具按源码列（名字直接写成字符串）；名字不是直接写的一律报错。
    #[test]
    fn tools_called_lists_the_names_written_out_and_rejects_the_rest() {
        let called = |source: &str| tools_called(source);
        for (source, want) in [
            ("say('好')", vec![]),
            ("tool('music')", vec!["music"]),
            (
                "local r = tool(\"music\", { action = \"play\" }) tool('lol.match') tool('music')",
                vec!["music", "lol.match"],
            ),
            ("tool 'lol.match'", vec!["lol.match"]),
            (
                "local r = _G.tool('My-Plugin.Get_Thing')",
                vec!["My-Plugin.Get_Thing"],
            ),
            ("-- tool(x)\nsay('tool(x)')", vec![]),
            ("--[[ tool(args.name) ]] log(\"tool\")", vec![]),
            (
                "local t = { tool = 1 } say(tostring(t.tool)) x:tool(y)",
                vec![],
            ),
            ("local s = [[ tool(x) ]] say(s)", vec![]),
        ] {
            assert_eq!(called(source).unwrap(), want, "{source}");
        }
        for source in [
            "tool(args.name)",
            "local name = 'music' tool(name)",
            "tool('lol.' .. 'match')",
            "tool(('music'))",
            "tool([[music]])",
            "tool(`music`)",
            "local f = tool f('music')",
            "pcall(tool, 'music')",
            "local x = `{tool(args.n)}`",
            "tool",
            "tool('mu\\115ic')",
            "tool('a b')",
            "tool('')",
        ] {
            assert!(called(source).is_err(), "{source}");
        }
        assert!(called("tool(args.name)")
            .unwrap_err()
            .contains("直接写工具名"));
    }

    /// D1、D2：保存时名字要直接写；自动化自己的工具（运行、改、停自动化）不能调。
    #[test]
    fn saving_rejects_tool_names_not_written_out_and_automation_tools() {
        let with = |source: &str| {
            draft(json!({"name": "x", "action": {"kind": "program", "source": source}}))
                .normalized(&EventCatalog::generic())
        };
        assert!(with("tool('music', { action = 'play' })").is_ok());
        assert!(with("tool(args.tool_name)")
            .unwrap_err()
            .contains("直接写工具名"));
        for tool in [
            "automation.run",
            "automation.save",
            "automation.stop",
            "saved.auto-1",
        ] {
            let err = with(&format!("tool('{tool}', {{ id = 'auto-1' }})")).unwrap_err();
            assert!(err.contains("自动化自己的工具"), "{tool}: {err}");
        }
    }

    fn calls_music() -> AutomationDraft {
        draft(json!({
            "name": "队友都倒了放首歌",
            "params": [{"name": "song", "type": "text", "maxLength": 100, "default": "Legends Never Die"}],
            "action": {"kind": "program", "source": "local r = tool(\"music.player\", { action = \"play\", query = args.song })\nif not r then log(\"没放成\") end\ntool('settings.get')"},
            "on": {"event": ["game.phase_changed"], "game": "demo", "match": {"to": "in_game"}, "cooldownSeconds": 60}
        }))
    }

    fn effects(map: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        map.iter()
            .map(|(tool, effects)| {
                (
                    tool.to_string(),
                    effects.iter().map(|e| e.to_string()).collect(),
                )
            })
            .collect()
    }

    /// D3：确认写不进来（草稿带 `confirmed` 直接拒，只有 `confirm` 能写，还要核对玩家看到的那份程序）；程序一改
    /// 就清掉；只改名字、参数、触发不动它；第三方插件的配置变了按前缀清掉；存盘读回一样。
    #[test]
    fn confirmations_come_only_from_confirm_and_go_when_the_program_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let catalog = EventCatalog::generic();
        // 草稿带 confirmed：说清楚再拒（她、外部 Agent 伪造不进来）
        let mut forged = serde_json::to_value(calls_music()).unwrap();
        forged["confirmed"] = json!({"music.player": ["plays-media"]});
        let err = serde_json::from_value::<AutomationDraft>(forged).unwrap_err();
        assert!(err.to_string().contains("「自动化」页"), "{err}");
        let saved = library
            .save(calls_music(), CreatedBy::Companion, &catalog)
            .unwrap();
        assert!(saved.confirmed.is_empty());
        let source = saved.action.source().to_string();
        // 玩家看到的不是现在这份 → 不认；程序里没有的工具 → 不认
        assert!(library
            .confirm(
                &saved.id,
                "tool('music.player')",
                effects(&[("music.player", &["plays-media"])])
            )
            .unwrap_err()
            .contains("刚被改过"));
        assert!(library
            .confirm(
                &saved.id,
                &source,
                effects(&[("game.act", &["sends-game-input"])])
            )
            .is_err());
        assert!(library
            .confirm(
                "auto-99",
                &source,
                effects(&[("music.player", &["plays-media"])])
            )
            .is_err());
        let confirmed = library
            .confirm(
                &saved.id,
                &format!("  {source}\n"),
                effects(&[("music.player", &["plays-media", "plays-media"])]),
            )
            .unwrap();
        assert_eq!(
            confirmed.confirmed,
            effects(&[("music.player", &["plays-media"])])
        );
        assert_eq!(confirmed.updated_at_ms, saved.updated_at_ms, "确认不是修改");
        // 和以前的合在一起
        let both = library
            .confirm(&saved.id, &source, effects(&[("settings.get", &[])]))
            .unwrap()
            .confirmed;
        assert_eq!(
            both,
            effects(&[("music.player", &["plays-media"]), ("settings.get", &[])])
        );
        // 只改名字、参数缺省值、触发：确认还在
        let mut renamed = calls_music();
        renamed.id = Some(saved.id.clone());
        renamed.name = "最后一个队友倒下放歌".into();
        renamed.params[0].default = Some(json!("晴天"));
        renamed
            .on
            .as_mut()
            .unwrap()
            .as_event_mut()
            .unwrap()
            .cooldown_seconds = 120;
        let kept = library.save(renamed, CreatedBy::User, &catalog).unwrap();
        assert_eq!(kept.confirmed, both);
        // 存盘读回一样；文件里有 confirmed
        drop(library);
        let library = AutomationLibrary::open(path.clone()).unwrap();
        assert_eq!(library.get(&saved.id).unwrap().confirmed, both);
        let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            file["automations"][0]["confirmed"]["music.player"],
            json!(["plays-media"])
        );
        // 第三方插件的配置变了：按前缀清掉
        assert!(!library.forget_confirmations("demo.").unwrap());
        assert!(library.forget_confirmations("settings.").unwrap());
        assert_eq!(
            library.get(&saved.id).unwrap().confirmed,
            effects(&[("music.player", &["plays-media"])])
        );
        // 改了程序（谁改的都算，多一个空格不算）：确认没了
        let mut same = calls_music();
        same.id = Some(saved.id.clone());
        let AutomationBody::Program(program) = &mut same.action;
        program.source = format!("\n{}  ", program.source);
        let still = library.save(same, CreatedBy::Agent, &catalog).unwrap();
        assert!(!still.confirmed.is_empty(), "首尾空白不算改了程序");
        let mut edited = calls_music();
        edited.id = Some(saved.id.clone());
        let AutomationBody::Program(program) = &mut edited.action;
        program.source.push_str("\nsay('好')");
        let cleared = library.save(edited, CreatedBy::User, &catalog).unwrap();
        assert!(cleared.confirmed.is_empty());
        let file: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(
            file["automations"][0].get("confirmed").is_none(),
            "空的不写"
        );
    }

    /// 兼容：rc.13 的定义不认识 `confirmed`、也不拒（它的 `Automation` 没有 `deny_unknown_fields`），读新文件不出错；
    /// 文件版本号还是 1。这里照 rc.13 的样子写一份读法对着查。
    #[test]
    fn rc13_reads_a_file_with_confirmations() {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        #[allow(dead_code)]
        struct Rc13Automation {
            id: String,
            name: String,
            #[serde(default)]
            description: String,
            #[serde(default)]
            params: Vec<ParamSpec>,
            action: AutomationBody,
            created_by: CreatedBy,
            created_at_ms: u64,
            updated_at_ms: u64,
            #[serde(default)]
            schedule: Option<Schedule>,
            #[serde(default)]
            on: Option<EventTrigger>,
        }
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        #[allow(dead_code)]
        struct Rc13File {
            version: u32,
            next_id: u64,
            automations: Vec<Rc13Automation>,
            #[serde(default)]
            builtin: Vec<String>,
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("automations.json");
        let library = AutomationLibrary::open(path.clone()).unwrap();
        let saved = library
            .save(calls_music(), CreatedBy::User, &EventCatalog::generic())
            .unwrap();
        library
            .confirm(
                &saved.id,
                saved.action.source(),
                effects(&[("music.player", &["plays-media"])]),
            )
            .unwrap();
        let file: Rc13File = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(file.version, 1);
        assert_eq!(file.automations[0].action, saved.action);
    }

    /// 一个“示例”游戏的事件目录：`demo.death` 带 team、champion、alliesAlive、meAlive（本体的代码里不写插件登记的事件名，
    /// kotone-core 的 tests/event_boundaries.rs）。
    fn death_catalog() -> EventCatalog {
        let mut catalog = EventCatalog::generic();
        catalog
            .add(kotone_core::catalog::CatalogEntry {
                spec: kotone_core::catalog::EventSpec {
                    kind: "demo.death".into(),
                    label: "有英雄阵亡".into(),
                    data: ["team", "champion", "alliesAlive", "meAlive"]
                        .iter()
                        .map(|f| (f.to_string(), format!("{f} 的说明")))
                        .collect(),
                    needs: Vec::new(),
                    untrusted: false,
                    external: true,
                    starts_match: false,
                },
                adapter: "demo".into(),
                plugin: Some(("demo".into(), "示例".into())),
                games: vec!["demo".into()],
                off: None,
                version: kotone_core::catalog::FIRST_VERSION,
                external: true,
                triggers: true,
            })
            .unwrap();
        catalog
    }

    /// ADR 046 的 2026-11-27 修订：按事件触发、开了一局一次或冷却，程序里又读了事件填的参数——保存时提醒一句（不拦）：
    /// 条件写在程序里，不满足就 return 的那次也算触发。条件都在 `on.match` 里的、没开次数和冷却的、读的参数不是事件字段的、
    /// 参数只在注释和字符串里出现的、字段已经写进 `on.match` 的、触发关着的都不提醒。
    #[test]
    fn a_trigger_that_spends_its_once_per_match_on_a_program_check_gets_a_hint() {
        let catalog = death_catalog();
        let dir = tempfile::tempdir().unwrap();
        let library = AutomationLibrary::open(dir.path().join("automations.json")).unwrap();
        let save = |name: &str, on: Value, params: Value, source: &str| {
            let d = draft(json!({
                "name": name, "params": params, "on": on,
                "action": {"kind": "program", "source": source},
            }));
            library.save(d, CreatedBy::Companion, &catalog).unwrap()
        };
        let allies_alive = json!([{"name": "allies_alive", "type": "number", "default": 0}]);
        let checks =
            "if type(args.allies_alive) == \"number\" and args.allies_alive > 1 then return end\n\
                      tool(\"music\", { action = \"play\", query = \"雨爱\" })";
        // 玩家机器上那一份（摘要）：触发只写了 team，一局一次 + 120 秒冷却，程序里按 args.allies_alive 判断
        let wrong = save(
            "队友都倒了放首歌",
            json!({"event": ["demo.death"], "game": "demo", "match": {"team": "ally"},
                   "oncePerMatch": true, "cooldownSeconds": 120}),
            allies_alive.clone(),
            checks,
        );
        let hints = trigger_hints(&wrong, &catalog);
        assert_eq!(hints.len(), 1, "{hints:?}");
        for text in [
            "开了一局一次和冷却（120 秒）",
            "args.allies_alive（alliesAlive）",
            "那一次也算触发",
            "写进 on.match",
            "只是拿来说话的不用改",
        ] {
            assert!(hints[0].contains(text), "{text}：{}", hints[0]);
        }
        // 正确的写法：条件都在 on.match 里，程序只管放歌
        let right = save(
            "队友都倒了放首歌（改）",
            json!({"event": ["demo.death"], "game": "demo",
                   "match": {"team": "ally", "alliesAlive": 1, "meAlive": true}, "oncePerMatch": true}),
            json!([]),
            "tool(\"music\", { action = \"play\", query = \"雨爱\" })",
        );
        assert!(trigger_hints(&right, &catalog).is_empty());
        // 没开一局一次也没冷却：每件都会再触发，不提醒；只开冷却的提醒
        let on = |extra: Value| {
            let mut on = json!({"event": ["demo.death"], "match": {"team": "ally"}});
            on.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            on
        };
        let plain = save("不限次数", on(json!({})), allies_alive.clone(), checks);
        assert!(trigger_hints(&plain, &catalog).is_empty());
        let cooled = save(
            "只有冷却",
            on(json!({"cooldownSeconds": 60})),
            allies_alive.clone(),
            checks,
        );
        let hints = trigger_hints(&cooled, &catalog);
        assert!(
            hints.len() == 1
                && hints[0].contains("开了冷却（60 秒）")
                && !hints[0].contains("一局一次"),
            "{hints:?}"
        );
        // 读的参数不是事件的字段（玩家自己填的歌名）：不提醒
        let song = save(
            "放我选的歌",
            on(json!({"oncePerMatch": true})),
            json!([{"name": "song", "type": "text", "default": "雨爱"}]),
            "tool(\"music\", { action = \"play\", query = args.song })",
        );
        assert!(trigger_hints(&song, &catalog).is_empty());
        // 声明了事件的参数，但只在注释、字符串、别的表的字段里出现：不提醒
        let unread = save(
            "没读",
            on(json!({"oncePerMatch": true})),
            allies_alive.clone(),
            "-- args.allies_alive\nlocal t = { args = {} }\nsay(\"args.allies_alive\" .. tostring(t.args.allies_alive))",
        );
        assert!(trigger_hints(&unread, &catalog).is_empty());
        // 字段已经写进 on.match 的不算；另一个没写的照样提醒（参数名和字段同名时不写括号）；前缀 demo.* 也认
        let partly = save(
            "一半写进 match",
            json!({"event": ["demo.*"], "match": {"alliesAlive": 1}, "oncePerMatch": true}),
            json!([{"name": "allies_alive", "type": "number", "default": 0},
                   {"name": "team", "type": "text", "default": ""}]),
            "if args.team ~= \"ally\" or args.allies_alive ~= 1 then return end\nsay(\"只剩你了\")",
        );
        let hints = trigger_hints(&partly, &catalog);
        assert!(
            hints.len() == 1
                && hints[0].contains("args.team：")
                && !hints[0].contains("allies_alive"),
            "{hints:?}"
        );
        // 触发关着：不提醒
        let off = save(
            "关着",
            on(json!({"oncePerMatch": true, "enabled": false})),
            allies_alive,
            checks,
        );
        assert!(trigger_hints(&off, &catalog).is_empty());
    }

    /// ADR 075 第 3 期：程序里的 `state(…)` 就是调 `state.get`（权限、确认照它算）；字段、方法、字符串里的不算。
    /// 条件里调了什么全局函数（`on.when` 保存时查）：字段、方法、关键字、自己定义的不算。
    #[test]
    fn state_calls_count_as_state_get_and_called_globals_skip_fields() {
        assert_eq!(
            tools_called("if state(\"farm.me.alive\") then say(\"x\") end").unwrap(),
            vec!["state.get"]
        );
        assert_eq!(
            tools_called("local s = state; tool(\"music\", {}); s'farm'").unwrap(),
            vec!["state.get", "music"]
        );
        for source in [
            "local t = {}; t.state = 1",
            "args.state = nil",
            "x:state()",
            "say(\"state(farm)\")",
        ] {
            assert!(tools_called(source).unwrap().is_empty(), "{source}");
        }
        // 保守：自己定义了叫 state 的变量也算（和 tool 一样，宁可多算；state.get 只读）
        assert_eq!(
            tools_called("local state = 1; say(tostring(state))").unwrap(),
            vec!["state.get"]
        );
        assert!(ProgramUses::of("state(\"kotone.playing\")") == ProgramUses::default());
        assert_eq!(
            called_globals("say(x) or math.max(1, 2) or me:lower() or not (a) or f\"s\" or g{1}"),
            vec!["say", "f", "g"]
        );
        assert_eq!(
            called_globals("(function(p) local function h(q) return q end return h(p) end)(1)"),
            Vec::<&str>::new()
        );
    }
}

#[cfg(test)]
mod bundled_tests;
#[cfg(test)]
mod output_tests;
