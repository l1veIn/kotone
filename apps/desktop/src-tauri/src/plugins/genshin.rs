//! 原神 已迁到外部包。这里仅保留从 0.1 / RC 跨版本升级所需的数据转换。
//!
//! - 设置：老插件表不照清单存（`settingsVersion` 0）。这里照插件的 [`upgrade::plan`] 换成清单 `[settings]` 第 1 版（BetterGI 的
//!   目录照搬、记一笔）。只跑一次。
//! - 以前的推送开关 `plugins.genshin.pushes.runs`（玩家关过“BetterGI 的运行”）：推送删了，成了自带的自动化“BetterGI 任务进度”
//!   （默认开）。玩家关过的在“变了什么”里记一笔（插件的 `upgrade::PUSH_OFF_NOTES`），开关本身不搬（自动化的实例这时还没记下来）。
//! - 老插件目录 `<KOTONE_HOME>/plugins/genshin/` 里的接收端地址（`webhook.json`：端口和令牌）、运行记录（`runs.json`）、改 BetterGI
//!   配置前的备份（`backups/`）：照搬进插件的数据目录（`<KOTONE_HOME>/plugins/genshin/data/`）。令牌不变，BetterGI 里填好的通知
//!   地址照旧能用，卸载时的 cleanup 也找得到以前的备份。旧文件不删；新的已经有了不覆盖。
//!
//! 第 4 步 9e-1：只属于这个插件的数据（以前的推送 id 和关过时记的那一笔、要照搬的文件）是插件 crate 给的（`upgrade` 模块），外壳照通用的
//! 搬法（[`super::old_data`]）。

use std::path::Path;

use kotone_core::settings::Settings;
pub(crate) mod upgrade;
pub(crate) use kotone_plugin::naming::MIGRATED_GENSHIN as ID;

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
pub(crate) fn upgrade(
    settings: &mut Settings,
    home: &Path,
) -> (bool, Vec<kotone_core::upgrade::notes::Said>) {
    super::old_data::carry_files(home, ID, upgrade::CARRIED);
    let Some(entry) = settings.plugins.get_mut(ID) else {
        return (false, Vec::new());
    };
    let plan = upgrade::plan(&mut entry.settings_version, &mut entry.settings);
    let mut notes = crate::startup::upgrade::from_plugin_all(plan.notes);
    let pushes = super::old_data::drop_old_pushes(&mut entry.pushes, upgrade::PUSH_OFF_NOTES);
    notes.extend(pushes.notes);
    let changed = plan.changed || pushes.changed;
    (changed, notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// 插件的数据目录（插件桥给插件的，`HostConfig::home`）。
    fn data_dir(home: &Path) -> PathBuf {
        crate::plugins::old_data::data_dir(home, ID)
    }

    /// 以前那条推送关过时记的一笔（插件 crate 给的，第 4 步 9e-1 从外壳挪过去）。
    const PUSH_OFF_NOTE: &str = crate::plugins::genshin::upgrade::PUSH_OFF_NOTES[0].1;
    use serde_json::{json, Value};

    fn settings_with(entry: Value) -> Settings {
        let mut settings = Settings::default();
        settings
            .plugins
            .insert(ID.into(), serde_json::from_value(entry).unwrap());
        settings
    }

    /// 0.1 / rc 存的原神设置（版本 0）：照插件的升级换成清单第 1 版（目录照搬、记一笔），开关照旧；只跑一次。
    #[test]
    fn old_genshin_settings_become_version_one_once() {
        let home = tempfile::tempdir().unwrap();
        let mut settings = settings_with(json!({"enabled": true,
            "settings": {"path": "E:/Tools/BetterGI", "trusted": true}}));
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(changed);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("E:/Tools/BetterGI"));
        let entry = &settings.plugins[ID];
        assert_eq!(entry.enabled, Some(true), "开关照旧");
        assert_eq!(entry.settings_version, upgrade::SETTINGS_VERSION);
        assert_eq!(
            Value::Object(entry.settings.clone()),
            json!({"path": "E:/Tools/BetterGI", "trusted": true})
        );
        let before = settings.plugins[ID].clone();
        assert_eq!(upgrade(&mut settings, home.path()), (false, Vec::new()));
        assert_eq!(settings.plugins[ID], before);
    }

    /// 以前关过“BetterGI 的运行”的推送：开关去掉、记一笔（成了自带的自动化）；开着的只去掉、不记。没有原神那一项什么都不改。
    #[test]
    fn the_old_push_switch_leaves_a_note_when_it_was_off() {
        let home = tempfile::tempdir().unwrap();
        let mut off = settings_with(json!({"settingsVersion": 1, "pushes": {"runs": false}}));
        assert_eq!(
            upgrade(&mut off, home.path()),
            (
                true,
                vec![kotone_core::upgrade::notes::Said::reset(PUSH_OFF_NOTE)]
            )
        );
        assert!(off.plugins[ID].pushes.is_empty());
        let mut on = settings_with(json!({"settingsVersion": 1, "pushes": {"runs": true}}));
        assert_eq!(upgrade(&mut on, home.path()), (true, Vec::new()));
        let mut fresh = Settings::default();
        assert_eq!(upgrade(&mut fresh, home.path()), (false, Vec::new()));
        assert!(fresh.plugins.is_empty());
    }

    /// 接收端的地址（令牌不变：BetterGI 里填好的地址照旧能用）、运行记录、备份搬进插件的数据目录；旧的不删；新的已经有了不覆盖。
    #[test]
    fn the_receiver_address_runs_and_backups_carry_over() {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join("plugins").join(ID);
        std::fs::create_dir_all(old.join("backups")).unwrap();
        let address = r#"{"port":17345,"token":"0123456789abcdef0123456789abcdef"}"#;
        std::fs::write(old.join("webhook.json"), address).unwrap();
        std::fs::write(old.join("runs.json"), "[]").unwrap();
        std::fs::write(old.join("backups/config-1.json"), "{}").unwrap();
        upgrade(&mut Settings::default(), home.path());
        let data = data_dir(home.path());
        assert_eq!(
            std::fs::read_to_string(data.join("webhook.json")).unwrap(),
            address
        );
        assert_eq!(
            std::fs::read_to_string(data.join("runs.json")).unwrap(),
            "[]"
        );
        assert_eq!(
            std::fs::read_to_string(data.join("backups/config-1.json")).unwrap(),
            "{}"
        );
        assert!(old.join("webhook.json").exists(), "旧文件不删");
        // 新的已经有了：不覆盖
        std::fs::write(data.join("webhook.json"), "{}").unwrap();
        upgrade(&mut Settings::default(), home.path());
        assert_eq!(
            std::fs::read_to_string(data.join("webhook.json")).unwrap(),
            "{}"
        );
        // 没有旧的：什么都不写
        let empty = tempfile::tempdir().unwrap();
        upgrade(&mut Settings::default(), empty.path());
        assert!(!data_dir(empty.path()).exists());
    }
}
