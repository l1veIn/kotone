//! ADR 070 第 1 期验收：文字处理（以前的 `kotone-postprocess` crate、`kotone_core::postprocess`）和识别记录
//! （`kotone_core::history`）搬进了语音输入插件（`plugins/voice-input`），`crates/` 里不再有它们；`crates/` 也不依赖这个插件
//! （插件只依赖 `kotone-plugin`，插件自己的测试管）。
//!
//! 照名字找（`.rs`、`Cargo.toml`；快照 `.json` 是改之前存的，不算）。还留着这些名字的文件写在 [`ALLOWED`] 里、写明为什么——
//! 都是“以前叫这个”的对照表、升级时认旧设置的地方、注释，或者同名的别的东西。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const NAMES: &[&str] = &[
    "postprocess",
    "post_processing",
    "PostProcess",
    "postProcessing",
    "kotone_core::history",
    "history_dir",
    "history.list",
    "history.delete",
    "history.clear",
    "HistoryMode",
    "HistoryConfig",
    "HistoryRecord",
    "HistoryOutcome",
    "\"history\"",
];

/// 还留着这些名字的文件：（相对仓库根的路径，为什么）。
const ALLOWED: &[(&str, &str)] = &[
    (
        "crates/kotone-cli/src/lib.rs",
        "测试：config set 不再认 history.* 配置键",
    ),
    (
        "crates/kotone-cli/src/mcp.rs",
        "MCP 快照测试：058 快照以后删掉的 kotone_postprocess_* 工具名",
    ),
    (
        "crates/kotone-core/src/config/foundation.rs",
        "快照测试：073 以后从内部记录那张表里拿掉的 history / postProcessing",
    ),
    (
        "crates/kotone-core/src/config/overrides.rs",
        "注释和测试：以前 postProcessing 整段写的那张表删了",
    ),
    (
        "crates/kotone-core/src/hotkey_bindings_tests.rs",
        "升级测试：0.1 的热键旧键名 togglePostProcessingHotkey / cyclePostProcessingHotkey",
    ),
    (
        "crates/kotone-core/src/settings/tests.rs",
        "升级：读配置时把 0.1 的 postProcessing / history 原样挪进插件的设置（RETIRED_VOICE_INPUT_IN_PLUGIN）的测试（函数第 4 步 10b 挪进了 upgrade_old_config.rs）",
    ),
    (
        "crates/kotone-core/src/upgrade_old_config.rs",
        "升级：读配置时把 0.1 的 postProcessing / history 原样挪进插件的设置（RETIRED_VOICE_INPUT_IN_PLUGIN；第 4 步 10b 从 settings.rs 挪来）",
    ),
    (
        "crates/kotone-core/src/upgrade.rs",
        "升级：删掉的工具名 history.* / postprocess.* 去哪儿了（REMOVED_TOOLS）和它的测试",
    ),
    (
        "crates/kotone-core/tests/voice_input_moved.rs",
        "这个测试自己（要找的名字）",
    ),
    (
        "crates/kotone-ocr/src/local.rs",
        "同名的别的东西：文字识别检测模型的后处理 db_postprocess",
    ),
    (
        "crates/kotone-ocr/src/ppocr.rs",
        "同名的别的东西：文字识别检测模型的后处理 db_postprocess",
    ),
    (
        "crates/kotone-plugin/src/naming.rs",
        "保留的插件 id：history / postprocess 是以前本体工具的前缀，不给第三方插件用（免得旧自动化里的名字指到别人那里）",
    ),
];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") {
                continue;
            }
            walk(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs")
            || path.file_name().is_some_and(|n| n == "Cargo.toml")
        {
            out.push(path);
        }
    }
}

fn rel(path: &Path) -> String {
    path.strip_prefix(repo())
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn text_processing_and_records_left_the_crates() {
    let mut files = Vec::new();
    walk(&repo().join("crates"), &mut files);
    assert!(files.len() > 100, "{}", files.len());
    let mut found: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        let hits: Vec<&str> = NAMES.iter().copied().filter(|n| text.contains(n)).collect();
        if !hits.is_empty() {
            found.insert(rel(file), hits);
        }
    }
    let extra: Vec<String> = found
        .iter()
        .filter(|(path, _)| !ALLOWED.iter().any(|(p, _)| p == path))
        .map(|(path, hits)| format!("{path}: {hits:?}"))
        .collect();
    assert!(
        extra.is_empty(),
        "crates/ 里还有文字处理 / 识别记录（挪进语音输入插件，或者写进白名单并写明原因）：\n{}",
        extra.join("\n")
    );
    let gone: Vec<&str> = ALLOWED
        .iter()
        .map(|(p, _)| *p)
        .filter(|p| !found.contains_key(*p))
        .collect();
    assert!(gone.is_empty(), "白名单里这几项已经没有了，删掉：{gone:?}");
    assert!(!repo().join("crates/kotone-postprocess").exists());
    assert!(!repo()
        .join("crates/kotone-core/src/postprocess.rs")
        .exists());
    assert!(!repo().join("crates/kotone-core/src/history.rs").exists());
}

#[test]
fn no_crate_depends_on_the_voice_input_plugin() {
    let mut files = Vec::new();
    walk(&repo().join("crates"), &mut files);
    for file in files.iter().filter(|f| f.ends_with("Cargo.toml")) {
        let text = std::fs::read_to_string(file).unwrap();
        assert!(
            !text.contains("kotone-plugin-voice-input"),
            "{} 依赖了语音输入插件（crates/ 不许依赖插件）",
            rel(file)
        );
    }
}
