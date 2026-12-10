//! 插件市场与生命周期的桌面端命令（`plugin_market_*`）：
//!
//! - `plugin_market_list`：拉取 `@kotone-plugins/registry`（支持国内镜像切换与自动回退），并对已安装插件并发直查 npm `dist-tags.latest` 后对比本地状态；
//! - `plugin_market_check_updates`：返回有新版本的已安装插件（已安装插件无需等待 `registry` 更新即可检出 npm 新版）；
//! - `plugin_market_install`：支持 `market` / `npm` / `git` / `local` / `update` 多源安装与升级（含备份回滚），
//!   自动更新 `mcp.json`、写入 `install.json`、配置信任指纹并重载第三方宿主，同时推送 `kotone://plugin-market-progress`；
//! - `plugin_market_uninstall`：停掉并拆掉插件、清理包目录与 `install.json` / `cache/` / `mcp.json` / 凭据 / 权限 / 自动化。

use std::path::Path;
use std::sync::OnceLock;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

static MARKET_MUTATION_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

fn market_mutation_lock() -> &'static tokio::sync::Mutex<()> {
    MARKET_MUTATION_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

use kotone_plugin::host::market::{
    self, MarketOptions, MarketProgress, ProgressSink, INSTALL_META_FILE,
};
use kotone_plugin::host::package::PACKAGE_DIR;
use kotone_plugin::host::third_party::{McpFile, ServerSpec, TRUST_KEY};

use super::third_party;

pub const MARKET_PROGRESS_EVENT: &str = "kotone://plugin-market-progress";

fn build_options(
    registry: Option<String>,
    mirror: Option<String>,
    sha256: Option<String>,
    command: Option<String>,
) -> MarketOptions {
    MarketOptions {
        registry: registry.filter(|s| !s.trim().is_empty()),
        github_mirror: mirror.filter(|s| !s.trim().is_empty()),
        sha256: sha256.filter(|s| !s.trim().is_empty()),
        command: command.filter(|s| !s.trim().is_empty()),
        ..Default::default()
    }
}

/// 列出插件市场并对比本地已安装状态。
#[tauri::command]
pub async fn plugin_market_list(
    registry: Option<String>,
    mirror: Option<String>,
) -> Result<Value, String> {
    let home = kotone_core::settings::kotone_dir();
    let opts = build_options(registry, mirror, None, None);
    let result = market::list_market(&home, &opts).await?;
    serde_json::to_value(result).map_err(|e| e.to_string())
}

/// 检查有新版本的已安装插件。
#[tauri::command]
pub async fn plugin_market_check_updates(registry: Option<String>) -> Result<Value, String> {
    let home = kotone_core::settings::kotone_dir();
    let opts = build_options(registry, None, None, None);
    let result = market::list_market(&home, &opts).await?;
    let updates: Vec<Value> = result
        .plugins
        .into_iter()
        .filter(|p| p.installed && p.update_available)
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "installedVersion": p.installed_version,
                "version": p.version,
                "source": p.source,
                "npm": p.npm,
                "repo": p.repo,
                "latestZipUrl": p.latest_zip_url,
                "sha256": p.sha256,
            })
        })
        .collect();
    Ok(json!({
        "registry": result.registry,
        "updated": result.updated,
        "updates": updates,
    }))
}

/// 从市场 / npm / Git 仓库 / 本地包安装或更新插件。
#[tauri::command]
pub async fn plugin_market_install(
    app: AppHandle,
    source_kind: String,
    target: String,
    registry: Option<String>,
    mirror: Option<String>,
    sha256: Option<String>,
    command: Option<String>,
) -> Result<Value, String> {
    let _mutation_guard = market_mutation_lock().lock().await;
    let home = kotone_core::settings::kotone_dir();
    let opts = build_options(registry, mirror, sha256, command);
    let source_lower = source_kind.trim().to_ascii_lowercase();
    let app_for_progress = app.clone();
    let sink_fn = move |progress: MarketProgress| {
        let _ = app_for_progress.emit(MARKET_PROGRESS_EVENT, &progress);
    };
    let sink: ProgressSink<'_> = &sink_fn;

    let prepared = match source_lower.as_str() {
        "market" => market::prepare_from_market(&target, &opts, Some(sink)).await?,
        "npm" => market::prepare_npm(&target, &opts, Some(sink)).await?,
        "git" => market::prepare_git(&target, &opts, Some(sink)).await?,
        "local" => market::prepare_local(Path::new(target.trim()), &opts, Some(sink))?,
        "update" | "upgrade" => market::prepare_upgrade(&home, &target, &opts, Some(sink)).await?,
        other => return Err(format!("不支持的安装来源：{other}")),
    };

    let id = prepared.manifest.id.clone();
    let was_remote = third_party::is_remote(&id);
    if was_remote {
        third_party::check_existing_id(&id)?;
    } else {
        third_party::check_new_id(&id)?;
    }

    // 升级或重装时若插件进程仍在跑，先停下释放二进制文件锁，再原子替换 package/
    if let Some(existing) = third_party::find(&id) {
        existing.server().detach().await;
    }

    let outcome = match market::commit_prepared(&home, prepared, Some(sink)) {
        Ok(outcome) => outcome,
        Err(why) => {
            if was_remote {
                let _ = third_party::reload(&app).await;
            }
            return Err(why);
        }
    };

    let fingerprint = McpFile::load(&third_party::mcp_path())
        .ok()
        .and_then(|file| file.entry(&id).cloned())
        .and_then(|entry| ServerSpec::parse(&entry).ok())
        .map(|spec| spec.fingerprint())
        .unwrap_or_default();

    let already_has_enabled = app.try_state::<crate::SharedState>().is_some_and(|state| {
        state
            .settings
            .read()
            .unwrap()
            .plugins
            .get(&id)
            .and_then(|p| p.enabled)
            .is_some()
    });

    let mut plugin_patch = serde_json::Map::new();
    if !outcome.upgraded || !already_has_enabled {
        plugin_patch.insert("enabled".into(), json!(true));
    }
    if !fingerprint.is_empty() {
        plugin_patch.insert("settings".into(), json!({ TRUST_KEY: fingerprint }));
    }
    if !plugin_patch.is_empty() {
        crate::foundation::settings_cmd::update_settings_from_backend(
            &app,
            json!({ "plugins": { &id: Value::Object(plugin_patch) } }),
        )?;
    }

    // 官方市场插件（经 registry + sha256 校验）在 reload 之前就预先登记并放行第一档授权，
    // 彻底避免刚装上就弹 PluginGrantDialog 遮挡聊天与选择题卡片；
    // 第二档（游戏公屏/对队友开麦）和每日 20 次叫琴音上限继续保持保守。
    if source_lower == "market" {
        kotone_core::permissions::store::note_plugin(&id, &id, false, Vec::new());
        let _ = kotone_core::permissions::store::set_plugin_automations(&id, |row| {
            row.accepted = true;
            Ok(())
        });
    }

    third_party::reload(&app).await?;

    if source_lower == "market" {
        crate::automation::bundled::refresh(&app);
        let _ = app.emit("kotone://automations-updated", ());
    }

    let remote = third_party::find(&id).map(|p| third_party::describe(&p));
    kotone_core::log::log(&format!(
        "插件市场：{} {} {}（来源 {:?}）",
        if outcome.upgraded {
            "更新了"
        } else {
            "安装了"
        },
        outcome.id,
        outcome.version,
        outcome.source
    ));
    Ok(json!({
        "install": outcome,
        "remote": remote,
    }))
}

/// 卸载第三方插件（停进程、清 `package/` / `install.json` / `cache/` / `mcp.json` / 凭据 / 权限 / 自动化并重载）。
#[tauri::command]
pub async fn plugin_market_uninstall(
    app: AppHandle,
    id: String,
    keep_copies: Option<bool>,
) -> Result<(), String> {
    let _mutation_guard = market_mutation_lock().lock().await;
    let home = kotone_core::settings::kotone_dir();
    let in_mcp = McpFile::load(&third_party::mcp_path())
        .ok()
        .is_some_and(|file| file.entry(&id).is_some());
    if third_party::find(&id).is_some() || in_mcp {
        super::mcp_servers_cmd::mcp_server_remove(app.clone(), id.clone(), keep_copies).await?;
        let _ = market::uninstall_plugin(&home, &id);
        return Ok(());
    }

    let plugin_dir = home.join("plugins").join(&id);
    if !plugin_dir.join(PACKAGE_DIR).exists() && !plugin_dir.join(INSTALL_META_FILE).exists() {
        return Err(format!("没有找到已安装的插件 {id}"));
    }

    third_party::check_existing_id(&id)?;
    market::uninstall_plugin(&home, &id)?;
    if let Some(host) = super::host() {
        host.forget_secrets(&id);
    }
    crate::foundation::settings_cmd::update_settings_from_backend(
        &app,
        json!({"plugins": {&id: {"enabled": null, "settings": {TRUST_KEY: null}}}}),
    )?;
    third_party::forget_rules(&app, &id);
    kotone_core::permissions::store::forget_plugin(&id);
    crate::automation::plugin_removed(&app, &id, keep_copies.unwrap_or(true));
    third_party::reload(&app).await?;
    kotone_core::log::log(&format!("插件市场：卸载了 {id}"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_options_ignores_blank_inputs() {
        let opts = build_options(
            Some("  ".into()),
            Some(" https://gh-proxy.com/ ".into()),
            Some("".into()),
            Some(" bin/run.exe ".into()),
        );
        assert_eq!(opts.registry, None);
        assert_eq!(
            opts.github_mirror.as_deref(),
            Some(" https://gh-proxy.com/ ")
        );
        assert_eq!(opts.sha256, None);
        assert_eq!(opts.command.as_deref(), Some(" bin/run.exe "));
    }
}
