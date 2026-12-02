//! 插件带的自动化的参数和配置目录（ADR 073 第 3 期）：`automation.set_params` 是 `config.set` 的薄封装——`{id, params}` 换成
//! `automation.<id>.<参数>` 那几项，交给地基 `config.set` 的同一段逻辑（`foundation::config_cmd::set`：记变更历史、出带「撤销」的
//! 回执、存回自动化库）。地基不碰脚本引擎，校验参数值（`kotone_script::bundled::check_value`）在这里。

use serde_json::{Map, Value};
use tauri::AppHandle;

use kotone_core::catalog::Caller;
use kotone_core::config::history::History;
use kotone_core::config::ops::{self, SetChange};
use kotone_core::config::registry::Registry;
use kotone_tools::host::HostError;

use crate::foundation::config_cmd;

/// `automation.set_params` 的 `{id, params}` 换成 `config.set` 的几项（`automation.<id>.<参数>`；null = 插件的默认值）。只对插件
/// 带的自动化（别的照以前的话拒），不认识的参数、放不进的值照以前的话拒（[`kotone_script::bundled::check_value`]）。
pub(crate) fn params_changes(
    registry: &Registry,
    library: &kotone_script::library::AutomationLibrary,
    id: &str,
    params: &Map<String, Value>,
) -> Result<Vec<SetChange>, String> {
    library.check_instance(id)?;
    let mut changes = Vec::new();
    for (name, value) in params {
        let key = format!("automation.{id}.{name}");
        let Some(entry) = registry.get(&key) else {
            let automation = library
                .get(id)
                .map(|a| a.name)
                .unwrap_or_else(|| id.to_string());
            return Err(format!("「{automation}」没有名为 {name} 的参数"));
        };
        let value = if value.is_null() {
            entry.spec.default.clone().unwrap_or(Value::Null)
        } else {
            kotone_script::bundled::check_value(&entry.spec, value)?;
            value.clone()
        };
        changes.push(SetChange { key, value });
    }
    Ok(changes)
}

/// 薄封装记进变更历史、回执的原因。
pub(crate) const SET_PARAMS_REASON: &str = "automation.set_params";

/// `automation.set_params`（ADR 067 第 2 期）是 `config.set` 的薄封装（ADR 073 第 3 期）：`{id, params}` 换成
/// `automation.<id>.<参数>` 那几项（null = 插件的默认值）交给 `config.set` 的同一段逻辑——记变更历史、出带「撤销」的回执。
/// 对外照旧：只对插件带的自动化（别的照以前的话拒），不认识的参数、放不进的值照以前的话拒，一次改几个都行（不套 `config.set`
/// 一次 10 项的上限），存不进去的话和以前一字不差（不加“一项都没改：”），返回改好以后的自动化（`automation.get` 的样子）。
/// 新多出来的失败只有一种：变更历史记不上就整个不改（改了却撤销不了不行），能力说明里写了。另外和 `config.set` 一样，文件夹、
/// 文件路径类的参数不能经这里改（最保守、待玩家定）。权限在它自己的关口判过了（`automation.set_params` 那一条），这里不再判。
pub(crate) async fn set_params(
    app: &AppHandle,
    caller: &Caller,
    id: &str,
    params: Map<String, Value>,
) -> Result<Value, String> {
    let library = super::library(app)?;
    let (worker, who, instance) = (app.clone(), caller.clone(), id.to_string());
    let outcome = config_cmd::blocking(move || {
        let registry = config_cmd::catalog(&worker);
        set_params_with(
            &registry,
            &config_cmd::store(&worker),
            &config_cmd::history(&registry),
            &library,
            &who,
            &instance,
            &params,
            &|p| super::set_instance(&worker, &instance, None, Some(p)).map(drop),
        )
        .map_err(HostError::Failed)
    })
    .await
    .map_err(|e| match e {
        HostError::InvalidArguments(m)
        | HostError::Failed(m)
        | HostError::Busy(m)
        | HostError::PlayerOnly(m) => m,
    })?;
    if let Some(outcome) = outcome {
        if let Err(e) = config_cmd::post_receipts(app, &outcome, caller, SET_PARAMS_REASON) {
            kotone_core::log::log(&format!("config: {id} 的参数改好了，回执没放上：{e}"));
        }
    }
    super::get(app, id)
}

/// 什么都没改时照以前调一次自动化库的 `set_instance`（给它的参数）。
pub(crate) type Touch<'a> = dyn Fn(&Map<String, Value>) -> Result<(), String> + 'a;

/// 薄封装不碰界面的那一段（测试直接比它和以前那条路的对外结果）：照以前的话拒，换成几项交给 `config.set` 的同一段逻辑
/// （[`ops::set_any_count`]），存不进去的话去掉“一项都没改：”还原成存放处原来的话。什么都没给、都已经是这个值了：照以前调一次
/// `touch`（自动化库的 `set_instance`：也清掉“升级后重置了”那行字），没有要放的回执（None）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn set_params_with(
    registry: &Registry,
    store: &dyn ops::Store,
    history: &History,
    library: &kotone_script::library::AutomationLibrary,
    caller: &Caller,
    id: &str,
    params: &Map<String, Value>,
    touch: &Touch<'_>,
) -> Result<Option<ops::Outcome>, String> {
    let changes = params_changes(registry, library, id, params)?;
    if changes.is_empty() {
        touch(params)?;
        return Ok(None);
    }
    let outcome = ops::set_any_count(
        registry,
        store,
        history,
        caller,
        &changes,
        SET_PARAMS_REASON,
    )
    .map_err(|e| match e.strip_prefix(ops::NOTHING_CHANGED) {
        Some(why) => why.to_string(),
        None => e,
    })?;
    if outcome.change_id.is_none() {
        touch(&Map::new())?;
        return Ok(None);
    }
    Ok(Some(outcome))
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
