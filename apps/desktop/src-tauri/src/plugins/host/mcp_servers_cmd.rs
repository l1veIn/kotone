//! 第三方插件（MCP 服务器）的命令（MCP 方案第 2 期，给插件页的“加 MCP 服务器”和卡片用；ADR 065 第 5 期挪到 `plugins/host/`，
//! 第三方插件由插件桥的新宿主起）：
//!
//! - `mcp_servers_preview`：粘贴的配置 → 候选（建议的 id、信任提示要的事实、会搬进凭据库的 Key、提醒）；
//! - `mcp_servers_import_sources`：Claude Desktop、VS Code 的配置文件里有哪些服务器（同样是候选）；
//! - `mcp_server_add`：玩家看过信任提示、同意了：明文的 Key 搬进凭据库、写进 `mcp.json`、打开开关、记下信任；
//! - `mcp_server_remove`、`mcp_server_trust`、`mcp_server_reconnect`、`mcp_server_set_key`、`mcp_servers_reload`；
//! - `mcp_servers_status`：`mcp.json` 读不出来的原因、没加进来的项（名字和 Kotone 的撞了、不能当 id）。
//!
//! 开关不另开命令：和内置插件一样走设置 `plugins.<id>.enabled`。插件清单在 `plugins_list`（每项多一个 `remote`）。

use serde_json::{json, Value};
use tauri::AppHandle;

use kotone_plugin::host::third_party::{import, McpFile, ServerSpec, CACHE_FILE, TRUST_KEY};

use super::third_party;

/// id 已经被用了：别的第三方插件，或者本体、内置插件（`check_new_id`）。
fn taken(id: &str) -> bool {
    third_party::is_remote(id) || third_party::check_new_id(id).is_err()
}

fn item(id: &str) -> Result<Value, String> {
    let plugin = third_party::find(id).ok_or_else(|| format!("没有第三方插件 {id}"))?;
    Ok(json!({"id": id, "remote": third_party::describe(&plugin)}))
}

/// 粘贴的配置里有哪些服务器（不改任何东西）。
#[tauri::command]
pub fn mcp_servers_preview(text: String) -> Result<Value, String> {
    let candidates = import::parse_text(&text)?;
    let mut ids: Vec<String> = Vec::new();
    let servers: Vec<Value> = candidates
        .iter()
        .map(|c| {
            // 同一次里建议的 id 也不能撞
            let preview = third_party::preview(&c.name, &c.entry, &c.warnings, &|id| {
                taken(id) || ids.iter().any(|i| i == id)
            });
            if let Some(id) = preview["id"].as_str() {
                ids.push(id.to_string());
            }
            preview
        })
        .collect();
    Ok(json!({"servers": servers}))
}

/// 这台电脑上 Claude Desktop、VS Code 的 MCP 配置（不改任何东西）。
#[tauri::command]
pub fn mcp_servers_import_sources() -> Value {
    let appdata = std::env::var_os("APPDATA").map(std::path::PathBuf::from);
    let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    let sources: Vec<Value> = import::Source::ALL
        .into_iter()
        .map(|source| {
            let found = source.scan(appdata.as_deref(), local.as_deref());
            let files: Vec<Value> = found
                .iter()
                .map(|f| match &f.servers {
                    Ok(list) => json!({
                        "path": f.path.display().to_string(),
                        "servers": list.iter().map(|c| third_party::preview(&c.name, &c.entry, &c.warnings, &taken)).collect::<Vec<_>>(),
                    }),
                    Err(error) => json!({"path": f.path.display().to_string(), "error": error, "servers": []}),
                })
                .collect();
            json!({"source": source.id(), "name": source.name(), "files": files})
        })
        .collect();
    json!({"sources": sources})
}

/// 加一个服务器（玩家看过信任提示、同意了才调）：`entry` 是候选里原样的配置。明文的 Key 搬进凭据库
/// （`<id>:<名字>`），`mcp.json` 里只留 `${input:名字}`；打开开关、记下信任（这一份配置的指纹）；登记并去连。
#[tauri::command]
pub async fn mcp_server_add(app: AppHandle, id: String, entry: Value) -> Result<Value, String> {
    let id = id.trim().to_string();
    if third_party::is_remote(&id) {
        return Err(format!("已经有叫“{id}”的插件了，换一个名字"));
    }
    third_party::check_new_id(&id)?;
    let (clean, secrets) = import::split_secrets(&entry);
    let spec = ServerSpec::parse(&clean)?;
    let path = third_party::mcp_path();
    let mut file = McpFile::load(&path)?;
    if file.entry(&id).is_some() {
        return Err(format!("mcp.json 里已经有“{id}”了"));
    }
    for (name, value) in &secrets {
        third_party::set_secret(&id, name, value)?;
    }
    file.set(&id, &spec);
    file.save(&path)?;
    crate::foundation::settings_cmd::update_settings_from_backend(
        &app,
        json!({"plugins": {&id: {"enabled": true, "settings": {TRUST_KEY: spec.fingerprint()}}}}),
    )?;
    third_party::reload(&app).await?;
    kotone_core::log::log(&format!(
        "加了第三方插件 {id}（{}）",
        if spec.is_stdio() { "子进程" } else { "HTTP" }
    ));
    item(&id)
}

/// 删掉一个：从宿主里拿掉、从 `mcp.json` 删掉、删掉它的 Key、记着的工具清单、装进来的包和它经桥存的凭据，清掉开关、信任和
/// “总是允许”。插件的 `data/` 留着（ADR 065 没写删插件时删不删，待玩家定）。
///
/// 它带的自动化（ADR 067 第 2 期）：实例都去掉（不再跑）；从它们复制出来的普通自动化默认留下，`keep_copies` 是 false（玩家在
/// 卸载时选了不留）才一起删。
///
/// 没加进来的项（名字和内置插件撞了，例如手抄来的 `lol`、`music`）**只从 `mcp.json` 删掉这一项**：
/// Key、工具清单、开关、规则都是同名的内置插件的，一样都不碰。
#[tauri::command]
pub async fn mcp_server_remove(
    app: AppHandle,
    id: String,
    keep_copies: Option<bool>,
) -> Result<(), String> {
    // 插件设置页也能卸载，不能从这里绕过市场的还原和验包。
    if kotone_plugin::host::market::is_migrated_plugin(&id) {
        return super::market_cmd::plugin_market_uninstall(app, id, keep_copies).await;
    }
    remove_server(app, id, keep_copies).await
}

pub(super) async fn remove_unregistered(app: &AppHandle, id: &str) -> Result<(), String> {
    let path = third_party::mcp_path();
    let mut file = McpFile::load(&path)?;
    if !file.remove(id) {
        return Err(format!("mcp.json 里没有“{id}”"));
    }
    file.save(&path)?;
    third_party::reload(app).await?;
    kotone_core::log::log(&format!("从 mcp.json 删掉了没加进来的「{id}」"));
    Ok(())
}

pub(super) async fn remove_server(
    app: AppHandle,
    id: String,
    keep_copies: Option<bool>,
) -> Result<(), String> {
    // 没加进来的（读文件时就被挡下的）只从文件里删这一项；和读文件是同一条规矩（`check_existing_id`）
    if third_party::check_existing_id(&id).is_err() {
        return remove_unregistered(&app, &id).await;
    }
    let plugin = third_party::find(&id);
    if let Some(plugin) = &plugin {
        // 从宿主里拿掉（打上“拆掉了”：正在换登记的不会再登记回去）
        plugin.server().detach().await;
    }
    let path = third_party::mcp_path();
    let mut file = McpFile::load(&path)?;
    let keys: Vec<String> = file
        .entry(&id)
        .and_then(|e| ServerSpec::parse(e).ok())
        .map(|s| s.keys())
        .unwrap_or_default();
    if !file.remove(&id) && plugin.is_none() {
        return Err(format!("没有第三方插件 {id}"));
    }
    file.save(&path)?;
    for name in keys {
        third_party::delete_secret(&id, &name);
    }
    // 装进来的包（同名再加时不会用到旧包里的清单和程序）、记着的工具清单、它经桥存的凭据（`plugin:<id>:*`）；
    // 插件的 data/ 不动（ADR 065 没写，待玩家定）
    match super::host() {
        Some(host) => kotone_plugin::host::third_party::forget(host, &id),
        None => {
            let _ = std::fs::remove_file(
                kotone_core::settings::kotone_dir()
                    .join("plugins")
                    .join(&id)
                    .join(CACHE_FILE),
            );
        }
    }
    crate::foundation::settings_cmd::update_settings_from_backend(
        &app,
        json!({"plugins": {&id: {"enabled": null, "settings": {TRUST_KEY: null}}}}),
    )?;
    third_party::forget_rules(&app, &id);
    // 权限表“插件带的自动化”里它那一行（点过的“好”、第二档、确认过的工具、接管入口方法）一起去掉：同名再装要重新点“好”
    kotone_core::permissions::store::forget_plugin(&id);
    crate::automation::plugin_removed(&app, &id, keep_copies.unwrap_or(true));
    third_party::reload(&app).await?;
    kotone_core::log::log(&format!("删掉了第三方插件 {id}"));
    Ok(())
}

/// 信任这个服务器（手改 `mcp.json` 加的、配置改过的）：它标了只读的工具以后不再问。记的是现在这份配置的指纹。
#[tauri::command]
pub fn mcp_server_trust(
    app: AppHandle,
    id: String,
    trusted: Option<bool>,
) -> Result<Value, String> {
    let plugin = third_party::find(&id).ok_or_else(|| format!("没有第三方插件 {id}"))?;
    let fingerprint = plugin.server().fingerprint().to_string();
    if fingerprint.is_empty() {
        return Err("配置写错了，先改好再信任".into());
    }
    let value = if trusted.unwrap_or(true) {
        json!(fingerprint)
    } else {
        Value::Null
    };
    crate::foundation::settings_cmd::update_settings_from_backend(
        &app,
        json!({"plugins": {&id: {"settings": {TRUST_KEY: value}}}}),
    )?;
    item(&id)
}

/// 重新连接（不管上次失败后的等待）：连上以后工具清单也重新列一遍。
#[tauri::command]
pub async fn mcp_server_reconnect(id: String) -> Result<Value, String> {
    let plugin = third_party::find(&id).ok_or_else(|| format!("没有第三方插件 {id}"))?;
    let connected = plugin.server().connect(true).await;
    let mut out = item(&id)?;
    out["connected"] = json!(connected.is_ok());
    if let Err(error) = connected {
        out["error"] = json!(error);
    }
    Ok(out)
}

/// 填（或清掉）一个 Key（`${input:名字}` 里的名字）：存进凭据库，下一次连接时用；连着的断开，下一次用时重连。
#[tauri::command]
pub async fn mcp_server_set_key(
    id: String,
    name: String,
    value: Option<String>,
) -> Result<Value, String> {
    let plugin = third_party::find(&id).ok_or_else(|| format!("没有第三方插件 {id}"))?;
    let keys = plugin
        .server()
        .spec()
        .as_ref()
        .map(ServerSpec::keys)
        .unwrap_or_default();
    if !keys.contains(&name) {
        return Err(format!(
            "「{id}」的配置里没有 Key “{name}”（有：{}）",
            keys.join("、")
        ));
    }
    match value.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => third_party::set_secret(&id, &name, v)?,
        None => third_party::delete_secret(&id, &name),
    }
    plugin.server().disconnect().await;
    item(&id)
}

/// 重新读 `mcp.json`（玩家手改过）：配置没变的不断开。
#[tauri::command]
pub async fn mcp_servers_reload(app: AppHandle) -> Result<Value, String> {
    third_party::reload(&app).await?;
    Ok(crate::plugins::plugins::list(&app))
}

/// `mcp.json` 的情况（插件页的第三方一组用）：文件在哪、读不出来的原因、没加进来的项和原因。
/// 插件清单（`plugins_list`）还是一个数组（好几处在读它），这些另外给。
#[tauri::command]
pub fn mcp_servers_status() -> Value {
    third_party::status()
}
