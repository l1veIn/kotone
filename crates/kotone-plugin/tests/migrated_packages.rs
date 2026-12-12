//! 手动集成测试，指定 KOTONE_TEST_MARKET_PLUGINS 为独立插件仓库的上级目录。
//! 只在临时目录里运行两个通过宿主校验的正式包，绝不接入真实 Steam 或 BetterGI。
#![cfg(all(windows, feature = "host"))]

use kotone_core::bus::Bus;
use kotone_plugin::host::market::{install_from_local, verify_migrated_install, MarketOptions};
use kotone_plugin::host::third_party::{Kind, McpFile, Server, ServerSpec};
use kotone_plugin::host::{settings::StoredSettings, HostConfig, PluginHost, Services};
use serde_json::json;
use std::{path::PathBuf, sync::Arc};

#[derive(Default)]
struct LocalServices {
    saved: std::sync::Mutex<StoredSettings>,
    checked: std::sync::atomic::AtomicBool,
}
impl Services for LocalServices {
    fn save_plugin_settings(&self, id: &str, settings: &StoredSettings) -> Result<(), String> {
        assert_eq!(id, "cs2");
        *self.saved.lock().unwrap() = settings.clone();
        Ok(())
    }
    fn game_input_blocked(
        &self,
        id: &str,
        _: &[String],
    ) -> Result<Option<(String, String)>, String> {
        assert_eq!(id, "genshin");
        self.checked
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(Some(("genshin".to_string(), "原神".to_string())))
    }
}

#[tokio::test]
#[ignore = "需要两份已打包的市场插件，运行时用隔离目录"]
async fn migrated_packages_install_start_and_reject_tampering() {
    let root = PathBuf::from(std::env::var_os("KOTONE_TEST_MARKET_PLUGINS").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    std::env::set_var("KOTONE_HOME", home);
    std::env::set_var("KOTONE_CS2_DIR", home.join("fake-cs2"));
    std::env::set_var("KOTONE_BETTERGI_DIR", home.join("fake-bettergi"));
    let services = Arc::new(LocalServices::default());
    let host = PluginHost::new(
        HostConfig::new(home, "0.2.4"),
        services.clone(),
        Arc::new(Bus::default()),
    );
    for (id, tools, cards, automations) in [("cs2", 5, 2, 4), ("genshin", 6, 1, 1)] {
        let zip = root.join(format!("release-dist/0.2.4/{id}-0.2.0.zip"));
        let data = home.join("plugins").join(id).join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("previous"), "old").unwrap();
        let options = MarketOptions::default();
        let install = install_from_local(home, &zip, &options, None).unwrap();
        assert!(!install.upgraded);
        assert!(
            install_from_local(home, &zip, &options, None)
                .unwrap()
                .upgraded
        );
        assert_eq!(
            std::fs::read_to_string(data.join("previous")).unwrap(),
            "old"
        );
        let config = McpFile::load(&McpFile::path(home)).unwrap();
        let entry = config.entry(id).unwrap();
        let spec = ServerSpec::parse(entry).unwrap();
        verify_migrated_install(home, id, &spec).unwrap();
        let mut changed = entry.clone();
        changed["args"] = json!(["extra"]);
        assert!(verify_migrated_install(home, id, &ServerSpec::parse(&changed).unwrap()).is_err());
        let server = Server::attach(&host, id, Ok(spec.clone()), Arc::new(|_| None));
        assert_eq!(server.kind(), Kind::Bridge, "{}", server.describe());
        server.set_trusted(true);
        server.connect(false).await.unwrap();
        let described = server.describe();
        assert_eq!(described["pages"].as_array().unwrap().len(), 1);
        assert_eq!(described["pages"][0]["uri"], format!("ui://{id}/home"));
        assert_eq!(described["cards"].as_array().unwrap().len(), cards);
        assert_eq!(server.tool_list().len(), tools);
        assert!(host.verified_skill(id).unwrap().contains(id));
        assert_eq!(host.automation_files(id).len(), automations);
        for (uri, _) in server.app_pages() {
            assert!(!server.read_app(&uri).await.unwrap().text.is_empty());
        }
        if id == "cs2" {
            assert!(host
                .catalog_entries()
                .iter()
                .any(|e| e.spec.kind == "cs2.match_started"
                    && e.spec.starts_match
                    && e.spec.untrusted));
            let result = server
                .call("cs2.cfg", &json!({"write":false}))
                .await
                .unwrap();
            assert!(!result.is_error, "{result:?}");
            assert_eq!(services.saved.lock().unwrap().values["write_cfg"], false);
            assert_eq!(
                server
                    .tool_list()
                    .into_iter()
                    .find(|t| t.name == "cs2.state")
                    .unwrap()
                    .page
                    .as_deref(),
                Some("ui://cs2/cards/match")
            );
        } else {
            let result = server
                .call("genshin.run", &json!({"kind":"dragon"}))
                .await
                .unwrap();
            assert!(
                services.checked.load(std::sync::atomic::Ordering::SeqCst),
                "{result:?}"
            );
            assert!(format!("{result:?}").contains("not_allowed"));
        }
        server
            .call(&format!("{id}.status"), &json!({}))
            .await
            .unwrap();
        let original = host.automation_files(id);
        std::fs::write(install.dir.join("automations/added.luau"), "changed").unwrap();
        assert_eq!(host.automation_files(id), original);
        assert!(verify_migrated_install(home, id, &spec).is_err());
        server.detach().await;
        assert!(host.verified_skill(id).is_none());
        std::fs::write(install.dir.join("plugin.toml"), "changed").unwrap();
        assert!(verify_migrated_install(home, id, &spec).is_err());
        let suspect = Server::attach(&host, id, Ok(spec), Arc::new(|_| None));
        assert!(host.manifest(id).is_none());
        assert!(suspect.connect(false).await.is_err());
        suspect.detach().await;
    }
    host.shutdown().await;
}
