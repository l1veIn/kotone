//! 权限表里外部 Agent 那几行（ADR 059 第 2 期）：列出这次运行里连进来过的连接和玩家设过完全信任的连接，玩家在页面上把一条
//! 连接设成（或取消）完全信任。只有界面能调这两个命令——它们不在能力目录里，外部 Agent、伙伴、自动化都碰不到；完全信任也不在
//! 设置里，`settings.update` 改不了。「设置 → 权限」页（第 3 期）用它们。

use std::collections::BTreeMap;

use serde_json::{json, Value};
use tauri::AppHandle;

/// 外部 Agent 的连接：这次运行里连进来过的（名字、最后一次的时间）和玩家设过完全信任的（`fullTrust`），按连接编号合在一起。
#[tauri::command]
pub(crate) fn permissions_external_agents(app: AppHandle) -> Value {
    let mut rows: BTreeMap<String, Value> = BTreeMap::new();
    for (connection, row) in kotone_core::permissions::store::table()
        .external_agents
        .iter()
    {
        rows.insert(
            connection.clone(),
            json!({"connection": connection, "agent": row.name, "fullTrust": row.full_trust, "lastSeenMs": null}),
        );
    }
    if let Some(service) = crate::exits::tool_service::service(&app) {
        for seen in service.external_connections() {
            let entry = rows.entry(seen.connection.clone()).or_insert_with(
                || json!({"connection": seen.connection, "agent": seen.agent, "fullTrust": false}),
            );
            entry["lastSeenMs"] = json!(seen.last_seen_ms);
            entry["agent"] = json!(seen.agent);
            entry["kept"] = json!(seen.kept);
        }
    }
    Value::Array(rows.into_values().collect())
}

/// 玩家把一条外部 Agent 的连接设成（或取消）完全信任：之后这条连接上的调用不再问。认的是连接，不是名字。凭证是客户端记着的
/// 连接（`KOTONE_AGENT_CONNECTION`）写进权限表；进程随机生成的只在这次运行里有效（进程没了它就不会再来，不写盘）。
#[tauri::command]
pub(crate) fn permissions_set_external_trust(
    app: AppHandle,
    connection: String,
    agent: String,
    trusted: bool,
) -> Result<(), String> {
    if !connection.starts_with("c-") || connection.len() > 64 {
        return Err("不认识这条连接".into());
    }
    let kept = crate::exits::tool_service::service(&app).is_some_and(|service| {
        service
            .external_connections()
            .iter()
            .any(|c| c.connection == connection && c.kept)
    });
    let stored = kotone_core::permissions::store::table()
        .external_agents
        .contains_key(&connection);
    if kept || (stored && !trusted) {
        kotone_core::permissions::store::set_external_trust(&connection, &agent, trusted);
    }
    if !kept {
        kotone_core::permissions::store::set_session_trust(&connection, &agent, trusted);
    }
    kotone_core::log::log(&format!(
        "permissions: 玩家把外部 Agent「{agent}」（{connection}）设成{}{}",
        if trusted { "完全信任" } else { "先问" },
        if kept {
            ""
        } else {
            "（只在这次运行里）"
        }
    ));
    Ok(())
}
