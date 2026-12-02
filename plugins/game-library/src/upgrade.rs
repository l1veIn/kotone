//! 升级到 0.2.0（ADR 072）时游戏库这一边的对照表：游戏中心（本体，ADR 069 第 4 期删了）在总线上发的 `game.*` 里，和游戏库的
//! 事件一一对应的那几个。外壳启动时拿它改写玩家存下的自动化的触发（`kotone_script::library::AutomationLibrary::rename_events`）：
//! 本体不写插件的事件名，对照表放在插件这里（和 1b 的 `Library::import_old_profiles` 一样）。
//!
//! 没有一一对应的（`game.phase_changed`、`game.match_started`、`game.match_ended`：游戏库不再合成阶段和局，ADR 069）不在表里：
//! 外壳不改那几条触发，记一笔“这条触发不会再发生”。

/// （游戏中心的事件，游戏库的事件）。
pub const RENAMED_EVENTS: &[(&str, &str)] = &[
    ("game.started", "game-library.started"),
    ("game.stopped", "game-library.stopped"),
    ("game.focused", "game-library.focused"),
    ("game.unfocused", "game-library.unfocused"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// 对照表的新名字都是游戏库清单里登记的事件，带的数据也一样只有游戏 id（`game`，事件上带着）。
    #[test]
    fn every_new_name_is_declared_in_the_manifest() {
        let manifest = kotone_plugin::Manifest::from_toml(crate::MANIFEST).unwrap();
        for (old, new) in RENAMED_EVENTS {
            assert!(old.starts_with("game."), "{old}");
            assert!(
                manifest.events.iter().any(|e| e.name == *new),
                "{new} 不在游戏库的清单里"
            );
        }
    }
}
