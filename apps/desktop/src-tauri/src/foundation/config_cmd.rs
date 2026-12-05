//! 配置目录的五个能力（ADR 073 第 2 期）的桌面端：`config.search` / `config.set` / `config.diff` / `config.revert` /
//! `output.recent`。逻辑都在 `kotone_core::config::ops`、`kotone_core::output::recent`（纯逻辑，有单元测试和端到端测试），
//! 这里只做这几件事：
//!
//! - **拼这一刻的整份目录**（[`catalog`]，ADR 073 第 3 期）：地基的 + 插件桥里插件的设置（清单 `[[settings.fields]]`）+ 自动化库
//!   里插件带的自动化的参数（`[[params]]`）。插件装上 / 卸载 / 升级、实例增删以后跟着变：每次用的时候现拼，不另存一份；
//! - 存交给各自原来的保存路径（[`Desktop`]）：地基的是设置页的**同一个**保存事务（`update_settings_expecting`：校验、热更新、
//!   热键重新登记、说话队列换参数、只存非默认、通知打开着的设置窗口刷新）；插件的设置是插件页「设置」表单那一条
//!   （`PluginHost::save_settings`：保存前测试、写、通知插件 `settings_changed`）；自动化的参数是「自动化」页那一条
//!   （`automation::set_instance`：库里存好、热更新）；插件带的自动化那一条的开关（收尾小修 11c）是「自动化」页那个开关同一条路；
//! - 插件的设置、自动化的参数的权限补一道（[`params_permitted`]，照 `automation.set_params`）；
//! - 改好以后在当前会话落一张带「撤销」的回执（`companion::agent::post_config_receipt`，ADR 073“玩家定的”第一条：必出）；
//! - 玩家点回执上的「撤销」（[`config_undo`]）= 玩家调 `config.revert{change_id}`（`Caller::Player`），回执原地更新成“已撤销”；
//! - `automation.set_params` 是 `config.set` 的薄封装（在自动化那一块：`automation::config::set_params`，[`set`]）；
//! - 设置页的“查找设置”（[`config_catalog_search`]）：只读地查这一份目录。

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager};

use kotone_core::catalog::Caller;
use kotone_core::config::history::History;
use kotone_core::config::ops::{self, Outcome, RevertTarget, SetChange};
use kotone_core::config::registry::{self, Entry, Registry};
use kotone_plugin::host::PluginHost;
use kotone_tools::catalog as c;
use kotone_tools::host::HostError;

use super::catalog::{parse, HostResult};

/// 这一刻的整份配置目录（ADR 073 第 3 期“一份目录，三个命名空间”）：地基的 + 插件桥里每个插件的设置 + 自动化库里插件带的自动化
/// 的参数。插件装上 / 卸载 / 升级、实例增删以后跟着变（每次用的时候现拼）。
pub(crate) fn catalog_of(host: Option<&PluginHost>, automations: Vec<Entry>) -> Registry {
    let mut more = host.map(PluginHost::config_entries).unwrap_or_default();
    more.extend(automations);
    registry::with_foundation(more)
}

pub(crate) fn catalog(app: &AppHandle) -> Registry {
    let (automations, _) = crate::automation::config_parts(app);
    catalog_of(crate::plugins::host::host(), automations)
}

/// 变更历史：判 `secret` 照这一份整目录（插件的设置、自动化的参数照目录判，查不到的才当它是）。
pub(crate) fn history(registry: &Registry) -> History {
    History::open().with_registry(Arc::new(registry.clone()))
}

/// 现在的样子（[`registry::snapshot`]）：整份设置 + 自动化实例改过的参数 + 凭据库里存着的插件 `secret` 的键。
pub(crate) fn snapshot_of(
    settings: &kotone_core::settings::Settings,
    host: Option<&PluginHost>,
    params: Map<String, Value>,
) -> Value {
    registry::snapshot(
        serde_json::to_value(settings).unwrap_or(Value::Null),
        params,
        host.map(PluginHost::secrets_set).unwrap_or_default(),
    )
}

/// 存进桌面端：地基的和设置页同一个保存事务，插件的设置和插件页同一条路，自动化的参数和「自动化」页同一条路。
struct Desktop {
    app: AppHandle,
}

/// 桌面端的存放处（`config.set` 存进去的那几条路）。
pub(crate) fn store(app: &AppHandle) -> impl ops::Store {
    Desktop { app: app.clone() }
}

impl ops::Store for Desktop {
    fn settings(&self) -> Value {
        let (_, params) = crate::automation::config_parts(&self.app);
        registry::with_switches(
            snapshot_of(
                &crate::get_settings(self.app.state()),
                crate::plugins::host::host(),
                params,
            ),
            crate::automation::config_switches(&self.app),
        )
    }

    /// 试存：设置合上补丁、照助手和输出的规矩查一遍（`config.set` 能改的白名单都在这两块里），不存。
    fn preview(&self, patch: &Value) -> Result<Value, String> {
        let next = ops::merged(&crate::get_settings(self.app.state()), patch)?;
        serde_json::to_value(next).map_err(|e| format!("序列化配置失败: {e}"))
    }

    fn apply(&self, patch: &Value, expect: &[(String, Value)]) -> Result<Value, String> {
        let updated = crate::foundation::settings_cmd::update_settings_expecting(
            &self.app,
            patch.clone(),
            expect,
        )?;
        serde_json::to_value(updated).map_err(|e| format!("序列化配置失败: {e}"))
    }

    fn apply_plugin(&self, plugin: &str, values: &Map<String, Value>) -> Result<(), String> {
        let host = crate::plugins::host::host().ok_or("插件桥还没起来")?;
        save_plugin_settings(host, plugin, values)
    }

    fn restore_plugin(&self, plugin: &str, values: &Map<String, Value>) -> Result<(), String> {
        let host = crate::plugins::host::host().ok_or("插件桥还没起来")?;
        restore_plugin_settings(host, plugin, values)
    }

    /// 「自动化」页那一条（库里存好、热更新、通知界面）。
    fn apply_params(&self, automation: &str, params: &Map<String, Value>) -> Result<(), String> {
        crate::automation::set_instance(&self.app, automation, None, Some(params)).map(|_| ())
    }

    /// 「自动化」页那个开关同一条路（收尾小修 11c：库里存好、热更新、`kotone://automations-updated` 让界面跟着变）。
    fn apply_switch(&self, automation: &str, enabled: bool) -> Result<(), String> {
        crate::automation::set_instance(&self.app, automation, Some(enabled), None).map(|_| ())
    }
}

/// 插件的几项设置经插件页「设置」表单那一条存（`PluginHost::save_settings`：查、保存前测试、写、通知插件 `settings_changed`、通知
/// 插件页开着的表单重新读）。`secret` 不经这里（凭据只由玩家在表单里填）。要在阻塞线程里调（[`blocking`]），这里等它存完。
pub(crate) fn save_plugin_settings(
    host: &PluginHost,
    plugin: &str,
    values: &Map<String, Value>,
) -> Result<(), String> {
    let change = kotone_plugin::host::settings::SettingsChange {
        values: values.clone(),
        secrets: Default::default(),
    };
    tauri::async_runtime::block_on(host.save_settings(plugin, change))
        .map_err(|e| e.to_string())
        .map(|_| ())
}

/// 存到一半失败往回退：插件的这几项按原样写回改之前的值（短名 → 值，null = 不再存），合进它现在存着的那份。走
/// `PluginHost::restore_settings`：不查、不跑保存前测试，照样通知插件 `settings_changed`。要在阻塞线程里调。
pub(crate) fn restore_plugin_settings(
    host: &PluginHost,
    plugin: &str,
    values: &Map<String, Value>,
) -> Result<(), String> {
    let mut stored = host.stored_settings(plugin);
    for (short, value) in values {
        if value.is_null() {
            stored.values.remove(short);
        } else {
            stored.values.insert(short.clone(), value.clone());
        }
    }
    tauri::async_runtime::block_on(host.restore_settings(plugin, stored)).map_err(|e| e.to_string())
}

/// 改配置的那一段（读 → 校验 → 记 → 存）放到阻塞线程里跑：插件的设置要等插件（保存前测试），不能卡住异步线程。
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, HostError> + Send + 'static,
) -> Result<T, HostError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| HostError::Failed(format!("改配置没跑完：{e}")))?
}

/// 插件的设置、自动化的参数（ADR 073 第 3 期，最保守、待玩家定）：权限照 `automation.set_params` 再判一次。她的端口、工具服务在
/// 问之前已经带着它判过（`Request::also`，要问的问过了）；这里补那两处看不到的：
///
/// - 程序里（自动化的 `tool()`）：`automation.set_params` 程序里调不了，所以程序也不能经 `config.set` / `config.revert` 改这些；
///   只有 **Kotone 自带插件**带的自动化改**同一个插件**带的自动化的参数（`automation.<插件>.…`）放行（ADR 070 第 2 期；照插件
///   宿主里的 transport 认，不写插件名），放行以后照样过下面那道规则；
/// - 规则在问完以后又改成禁止的：拒（玩家把 `automation.set_params` 设成禁止的，自带插件的自动化也拒）。
///
/// 玩家自己（回执上的「撤销」）、Kotone 自己不拦。`is_switch` 认插件带的自动化那一条的开关（`switch_in`：照目录里登记的那一项，
/// 不照键名猜——参数里也可能有叫 `enabled` 的）。
pub(crate) fn params_permitted(
    tool: &str,
    caller: &Caller,
    keys: &[String],
    is_switch: &dyn Fn(&str) -> bool,
) -> Result<(), HostError> {
    if !ops::touches_plugins_or_automations(keys) || caller.is_player() {
        return Ok(());
    }
    if matches!(caller, Caller::Kotone) {
        return Ok(());
    }
    let kotone_own = crate::automation::grants::kotone_own(caller);
    params_permitted_in(
        tool,
        caller,
        keys,
        kotone_own,
        &kotone_core::permissions::store::table(),
        is_switch,
    )
}

/// [`params_permitted`] 在桌面端用的 `is_switch`：要用到时才拼一次整份目录（多半用不到：只有程序改插件的那几个键时才看）。
fn lazy_switch(app: &AppHandle) -> impl Fn(&str) -> bool + '_ {
    let registry = std::cell::OnceCell::new();
    move |key| {
        registry
            .get_or_init(|| catalog(app))
            .get(key)
            .is_some_and(Entry::is_switch)
    }
}

/// 这个键是不是插件带的自动化那一条的开关（照目录里登记的那一项认：参数里也有叫 `enabled` 的，第二批审查）。
#[cfg(test)]
pub(crate) fn switch_in(registry: &Registry) -> impl Fn(&str) -> bool + '_ {
    |key| registry.get(key).is_some_and(Entry::is_switch)
}

/// [`params_permitted`] 照给的表判（测试直接用）：`kotone_own` 是这段程序是不是 Kotone 自带插件带的自动化；`is_switch` 认开关
/// （`switch_in`）。
pub(crate) fn params_permitted_in(
    tool: &str,
    caller: &Caller,
    keys: &[String],
    kotone_own: bool,
    table: &kotone_core::permissions::Table,
    is_switch: &dyn Fn(&str) -> bool,
) -> Result<(), HostError> {
    if !ops::touches_plugins_or_automations(keys) || caller.is_player() {
        return Ok(());
    }
    if matches!(caller, Caller::Kotone) {
        return Ok(());
    }
    // Kotone 自带插件带的自动化改同一个插件带的自动化的参数（ADR 070 第 2 期：语音输入的“开关文字处理”“换一种处理”改“语音输入”
    // 那条的参数）：插件自己的数据，照样记变更历史、出能撤销的回执。别的键（插件设置、别的插件的自动化）、第三方插件照旧拒
    let own_params = match caller {
        Caller::Automation {
            author: kotone_core::catalog::Author::Plugin { id },
            ..
        } if kotone_own => {
            // 开关（收尾小修 11c）不算：程序里不能开关自动化，只有参数放行
            let own = format!("automation.{id}.");
            !keys.is_empty() && keys.iter().all(|k| k.starts_with(&own) && !is_switch(k))
        }
        _ => false,
    };
    if matches!(caller, Caller::Automation { .. }) && !own_params {
        return Err(HostError::PlayerOnly(format!(
            "程序里不能经 {tool} 改插件的设置和自动化的参数（和 automation.set_params 一样，程序里调不了）"
        )));
    }
    let effects = [kotone_core::catalog::host::WRITES_CONFIG];
    let request = kotone_core::permissions::Request::new(tool, &effects)
        .with_also(Some(ops::params_request()));
    let denied = match table.decide(caller, &request) {
        kotone_core::permissions::Decision::Deny { reason } => Some(reason),
        // 插件带的自动化那一行（ADR 067 两档）里没有“改参数”的禁止：玩家在「设置 → 权限」里把 automation.set_params 设成禁止的，
        // 它也照着拒
        _ if own_params
            && table
                .companion
                .rules
                .get(kotone_core::catalog::host::TOOL_AUTOMATION_SET_PARAMS)
                == Some(&kotone_core::permissions::Rule::Deny) =>
        {
            Some("用户设置为禁止".to_string())
        }
        _ => None,
    };
    match denied {
        Some(reason) => Err(HostError::PlayerOnly(format!(
            "没有执行：{reason}（插件的设置、自动化的参数照 automation.set_params 的规则）"
        ))),
        None => Ok(()),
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

/// 改好以后放回执；撤销的是某一次的话，那一次的回执原地更新成“已撤销”。什么都没改（没有 `change_id`）不放。存到一半失败、
/// 有几项没退回去（[`Outcome::failed`]）：那几项照常放一张回执（玩家能撤），撤销的那一次不标“已撤销”（没撤完）。
pub(crate) fn post_receipts(
    app: &AppHandle,
    outcome: &Outcome,
    by: &Caller,
    reason: &str,
) -> Result<(), String> {
    let Some(change_id) = outcome.change_id.as_deref() else {
        return Ok(());
    };
    let mut errors = Vec::new();
    let partial = outcome.failed.is_some();
    if let Some(undone) = outcome.reverts.as_deref().filter(|_| !partial) {
        if let Err(e) = mark_undone(app, undone, by, change_id) {
            errors.push(e);
        }
    }
    // 玩家自己点的「撤销」只更新原来那张（不另放一张）
    if *by != Caller::Player || outcome.reverts.is_none() || partial {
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
    let registry = catalog(app);
    let history = history(&registry);
    let Some(was) = ops::recorded(&registry, &history, undone) else {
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
    match tool {
        c::TOOL_CONFIG_SEARCH => {
            let SearchArgs {
                query,
                scope,
                only_modified,
            } = parse(tool, args)?;
            let registry = catalog(app);
            let settings = ops::Store::settings(&Desktop { app: app.clone() });
            let found = ops::search(
                &registry,
                &settings,
                &query,
                scope.as_deref(),
                only_modified,
            );
            serde_json::to_value(found).map_err(|e| HostError::Failed(e.to_string()))
        }
        c::TOOL_CONFIG_DIFF => {
            let ScopeArgs { scope } = parse(tool, args)?;
            let registry = catalog(app);
            let settings = ops::Store::settings(&Desktop { app: app.clone() });
            Ok(ops::diff(
                &registry,
                &settings,
                &history(&registry),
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
            let keys: Vec<String> = changes.iter().map(|c| c.key.clone()).collect();
            params_permitted(tool, caller, &keys, &lazy_switch(app))?;
            let outcome = set(app, caller, changes, reason.clone()).await?;
            let receipt = post_receipts(app, &outcome, caller, reason.trim());
            Ok(outcome_json(app, &outcome, receipt))
        }
        c::TOOL_CONFIG_REVERT => {
            let keys = ops::touched_keys(tool, &args, &history(&catalog(app)));
            params_permitted(tool, caller, &keys, &lazy_switch(app))?;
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
            let (outcome, reason) = revert(app, target, caller.clone(), reason).await?;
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

/// `config.set`（在阻塞线程里：插件的设置要等插件）。
pub(crate) async fn set(
    app: &AppHandle,
    caller: &Caller,
    changes: Vec<SetChange>,
    reason: String,
) -> Result<Outcome, HostError> {
    let app = app.clone();
    let caller = caller.clone();
    blocking(move || {
        let registry = catalog(&app);
        ops::set(
            &registry,
            &Desktop { app: app.clone() },
            &history(&registry),
            &caller,
            &changes,
            &reason,
        )
        .map_err(rejected)
    })
    .await
}

/// 撤销（工具、回执上的「撤销」都走这里；在阻塞线程里）：返回结果和记进历史的原因。
async fn revert(
    app: &AppHandle,
    target: RevertTarget,
    caller: Caller,
    reason: Option<String>,
) -> Result<(Outcome, String), HostError> {
    let app = app.clone();
    blocking(move || {
        let registry = catalog(&app);
        let history = history(&registry);
        let outcome = ops::revert(
            &registry,
            &Desktop { app: app.clone() },
            &history,
            &caller,
            &target,
            reason.as_deref(),
        )
        .map_err(rejected)?;
        let reason = outcome
            .change_id
            .as_deref()
            .and_then(|id| history.find(id).first().map(|l| l.reason.clone()))
            .unwrap_or_default();
        Ok((outcome, reason))
    })
    .await
}

/// 回执上的「撤销」（ADR 073 第 2 期）：玩家调 `config.revert{change_id}`（记成 `Caller::Player`），那张回执原地更新成
/// “已撤销”。撤不了（之后又改过、历史轮转掉了）把原因交回界面显示在回执上。
#[tauri::command]
pub(crate) async fn config_undo(app: AppHandle, change_id: String) -> Result<Value, String> {
    let target = RevertTarget::Change(change_id.trim().to_string());
    let (outcome, reason) =
        revert(&app, target, Caller::Player, None)
            .await
            .map_err(|e| match e {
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

/// 设置页的“查找设置”（ADR 073“玩家能看到什么变化”第二条，第 3 期）：只读地查这一刻的整份目录（地基的、插件的设置、插件带的
/// 自动化的参数），给说明、现在的值、默认值、改没改过；`secret` 一律 `***`。改值不在这里：界面跳到它原来的位置。拼目录、读
/// 现在的值（插件的设置、凭据库里存着哪些）放到阻塞线程里跑，不占主线程。
#[tauri::command]
pub(crate) async fn config_catalog_search(
    app: AppHandle,
    query: String,
    only_modified: Option<bool>,
) -> Result<ops::SearchResult, String> {
    blocking(move || {
        let registry = catalog(&app);
        let settings = ops::Store::settings(&Desktop { app: app.clone() });
        let mut found = ops::search(
            &registry,
            &settings,
            &query,
            None,
            only_modified.unwrap_or(false),
        );
        // 只给伙伴看的那句不给界面
        for field in &mut found.fields {
            if let Some(field) = field.as_object_mut() {
                field.remove("agentNote");
            }
        }
        Ok(found)
    })
    .await
    .map_err(|e| match e {
        HostError::InvalidArguments(m)
        | HostError::Failed(m)
        | HostError::Busy(m)
        | HostError::PlayerOnly(m) => m,
    })
}
