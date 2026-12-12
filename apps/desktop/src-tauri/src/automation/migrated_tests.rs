//! Read the local release packages through the real marketplace and automation library.
//! KOTONE_TEST_MARKET_PLUGINS points to the directory containing the two plugin repositories.
//! The test never connects a plugin or starts a game.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use kotone_core::bus::{Bus, Event};
use kotone_core::catalog::Caller;
use kotone_core::permissions::{PluginAutomations, Table};
use kotone_core::settings::Settings;
use kotone_core::state::Owner;
use kotone_plugin::host::market::{install_from_local, verify_migrated_install, MarketOptions};
use kotone_plugin::host::third_party::{Kind, McpFile, Server, ServerSpec};
use kotone_plugin::host::{HostConfig, NoServices, PluginHost};
use kotone_script::library::{instance_event_args, tools_called, AutomationLibrary};
use kotone_script::triggers::{Armed, Triggers};
use serde_json::json;

use super::{automation_json, bundled, instance_runs, program, ToolRules};

const COUNTDOWN: &str = "cs2.bomb-countdown";
const PROGRESS: &str = "genshin.run-progress";

fn attach(root: &Path, home: &Path, host: &PluginHost, id: &str) -> Arc<Server> {
    let package = root.join(format!("release-dist/0.2.4/{id}-0.2.0.zip"));
    install_from_local(home, &package, &MarketOptions::default(), None).unwrap();
    let config = McpFile::load(&McpFile::path(home)).unwrap();
    let spec = ServerSpec::parse(config.entry(id).unwrap()).unwrap();
    verify_migrated_install(home, id, &spec).unwrap();
    let server = Server::attach(host, id, Ok(spec), Arc::new(|_| None));
    assert_eq!(server.kind(), Kind::Bridge, "{}", server.describe());
    assert_eq!(host.builtin(id), Some(false));
    server.set_trusted(true);
    server
}

#[tokio::test]
#[ignore = "需要本地构建并通过宿主校验的 CS2 和原神市场包"]
async fn migrated_market_automations_keep_saved_instances_and_read_their_own_state() {
    let root = PathBuf::from(std::env::var_os("KOTONE_TEST_MARKET_PLUGINS").unwrap());
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let bus = Arc::new(Bus::default().checking_schema(true));
    let host = PluginHost::new(
        HostConfig::new(home, "0.2.4"),
        Arc::new(NoServices),
        bus.clone(),
    );
    let cs2 = attach(&root, home, &host, "cs2");
    let genshin = attach(&root, home, &host, "genshin");

    // Pre-migration instances only stored their original IDs, switches and non-default parameters.
    let path = home.join("automations.json");
    std::fs::write(&path, json!({
        "version": 1, "nextId": 1, "automations": [],
        "instances": [
            {"plugin":"cs2", "automation":"bomb-countdown", "pluginVersion":"0.2.0", "enabled":true,
                "params":{"remind_seconds":20}, "paramKinds":{"remind_seconds":"number"}},
            {"plugin":"cs2", "automation":"halftime", "pluginVersion":"0.2.0", "enabled":false},
            {"plugin":"genshin", "automation":"run-progress", "pluginVersion":"0.2.0", "enabled":true,
                "params":{"show_steps":false}, "paramKinds":{"show_steps":"boolean"}}
        ]
    }).to_string()).unwrap();
    let library = AutomationLibrary::open(path).unwrap();
    let mut settings = Settings::default();
    let mut grants = Table::default();
    for id in ["cs2", "genshin"] {
        settings.plugins.entry(id.into()).or_default().enabled = Some(true);
        let manifest = host.manifest(id).unwrap();
        grants.plugin_automations.insert(
            id.into(),
            PluginAutomations {
                name: manifest.name.clone(),
                declared_tools: bundled::declared_tools(&manifest),
                builtin: false,
                accepted: true,
                ..PluginAutomations::default()
            },
        );
    }
    let refresh = |table: &Table| {
        bundled::refresh_keyed_at(
            home,
            &[],
            &|| table.clone(),
            Some(&host),
            &library,
            &|| settings.clone(),
            &|settings| bundled::tests::events(&host, settings),
            &|| {},
        )
        .unwrap();
    };
    refresh(&Table::default());
    assert_eq!(library.list().len(), 5);
    for instance in library.list() {
        assert_eq!(
            automation_json(&instance, false)["instance"]["blocked"],
            "needsPermission"
        );
    }
    refresh(&grants);
    for id in [
        COUNTDOWN,
        "cs2.halftime",
        "cs2.match-point",
        "cs2.match-end",
        PROGRESS,
    ] {
        let item = library.get(id).unwrap_or_else(|| panic!("missing {id}"));
        assert_eq!(instance_runs(&item).is_ok(), id != "cs2.halftime", "{id}");
    }
    let bomb = library.get(COUNTDOWN).unwrap();
    let run = library.get(PROGRESS).unwrap();
    let full = automation_json(&bomb, true);
    assert_eq!(full["instance"]["values"]["remind_seconds"], 20);
    assert_eq!(
        automation_json(&run, false)["instance"]["values"]["show_steps"],
        false
    );

    let events = bundled::tests::events(&host, &settings);
    bus.set_lookup(Arc::new(move |kind: &str| events.info(kind)));
    let planted = json!({
        "matchId":"de_dust2-1700000000000", "round":4, "state":"planted",
        "plantedAtMs":1700000001000_u64, "explodesAtMs":1700000041000_u64,
        "map":"de_dust2", "mapName":"炙热沙城 II"
    });
    let event = bus
        .publish(
            Event::new("cs2.bomb_planted", Caller::plugin("cs2"))
                .in_game("cs2")
                .at(1_700_000_001_000)
                .with_data(
                    json!({"bomb":planted, "round":4, "seconds":40})
                        .as_object()
                        .unwrap()
                        .clone(),
                ),
        )
        .unwrap();
    assert!(event.untrusted);
    let armed: Vec<_> = bomb
        .on
        .iter()
        .filter_map(|on| on.as_event())
        .map(|trigger| Armed {
            id: &bomb.id,
            trigger,
        })
        .collect();
    let fires = Triggers::default().on_event(&armed, &event, 1_700_000_001_001);
    assert_eq!(fires.len(), 1);
    let args = instance_event_args(&bomb.params, &fires[0].event).unwrap();
    assert_eq!(args["bomb"], planted);
    assert_eq!(args["remind_seconds"], 20);

    // The real countdown exits early if either matchId or state becomes null.
    let source = full["action"]["source"].as_str().unwrap();
    let called = tools_called(source).unwrap();
    assert!(called
        .iter()
        .any(|tool| tool == kotone_core::catalog::state::GET));
    let store = host.state_store();
    store
        .put(&Owner::plugin("cs2"), "cs2", json!({"bomb":planted}))
        .unwrap();
    store.flush();
    let read_as = |instance: &kotone_script::library::Automation| {
        let caller = Caller::automation(instance.id.clone(), program::author_of(instance));
        let plugin = &instance.instance.as_ref().unwrap().plugin;
        let rules = ToolRules::of(settings.clone()).for_plugin(plugin, grants.clone());
        program::program_state(&called, &rules, None, store, "cs2.bomb", |ns| {
            program::readable_state(Some(&host), &caller, ns)
        })
        .unwrap()
    };
    assert_eq!(read_as(&bomb), planted);
    let other = read_as(&run);
    assert_eq!(other["round"], 4);
    assert!(other["matchId"].is_null() && other["state"].is_null());

    cs2.detach().await;
    genshin.detach().await;
    host.shutdown().await;
}
