//! 伙伴的委托工具（ADR 058 第 3 期：实现交还所属的块）：角色（`roles.*`）和她的连接
//! （`companion.status` / `companion.check`、一段时间里有几条记录 `companion.activity`；读游戏聊天 ADR 061 第 4 期挪进了地基的输出，入口 `game_chat.read`）。外部 Agent、MCP 经工具服务调到这里，和设置页、她自己
//! 调的是同一个实现。由 [`crate::foundation::catalog::invoke_from`] 按能力目录里的 `owner` 交过来。

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::AppHandle;

use kotone_tools::catalog as c;
use kotone_tools::host::HostError;

use super::{companion, roles};
use crate::foundation::catalog::{parse, HostResult, IdArgs, NoArgs};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivityArgs {
    since: u64,
    until: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RoleUpdateArgs {
    id: String,
    patch: kotone_agent::roles::RolePatch,
}

pub(crate) async fn invoke(
    app: &AppHandle,
    tool: &str,
    args: Value,
    caller: &kotone_core::catalog::Caller,
) -> HostResult {
    match tool {
        c::TOOL_ROLES_LIST => {
            let _: NoArgs = parse(tool, args)?;
            Ok(roles::list(app))
        }
        c::TOOL_ROLES_GET => {
            let IdArgs { id } = parse(tool, args)?;
            roles::get(app, &id).map_err(HostError::InvalidArguments)
        }
        c::TOOL_ROLES_SWITCH => {
            let IdArgs { id } = parse(tool, args)?;
            roles::switch(app, &id).map_err(HostError::InvalidArguments)
        }
        c::TOOL_ROLES_CREATE => {
            let patch: kotone_agent::roles::RolePatch = parse(tool, args)?;
            roles::create(app, patch).map_err(HostError::InvalidArguments)
        }
        c::TOOL_ROLES_UPDATE => {
            let RoleUpdateArgs { id, patch } = parse(tool, args)?;
            roles::update(app, &id, patch).map_err(HostError::InvalidArguments)
        }
        c::TOOL_ROLES_DELETE => {
            let IdArgs { id } = parse(tool, args)?;
            roles::delete(app, &id).map_err(HostError::InvalidArguments)
        }
        c::TOOL_COMPANION_STATUS => {
            let _: NoArgs = parse(tool, args)?;
            Ok(companion::status(app))
        }
        c::TOOL_COMPANION_ACTIVITY => {
            let ActivityArgs { since, until } = parse(tool, args)?;
            let app = app.clone();
            let automation = match caller {
                kotone_core::catalog::Caller::Automation { id, .. } => Some(id.clone()),
                _ => None,
            };
            crate::foundation::catalog::blocking(move || {
                Ok(super::match_log::activity(
                    &app,
                    since,
                    until,
                    automation.as_deref(),
                ))
            })
            .await
        }
        c::TOOL_COMPANION_CHECK => {
            let _: NoArgs = parse(tool, args)?;
            let task_app = app.clone();
            tauri::async_runtime::spawn(async move {
                match companion::self_check(&task_app).await {
                    Ok(check) => crate::foundation::bus::publish_kotone(
                        "companion.check.finished",
                        json!({"check": check}),
                    ),
                    Err(message) => crate::foundation::bus::publish_kotone(
                        "companion.check.failed",
                        json!({"message": message}),
                    ),
                }
            });
            Ok(json!({"status": "started"}))
        }
        other => Err(HostError::Failed(format!("桌面端未实现工具 {other}"))),
    }
}
