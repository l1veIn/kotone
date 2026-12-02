//! 配置目录的五个能力（ADR 073 第 2 期）的桌面端：`config.search` / `config.set` / `config.diff` / `config.revert` /
//! `output.recent`。逻辑都在 `kotone_core::config::ops`、`kotone_core::output::recent`（纯逻辑，有单元测试和端到端测试），
//! 这里只做三件事：
//!
//! - 存设置交给设置页的**同一个**保存事务（[`Desktop`] → `update_settings_from_backend`：校验、热更新、热键重新登记、
//!   说话队列换参数、只存非默认、通知打开着的设置窗口刷新）；
//! - 改好以后在当前会话落一张带「撤销」的回执（`companion::agent::post_config_receipt`，ADR 073“玩家定的”第一条：必出）；
//! - 玩家点回执上的「撤销」（[`config_undo`]）= 玩家调 `config.revert{change_id}`（`Caller::Player`），回执原地更新成“已撤销”。

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use kotone_core::catalog::Caller;
use kotone_core::config::history::History;
use kotone_core::config::ops::{self, Outcome, RevertTarget, SetChange};
use kotone_core::config::registry::{self, Registry};
use kotone_tools::catalog as c;
use kotone_tools::host::HostError;

use super::catalog::{parse, HostResult};

/// 存进桌面端的设置：和设置页保存同一个事务。
struct Desktop<'a> {
    app: &'a AppHandle,
}

impl ops::Store for Desktop<'_> {
    fn settings(&self) -> Value {
        serde_json::to_value(crate::get_settings(self.app.state())).unwrap_or(Value::Null)
    }

    /// 试存：设置合上补丁、照助手和输出的规矩查一遍（`config.set` 能改的白名单都在这两块里），不存。
    fn preview(&self, patch: &Value) -> Result<Value, String> {
        let next = ops::merged(&crate::get_settings(self.app.state()), patch)?;
        serde_json::to_value(next).map_err(|e| format!("序列化配置失败: {e}"))
    }

    fn apply(&self, patch: &Value, expect: &[(String, Value)]) -> Result<Value, String> {
        let updated = crate::foundation::settings_cmd::update_settings_expecting(
            self.app,
            patch.clone(),
            expect,
        )?;
        serde_json::to_value(updated).map_err(|e| format!("序列化配置失败: {e}"))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    #[serde(default)]
    query: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    only_modified: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeArg {
    key: String,
    value: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetArgs {
    changes: Vec<ChangeArg>,
    /// 必填（没写由 `ops::set` 说清楚要写什么）。
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct ScopeArgs {
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevertArgs {
    #[serde(default)]
    change_id: Option<String>,
    #[serde(default)]
    keys: Option<Vec<String>>,
    #[serde(default)]
    reason: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RecentArgs {
    #[serde(default)]
    minutes: Option<u32>,
    #[serde(default)]
    caller: Option<String>,
}

/// 这一期的配置目录：地基的（插件设置、自动化参数第 3 期才登记）。
fn catalog() -> &'static Registry {
    registry::kotone()
}

/// 改好、撤销好的结果：一句摘要、哪几项、要不要重启才生效（和 `settings.update` 一样的 `effects`）、回执放没放上。
fn outcome_json(app: &AppHandle, outcome: &Outcome, receipt: Result<(), String>) -> Value {
    let hearing = super::hearing::current_status(app, None)
        .and_then(|status| serde_json::to_value(status).ok())
        .unwrap_or(Value::Null);
    let effects = kotone_core::config::foundation::effects(
        outcome.paths.clone(),
        hearing["restartNeeded"] == true,
    );
    let mut out = serde_json::to_value(outcome).unwrap_or(Value::Null);
    out["effects"] = serde_json::to_value(effects).unwrap_or(Value::Null);
    out["receipt"] = match receipt {
        Ok(()) if outcome.change_id.is_some() => json!("posted"),
        Ok(()) => json!("none"),
        Err(e) => json!(format!("回执没放上：{e}")),
    };
    out
}

/// 改好以后放回执；撤销的是某一次的话，那一次的回执原地更新成“已撤销”。什么都没改（没有 `change_id`）不放。
fn post_receipts(
    app: &AppHandle,
    outcome: &Outcome,
    by: &Caller,
    reason: &str,
) -> Result<(), String> {
    let Some(change_id) = outcome.change_id.as_deref() else {
        return Ok(());
    };
    let mut errors = Vec::new();
    if let Some(undone) = outcome.reverts.as_deref() {
        if let Err(e) = mark_undone(app, undone, by, change_id) {
            errors.push(e);
        }
    }
    // 玩家自己点的「撤销」只更新原来那张（不另放一张）
    if *by != Caller::Player || outcome.reverts.is_none() {
        let receipt = crate::companion::agent::ConfigReceipt {
            change_id,
            by,
            items: &outcome.changed,
            summary: &outcome.summary,
            reason,
            reverts: outcome.reverts.as_deref(),
            undone: None,
        };
        if let Err(e) = crate::companion::agent::post_config_receipt(app, &receipt) {
            errors.push(e);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("；"))
    }
}

/// 那一次（`undone`）的回执原地更新成“已撤销”（谁撤销的、撤销那次的编号）。内容从变更历史里找回来。
fn mark_undone(app: &AppHandle, undone: &str, by: &Caller, change_id: &str) -> Result<(), String> {
    let history = History::open();
    let Some(was) = ops::recorded(catalog(), &history, undone) else {
        return Ok(());
    };
    let receipt = crate::companion::agent::ConfigReceipt {
        change_id: undone,
        by: &was.caller,
        items: &was.items,
        summary: &was.summary,
        reason: &was.reason,
        reverts: None,
        undone: Some((by, change_id)),
    };
    crate::companion::agent::post_config_receipt(app, &receipt).map(|_| ())
}

/// 设置存不进去（反序列化、取值不合法）和能力自己的拒绝一样算参数问题：调用方改了参数可以再试。
fn rejected(message: String) -> HostError {
    HostError::InvalidArguments(message)
}

/// 地基的配置目录能力（[`super::host_tools::invoke`] 交过来）。`caller` 记进变更历史和回执。
pub(crate) async fn invoke(
    app: &AppHandle,
    tool: &str,
    args: Value,
    caller: &Caller,
) -> HostResult {
    let args = if args.is_null() { json!({}) } else { args };
    let store = Desktop { app };
    match tool {
        c::TOOL_CONFIG_SEARCH => {
            let SearchArgs {
                query,
                scope,
                only_modified,
            } = parse(tool, args)?;
            let settings = ops::Store::settings(&store);
            let found = ops::search(
                catalog(),
                &settings,
                &query,
                scope.as_deref(),
                only_modified,
            );
            serde_json::to_value(found).map_err(|e| HostError::Failed(e.to_string()))
        }
        c::TOOL_CONFIG_DIFF => {
            let ScopeArgs { scope } = parse(tool, args)?;
            let settings = ops::Store::settings(&store);
            Ok(ops::diff(
                catalog(),
                &settings,
                &History::open(),
                scope.as_deref(),
            ))
        }
        c::TOOL_CONFIG_SET => {
            let SetArgs { changes, reason } = parse(tool, args)?;
            let changes: Vec<SetChange> = changes
                .into_iter()
                .map(|c| SetChange {
                    key: c.key,
                    value: c.value,
                })
                .collect();
            let outcome = ops::set(
                catalog(),
                &store,
                &History::open(),
                caller,
                &changes,
                &reason,
            )
            .map_err(rejected)?;
            let receipt = post_receipts(app, &outcome, caller, reason.trim());
            Ok(outcome_json(app, &outcome, receipt))
        }
        c::TOOL_CONFIG_REVERT => {
            let RevertArgs {
                change_id,
                keys,
                reason,
            } = parse(tool, args)?;
            let target = match (change_id, keys) {
                (Some(id), None) if !id.trim().is_empty() => RevertTarget::Change(id.trim().into()),
                (None, Some(keys)) => RevertTarget::Keys(keys),
                _ => {
                    return Err(HostError::InvalidArguments(
                        "给 change_id（撤销那一次）或 keys（这几项恢复默认）其中一个".into(),
                    ))
                }
            };
            let (outcome, reason) = revert(app, &target, caller, reason.as_deref())?;
            let receipt = post_receipts(app, &outcome, caller, &reason);
            Ok(outcome_json(app, &outcome, receipt))
        }
        c::TOOL_OUTPUT_RECENT => {
            let RecentArgs { minutes, caller } = parse(tool, args)?;
            let outputs = super::output::recent_outputs(app).unwrap_or_default();
            Ok(kotone_core::output::recent::report(
                &outputs,
                std::time::Instant::now(),
                minutes,
                caller.as_deref(),
            ))
        }
        other => Err(HostError::Failed(format!("{other} 不是配置目录的能力"))),
    }
}

/// 撤销（工具、回执上的「撤销」都走这里）：返回结果和记进历史的原因。
fn revert(
    app: &AppHandle,
    target: &RevertTarget,
    caller: &Caller,
    reason: Option<&str>,
) -> Result<(Outcome, String), HostError> {
    let history = History::open();
    let outcome = ops::revert(
        catalog(),
        &Desktop { app },
        &history,
        caller,
        target,
        reason,
    )
    .map_err(rejected)?;
    let reason = outcome
        .change_id
        .as_deref()
        .and_then(|id| history.find(id).first().map(|l| l.reason.clone()))
        .unwrap_or_default();
    Ok((outcome, reason))
}

/// 回执上的「撤销」（ADR 073 第 2 期）：玩家调 `config.revert{change_id}`（记成 `Caller::Player`），那张回执原地更新成
/// “已撤销”。撤不了（之后又改过、历史轮转掉了）把原因交回界面显示在回执上。
#[tauri::command]
pub(crate) fn config_undo(app: AppHandle, change_id: String) -> Result<Value, String> {
    let target = RevertTarget::Change(change_id.trim().to_string());
    let (outcome, reason) = revert(&app, &target, &Caller::Player, None).map_err(|e| match e {
        HostError::InvalidArguments(m)
        | HostError::Failed(m)
        | HostError::Busy(m)
        | HostError::PlayerOnly(m) => m,
    })?;
    let receipt = post_receipts(&app, &outcome, &Caller::Player, &reason);
    if let Err(e) = &receipt {
        kotone_core::log::log(&format!("config: 撤销好了，回执没更新：{e}"));
    }
    Ok(outcome_json(&app, &outcome, receipt))
}
