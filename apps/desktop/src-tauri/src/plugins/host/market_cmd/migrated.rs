//! 原内置的 CS2 和原神曾改过游戏或 BetterGI 的配置。停服后只运行官方包的还原入口，
//! 不重新启用插件或启动它平常的监听任务。升级时只换包，不能误还原用户仍在用的配置。

use std::path::Path;
use std::time::Duration;

use kotone_platform_windows::unelevated::{self, PipedCommand};
use kotone_plugin::host::market;
use kotone_plugin::host::third_party::{McpFile, Server, ServerSpec, SpecLaunch};
use serde_json::json;
use tauri::{AppHandle, Manager};
use tokio::io::AsyncReadExt;

use super::third_party;

pub(in crate::plugins::host) async fn cleanup_on_disable(server: &Server) -> Result<(), String> {
    let home = kotone_core::settings::kotone_dir();
    let spec = server.spec().as_ref().map_err(Clone::clone)?;
    cleanup(&home, server.id(), spec, None).await
}

pub(super) async fn cleanup_before_remove(
    app: &AppHandle,
    home: &Path,
    id: &str,
) -> Result<(), String> {
    // 开关已关、重启过，甚至 mcp.json 那一项已被手动删掉时，仍要能还原。
    let file = McpFile::load(&McpFile::path(home))?;
    let spec = match file.entry(id) {
        Some(entry) => ServerSpec::parse(entry)?,
        None => {
            let record = market::read_install_record(home, id)
                .ok_or_else(|| format!("找不到 {id} 的安装记录，请先重新安装官方插件"))?;
            ServerSpec::parse(&json!({"command": record.command, "args": record.args}))?
        }
    };
    let path_setting = market::migration_for(id).and_then(|m| m.cleanup_path_setting.as_deref());
    let configured_path = app.try_state::<crate::SharedState>().and_then(|state| {
        let settings = state.settings.read().unwrap();
        settings
            .plugins
            .get(id)?
            .settings
            .get(path_setting?)?
            .as_str()
            .map(str::to_owned)
    });
    let plugin = third_party::find(id);
    if let Some(p) = &plugin {
        p.server().detach().await;
    }
    if let Err(why) = cleanup(home, id, &spec, configured_path.as_deref()).await {
        // 保留包、安装记录、开关和备份。把原来在用的服务器接回去，用户可以稍后重试卸载。
        if plugin.is_some() {
            third_party::reload(app).await?;
        }
        return Err(format!("没有卸载 {id}，还原配置失败，请稍后重试。{why}"));
    }
    Ok(())
}

fn cleanup_args(home: &Path, id: &str, path: Option<&str>) -> Vec<String> {
    let data = home.join("plugins").join(id).join("data");
    let mut args = vec!["--cleanup".to_string(), data.display().to_string()];
    if market::migration_for(id).is_some_and(|m| m.cleanup_path_setting.is_some()) {
        if let Some(path) = path.filter(|p| !p.trim().is_empty()) {
            args.push(path.into());
        }
    }
    args
}

async fn cleanup(
    home: &Path,
    id: &str,
    spec: &ServerSpec,
    path: Option<&str>,
) -> Result<(), String> {
    cleanup_with_env(home, id, spec, path, |key| std::env::var_os(key)).await
}

async fn cleanup_with_env(
    home: &Path,
    id: &str,
    spec: &ServerSpec,
    path: Option<&str>,
    env_var: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<(), String> {
    // 不采用玩家手填的命令、参数和环境变量。每次执行前重新验证程序路径和文件摘要。
    market::verify_migrated_install(home, id, spec)?;
    let SpecLaunch::Stdio { command, .. } = &spec.launch else {
        return Err("找不到官方插件程序，请先重新安装".into());
    };
    // 测试实例的 KOTONE_HOME 让 CS2 跳过真实的 Steam 安装，显式设置的测试目录优先。
    let policy = market::migration_for(id).ok_or("找不到官方插件迁移配置")?;
    let env = [
        "SystemRoot",
        "WINDIR",
        "SystemDrive",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
    ]
    .into_iter()
    .chain(policy.env.iter().map(String::as_str))
    .filter_map(|k| env_var(k).map(|v| (k.into(), v)))
    .collect();
    let cmd = PipedCommand::new(command)
        .args(cleanup_args(home, id, path))
        .env_clear_and_set(env);
    let (mut child, _job) =
        unelevated::spawn_piped_in_job(&cmd).map_err(|e| format!("启动还原程序失败。{e}"))?;
    drop(child.stdin.take());
    let mut stderr = child
        .stderr
        .take()
        .ok_or("读不到还原程序的错误说明")?
        .take(4096);
    let mut note = Vec::new();
    let result = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::try_join!(child.wait(), stderr.read_to_end(&mut note))
    })
    .await
    .map_err(|_| "还原配置超时")?
    .map_err(|e| format!("还原程序出错。{e}"))?;
    if !result.0.success() {
        return Err(format!(
            "{}。{}",
            result.0,
            String::from_utf8_lossy(&note).trim()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_targets_the_existing_data_and_only_forwards_the_bettergi_path() {
        let home = Path::new("with spaces");
        let cs2 = cleanup_args(home, "cs2", Some("ignored"));
        assert_eq!(cs2.len(), 2);
        assert_eq!(cs2[0], "--cleanup");
        assert_eq!(Path::new(&cs2[1]), home.join("plugins/cs2/data"));
        let genshin = cleanup_args(home, "genshin", Some("Better GI"));
        assert_eq!(genshin.len(), 3);
        assert_eq!(genshin[2], "Better GI");
        assert_eq!(cleanup_args(home, "genshin", Some(" ")).len(), 2);
    }

    #[tokio::test]
    async fn never_run_cleanup_for_an_unverified_command() {
        let home = tempfile::tempdir().unwrap();
        let spec = ServerSpec::parse(&json!({"command": "other.exe"})).unwrap();
        for id in ["cs2", "genshin"] {
            let err = market::verify_migrated_install(home.path(), id, &spec).unwrap_err();
            assert_eq!(cleanup(home.path(), id, &spec, None).await, Err(err));
        }
    }

    /// 本机打出的官方包和 .sha256。在临时目录试真实的 EXE，隔离目录只交给子进程。
    #[tokio::test]
    #[ignore = "需设置 KOTONE_TEST_MARKET_PLUGINS 为独立插件仓库的上级目录，并关闭 BetterGI"]
    async fn migrated_official_packages_restore_config_and_keep_backups() {
        use std::fs;
        use std::path::PathBuf;
        let root = PathBuf::from(std::env::var_os("KOTONE_TEST_MARKET_PLUGINS").unwrap());
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("Kotone 测试");
        let cs2 = tmp.path().join("CS2");
        let bgi = tmp.path().join("Better GI");
        let env = |key: &str| match key {
            "KOTONE_HOME" => Some(home.clone().into_os_string()),
            "KOTONE_CS2_DIR" => Some(cs2.clone().into_os_string()),
            "KOTONE_BETTERGI_DIR" => Some(bgi.clone().into_os_string()),
            _ => std::env::var_os(key),
        };
        let install = |id: &str| {
            let zip = root.join(format!("release-dist/0.2.4/{id}-0.2.0.zip"));
            market::install_from_local(&home, &zip, &Default::default(), None).unwrap();
            let file = McpFile::load(&McpFile::path(&home)).unwrap();
            ServerSpec::parse(file.entry(id).unwrap()).unwrap()
        };
        let spec = install("cs2");
        let cfg = cs2.join("game/csgo/cfg/gamestate_integration_kotone.cfg");
        let backup = home.join("plugins/cs2/data/backups/gamestate_integration_kotone.cfg.1.bak");
        fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        fs::create_dir_all(backup.parent().unwrap()).unwrap();
        fs::write(&cfg, "// Written by Kotone (CS2 plugin).\n").unwrap();
        fs::write(&backup, "player").unwrap();
        for _ in 0..2 {
            cleanup_with_env(&home, "cs2", &spec, None, env)
                .await
                .unwrap();
            assert_eq!(fs::read_to_string(&cfg).unwrap(), "player");
            assert!(backup.exists());
        }

        let spec = install("genshin");
        let data = home.join("plugins/genshin/data");
        fs::create_dir_all(&data).unwrap();
        fs::write(
            data.join("original.json"),
            r#"{"webhookEnabled":false,"webhookEndpoint":"saved"}"#,
        )
        .unwrap();
        fs::write(
            data.join("webhook.json"),
            r#"{"port":12345,"token":"sample"}"#,
        )
        .unwrap();
        // 路径不可用时必须保留现场并报错。修好路径后可直接重试。
        assert!(cleanup_with_env(&home, "genshin", &spec, bgi.to_str(), env)
            .await
            .is_err());
        assert!(data.join("original.json").exists());
        fs::create_dir_all(bgi.join("User")).unwrap();
        fs::write(bgi.join("BetterGI.exe"), []).unwrap();
        let config = bgi.join("User/config.json");
        fs::write(&config, r#"{"other":1,"notificationConfig":{"webhookEnabled":true,"webhookEndpoint":"http://127.0.0.1:12345/genshin/sample"}}"#).unwrap();
        cleanup_with_env(&home, "genshin", &spec, bgi.to_str(), env)
            .await
            .unwrap();
        let restored: serde_json::Value =
            serde_json::from_slice(&fs::read(config).unwrap()).unwrap();
        assert_eq!(restored["notificationConfig"]["webhookEndpoint"], "saved");
        assert_eq!(restored["notificationConfig"]["webhookEnabled"], false);
        assert_eq!(restored["other"], 1);
    }
}
