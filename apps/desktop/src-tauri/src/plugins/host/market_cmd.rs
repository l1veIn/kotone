//! 插件市场与生命周期的桌面端命令（`plugin_market_*`）：
//!
//! - `plugin_market_list`：拉取 `@kotone-plugins/registry`（支持国内镜像切换与自动回退），并对已安装插件并发直查 npm `dist-tags.latest` 后对比本地状态；
//! - `plugin_market_check_updates`：返回有兼容新版本的已安装插件（迁出的官方包以目录发布的版本为准）；
//! - `plugin_market_install`：支持 `market` / `npm` / `git` / `local` / `update` 多源安装与升级（含备份回滚），
//!   自动更新 `mcp.json`、写入 `install.json`、配置信任指纹并重载第三方宿主，同时推送 `kotone://plugin-market-progress`；
//! - `plugin_market_uninstall`：停掉并拆掉插件、清理包目录与 `install.json` / `cache/` / `mcp.json` / 凭据 / 权限 / 自动化。

use std::path::Path;
use std::sync::OnceLock;

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

static MARKET_MUTATION_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

pub(super) fn market_mutation_lock() -> &'static tokio::sync::Mutex<()> {
    MARKET_MUTATION_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

use kotone_plugin::host::market::{
    self, MarketOptions, MarketProgress, ProgressSink, INSTALL_META_FILE,
};
use kotone_plugin::host::package::PACKAGE_DIR;
use kotone_plugin::host::third_party::{McpFile, ServerSpec, TRUST_KEY};

use super::third_party;

mod migrated;
pub(super) use migrated::cleanup_on_disable;

pub const MARKET_PROGRESS_EVENT: &str = "kotone://plugin-market-progress";

fn build_options(
    registry: Option<String>,
    mirror: Option<String>,
    sha256: Option<String>,
    command: Option<String>,
) -> MarketOptions {
    MarketOptions {
        kotone_version: Some(
            super::host()
                .map(|h| h.config().kotone_version.clone())
                .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
        ),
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
    if matches!(source_lower.as_str(), "market" | "update" | "upgrade") && id != target {
        return Err(format!("要安装的是 {target}，下载到的却是 {id}"));
    }
    let was_remote = third_party::is_remote(&id);
    if was_remote {
        third_party::check_existing_id(&id)?;
    } else {
        // 手动加 MCP 仍保留迁出的名字。只有通过校验的官方包才能使用。
        third_party::check_install_id(&id)?;
    }

    // 升级或重装时若插件进程仍在跑，先停下释放二进制文件锁，再原子替换 package/
    if let Some(existing) = third_party::find(&id) {
        existing.server().detach().await;
    }

    let pending = match market::begin_install(&home, prepared, Some(sink)) {
        Ok(outcome) => outcome,
        Err(why) => {
            if was_remote {
                let _ = third_party::reload(&app).await;
            }
            return Err(why);
        }
    };

    if let Err(why) = activate_install(&app, &home, &pending.outcome, &source_lower).await {
        // Windows 下要先释放新版 exe，再恢复旧包和原来的配置；同路径也要重新登记。
        if let Some(plugin) = third_party::find(&id) {
            plugin.server().detach().await;
        }
        pending
            .rollback()
            .map_err(|e| format!("{why}。回滚失败：{e}"))?;
        third_party::reload(&app)
            .await
            .map_err(|e| format!("{why}。已恢复文件，重新加载失败：{e}"))?;
        crate::automation::bundled::refresh(&app);
        let _ = app.emit("kotone://automations-updated", ());
        return Err(format!("{why}。已撤销本次安装。"));
    }
    let outcome = pending.commit(Some(sink));

    // 本地安装的迁出包也要同步实例，包括沿用旧“关闭”开关、不会有连接回调的情况。
    if source_lower == "market" || market::is_migrated_plugin(&id) {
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

/// reload 只负责登记，启动在后台进行。等待真实握手，防止把登记成功当成可用。
async fn check_official_update(app: &AppHandle, id: &str, version: &str) -> Result<(), String> {
    third_party::reload(app).await?;
    let plugin = third_party::find(id).ok_or_else(|| format!("新版 {id} 未能登记"))?;
    let enabled = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .plugin_enabled(id, true);
    check_update_server(plugin.server(), version, enabled).await
}

async fn check_update_server(
    server: &kotone_plugin::host::third_party::Server,
    version: &str,
    enabled: bool,
) -> Result<(), String> {
    use kotone_plugin::host::third_party::{Kind, Status};
    let id = server.id();
    if server.kind() != Kind::Bridge || server.manifest().version != version || server.is_detached()
    {
        return Err(format!("新版 {id} {version} 未能接入插件桥"));
    }
    if !enabled {
        return server.error().map_or(Ok(()), Err);
    }
    tokio::time::timeout(std::time::Duration::from_secs(30), server.connect(false))
        .await
        .map_err(|_| format!("新版 {id} 握手超时"))?
        .map_err(|why| format!("新版 {id} 握手失败：{why}"))?;
    if server.status() != Status::Connected || server.is_detached() {
        return Err(format!("新版 {id} 未保持连接"));
    }
    Ok(())
}

async fn activate_install(
    app: &AppHandle,
    home: &Path,
    outcome: &market::MarketInstallOutcome,
    source_lower: &str,
) -> Result<(), String> {
    let id = outcome.id.as_str();
    let installed_spec = McpFile::load(&third_party::mcp_path())
        .ok()
        .and_then(|file| file.entry(id).cloned())
        .and_then(|entry| ServerSpec::parse(&entry).ok());
    let migrated = market::is_migrated_plugin(id);
    let official_update = migrated && outcome.upgraded;
    if migrated {
        let spec = installed_spec
            .as_ref()
            .ok_or_else(|| format!("插件 {id} 缺少启动配置"))?;
        market::verify_migrated_install(home, id, spec)?;
        if official_update {
            // 先沿用当前的开关、信任和授权验收。失败时不会向玩家配置写入新授权。
            check_official_update(app, id, &outcome.version).await?;
        }
    }
    let fingerprint = installed_spec
        .map(|spec| spec.fingerprint())
        .unwrap_or_default();
    let previous = app
        .try_state::<crate::SharedState>()
        .and_then(|state| state.settings.read().unwrap().plugins.get(id).cloned());

    let mut plugin_patch = serde_json::Map::new();
    if let Some(enabled) = enabled_on_install(id, outcome.upgraded, previous.as_ref()) {
        plugin_patch.insert("enabled".into(), json!(enabled));
    }
    if !fingerprint.is_empty() {
        plugin_patch.insert("settings".into(), json!({ TRUST_KEY: fingerprint }));
    }
    if !plugin_patch.is_empty() {
        crate::foundation::settings_cmd::update_settings_from_backend(
            app,
            json!({ "plugins": { (id): Value::Object(plugin_patch) } }),
        )?;
    }

    // 官方市场插件（经 registry + sha256 校验）在 reload 之前就预先登记并放行第一档授权，
    // 彻底避免刚装上就弹 PluginGrantDialog 遮挡聊天与选择题卡片；
    // 第二档（游戏公屏/对队友开麦）和每日 20 次叫琴音上限继续保持保守。
    if source_lower == "market" && !official_update {
        kotone_core::permissions::store::note_plugin(id, id, false, Vec::new());
        let _ = kotone_core::permissions::store::set_plugin_automations(id, |row| {
            row.accepted = true;
            Ok(())
        });
    }

    if !official_update {
        third_party::reload(app).await?;
    }
    Ok(())
}

/// 第一次接管内置插件时 package/ 还不存在，市场会把它当作全新安装。
/// 保留原开关，包括“有旧设置、没显式写开关”时原来的默认关。用户首次主动安装才默认开。
fn enabled_on_install(
    id: &str,
    upgraded: bool,
    previous: Option<&kotone_core::settings::PluginConfig>,
) -> Option<bool> {
    if !upgraded && market::is_migrated_plugin(id) {
        if let Some(old) = previous {
            return old.enabled.is_none().then_some(false);
        }
    }
    (!upgraded || previous.and_then(|p| p.enabled).is_none()).then_some(true)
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
    let plugin_dir = home.join("plugins").join(&id);
    let in_mcp = McpFile::load(&third_party::mcp_path())
        .ok()
        .is_some_and(|file| file.entry(&id).is_some());
    let has_install =
        plugin_dir.join(PACKAGE_DIR).exists() || plugin_dir.join(INSTALL_META_FILE).exists();
    if market::is_migrated_plugin(&id) {
        if !has_install && third_party::find(&id).is_none() {
            // 旧版就被挡下的手填同名项。只删除那一项，保留用户的游戏设置和插件数据。
            return super::mcp_servers_cmd::remove_unregistered(&app, &id).await;
        }
        migrated::cleanup_before_remove(&app, &home, &id).await?;
    }
    if third_party::find(&id).is_some() || in_mcp {
        super::mcp_servers_cmd::remove_server(app.clone(), id.clone(), keep_copies).await?;
        market::uninstall_plugin(&home, &id)?;
        return Ok(());
    }

    if !has_install {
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

    #[tokio::test]
    async fn disabled_update_does_not_launch_and_enabled_update_requires_a_handshake() {
        use kotone_plugin::host::third_party::{Server, Status};
        use kotone_plugin::host::{HostConfig, NoServices, PluginHost};
        use std::sync::Arc;
        let home = tempfile::tempdir().unwrap();
        let host = PluginHost::new(
            HostConfig::new(home.path(), "0.2.4"),
            Arc::new(NoServices),
            Arc::new(kotone_core::bus::Bus::default()),
        );
        let id = "update-check";
        let dir = home.path().join("plugins").join(id).join(PACKAGE_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("plugin.toml"),
            r#"
manifest_version = 2
kotone = ">=0.2.4"
bridge_api = 1
id = "update-check"
name = "更新检查"
version = "0.2.1"
activation = "always"
"#,
        )
        .unwrap();
        let spec = ServerSpec::parse(&json!({"command": dir.join("missing.exe")})).unwrap();
        let server = Server::attach(&host, id, Ok(spec), Arc::new(|_| None));
        check_update_server(&server, "0.2.1", false).await.unwrap();
        assert_eq!(server.status(), Status::NotConnected);
        let error = check_update_server(&server, "0.2.1", true)
            .await
            .unwrap_err();
        assert!(error.contains("握手失败"), "{error}");
        server.detach().await;
    }

    #[test]
    fn migrated_first_install_preserves_explicit_and_default_switches() {
        use kotone_core::settings::PluginConfig;
        for id in ["cs2", "genshin"] {
            for enabled in [Some(true), Some(false), None] {
                let old = PluginConfig {
                    enabled,
                    ..Default::default()
                };
                let patch = enabled_on_install(id, false, Some(&old));
                assert_eq!(patch.or(old.enabled), Some(enabled.unwrap_or(false)));
                if enabled.is_some() {
                    assert_eq!(enabled_on_install(id, true, Some(&old)), None);
                }
            }
            assert_eq!(enabled_on_install(id, false, None), Some(true));
        }
        assert_eq!(
            enabled_on_install("other", false, Some(&PluginConfig::default())),
            Some(true)
        );
    }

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
