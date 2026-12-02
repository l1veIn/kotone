//! 编进 Kotone 的内置插件带的自动化（ADR 069 第 3 期：游戏库的对局复盘是第一条）：内置插件在 Kotone 进程里跑、没有可读的文件夹，
//! 它的 `automations/*.luau` 编译时嵌入、交给宿主（`PluginHost::embed_automations`）。宿主交出去的和插件文件夹里读的**同一套规矩**：
//! 只认 `.luau`、按文件名排、最多 32 个、每个不超过 64 KB、不是 UTF-8 的说为什么；嵌入的优先于文件夹；只给进程内的插件。
#![cfg(feature = "host")]

use std::sync::Arc;

use kotone_core::bus::Bus;
use kotone_plugin::host::automations::{AutomationFile, MAX_FILES, MAX_FILE_BYTES};
use kotone_plugin::host::{HostConfig, Launch, NoServices, PluginHost};
use kotone_plugin::sdk::PluginServer;

fn manifest(id: &str) -> String {
    format!(
        r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "{id}"
name = "带自动化的"
version = "0.2.0"
activation = "always"
"#
    )
}

fn add_in_process(host: &PluginHost, id: &'static str) {
    let text: &'static str = Box::leak(manifest(id).into_boxed_str());
    host.add(
        kotone_plugin::Manifest::from_toml(text).unwrap(),
        Launch::in_process(move || PluginServer::from_toml(text).unwrap()),
    )
    .unwrap();
}

fn stems(files: &[AutomationFile]) -> Vec<&str> {
    files.iter().map(|f| f.stem.as_str()).collect()
}

#[tokio::test]
async fn embedded_automations_follow_the_folder_rules() {
    let home = tempfile::tempdir().unwrap();
    let host = PluginHost::new(
        HostConfig::new(home.path(), "0.2.0-test"),
        Arc::new(NoServices),
        Arc::new(Bus::default()),
    );
    add_in_process(&host, "built-in");
    add_in_process(&host, "from-folder");

    // 同一批文件：一份嵌入，一份放进文件夹
    let big = "-".repeat(MAX_FILE_BYTES as usize + 1);
    let files: Vec<(String, String)> = vec![
        ("b-second.luau".into(), "-- b".into()),
        ("a-first.luau".into(), "-- a".into()),
        ("readme.txt".into(), "不是自动化".into()),
        ("too-big.luau".into(), big),
    ];
    let borrowed: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .collect();
    host.embed_automations("built-in", &borrowed).unwrap();
    let folder = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(folder.path().join("automations")).unwrap();
    for (name, text) in &files {
        std::fs::write(folder.path().join("automations").join(name), text).unwrap();
    }
    host.set_folder("from-folder", folder.path().to_path_buf());

    let embedded = host.automation_files("built-in");
    let read = host.automation_files("from-folder");
    assert_eq!(stems(&embedded), ["a-first", "b-second", "too-big"]);
    assert_eq!(embedded, read, "嵌入的和文件夹里的读出来一样");
    assert_eq!(embedded[0].text.as_deref(), Ok("-- a"));
    assert!(embedded[2].text.as_ref().unwrap_err().contains("KB"));

    // 个数上限一样
    let many: Vec<(String, String)> = (0..MAX_FILES + 3)
        .map(|i| (format!("n{i:03}.luau"), String::new()))
        .collect();
    let many: Vec<(&str, &str)> = many.iter().map(|(n, t)| (n.as_str(), t.as_str())).collect();
    host.embed_automations("built-in", &many).unwrap();
    assert_eq!(host.automation_files("built-in").len(), MAX_FILES);

    // 嵌入的优先于文件夹
    host.embed_automations("from-folder", &[("only.luau", "-- only")])
        .unwrap();
    assert_eq!(stems(&host.automation_files("from-folder")), ["only"]);
}

#[tokio::test]
async fn only_in_process_plugins_take_embedded_automations() {
    let home = tempfile::tempdir().unwrap();
    let host = PluginHost::new(
        HostConfig::new(home.path(), "0.2.0-test"),
        Arc::new(NoServices),
        Arc::new(Bus::default()),
    );
    let text = manifest("outside");
    host.add(
        kotone_plugin::Manifest::from_toml(&text).unwrap(),
        Launch::stdio("outside.exe", Vec::new()),
    )
    .unwrap();
    let refused = host
        .embed_automations("outside", &[("x.luau", "-- x")])
        .unwrap_err();
    assert!(refused.contains("进程内"), "{refused}");
    assert!(host.automation_files("outside").is_empty());
    assert!(host
        .embed_automations("nobody", &[("x.luau", "-- x")])
        .unwrap_err()
        .contains("没有"));
}
