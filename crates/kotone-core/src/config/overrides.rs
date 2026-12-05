//! `config.json` 只存相对默认值的覆写（ADR 073“历史记录与只存非默认”）。`crate::settings::save_to` 写盘前用 [`prune`]
//! 去掉和默认一样的叶子；读的时候照旧“默认为底、文件盖上去”（`crate::settings::load_from`），旧的完整文件照常读。
//!
//! 有几处读配置时的迁移是看“文件里有没有这一项”的（没有就当老配置迁），去掉它们会让下次读出来的不一样，所以：
//! - [`PINNED`]：这几项一直写，和默认一样也写；
//! - [`ATOMIC`]：这几段要么整段不写（和默认一样），要么整段写（迁移按整段的形状认新旧）。
//!
//! 写盘时还会兜底：把去掉默认以后的那份照读配置的路子读一遍，和完整的那份读出来的比，不一样就整份照旧写（`save_to`），
//! 保证玩家下次打开看到的和现在一样。

use serde_json::{Map, Value};

/// 和默认一样也一直写的路径（点分）。读配置时的迁移看它们在不在：
/// - `assistant.callMode`：没有 = 老用户，按“说一句就走”（`migrate_call_mode_json`）；
/// - `assistant.callHotkeyRevision`：没有 = 版本 0，呼叫键还是旧默认的会被改（`migrate_call_hotkey_json`）；
/// - `assistant.callIdleSeconds`：没有、又把“接着听”关了的，会被改成不通话（`migrate_call_idle_json`）；
/// - `assistant.callHotkeyDefaulted`：0.1.x 升级的判断看它（`migrate_legacy_upgrade_json`：没有就清空呼叫键和连接）；
/// - `hotkeys.bindings`：没有就从旧字段重新造热键表（`migrate_hotkeys_json`）；
/// - `configVersion`（ADR 072）：没有 = 0.2 以前的配置，第一次启动会再备份、升级一次（`upgrade::to_0_2`）；是 0 时本来就不写
///   （`Settings::config_version`），所以这里只在 0.2 起（2）的配置上起作用；
/// - 热键表的旧字段镜像 `assistant.hotkey`、`automationStopHotkey`、`assistant.companion.quickMessages`：每次保存“照表写全”
///   （ADR 040 D8），装回旧版本时旧版本读的是它们（不写的话旧版本会用它自己的旧默认键）。
pub const PINNED: &[&str] = &[
    "configVersion",
    "assistant.callMode",
    "assistant.callHotkeyRevision",
    "assistant.callIdleSeconds",
    "assistant.callHotkeyDefaulted",
    "hotkeys.bindings",
    "assistant.hotkey",
    "automationStopHotkey",
    "assistant.companion.quickMessages",
];

/// 去掉和默认一样的：对象逐个键比（默认里没有的键整个留下），别的（数、文字、数组、null）整个比。[`PINNED`] 一直留。
/// 去掉以后空了的对象也不写。
///
/// 以前还有一张“要么整段写、要么整段不写”的表（`ATOMIC`：文字处理 `postProcessing`、识别记录 `history`，读配置时要看整段
/// 认新旧格式）：ADR 070 第 1 期这两段搬进语音输入插件，本体不再有它们的默认值，默认里没有的键本来就整个留下，表跟着删了。
pub fn prune(full: &Value, default: &Value) -> Value {
    let mut out = prune_at("", full, Some(default)).unwrap_or_else(|| Value::Object(Map::new()));
    for path in PINNED {
        if let Some(value) = get(full, path) {
            set(&mut out, path, value.clone());
        }
    }
    out
}

fn prune_at(path: &str, full: &Value, default: Option<&Value>) -> Option<Value> {
    match (full, default) {
        (_, Some(default)) if full == default => None,
        (Value::Object(map), Some(Value::Object(defaults))) => {
            let mut out = Map::new();
            for (key, value) in map {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                if let Some(kept) = prune_at(&child, value, defaults.get(key)) {
                    out.insert(key.clone(), kept);
                }
            }
            (!out.is_empty()).then_some(Value::Object(out))
        }
        _ => Some(full.clone()),
    }
}

fn get<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |node, part| node.get(part))
}

fn set(value: &mut Value, path: &str, leaf: Value) {
    let parts: Vec<&str> = path.split('.').collect();
    let mut node = value;
    for part in &parts[..parts.len() - 1] {
        if !node.is_object() {
            *node = Value::Object(Map::new());
        }
        node = node
            .as_object_mut()
            .expect("just made an object")
            .entry(part.to_string())
            .or_insert_with(|| Value::Object(Map::new()));
    }
    if !node.is_object() {
        *node = Value::Object(Map::new());
    }
    if let Some(object) = node.as_object_mut() {
        object.insert(parts[parts.len() - 1].to_string(), leaf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_differences_are_kept() {
        let default = json!({
            "a": 1,
            "nested": {"x": true, "y": "keep me default"},
            "list": [1, 2],
            "map": {},
            "maybe": null
        });
        let full = json!({
            "a": 1,
            "nested": {"x": false, "y": "keep me default"},
            "list": [1, 2],
            "map": {"lol": {"enabled": true}},
            "maybe": null,
            "extra": "new"
        });
        assert_eq!(
            prune(&full, &default),
            json!({
                "nested": {"x": false},
                "map": {"lol": {"enabled": true}},
                "extra": "new"
            })
        );
        // 数组整个比：改了一个元素整个数组都写
        let changed = json!({"list": [1, 3]});
        assert_eq!(
            prune(&changed, &json!({"list": [1, 2]})),
            json!({"list": [1, 3]})
        );
        // 一样的全去掉
        assert_eq!(prune(&default, &default), json!({}));
    }

    /// 以前叫 `pinned_paths_are_always_written_and_atomic_ones_whole`：`postProcessing` 以前在 `ATOMIC` 表里整段写；ADR 070
    /// 第 1 期以后本体的默认值里没有它（搬进了语音输入插件的设置），默认里没有的照样整段写。
    #[test]
    fn pinned_paths_are_always_written_and_unknown_objects_whole() {
        let default = json!({
            "assistant": {"callMode": "auto", "callHotkeyRevision": 1, "callIdleSeconds": 30,
                          "callHotkeyDefaulted": true, "hotkey": "Ctrl+Backquote"},
            "hotkeys": {"bindings": [{"key": "Ctrl+Backquote", "command": "kotone.call"}]}
        });
        assert_eq!(
            prune(&default, &default),
            json!({
                "assistant": {"callMode": "auto", "callHotkeyRevision": 1, "callIdleSeconds": 30,
                              "callHotkeyDefaulted": true, "hotkey": "Ctrl+Backquote"},
                "hotkeys": {"bindings": [{"key": "Ctrl+Backquote", "command": "kotone.call"}]}
            })
        );
        let mut off = default.clone();
        off["postProcessing"] = json!({"enabled": false, "pipelines": [{"id": "default"}]});
        assert_eq!(
            prune(&off, &default)["postProcessing"],
            json!({"enabled": false, "pipelines": [{"id": "default"}]}),
            "默认里没有的整段写"
        );
    }
}
