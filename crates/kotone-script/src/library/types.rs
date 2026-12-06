//! 自动化库的核心数据结构、草稿解析与旧写法兼容转换。

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use kotone_core::assistant::validate_content;
use kotone_core::output::DeliveryKind;

use crate::bundled::{ForkedFrom, Instance, InstanceView};
use crate::runs::{reminder_source, SpeakAction};
use crate::triggers::Trigger;

use super::analyze::ProgramUses;
use super::params::is_identifier;

pub const MAX_AUTOMATIONS: usize = 200;
pub const MAX_PARAMS: usize = 16;
pub(super) const MAX_DESCRIPTION_CHARS: usize = 200;
pub(super) const MAX_LABEL_CHARS: usize = 40;
pub(super) const MAX_TEXT_PARAM_CHARS: u32 = 200;
pub(super) const MAX_CHOICES: usize = 16;
pub(super) const STORE_VERSION: u32 = 1;
/// 旧写法“让她做”那句话最多多少字（和脚本引擎里 `ask()` 的上限一样）。
const MAX_PROMPT_CHARS: usize = 500;

/// 自动化自己的工具（运行、改、停自动化，`saved.<id>` 也是运行自动化）：程序里不能调（ADR 046 D2）。名字的规矩是能力目录的，
/// 留在地基（[`kotone_core::catalog::capability::program_refusal`] 也用它）。
pub use kotone_core::catalog::capability::is_automation_tool;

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

/// 表示“几秒后再开始”的参数名（ADR 045 D7：任何自动化声明了这个数字参数都生效，见 [`super::delay_ms`]）。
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
    /// （[`super::AutomationLibrary::confirm`]）；提交的草稿带它直接拒；程序一改就清掉（谁改的都算），只改名字、参数、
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
    /// 插件自带自动化的实例（ADR 067 第 2 期）：库按插件现在的文件现算出来的（[`super::AutomationLibrary::list`] / [`super::AutomationLibrary::get`]），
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
pub(super) struct StoredAutomation {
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
    pub(super) fn upgrade(self) -> (Automation, bool) {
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

/// [`super::AutomationLibrary::rename_events`] 改了什么：按新名字改写了的（自动化的名字，[(旧名字, 新名字)]）、写着不会再发生的事件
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

/// 升级时的一次搬迁（[`super::AutomationLibrary::migrate`]）：哪一次、改名对照表、不会再发生的、写着通配会多匹配到新事件的。
pub struct Migration<'a> {
    pub id: &'a str,
    pub renames: &'a [(&'a str, &'a str)],
    pub gone: &'a dyn Fn(&str) -> bool,
    pub widened: &'a dyn Fn(&str) -> bool,
}

/// [`super::AutomationLibrary::scan_once`] 的结果：说了话的那几条（自动化的名字，说的几项）。
pub type Scanned = Vec<(String, Vec<String>)>;

/// [`super::AutomationLibrary::adopt_upgraded`] 的结果：（收了的 id，跳过的 (id, 原因)）。
pub type Adopted = (Vec<String>, Vec<(String, String)>);

/// 以前装进玩家库里的一条本体 / 内置插件自带的自动化，升级时怎么办（[`super::AutomationLibrary::retire_builtins`]，ADR 067 第 5 期）。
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

/// [`super::AutomationLibrary::retire_builtins`] 处理过的一条：id、原来的样子（玩家删过的是 None）、怎么办的。
#[derive(Debug, Clone, PartialEq)]
pub struct Retired {
    pub id: String,
    pub before: Option<Automation>,
    pub what: Retire,
}
