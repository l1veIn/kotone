//! 内置 Agent 怎么问（ADR 014 §5，参照 Claude Code / Codex / dsh）。
//!
//! 能不能做只有一处判断：地基的权限表（`kotone_core::permissions`，ADR 059）——每个工具一条规则、整体模式、按副作用推的
//! 默认规则、按游戏 / 按网站的规则都在那里。这里只留伙伴这边的事：
//! - 怎么问（[`Asker`]、[`PermissionRequest`]、[`Answer`]）；
//! - 用户在询问时选“本段对话都允许”，同一段对话里不再问（[`Grants`]，AI 写的程序按源码区分）；
//! - 把她的工具条目（[`ToolEntry`]）交给权限表的那几个小函数（[`request`]、[`Decide`]、[`hotkey_standing`]、
//!   [`program_standing`]、[`program_callable`]）。
//!
//! 玩家设下的热键（ADR 040 D9）和自动化程序里的 `tool()`（ADR 046 D3）照同一张表：要问的在设下的时候确认一次，跑的时候不问。
//! 外部 Agent 这一期还不经这张表（ADR 059 第 2 期接上）。

use std::borrow::Cow;
use std::collections::HashSet;
use std::future::Future;
use std::sync::Mutex;

use kotone_core::cancel::CancellationToken;
use kotone_core::catalog::{Author, Caller};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::catalog::{Source, ToolEntry};

/// 权限表的类型和判断在 kotone-core（ADR 059），这里转一下手。
pub use kotone_core::permissions::{
    asks_by_default, Decision, Mode, Policy, Request, Rule, Scope, ScopedTable, Standing, Table,
    CONFIRMED_TOOL_EFFECT,
};

/// 程序里的 `tool()` 这一期算谁（ADR 059 第 1 期自动化那一行不分作者，照现在借她那一行；ADR 063 / 067 分作者时换成真正的调用方）。
const AN_AUTOMATION: &str = "program";

/// 她的一个工具条目这一次调用要判断的东西（AI 新写的程序：工具服务的 `automation.run` 带 `source`；`config.set` /
/// `config.revert` 改到插件的设置、自动化的参数时顺带照 `automation.set_params` 判，ADR 073 第 3 期）。
pub fn request<'a>(entry: &'a ToolEntry, arguments: &'a Value) -> Request<'a> {
    Request::new(&entry.name, &entry.side_effects)
        .with_new_program(new_program(entry, arguments))
        .with_bindable(entry.bindable())
        .with_not_for_programs(entry.not_for_programs)
        .with_untrusted(entry.untrusted)
        .with_also(also(entry, arguments))
}

/// 工具服务的 `config.set` / `config.revert` 顺带要判的（[`kotone_core::config::ops::also_for`]）。
fn also(entry: &ToolEntry, arguments: &Value) -> Option<Request<'static>> {
    if entry.source != Source::Service {
        return None;
    }
    kotone_core::config::ops::also_for(&entry.name, arguments)
}

/// 权限表，或者只有她那一行（测试、只判不带范围的）。
pub trait Rows {
    fn rows(&self) -> Cow<'_, Table>;
}

impl Rows for Table {
    fn rows(&self) -> Cow<'_, Table> {
        Cow::Borrowed(self)
    }
}

impl Rows for Policy {
    fn rows(&self) -> Cow<'_, Table> {
        Cow::Owned(Table::with_companion(self.clone()))
    }
}

/// 由副作用与名字推出的默认规则（权限表里伙伴那一行的默认，`kotone_core::permissions::default_decision`）。
pub fn default_decision(entry: &ToolEntry, arguments: &Value) -> Decision {
    kotone_core::permissions::default_decision(&request(entry, arguments))
}

/// 她（前台）照权限表判这一次调用（不带范围；带范围的在 `port` 里经宿主取表）。
pub trait Decide {
    fn decide(&self, entry: &ToolEntry, arguments: &Value) -> Decision;
    fn decide_with(&self, entry: &ToolEntry, arguments: &Value, grants: &Grants) -> Decision;
}

impl<T: Rows> Decide for T {
    /// 这次调用该怎么处理（不含“本段对话都允许”的记录，见 [`Self::decide_with`]）。
    fn decide(&self, entry: &ToolEntry, arguments: &Value) -> Decision {
        self.rows()
            .decide(&Caller::companion(), &request(entry, arguments))
    }

    /// 考虑本段对话里已经给过的授权。
    fn decide_with(&self, entry: &ToolEntry, arguments: &Value, grants: &Grants) -> Decision {
        granted(self.decide(entry, arguments), grants, entry, arguments)
    }
}

/// 要问的、这段对话里已经“都允许”过的，不再问。
pub(crate) fn granted(
    decision: Decision,
    grants: &Grants,
    entry: &ToolEntry,
    arguments: &Value,
) -> Decision {
    match decision {
        Decision::Ask { .. } if grants.has(&grant_key(entry, arguments)) => Decision::Allow,
        other => other,
    }
}

/// 玩家设下的热键调这个工具（ADR 040 D9，照浏览器扩展装的时候问权限、按快捷键时不问）：照权限表（`Table::standing`）——
/// 允许 → 跑；禁止 → 不能跑；要问 → 绑的时候问过一次（`confirmed` 是当时这个工具的副作用）就跑，工具后来多了没确认过的
/// 副作用要重新确认。参数变了要重新确认由存法保证（改了参数，确认就被抹掉，`kotone_core::hotkey_custom`）。
pub fn hotkey_standing(
    rows: &impl Rows,
    entry: &ToolEntry,
    arguments: &Value,
    confirmed: Option<&[&str]>,
) -> Standing {
    rows.rows()
        .standing(&Caller::hotkey(), &request(entry, arguments), confirmed)
}

/// 程序里能不能调这个工具（ADR 046 D2，`kotone_core::permissions::program_callable`）。
pub fn program_callable(entry: &ToolEntry) -> Result<(), String> {
    kotone_core::permissions::program_callable(&request(entry, &Value::Null))
}

/// 程序里这一次 `tool()` 能不能调（ADR 046 D3，`Table::program_standing`）：保存的自动化确认过（`confirmed`）才调要问的；
/// 临时程序（`saved = false`）要问的就是不能调，先存起来让玩家确认。宿主在安排时和每次 `tool()` 时都判一次（规则可能刚改过）；
/// 插件、数据开关关着由宿主先查。
pub fn program_standing(
    rows: &impl Rows,
    entry: &ToolEntry,
    confirmed: Option<&[&str]>,
    saved: bool,
) -> Standing {
    let caller = Caller::automation(AN_AUTOMATION, Author::Player);
    rows.rows().program_standing(
        &caller,
        &request(entry, &Value::Object(Default::default())),
        confirmed,
        saved,
    )
}

/// 一段对话里“本段对话都允许”的记录。
#[derive(Default)]
pub struct Grants {
    keys: Mutex<HashSet<String>>,
}

impl Grants {
    fn has(&self, key: &str) -> bool {
        self.keys.lock().unwrap().contains(key)
    }

    fn add(&self, key: String) {
        self.keys.lock().unwrap().insert(key);
    }
}

/// 授权键：AI 新写的程序（`automation.run` 带 `source`）按源码区分；顺带要照另一样判的（`config.set` 改插件的设置、自动化的
/// 参数，[`also`]）和只改地基的分开记（“这段对话都允许改设置”不连带插件和自动化的）。
fn grant_key(entry: &ToolEntry, arguments: &Value) -> String {
    match new_program(entry, arguments) {
        Some(source) => {
            let digest = Sha256::digest(source.as_bytes());
            let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
            format!("{}#{hex}", entry.name)
        }
        None => match also(entry, arguments) {
            Some(also) => format!("{}+{}", entry.name, also.name),
            None => entry.name.clone(),
        },
    }
}

fn new_program<'a>(entry: &ToolEntry, arguments: &'a Value) -> Option<&'a str> {
    if entry.name == "automation.run" && entry.source == Source::Service {
        arguments.get("source").and_then(Value::as_str)
    } else {
        None
    }
}

/// 一次询问（界面给按钮；游戏内用语音 / 弹幕问或留到窗口里确认）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionRequest {
    /// 对应的工具调用 id（界面把按钮放在那张工具卡片上）。
    pub call_id: String,
    pub tool: String,
    /// 一句话说明要做什么。
    pub title: String,
    pub reason: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Answer {
    AllowOnce,
    /// 本段对话里同一个工具（AI 写的程序：同一段源码）不再询问。
    AllowForConversation,
    Deny,
}

/// 询问用户的端口。取消时应尽快返回（返回值会被忽略）。
pub trait Asker: Send + Sync {
    fn ask(
        &self,
        request: PermissionRequest,
        cancel: &CancellationToken,
    ) -> impl Future<Output = Answer> + Send;
}

/// 记录“本段对话都允许”。
pub(crate) fn remember(grants: &Grants, entry: &ToolEntry, arguments: &Value) {
    grants.add(grant_key(entry, arguments));
}

/// 询问里给用户看的一句话。
pub(crate) fn title(entry: &ToolEntry) -> String {
    let first = entry
        .description
        .split(['。', '.', '\n'])
        .next()
        .unwrap_or("")
        .trim();
    if first.is_empty() {
        entry.name.clone()
    } else {
        format!(
            "{}（{}）",
            first.chars().take(80).collect::<String>(),
            entry.name
        )
    }
}
