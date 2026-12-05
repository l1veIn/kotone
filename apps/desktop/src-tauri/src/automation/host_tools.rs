//! 自动化的委托工具（ADR 058 第 3 期：实现交还所属的块）：运行、保存、看、停（`automation.*`）。外部 Agent、MCP、她经工具服务
//! 调到这里，和「自动化」页调的是同一个实现。由 [`crate::foundation::catalog::invoke_from`] 按能力目录里的 `owner` 交过来。

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::AppHandle;

use kotone_core::catalog::Caller;
use kotone_tools::catalog as c;
use kotone_tools::host::HostError;

use crate::foundation::catalog::{parse, HostResult, NoArgs};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AutomationRunArgs {
    /// 临时程序（与 `id` 二选一）。
    #[serde(default)]
    source: Option<String>,
    /// 已保存的自动化。
    #[serde(default)]
    id: Option<String>,
    /// 已保存自动化的入参（按它的声明校验）。
    #[serde(default)]
    args: Option<serde_json::Map<String, Value>>,
    #[serde(default)]
    name: Option<String>,
    /// 延迟几秒后开始（与 `at` 二选一；都不传 = 立即）。
    #[serde(default)]
    delay_seconds: Option<u64>,
    /// 指定开始时刻（Unix 毫秒）。
    #[serde(default)]
    at: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AutomationRunsArgs {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AutomationIdArgs {
    id: String,
}

/// `automation.set_params`（ADR 067 第 2 期）：插件带的自动化的参数。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AutomationSetParamsArgs {
    id: String,
    params: serde_json::Map<String, Value>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AutomationStopArgs {
    #[serde(default)]
    id: Option<String>,
}

/// 自动化相关错误的分类：名额满 = BUSY；运行环境问题（没有前台游戏、存储失败等）= FAILED；
/// 其余是调用方给的内容不对 = INVALID_ARGUMENTS。
pub(super) fn automation_error(e: String) -> HostError {
    // 发起方那一行不让（收尾小修 11e，`grants::initiators_allow`）：要玩家在「设置 → 权限」改，照 PERMISSION_DENIED 交回
    if let Some(reason) = e
        .strip_prefix(kotone_core::permissions::PERMISSION_DENIED)
        .filter(|_| e.contains(crate::automation::grants::INITIATOR_REFUSED))
    {
        return HostError::PlayerOnly(reason.trim_start_matches('：').to_string());
    }
    if e.contains("最多同时运行") {
        HostError::Busy(e)
    } else if e.contains("前台")
        || e.contains("尚未就绪")
        || e.contains("不可用")
        || e.contains("已关闭")
        || e.contains("无法启动")
        || ["写入", "保存", "创建", "读取"]
            .iter()
            .any(|p| e.starts_with(p))
    {
        HostError::Failed(e)
    } else {
        HostError::InvalidArguments(e)
    }
}

/// `caller`：谁调的（她、后台的事、外部 Agent……，ADR 059 第 1 期起分得开）：运行、安排的执行记录记成它。
pub(crate) async fn invoke(
    app: &AppHandle,
    tool: &str,
    args: Value,
    caller: &Caller,
) -> HostResult {
    match tool {
        c::TOOL_AUTOMATION_RUN => {
            let AutomationRunArgs {
                source,
                id,
                args: run_args,
                name,
                delay_seconds,
                at,
            } = parse(tool, args)?;
            let now = kotone_core::clock::now_ms();
            let due = match (delay_seconds, at) {
                (Some(_), Some(_)) => {
                    return Err(HostError::InvalidArguments(
                        "delaySeconds 与 at 只能给一个".into(),
                    ))
                }
                (Some(d), None) if d > kotone_script::schedule::MAX_DELAY_SECONDS => {
                    return Err(HostError::InvalidArguments(
                        "delaySeconds 最多 604800（7 天）".into(),
                    ))
                }
                (Some(d), None) => now + d * 1_000,
                (None, Some(at)) => at,
                (None, None) => now,
            };
            match (id, source) {
                (Some(id), None) => crate::automation::run_saved(
                    app,
                    caller,
                    &id,
                    &run_args.unwrap_or_default(),
                    due,
                ),
                (None, Some(source)) if run_args.is_none() => crate::automation::start(
                    app,
                    caller,
                    crate::automation::ProgramRequest {
                        name: name.as_deref().unwrap_or("Agent 自动化"),
                        source: &source,
                        automation_id: None,
                        args: Default::default(),
                    },
                    due,
                ),
                (None, Some(_)) => Err("args 只能和 id（已保存的自动化）一起用".into()),
                _ => Err("id 与 source 要给且只给一个".into()),
            }
            .map_err(automation_error)
        }
        c::TOOL_AUTOMATION_RUNS => {
            let _: AutomationRunsArgs = if args.is_null() {
                AutomationRunsArgs::default()
            } else {
                parse(tool, args)?
            };
            crate::automation::list(app).map_err(HostError::Failed)
        }
        c::TOOL_AUTOMATION_SAVE => {
            let draft: kotone_script::library::AutomationDraft = parse(tool, args)?;
            crate::automation::save(app, draft, kotone_script::library::CreatedBy::Agent)
                .map_err(automation_error)
        }
        c::TOOL_AUTOMATION_GET => {
            let AutomationIdArgs { id } = parse(tool, args)?;
            crate::automation::get(app, &id).map_err(automation_error)
        }
        c::TOOL_AUTOMATION_LIST => {
            if !args.is_null() {
                let _: NoArgs = parse(tool, args)?;
            }
            crate::automation::list_saved(app).map_err(automation_error)
        }
        c::TOOL_AUTOMATION_DELETE => {
            let AutomationIdArgs { id } = parse(tool, args)?;
            crate::automation::delete(app, &id)
                .map(|deleted| json!({"deleted": deleted}))
                .map_err(automation_error)
        }
        c::TOOL_AUTOMATION_SET_PARAMS => {
            let AutomationSetParamsArgs { id, params } = parse(tool, args)?;
            // ADR 073 第 3 期：`config.set` 的薄封装（记变更历史、出带「撤销」的回执），对外照旧
            super::config::set_params(app, caller, &id, params)
                .await
                .map_err(automation_error)
        }
        c::TOOL_AUTOMATION_STOP => {
            let AutomationStopArgs { id } = if args.is_null() {
                AutomationStopArgs::default()
            } else {
                parse(tool, args)?
            };
            Ok(
                json!({"stopped": crate::automation::stop(app, id.as_deref(), "工具 automation.stop")}),
            )
        }
        other => Err(HostError::Failed(format!("桌面端未实现工具 {other}"))),
    }
}
