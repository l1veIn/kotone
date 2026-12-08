//! 插件带的自动化能用什么（ADR 067 第 3 期：两档、输出以外的工具、叫伙伴每天的上限），外壳这一半。
//!
//! **规矩只有一份**，在权限表（`kotone_core::permissions`，“插件带的自动化”每个插件一行 [`PluginAutomations`]）；这里管：
//!
//! - **运行时的检查**：插件带的自动化每次说一句、弹幕、卡片、问玩家、画标注、发到游戏聊天、说到游戏语音里、叫她，先照这一刻
//!   的表判一次（[`gate_now`]，玩家刚改过也算数）；被拒的在程序里是一个明确的错（第二档没打开：`PERMISSION_DENIED`）。
//!   `ask()` 另过每天的上限（[`ask_gate`]：`LIMIT_REACHED`），每局 3 次照旧，两个都要满足。别的作者的自动化不走这里（照旧）。
//! - **“这个插件能做什么”**（[`view`]）：插件页的弹窗和「设置 → 权限」那一行用**同一份**数据画（内容一致）：带几条自动化、会用到
//!   哪些输出（第一档 / 第二档每一样开没开、默认是什么）、叫她每天最多几次和今天叫了几次、要确认的工具、带的技能、会连的网站。
//! - **玩家改**（[`plugin_automation_grant_set`]）：点“好”、打开 / 关第二档的一样、调上限、确认 / 撤销一个工具。只有界面的命令能改
//!   （不在设置里，`settings.update` 碰不到，ADR 059）。
//!
//! **页面上点的（`Caller::Player`，ADR 066）**：插件页面里点了、跑这个插件自带的一条自动化（[`page_run`]，页面调
//! `kotone.automation.run`）——这一次记成玩家发起的，但**两档和每天的上限照插件那一行算**（最保守，待玩家定）：页面里的点击
//! Kotone 核实不了（iframe 里的点击外面看不到），不能让页面借“玩家点的”多花钱或者打开第二档。热键、别的触发也一样照算。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use kotone_core::catalog::{Author, Caller};
use kotone_core::permissions::{
    self, Decision, PluginAutomations, Request, Table, DEFAULT_ASKS_PER_DAY, LIMIT_REACHED,
    PERMISSION_DENIED, PROGRAM_INPUT,
};
use kotone_script::daily_asks::{DailyAsks, Take};
use kotone_script::library::{self, Automation};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

/// `ask()` 额度卡更新事件。
pub const ASK_QUOTA_UPDATED_EVENT: &str = "kotone://ask-quota-updated";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskQuotaLimitKind {
    Daily,
    PerMatch,
    PerHour,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskQuotaStatus {
    Pending,
    AllowedOnce,
    LiftedToday,
    Kept,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskQuotaRequest {
    pub id: String,
    pub automation_id: String,
    pub automation_name: String,
    pub plugin_id: Option<String>,
    pub plugin_name: Option<String>,
    pub limit_kind: AskQuotaLimitKind,
    pub reason: String,
    pub prompt_preview: String,
    #[serde(skip_serializing)]
    pub text: String,
    #[serde(skip_serializing)]
    pub caller: Caller,
    #[serde(skip_serializing)]
    pub event: Option<kotone_core::bus::Event>,
    #[serde(skip_serializing)]
    pub for_player: bool,
    pub created_at_ms: u64,
    pub status: AskQuotaStatus,
}

#[derive(Debug, Clone)]
pub(crate) struct BlockedAsk {
    pub automation_id: String,
    pub automation_name: String,
    pub plugin_id: Option<String>,
    pub plugin_name: Option<String>,
    pub limit_kind: AskQuotaLimitKind,
    pub reason: String,
    pub text: String,
    pub caller: Caller,
    pub event: Option<kotone_core::bus::Event>,
    pub for_player: bool,
    pub created_at_ms: u64,
}

#[derive(Debug, Default)]
pub(crate) struct AskQuotaState {
    pub lifted_today: HashMap<String, String>,
    pub pending: Vec<AskQuotaRequest>,
    next_seq: u64,
}

fn prompt_preview(text: &str) -> String {
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = compact.chars();
    let preview: String = chars.by_ref().take(100).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

impl AskQuotaState {
    pub(crate) fn is_lifted(
        &self,
        plugin_id: Option<&str>,
        automation_id: Option<&str>,
        today: &str,
    ) -> bool {
        plugin_id
            .filter(|id| !id.is_empty())
            .is_some_and(|id| self.lifted_today.get(id).is_some_and(|d| d == today))
            || automation_id
                .filter(|id| !id.is_empty())
                .is_some_and(|id| self.lifted_today.get(id).is_some_and(|d| d == today))
    }

    pub(crate) fn record_blocked(&mut self, blocked: BlockedAsk) -> AskQuotaRequest {
        let preview = prompt_preview(&blocked.text);
        if let Some(existing) = self.pending.iter_mut().find(|r| {
            r.status == AskQuotaStatus::Pending
                && r.automation_id == blocked.automation_id
                && r.plugin_id == blocked.plugin_id
        }) {
            existing.automation_name = blocked.automation_name;
            existing.plugin_name = blocked.plugin_name;
            existing.limit_kind = blocked.limit_kind;
            existing.reason = blocked.reason;
            existing.prompt_preview = preview;
            existing.text = blocked.text;
            existing.caller = blocked.caller;
            existing.event = blocked.event;
            existing.for_player = blocked.for_player;
            existing.created_at_ms = blocked.created_at_ms;
            return existing.clone();
        }
        self.next_seq += 1;
        let req = AskQuotaRequest {
            id: format!("ask-quota-{}", self.next_seq),
            automation_id: blocked.automation_id,
            automation_name: blocked.automation_name,
            plugin_id: blocked.plugin_id,
            plugin_name: blocked.plugin_name,
            limit_kind: blocked.limit_kind,
            reason: blocked.reason,
            prompt_preview: preview,
            text: blocked.text,
            caller: blocked.caller,
            event: blocked.event,
            for_player: blocked.for_player,
            created_at_ms: blocked.created_at_ms,
            status: AskQuotaStatus::Pending,
        };
        self.pending.push(req.clone());
        while self.pending.len() > 30 {
            if let Some(idx) = self
                .pending
                .iter()
                .position(|r| r.status != AskQuotaStatus::Pending)
            {
                self.pending.remove(idx);
            } else {
                self.pending.remove(0);
            }
        }
        req
    }

    pub(crate) fn list(&self) -> Vec<AskQuotaRequest> {
        self.pending.clone()
    }

    pub(crate) fn decide(
        &mut self,
        id: &str,
        decision: &str,
        today: &str,
    ) -> Result<Option<AskQuotaRequest>, String> {
        let Some(req) = self.pending.iter_mut().find(|r| r.id == id) else {
            return Err(format!("找不到这条额度请求：{id}"));
        };
        if req.status != AskQuotaStatus::Pending {
            return Err("这条额度请求已经处理过了".into());
        }
        match decision {
            "allow_once" => {
                req.status = AskQuotaStatus::AllowedOnce;
                Ok(Some(req.clone()))
            }
            "lift_today" => {
                req.status = AskQuotaStatus::LiftedToday;
                let key = req
                    .plugin_id
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| req.automation_id.clone());
                let out = req.clone();
                if !key.is_empty() {
                    self.lifted_today.retain(|_, d| d == today);
                    self.lifted_today.insert(key, today.to_string());
                }
                Ok(Some(out))
            }
            "keep" => {
                req.status = AskQuotaStatus::Kept;
                Ok(None)
            }
            _ => Err(format!("不支持的决定：{decision}")),
        }
    }
}

fn ask_quota_state() -> &'static Mutex<AskQuotaState> {
    static STATE: OnceLock<Mutex<AskQuotaState>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

pub(crate) fn is_lifted_today(
    plugin_id: Option<&str>,
    automation_id: Option<&str>,
    today: &str,
) -> bool {
    ask_quota_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_lifted(plugin_id, automation_id, today)
}

pub(crate) fn record_blocked_ask(app: &AppHandle, blocked: BlockedAsk) {
    let list = {
        let mut state = ask_quota_state().lock().unwrap_or_else(|e| e.into_inner());
        state.record_blocked(blocked);
        state.list()
    };
    let _ = app.emit(ASK_QUOTA_UPDATED_EVENT, &list);
}

#[tauri::command]
pub fn automation_ask_quota_list() -> Vec<AskQuotaRequest> {
    ask_quota_state()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .list()
}

#[tauri::command]
pub fn automation_ask_quota_decide(
    app: AppHandle,
    id: String,
    decision: String,
) -> Result<Vec<AskQuotaRequest>, String> {
    let today = kotone_script::daily_asks::today();
    let (dispatch, list) = {
        let mut state = ask_quota_state().lock().unwrap_or_else(|e| e.into_inner());
        let dispatch = state.decide(&id, &decision, &today)?;
        let list = state.list();
        (dispatch, list)
    };
    let _ = app.emit(ASK_QUOTA_UPDATED_EVENT, &list);
    if let Some(req) = dispatch {
        if let Some(plugin) = &req.plugin_id {
            let _ = kotone_script::daily_asks::current().take(plugin, u32::MAX, &today);
            let _ = app.emit("kotone://automations-updated", ());
        }
        let app_for_ask = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) = crate::companion::agent::ask_from_automation(
                &app_for_ask,
                &req.caller,
                &req.automation_name,
                &req.text,
                req.event.as_ref(),
                req.for_player,
                || false,
            )
            .await
            {
                kotone_core::log::log(&format!(
                    "automation {}: 放行 ask() 失败（{err}）",
                    req.automation_id
                ));
            }
        });
    }
    Ok(list)
}

/// 页面跑本插件自带的一条自动化时调的“工具”名（`kotone.` 开头是保留的，插件起不了这个名字）。
pub const PAGE_RUN: &str = "kotone.automation.run";

/// 这段程序是哪个插件带的（不是插件带的是 None）。
pub(crate) fn plugin_of(caller: &Caller) -> Option<&str> {
    match caller {
        Caller::Automation {
            author: Author::Plugin { id },
            ..
        } => Some(id.as_str()),
        _ => None,
    }
}

/// 这段程序是 Kotone 自带插件带的自动化（[`kotone_own_in`]，查的是现在的插件宿主）。
pub(crate) fn kotone_own(caller: &Caller) -> bool {
    kotone_own_in(crate::plugins::host::host(), caller)
}

/// 这段程序是 Kotone 自带插件带的自动化：插件带的、插件宿主里这个插件跑在 Kotone 进程里（transport 是 `in_process`）。
/// 不写插件名；宿主不在、第三方插件、不是插件带的都是 false。
pub(crate) fn kotone_own_in(
    host: Option<&kotone_plugin::host::PluginHost>,
    caller: &Caller,
) -> bool {
    plugin_of(caller).is_some_and(|id| host.is_some_and(|h| h.transport(id) == Some("in_process")))
}

/// 这段程序是哪个内置插件带的、那个插件热键自动化里的 `chat()` 算不算“玩家自己的语音输入”（[`super::program::players_voice`]
/// 还要 [`kotone_own`] 和热键触发）：只认内置插件表登记的（`plugins::host::builtin::PLAYERS_VOICE`，ADR 070 第 2 期的语音输入）。
/// 第 4 步 8d-2b 英雄联盟搬上插件桥、也成了进程内的：它的一键喊话照旧“替你发”（绑前台的游戏窗口、要这个游戏允许自动化输入），
/// 不因为进了宿主变成玩家自己的语音输入（待玩家定）。
pub(crate) fn speaks_as_player(caller: &Caller) -> bool {
    plugin_of(caller).is_some_and(|id| crate::plugins::host::builtin::PLAYERS_VOICE.contains(&id))
}

/// 插件的名字（权限表那一行记的；没有就是 id）。
pub(crate) fn plugin_name(plugin: &str) -> String {
    permissions::store::table()
        .plugin_automations
        .get(plugin)
        .map(|row| row.name.trim().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| plugin.to_string())
}

/// 这个插件带的自动化第一档能不能用（内置、或者玩家在弹窗里点过“好”）。第三方插件的“问玩家”（elicitation）也照它。
pub(crate) fn first_tier_on(plugin: &str) -> bool {
    permissions::store::table()
        .plugin_automations
        .get(plugin)
        .is_some_and(PluginAutomations::first_tier_on)
}

/// 照这张表判插件带的自动化能不能用这个输出（ADR 067 两档）。不是插件带的自动化：不管（照旧）。
pub(crate) fn gate(table: &Table, caller: &Caller, output: &str) -> Result<(), String> {
    if plugin_of(caller).is_none() {
        return Ok(());
    }
    match table.decide(caller, &Request::named(output, &[])) {
        Decision::Deny { reason } => Err(if reason.starts_with(PERMISSION_DENIED) {
            reason
        } else {
            format!("{PERMISSION_DENIED}：{reason}")
        }),
        _ => Ok(()),
    }
}

/// [`gate`]，照这一刻存着的表（玩家刚改过也算数）。
pub(crate) fn gate_now(caller: &Caller, output: &str) -> Result<(), String> {
    if plugin_of(caller).is_none() {
        return Ok(());
    }
    gate(&permissions::store::table(), caller, output)
}

/// 发起方那几行对第二档输出的判断（收尾小修 11e，玩家 2026-12-05 定的 #3，锚点原则 7）：伙伴或外部 Agent 用 `automation.run`
/// 跑的这一次（[`kotone_script::runs::ProgramAction::initiators`]），发到游戏聊天、说到游戏语音里、叫伙伴除了照作者那一行
/// （[`gate`]），还照发起方那一行判，取严（禁止 > 先问 > 允许）。第一档输出、别的工具不管（`Ok`）。
///
/// - 照它直接调这个输出时的样子判：能力目录里这个输出的副作用、影响分级（`game_chat.send` 是 `input`、对外；`game_voice.say`
///   是 `speaks-to-teammates`）——她把它设成禁止、只读模式、外部 Agent 没设成完全信任的，和直接调一样；
/// - 那一行要“先问”的：程序跑到一半没法照直接调那样问（她的问法在她的会话里、外部 Agent 的在工具服务的连接上），选最保守的——
///   不做，说要在「设置 → 权限」允许；
/// - 叫伙伴（`ask`）由她发起的：叫的就是她自己，她那一行没有“叫她”这一格，只认玩家按名字设的规则（外部 Agent 发起的照影响
///   分级“对外”，没设成完全信任的不叫）。
///
/// 拒了的原因以 [`PERMISSION_DENIED`] 开头。跑的时候拒的（这里）后面是给玩家听、看的一句（第二批审查后：一键喊话把
/// `raise = false` 回执里的原因念出来，执行记录里也是它）：“权限里没允许她发到游戏聊天（她运行的自动化也照这一条），可以在「设置 → 权限」她那一节的「按工具单独设置」里改”（[`spoken_refusal`]），不说
/// “发起方”、不说“请玩家”；回执里代号另放（`code`）。安排前交回给她、外部 Agent 的（[`initiators_allow`]）照旧写明是发起方的权限。
pub(crate) fn initiator_gate(
    table: &Table,
    initiators: &[Caller],
    output: &str,
) -> Result<(), String> {
    initiator_refusal(table, initiators, output, None)
}

/// 发起方那一行拒的原因里都有这一句（`host_tools` 认它，照 PERMISSION_DENIED 交回）。
pub(crate) const INITIATOR_REFUSED: &str = "是发起方的权限，不是这条自动化坏了";

/// [`initiator_gate`]；`you` 是这次直接调 `automation.run` 的那一个：原因只交回给它（安排前先查，[`initiators_allow`]），说“你那一行”。
fn initiator_refusal(
    table: &Table,
    initiators: &[Caller],
    output: &str,
    you: Option<&Caller>,
) -> Result<(), String> {
    if initiators.is_empty() || !permissions::SECOND_TIER_OUTPUTS.contains(&output) {
        return Ok(());
    }
    let capability = crate::foundation::catalog::catalog().get(output);
    let (req_name, effects, effect) = if let Some(cap) = capability {
        (
            output,
            cap.side_effects
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            Some(cap.effect),
        )
    } else if output == permissions::OUTPUT_GAME_VOICE {
        (
            kotone_plugin_game_voice::TOOL_SAY,
            vec!["speaks-to-teammates"],
            Some(kotone_core::catalog::Effect::External),
        )
    } else {
        (output, Vec::new(), None)
    };
    let mut worst: Option<(u8, String)> = None;
    for who in initiators {
        let hers = matches!(who, Caller::Companion { .. });
        let effects: Vec<&str> = if hers && output == kotone_core::catalog::output::ASK {
            Vec::new()
        } else {
            effects.clone()
        };
        let mut request = Request::named(req_name, &effects);
        if let Some(eff) = effect.filter(|_| !effects.is_empty()) {
            request = request.with_effect(eff);
        }
        let what = permissions::second_tier_label(output);
        let decision = table.decide(who, &request);
        if matches!(decision, Decision::Allow) {
            continue;
        }
        // 跑的时候（`you` 没有）：给玩家听、看的一句
        if you.is_none() {
            let denied = matches!(decision, Decision::Deny { .. });
            let refused = (
                if denied { 2 } else { 1 },
                format!(
                    "{PERMISSION_DENIED}：{}",
                    spoken_refusal(who, output, what, &decision)
                ),
            );
            if worst.as_ref().map_or(true, |(rank, _)| refused.0 > *rank) {
                worst = Some(refused);
            }
            continue;
        }
        let row = if you == Some(who) {
            "你".to_string()
        } else {
            format!("发起这次运行的{}", initiator_row(who))
        };
        let refused = match decision {
            Decision::Allow => continue,
            Decision::Deny { reason } => (
                2,
                format!(
                    "{PERMISSION_DENIED}：{row}那一行不允许“{what}”（{reason}）。{INITIATOR_REFUSED}；要做就请玩家在「设置 → 权限」里改"
                ),
            ),
            Decision::Ask { reason } => (
                1,
                format!(
                    "{PERMISSION_DENIED}：{row}那一行“{what}”要先问玩家（{reason}），自动化跑到一半没法问，这次不做。{INITIATOR_REFUSED}；要在「设置 → 权限」允许"
                ),
            ),
        };
        if worst.as_ref().map_or(true, |(rank, _)| refused.0 > *rank) {
            worst = Some(refused);
        }
    }
    match worst {
        Some((_, reason)) => Err(reason),
        None => Ok(()),
    }
}

/// 跑的时候拒了、给玩家听和看的那一句：照「设置 → 权限」页面上的原字指到真挡下来的地方（第三批复审，两次）：
///
/// - 她发起的：挡下来的是她那一节（标题是她的名字）——只读模式挡的指「权限模式」，别的指「按工具单独设置」（总览那一格常常
///   显示“按工具”，不指它）；叫她（`ask`）她没有“叫她”这一格（ADR 059 第 3 条），挡下来的是在「按工具单独设置」里按名字
///   设的那条规则；
/// - 外部 Agent 发起的：只会是“先问”（没设成完全信任），指「外部 Agent」那一节的“完全信任”；
/// - 不说“发起方”、不说“请玩家”，不带代号（代号另放，[`PERMISSION_DENIED`]）。
fn spoken_refusal(who: &Caller, output: &str, what: &str, decision: &Decision) -> String {
    let asked = "，运行到一半没法问，这次没做";
    let denied = matches!(decision, Decision::Deny { .. });
    let read_only = matches!(decision, Decision::Deny { reason } if reason.contains("只读模式"));
    let her_rules = "可以在「设置 → 权限」她那一节的「按工具单独设置」里改";
    match who {
        Caller::Companion { .. } if read_only => format!(
            "权限里她现在是只读模式，不能{what}（她运行的自动化也一样），可以在「设置 → 权限」她那一节的「权限模式」里改"
        ),
        Caller::Companion { .. } if output == kotone_core::catalog::output::ASK => {
            if denied {
                format!("权限里给她设了不许叫她的规则（她运行的自动化也照这条），{her_rules}")
            } else {
                format!("权限里给她设了叫她要先问的规则（她运行的自动化也照这条）{asked}，{her_rules}成允许")
            }
        }
        Caller::Companion { .. } => {
            if denied {
                format!("权限里没允许她{what}（她运行的自动化也照这一条），{her_rules}")
            } else {
                format!("权限里她{what}要先问（她运行的自动化也照这一条）{asked}，{her_rules}成允许")
            }
        }
        // 外部 Agent 那一行不会给“禁止”（没设成完全信任的有影响的事都是先问，设成了就允许），禁止的分支现在到不了；
        // 万一以后有了，照通用的说法
        Caller::ExternalAgent { name, .. } if !denied => format!(
            "权限里外部 Agent「{name}」{what}要先问（它运行的自动化也一样）{asked}，可以在「设置 → 权限」的「外部 Agent」那一节里把这条连接设成完全信任"
        ),
        other => {
            let name = initiator_row(other);
            if denied {
                format!("权限里没允许{name}{what}（它运行的自动化也一样），可以在「设置 → 权限」里改")
            } else {
                format!("权限里{name}{what}要先问（它运行的自动化也一样）{asked}，可以在「设置 → 权限」里改成允许")
            }
        }
    }
}

/// 发起方是谁（拒的原因里用，玩家也看得到：她写“她”）。
fn initiator_row(who: &Caller) -> String {
    match who {
        Caller::Companion { .. } => "她".to_string(),
        Caller::ExternalAgent { name, .. } => format!("外部 Agent「{name}」"),
        other => other.label(),
    }
}

/// 这段程序用到的第二档输出：`chat()` 发到游戏聊天、`tool("game-voice.say")` 说到游戏语音里、`ask()` 叫伙伴（照源码判，注释和
/// 字符串里的不算）。
pub(crate) fn second_tier_used(source: &str) -> Vec<&'static str> {
    use kotone_core::catalog::output;
    use kotone_core::permissions::OUTPUT_GAME_VOICE;
    let mut used = Vec::new();
    if library::calls(source, "chat") {
        used.push(output::GAME_CHAT);
    }
    if library::tools_called(source)
        .unwrap_or_default()
        .iter()
        .any(|t| t == kotone_plugin_game_voice::TOOL_SAY || t == OUTPUT_GAME_VOICE)
    {
        used.push(OUTPUT_GAME_VOICE);
    }
    if library::calls(source, "ask") {
        used.push(output::ASK);
    }
    used
}

/// 安排之前先查一次（收尾小修 11e）：这段程序用到的第二档输出，发起方那几行现在就不让的，不排、原因直接交回给调 `automation.run`
/// 的那一个（`by`：她、外部 Agent 看到“你那一行不允许……”；程序里再跑的，交回给外面那段程序）。跑的时候每一次照样再判
/// （[`initiator_gate`]：玩家中途改了也算数）。
pub(crate) fn initiators_allow(
    table: &Table,
    by: &Caller,
    initiators: &[Caller],
    source: &str,
) -> Result<(), String> {
    for output in second_tier_used(source) {
        initiator_refusal(table, initiators, output, Some(by))?;
    }
    Ok(())
}

/// 第二档输出（和第一档）每一次的检查：作者那一行（[`gate`]，插件带的自动化的两档）+ 发起方那几行（[`initiator_gate`]）。
pub(crate) fn output_gate(
    table: &Table,
    caller: &Caller,
    initiators: &[Caller],
    output: &str,
) -> Result<(), String> {
    gate(table, caller, output)?;
    initiator_gate(table, initiators, output)
}

/// [`output_gate`]，照这一刻存着的表（玩家刚改过也算数）。
pub(crate) fn output_gate_now(
    caller: &Caller,
    initiators: &[Caller],
    output: &str,
) -> Result<(), String> {
    if plugin_of(caller).is_none() && initiators.is_empty() {
        return Ok(());
    }
    output_gate(&permissions::store::table(), caller, initiators, output)
}

/// 这个工具是不是“说到游戏语音里”（`game-voice.say`、插件的标了 `speaks-to-teammates` 的这类用麦克风对队友说话的）。
pub(crate) fn speaks_in_game_voice(entry: &kotone_agent::catalog::ToolEntry) -> bool {
    entry.name == kotone_plugin_game_voice::TOOL_SAY
        || entry.name == kotone_core::permissions::OUTPUT_GAME_VOICE
        || entry
            .side_effects
            .iter()
            .any(|effect| effect == "speaks-to-teammates")
}

/// 插件带的自动化叫她之前（ADR 067“叫伙伴会花钱”）：第二档“叫她”打开没有 → 今天叫满了没有 → 每局 3 次（`per_match`，按游戏
/// 事件触发的才数）→ 记一次。`Ok(true)` 叫；`Ok(false)` 这局叫过 3 次了（不交，照旧）；`Err(代号)` 被拒（`PERMISSION_DENIED` /
/// `LIMIT_REACHED`）。内置插件默认不限时（`ask_limit()` 为 `None`）且今日未显式限制时同时跳过每局 / 每小时上限；第三方插件或手动设限保留。
#[cfg(test)]
pub(crate) fn ask_gate(
    table: &Table,
    caller: &Caller,
    asks: &DailyAsks,
    today: &str,
    per_match: impl FnOnce() -> bool,
) -> Result<bool, String> {
    ask_gate_in(table, caller, asks, today, false, per_match)
}

pub(crate) fn ask_gate_in(
    table: &Table,
    caller: &Caller,
    asks: &DailyAsks,
    today: &str,
    lifted_today: bool,
    per_match: impl FnOnce() -> bool,
) -> Result<bool, String> {
    let Some(plugin) = plugin_of(caller) else {
        if lifted_today {
            return Ok(true);
        }
        return Ok(per_match());
    };
    if gate(table, caller, kotone_core::catalog::output::ASK).is_err() {
        return Err(PERMISSION_DENIED.to_string());
    }
    let row = table.plugin_automations.get(plugin);
    let limit = row.map_or(Some(DEFAULT_ASKS_PER_DAY), PluginAutomations::ask_limit);
    let builtin_unlimited = row.is_some_and(|r| r.builtin && r.ask_limit().is_none());
    if lifted_today {
        let _ = asks.take(plugin, u32::MAX, today);
        return Ok(true);
    }
    if let Some(limit) = limit {
        if asks.count(plugin, today) >= limit {
            return Err(LIMIT_REACHED.to_string());
        }
    } else if asks.broken(today) {
        return Err(LIMIT_REACHED.to_string());
    }
    if !builtin_unlimited && !per_match() {
        return Ok(false);
    }
    match asks.take(plugin, limit.unwrap_or(u32::MAX), today) {
        Take::Taken(_) => Ok(true),
        Take::LimitReached(_) => Err(LIMIT_REACHED.to_string()),
    }
}

pub(crate) fn daily_limit_reason(
    table: &Table,
    caller: &Caller,
    asks: &DailyAsks,
    today: &str,
) -> String {
    if asks.broken(today) {
        return "调用计数异常，今日已暂停调用".into();
    }
    let limit = plugin_of(caller).and_then(|plugin| {
        table
            .plugin_automations
            .get(plugin)
            .map_or(Some(DEFAULT_ASKS_PER_DAY), PluginAutomations::ask_limit)
    });
    match limit {
        Some(n) => format!("已达到每日调用上限（{n} 次）"),
        None => "已达到每日调用上限".into(),
    }
}

/// 插件带的自动化安排之前（ADR 067）：程序自己按键、点鼠标的（[`library::presses_keys`]），第三方要玩家确认过这一条。别的作者不管。
pub(crate) fn input_allowed(table: &Table, caller: &Caller, source: &str) -> Result<(), String> {
    if plugin_of(caller).is_none() || !library::presses_keys(source) {
        return Ok(());
    }
    match table.decide(caller, &Request::program_builtin()) {
        Decision::Deny { reason } => Err(reason),
        _ => Ok(()),
    }
}

// ---------- 页面上点的（ADR 066 的 `Caller::Player`） ----------

/// 页面调 [`PAGE_RUN`]：`{automation: "<自动化 id>"}` → 要跑的实例 id（`<插件>.<自动化>`，只能是页面所属插件自己带的）。
pub(crate) fn page_run_target(page_plugin: &str, arguments: &Value) -> Result<String, String> {
    let automation = arguments
        .get("automation")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .ok_or_else(|| format!("{PAGE_RUN} 要写 automation（这个插件带的自动化的 id）"))?;
    if automation.contains('.') || !kotone_script::bundled::valid_id(automation) {
        return Err(format!(
            "{page_plugin} 的页面只能跑它自己带的自动化（automation 写 id，不带插件名）"
        ));
    }
    Ok(kotone_script::bundled::instance_id(page_plugin, automation))
}

/// [`page_run`] 要跑的那一条：页面所属插件自己带的（别的插件的、普通自动化一律不行），现在跑得了（开着、插件开着、第三方插件
/// 点过“好”：和 ▶ 同一个判断 `instance_runs`）。
pub(crate) fn page_run_pick(
    library: &kotone_script::library::AutomationLibrary,
    page_plugin: &str,
    arguments: &Value,
) -> Result<Automation, String> {
    let id = page_run_target(page_plugin, arguments)?;
    let automation = library
        .get(&id)
        .filter(|a| {
            a.instance
                .as_ref()
                .is_some_and(|instance| instance.plugin == page_plugin)
        })
        .ok_or_else(|| format!("「{page_plugin}」没有带 {id} 这条自动化"))?;
    super::instance_runs(&automation)?;
    Ok(automation)
}

/// [`page_run`] 要跑的那一条会叫她（`ask()`），而这个插件今天叫她的次数已经用完了（[`ask_gate`] 的每天上限；页面上点的不是
/// 游戏事件触发的，不数每局 3 次）：不安排，回 `LIMIT_REACHED` 开头的原因（页面照它单独说“今天的次数用完了”，第 4 步 6b 审查），
/// 不让页面以为是“关着或者还没允许”。
pub(crate) fn page_asks_left(
    table: &Table,
    page_plugin: &str,
    asks_her: bool,
    asks: &DailyAsks,
    today: &str,
) -> Result<(), String> {
    if !asks_her {
        return Ok(());
    }
    if is_lifted_today(Some(page_plugin), None, today) {
        return Ok(());
    }
    let limit = table
        .plugin_automations
        .get(page_plugin)
        .map_or(Some(DEFAULT_ASKS_PER_DAY), PluginAutomations::ask_limit);
    if let Some(limit) = limit {
        if asks.count(page_plugin, today) >= limit {
            return Err(format!(
                "{LIMIT_REACHED}：这个插件的自动化今天叫她的次数用完了（每天最多 {limit} 次，插件的设置里能改）"
            ));
        }
    } else if asks.broken(today) {
        return Err(format!("{LIMIT_REACHED}：调用计数异常，今日已暂停调用"));
    }
    Ok(())
}

/// [`page_run`] 这一次算不算“玩家刚在这个插件的页面上点了”：这个插件的页面 3 秒以内被点过（看一眼、不用掉，和标“玩家开的”同一个
/// 判断 `PageClicks::fresh`）。
pub(crate) fn page_clicked(
    clicks: &crate::plugins::gate::PageClicks,
    page_plugin: &str,
    now: std::time::Instant,
) -> bool {
    clicks.fresh(page_plugin, now)
}

/// 插件的页面跑它自带的一条自动化（ADR 066：页面发起的记为玩家，`Caller::Player`）。实例要存在、是这个插件的、开着、能跑；
/// 两档和每天的上限照插件那一行算（见模块说明）。返回安排的结果（和 ▶ 一样）。
pub(crate) fn page_run(
    app: &AppHandle,
    page_plugin: &str,
    arguments: &Value,
) -> Result<Value, String> {
    let library = super::library(app)?;
    let automation = page_run_pick(&library, page_plugin, arguments)?;
    page_asks_left(
        &permissions::store::table(),
        page_plugin,
        automation.action.uses().asks,
        kotone_script::daily_asks::current(),
        &kotone_script::daily_asks::today(),
    )?;
    kotone_core::log::log(&format!(
        "automation: 「{page_plugin}」的页面上玩家点了，跑 {}",
        automation.id
    ));
    // 玩家刚（3 秒内）在这个插件的页面上点了（界面经 `plugin_page_clicked` 记的）：这一次记“页面上刚点的”，里面的 `ask()` 替玩家说
    // （ADR 062：标记只能在“玩家刚在页面上点了”那一次打上）；没点过的（脚本点的、过期的）照普通的玩家运行跑，`ask()` 不算玩家的话
    if page_clicked(
        crate::plugins::gate::page_clicks(),
        page_plugin,
        std::time::Instant::now(),
    ) {
        super::run_saved_from_page(
            app,
            &Caller::Player,
            &automation.id,
            &serde_json::Map::new(),
        )
    } else {
        super::run_saved(
            app,
            &Caller::Player,
            &automation.id,
            &serde_json::Map::new(),
            0,
        )
    }
}

// ---------- “这个插件能做什么”：弹窗和「设置 → 权限」那一行同一份 ----------

/// 第一档的输出（ADR 067 的表，原则 8 还有屏幕标注），按显示的先后。
const FIRST_TIER: &[&str] = &[
    kotone_core::catalog::output::SAY,
    kotone_core::catalog::output::DANMAKU,
    kotone_core::catalog::output::CARD,
    kotone_core::catalog::output::ASK_PLAYER,
    kotone_core::catalog::output::OVERLAY_DRAW,
];

/// 一个工具在弹窗里的样子：名字、显示名、影响、副作用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolInfo {
    pub name: String,
    pub title: String,
    pub effect: kotone_core::catalog::Effect,
    pub side_effects: Vec<String>,
}

/// 插件包里带的技能（`skills/<名字>/SKILL.md`）、会连的网站（清单 `[declares] network`）、登记的入口方法（第三方的：入口 +
/// 游戏，例如 `game_chat.send` · `hello-game`）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Package {
    pub skills: Vec<(String, String)>,
    pub network: Vec<String>,
    pub methods: Vec<(String, Vec<String>)>,
}

/// 一个插件的“这个插件能做什么”（纯函数，测试直接调）。`automations` 是库里这个插件的实例；`tool` 查一个工具的样子（查不到
/// 的当“动本机”，宁可多确认）；`today` 是今天叫了她几次。
pub(crate) fn view(
    plugin: &str,
    row: &PluginAutomations,
    automations: &[Automation],
    tool: &dyn Fn(&str) -> Option<ToolInfo>,
    today: u32,
    package: &Package,
) -> Value {
    use kotone_core::catalog::{output, Effect};
    let mut used: Vec<(&'static str, Vec<String>)> = Vec::new();
    let mut note =
        |output: &'static str, name: &str| match used.iter_mut().find(|(o, _)| *o == output) {
            Some((_, names)) => {
                if !names.iter().any(|n| n == name) {
                    names.push(name.to_string());
                }
            }
            None => used.push((output, vec![name.to_string()])),
        };
    let mut tools: Vec<(String, Vec<String>)> = Vec::new();
    let mut presses = Vec::new();
    for automation in automations {
        let source = automation.action.source();
        for output in library::outputs_used(source) {
            note(output, &automation.name);
        }
        for name in library::tools_called(source).unwrap_or_default() {
            let info = tool(&name);
            let voice = info
                .as_ref()
                .is_some_and(|i| i.side_effects.iter().any(|e| e == "speaks-to-teammates"))
                || name == kotone_plugin_game_voice::TOOL_SAY
                || name == permissions::OUTPUT_GAME_VOICE;
            if voice {
                note(permissions::OUTPUT_GAME_VOICE, &automation.name);
            }
            match tools.iter_mut().find(|(n, _)| *n == name) {
                Some((_, names)) => names.push(automation.name.clone()),
                None => tools.push((name, vec![automation.name.clone()])),
            }
        }
        if library::presses_keys(source) {
            presses.push(automation.name.clone());
        }
    }
    let names_of = |o: &str| {
        used.iter()
            .find(|(u, _)| *u == o)
            .map(|(_, names)| names.clone())
    };
    let first: Vec<Value> = FIRST_TIER
        .iter()
        .filter_map(|o| names_of(o).map(|names| json!({"output": o, "automations": names})))
        .collect();
    let second: Vec<Value> = permissions::SECOND_TIER_OUTPUTS
        .iter()
        .filter_map(|o| {
            names_of(o).map(|names| {
                json!({
                    "output": o,
                    "on": row.second_tier_on(o),
                    "default": row.builtin,
                    "automations": names,
                })
            })
        })
        .collect();
    let mut confirm: Vec<Value> = Vec::new();
    if !presses.is_empty() {
        confirm.push(json!({
            "name": PROGRAM_INPUT,
            "title": "",
            "effect": Effect::Game.as_str(),
            "state": tool_state(row, PROGRAM_INPUT, &[]),
            "automations": presses,
        }));
    }
    for (name, by) in &tools {
        let info = tool(name).unwrap_or(ToolInfo {
            name: name.clone(),
            title: String::new(),
            effect: Effect::Local,
            side_effects: Vec::new(),
        });
        if info.effect == Effect::Read {
            continue;
        }
        confirm.push(json!({
            "name": name,
            "title": info.title,
            "effect": info.effect.as_str(),
            "state": tool_state(row, name, &info.side_effects),
            "automations": by,
        }));
    }
    let asks = names_of(output::ASK).is_some();
    // 不带自动化的第三方插件（ADR 067 第 3 期审查后）：也有一行，只有第一档里的“问你”（它经 MCP 问玩家），点了“好”才能问
    let first = if automations.is_empty() {
        vec![json!({"output": output::ASK_PLAYER, "automations": []})]
    } else {
        first
    };
    // 接管入口方法（第三方登记了 `[[methods]]` 的）：单独一个开关，默认关
    let methods = (!row.builtin && !package.methods.is_empty()).then(|| {
        json!({
            "on": row.methods,
            "entries": package.methods.iter().map(|(entry, games)| json!({"entry": entry, "games": games})).collect::<Vec<_>>(),
        })
    });
    let ask_limit = row.ask_limit();
    json!({
        "plugin": plugin,
        "name": if row.name.trim().is_empty() { plugin } else { row.name.as_str() },
        "builtin": row.builtin,
        "accepted": row.accepted,
        "automations": automations.iter().map(|a| json!({
            "id": a.id,
            "name": a.name,
            "enabled": a.instance.as_ref().is_some_and(|i| i.enabled),
            "defaultEnabled": a.instance.as_ref().is_some_and(|i| i.default_enabled),
        })).collect::<Vec<_>>(),
        "firstTier": first,
        "secondTier": second,
        "asks": {
            "used": asks,
            "limit": ask_limit,
            "unlimited": ask_limit.is_none(),
            "default": DEFAULT_ASKS_PER_DAY,
            "max": permissions::MAX_ASKS_PER_DAY,
            // 次数文件读不懂时当今天叫满了（数是最大值）：界面不写叫了几次，写“次数记录坏了”
            "today": today.min(permissions::MAX_ASKS_PER_DAY),
            "broken": today == u32::MAX,
        },
        "methods": methods,
        "tools": confirm,
        "skills": package.skills.iter().map(|(name, description)| json!({"name": name, "description": description})).collect::<Vec<_>>(),
        "network": package.network,
    })
}

/// 一个要确认的工具现在怎么样：`allowed`（内置插件清单里声明过的；程序自己按键内置也允许）、`confirmed`（玩家确认过、副作用
/// 没多）、`confirm`（要玩家确认）。
fn tool_state(row: &PluginAutomations, name: &str, side_effects: &[String]) -> &'static str {
    if row.builtin && (name == PROGRAM_INPUT || row.declares(name)) {
        return "allowed";
    }
    match row.tools.get(name) {
        Some(seen) if side_effects.iter().all(|e| seen.contains(e)) => "confirmed",
        _ => "confirm",
    }
}

/// 插件包里的技能、会连的网站、登记的入口方法。
fn package(plugin: &str) -> Package {
    match crate::plugins::host::host() {
        Some(host) => package_in(host, plugin),
        None => Package::default(),
    }
}

/// [`package`]，看给的这个宿主（测试）。
pub(crate) fn package_in(host: &kotone_plugin::host::PluginHost, plugin: &str) -> Package {
    let manifest = host.manifest(plugin);
    let network = manifest
        .as_ref()
        .and_then(|m| m.declares.clone())
        .map(|d| d.network)
        .unwrap_or_default();
    let methods = manifest
        .map(|m| {
            m.methods
                .iter()
                .map(|method| (method.entry.as_str().to_string(), method.games.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut skills = Vec::new();
    if let Some(dir) = host.folder(plugin) {
        if let Ok(entries) = std::fs::read_dir(dir.join("skills")) {
            let mut paths: Vec<_> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
            paths.sort();
            for path in paths {
                let Ok(text) = std::fs::read_to_string(path.join("SKILL.md")) else {
                    continue;
                };
                if let Ok(skill) = kotone_plugin::bundle::parse_skill(&text) {
                    skills.push((skill.name, skill.description));
                }
            }
        }
    }
    Package {
        skills,
        network,
        methods,
    }
}

/// 这一刻能调的工具里查一个（和程序里 `tool()` 同一份目录）。
fn tool_info(rules: &super::ToolRules, name: &str) -> Option<ToolInfo> {
    let entry = rules.catalog_entry(name)?;
    let derived = kotone_core::catalog::effect_of(&entry.side_effects);
    let mut effect = crate::foundation::catalog::catalog()
        .get(&entry.name)
        .map_or(derived, |cap| cap.effect.max(derived));
    // 内置插件里会把东西发给服务商的工具（润色、翻译……）：至少对外，和工具服务、插件清单的档位一致（2a 待定 6）
    if crate::plugins::host::builtin::sends_data_out(&entry.name) {
        effect = effect.max(kotone_core::catalog::Effect::External);
    }
    Some(ToolInfo {
        name: entry.name.clone(),
        title: rules.title_of(name),
        effect,
        side_effects: entry.side_effects.clone(),
    })
}

/// 库里每个插件带的自动化（按插件分组，插件按第一次出现的先后）。
fn instances_by_plugin(app: &AppHandle) -> Vec<(String, Vec<Automation>)> {
    let Ok(library) = super::library(app) else {
        return Vec::new();
    };
    let mut out: Vec<(String, Vec<Automation>)> = Vec::new();
    for automation in library.list() {
        let Some(plugin) = automation.instance.as_ref().map(|i| i.plugin.clone()) else {
            continue;
        };
        match out.iter_mut().find(|(p, _)| *p == plugin) {
            Some((_, list)) => list.push(automation),
            None => out.push((plugin, vec![automation])),
        }
    }
    out
}

fn views(app: &AppHandle, only: Option<&str>) -> Vec<Value> {
    let table = permissions::store::table();
    let rules = super::ToolRules::now(app);
    let asks = kotone_script::daily_asks::current();
    let today = kotone_script::daily_asks::today();
    let mut plugins = instances_by_plugin(app);
    // 不带自动化的第三方插件也有一行（只有第一档，点了“好”它才能问玩家）
    if let Some(host) = crate::plugins::host::host() {
        for id in host.ids() {
            if host.transport(&id) != Some("in_process") && !plugins.iter().any(|(p, _)| *p == id) {
                plugins.push((id, Vec::new()));
            }
        }
    }
    plugins
        .into_iter()
        .filter(|(plugin, _)| only.map_or(true, |o| o == plugin))
        .map(|(plugin, automations)| {
            let mut row = table
                .plugin_automations
                .get(&plugin)
                .cloned()
                .unwrap_or_default();
            if row.name.trim().is_empty() {
                row.name = automations
                    .first()
                    .and_then(|a| a.instance.as_ref())
                    .map(|i| i.plugin_name.clone())
                    .unwrap_or_default();
            }
            view(
                &plugin,
                &row,
                &automations,
                &|name| tool_info(&rules, name),
                asks.count(&plugin, &today),
                &package(&plugin),
            )
        })
        .collect()
}

/// 插件带的自动化能用什么：`plugin` 给了只要那一个（没带自动化是 null），没给是全部（「设置 → 权限」）。
#[tauri::command]
pub fn plugin_automation_grants(app: AppHandle, plugin: Option<String>) -> Value {
    let all = views(&app, plugin.as_deref());
    match plugin {
        Some(_) => all.into_iter().next().unwrap_or(Value::Null),
        None => Value::Array(all),
    }
}

/// 玩家改一处（一次只改一样）。
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantChange {
    /// 弹窗里点了“好”（第三方插件的第一档跟着允许；内置记下“弹过了”）。
    #[serde(default)]
    pub accept: bool,
    /// 第二档的一样（`game_chat.send` / `game_voice.say` / `ask`）打开或关。
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub on: Option<bool>,
    /// 叫她每天最多几次。
    #[serde(default)]
    pub asks_per_day: Option<u32>,
    /// 确认一个工具（照它这一刻的副作用记），或者撤销确认。
    #[serde(default)]
    pub confirm_tool: Option<String>,
    #[serde(default)]
    pub revoke_tool: Option<String>,
    /// 接管入口方法（第三方登记的“这个游戏怎么发聊天 / 读聊天 / 说到游戏语音里”）打开或关。
    #[serde(default)]
    pub methods: Option<bool>,
}

/// 把一处改动落到那一行上（纯函数，测试直接调）。`side_effects`：要确认的那个工具这一刻的副作用。
pub(crate) fn apply(
    row: &mut PluginAutomations,
    change: &GrantChange,
    side_effects: Option<Vec<String>>,
) -> Result<(), String> {
    if change.accept {
        row.accepted = true;
    }
    if let Some(output) = &change.output {
        if !permissions::SECOND_TIER_OUTPUTS.contains(&output.as_str()) {
            return Err(format!("{output} 不是第二档的输出"));
        }
        let on = change.on.ok_or("要写 on（打开 true / 关 false）")?;
        row.outputs.insert(output.clone(), on);
    }
    if let Some(n) = change.asks_per_day {
        if n > permissions::MAX_ASKS_PER_DAY {
            return Err(format!("每天最多 {} 次", permissions::MAX_ASKS_PER_DAY));
        }
        row.asks_per_day = if n == 0 {
            if row.builtin {
                None
            } else {
                Some(0)
            }
        } else if !row.builtin && n == DEFAULT_ASKS_PER_DAY {
            None
        } else {
            Some(n)
        };
    }
    if let Some(tool) = &change.confirm_tool {
        row.tools
            .insert(tool.clone(), side_effects.unwrap_or_default());
    }
    if let Some(tool) = &change.revoke_tool {
        row.tools.remove(tool);
    }
    if let Some(on) = change.methods {
        if row.builtin {
            return Err("Kotone 自带的插件没有这个开关".into());
        }
        row.methods = on;
    }
    Ok(())
}

/// 玩家在插件的弹窗或「设置 → 权限」里改插件带的自动化那一行（只有界面调它）。改完重新交一遍插件带的自动化（第三方点了“好”就不再
/// 挡它的实例）、界面刷新。返回改完的“这个插件能做什么”。
#[tauri::command]
pub fn plugin_automation_grant_set(
    app: AppHandle,
    plugin: String,
    change: GrantChange,
) -> Result<Value, String> {
    let side_effects = match change.confirm_tool.as_deref() {
        Some(PROGRAM_INPUT) => Some(Vec::new()),
        Some(tool) => Some(
            super::ToolRules::now(&app)
                .catalog_entry(tool)
                .map(|e| e.side_effects.clone())
                .ok_or_else(|| format!("现在没有 {tool} 这个工具（插件没连上或者关着）"))?,
        ),
        None => None,
    };
    // 先在副本上改，改成了才写；没登记过的插件报错（不建这一行）
    permissions::store::set_plugin_automations(&plugin, |row| apply(row, &change, side_effects))?;
    kotone_core::log::log(&format!(
        "permissions: 玩家改了「{plugin}」带的自动化能用的：{change:?}"
    ));
    super::bundled::refresh(&app);
    let _ = app.emit("kotone://automations-updated", ());
    Ok(plugin_automation_grants(app, Some(plugin)))
}

#[cfg(test)]
mod tests;
