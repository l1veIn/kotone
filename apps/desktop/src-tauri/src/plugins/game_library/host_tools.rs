//! 游戏库的委托工具（ADR 058 第 3 期：实现交还所属的块；ADR 069 把游戏库做成插件）：游戏配置（`profiles.*`）、在玩什么、
//! 列出 / 切过去 / 打开 / 关闭 / 装了哪些游戏（`game.*`）、复盘（`game.recap`）。外部 Agent、MCP、她经工具服务调到这里。
//! 由 [`crate::foundation::catalog::invoke_from`] 按能力目录里的 `owner` 交过来。

use serde::Deserialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::SharedState;

use kotone_tools::catalog as c;
use kotone_tools::host::HostError;

use super::{game_tools, games, recap};
use crate::foundation::catalog::{blocking, parse, to_json, HostResult, IdArgs, NoArgs};

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct RecapArgs {
    game: Option<String>,
    since_minutes: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GameFocusArgs {
    #[serde(default)]
    profile_id: Option<String>,
    #[serde(default)]
    process_name: Option<String>,
    #[serde(default)]
    title_contains: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GameIdArgs {
    profile_id: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct GameLaunchArgs {
    #[serde(default)]
    profile_id: Option<String>,
    #[serde(default)]
    installed_id: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct GameInstalledArgs {
    #[serde(default)]
    query: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProfileArgs {
    profile: kotone_core::profile::GameProfile,
}

/// `profiles.save` / `profiles.delete` 动了游戏配置里的两个开关（权限表里按游戏的规则，ADR 059）：除了玩家谁调都拒，返回原因。
/// 工具服务在问玩家之前查一次（`AppHost::player_only`），这里执行时再查一次。
pub(crate) fn profile_player_only(
    caller: &kotone_core::catalog::Caller,
    tool: &str,
    args: &Value,
) -> Option<String> {
    match tool {
        c::TOOL_PROFILES_SAVE => {
            let profile: kotone_core::profile::GameProfile =
                serde_json::from_value(args.get("profile")?.clone()).ok()?;
            let before = kotone_core::profile::get(&profile.id);
            kotone_core::permissions::profile_change_violation(
                caller,
                &kotone_core::permissions::store::table(),
                before.as_ref(),
                Some(&profile),
            )
        }
        c::TOOL_PROFILES_DELETE => {
            let id = args.get("id")?.as_str()?;
            let before = kotone_core::profile::get(id);
            kotone_core::permissions::profile_change_violation(
                caller,
                &kotone_core::permissions::store::table(),
                before.as_ref(),
                None,
            )
        }
        _ => None,
    }
}

/// `caller`：谁调的——外部 Agent 经 HTTP（CLI、MCP）来的，`game.state` 给它的那份去掉事件目录标了不给外部 Agent 的（ADR 057）。
pub(crate) async fn invoke(
    app: &AppHandle,
    tool: &str,
    args: Value,
    caller: &kotone_core::catalog::Caller,
) -> HostResult {
    match tool {
        c::TOOL_PROFILES_LIST => {
            let _: NoArgs = parse(tool, args)?;
            let active = app
                .state::<SharedState>()
                .settings
                .read()
                .unwrap()
                .active_profile_id
                .clone();
            Ok(json!({"profiles": crate::list_profiles(), "activeProfileId": active}))
        }
        c::TOOL_PROFILES_SAVE => {
            let ProfileArgs { profile } = parse(tool, args)?;
            let id = profile.id.clone();
            // 两个按游戏的开关是权限表里的规则：只有玩家能改（ADR 059）
            let before = kotone_core::profile::get(&id);
            if let Some(reason) = kotone_core::permissions::profile_change_violation(
                caller,
                &kotone_core::permissions::store::table(),
                before.as_ref(),
                Some(&profile),
            ) {
                return Err(HostError::PlayerOnly(format!("没有保存：{reason}")));
            }
            crate::save_profile(profile)?;
            crate::foundation::host_tools::notify_settings_changed(app);
            Ok(json!({"saved": id}))
        }
        c::TOOL_PROFILES_DELETE => {
            let IdArgs { id } = parse(tool, args)?;
            let before = kotone_core::profile::get(&id);
            if let Some(reason) = kotone_core::permissions::profile_change_violation(
                caller,
                &kotone_core::permissions::store::table(),
                before.as_ref(),
                None,
            ) {
                return Err(HostError::PlayerOnly(format!("没有删除：{reason}")));
            }
            let outcome = crate::delete_profile(id)?;
            crate::foundation::host_tools::notify_settings_changed(app);
            to_json(outcome)
        }
        c::TOOL_GAME_RECAP => {
            let RecapArgs {
                game,
                since_minutes,
            } = parse(tool, args)?;
            recap::recap_now(app, game, since_minutes, caller)
                .await
                .map_err(HostError::InvalidArguments)
        }
        c::TOOL_GAME_LIST => blocking(game_tools::list).await,
        c::TOOL_GAME_FOCUS => {
            let a: GameFocusArgs = if args.is_null() {
                GameFocusArgs::default()
            } else {
                parse(tool, args)?
            };
            blocking(move || {
                game_tools::focus(
                    a.profile_id.as_deref(),
                    a.process_name.as_deref(),
                    a.title_contains.as_deref(),
                )
            })
            .await
        }
        c::TOOL_GAME_LAUNCH => {
            let a: GameLaunchArgs = parse(tool, args)?;
            blocking(move || game_tools::launch(a.profile_id.as_deref(), a.installed_id.as_deref()))
                .await
        }
        c::TOOL_GAME_INSTALLED => {
            let a: GameInstalledArgs = if args.is_null() {
                GameInstalledArgs::default()
            } else {
                parse(tool, args)?
            };
            blocking(move || Ok(game_tools::installed(a.query.as_deref()))).await
        }
        c::TOOL_GAME_STATE => {
            let game = args
                .get("game")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|g| !g.is_empty());
            // 外部 Agent 看不到事件目录里不给它的事（同传翻好的一句……），她照旧看得到（包成数据块）
            Ok(games::state_json_for(app, game, caller))
        }
        c::TOOL_GAME_CLOSE => {
            let a: GameIdArgs = parse(tool, args)?;
            blocking(move || game_tools::close(&a.profile_id)).await
        }
        other => Err(HostError::Failed(format!("桌面端未实现工具 {other}"))),
    }
}
