//! CS2 已迁到外部包。这里仅保留从 0.1 / RC 跨版本升级所需的数据转换。
//!
//! - 设置：老插件表不照清单存（`settingsVersion` 0）。这里照插件的 [`upgrade::plan`] 换成清单 `[settings]` 第 1 版（关过的“写入
//!   游戏的配置文件”照搬成关、记一笔）。只跑一次。
//! - 以前设置里的端口和令牌（不是玩家的设置）：写进插件的数据目录（`<KOTONE_HOME>/plugins/cs2/data/gsi.json`）。令牌不变，游戏目录
//!   里已经写好的 cfg 照旧能用。那里已经有了不覆盖。
//! - 以前写 cfg 前的备份（老插件目录 `<KOTONE_HOME>/plugins/cs2/backups/`）：照搬进数据目录的 `backups/`，卸载时的 cleanup 也找得到
//!   以前的备份。旧文件不删；新的已经有了不覆盖。
//! - 以前的五个推送开关 `plugins.cs2.pushes.*`：推送删了，成了自带的自动化（默认开）。玩家关过的在“变了什么”里记一笔
//!   （[`PUSH_OFF_NOTES`]），开关本身不搬（自动化的实例这时还没记下来；和 5a 原神一样）。
//! - 第 4 步 9e-1：只属于 CS2 的数据（推送 id 和那几笔、要照搬的文件夹）是插件 crate 给的（`upgrade::PUSH_OFF_NOTES`、
//!   `upgrade::CARRIED`），外壳照通用的搬法（[`super::old_data`]）。

use std::path::{Path, PathBuf};

use kotone_core::settings::Settings;
pub(crate) mod upgrade;
pub(crate) use kotone_plugin::naming::MIGRATED_CS2 as ID;

/// 插件的数据目录（插件桥给插件的，`HostConfig::home`）。
pub(crate) fn data_dir(home: &Path) -> PathBuf {
    super::old_data::data_dir(home, ID)
}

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
    if let Some(gsi) = &plan.gsi {
        write_gsi(home, gsi);
    }
    let mut notes = crate::startup::upgrade::from_plugin_all(plan.notes);
    let pushes = super::old_data::drop_old_pushes(&mut entry.pushes, upgrade::PUSH_OFF_NOTES);
    notes.extend(pushes.notes);
    (plan.changed || pushes.changed, notes)
}

/// 以前设置里的端口和令牌写进数据目录（那里已经有了不覆盖）。
fn write_gsi(home: &Path, gsi: &serde_json::Value) {
    let dir = data_dir(home);
    let file = dir.join(upgrade::GSI_FILE);
    if file.exists() {
        return;
    }
    if let Err(error) =
        std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&file, gsi.to_string()))
    {
        kotone_core::log::log(&format!(
            "升级（ADR 072）：CS2 插件以前的端口和令牌没搬过去：{error}"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::cs2::upgrade::PUSH_OFF_NOTES;
    use serde_json::{json, Value};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn settings_with(entry: Value) -> Settings {
        let mut settings = Settings::default();
        settings
            .plugins
            .insert(ID.into(), serde_json::from_value(entry).unwrap());
        settings
    }

    /// 0.1 / rc 存的 CS2 设置（版本 0）：关过的“写入游戏的配置文件”照搬成关、记一笔；端口和令牌写进数据目录（令牌不变）、
    /// 从设置里去掉；开关照旧；只跑一次。
    #[test]
    fn old_cs2_settings_become_version_one_once() {
        let home = tempfile::tempdir().unwrap();
        let mut settings = settings_with(json!({"enabled": true,
            "settings": {"writeCfg": false, "port": 23731, "token": TOKEN}}));
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(changed);
        assert_eq!(notes, [upgrade::write_cfg_off_note()]);
        let entry = &settings.plugins[ID];
        assert_eq!(entry.enabled, Some(true), "开关照旧");
        assert_eq!(entry.settings_version, upgrade::SETTINGS_VERSION);
        assert_eq!(
            Value::Object(entry.settings.clone()),
            json!({"write_cfg": false})
        );
        let gsi: Value = serde_json::from_str(
            &std::fs::read_to_string(data_dir(home.path()).join(upgrade::GSI_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(gsi, json!({"port": 23731, "token": TOKEN}));
        let before = settings.plugins[ID].clone();
        assert_eq!(upgrade(&mut settings, home.path()), (false, Vec::new()));
        assert_eq!(settings.plugins[ID], before);
        // 数据目录里已经有了：不覆盖
        let mut again = settings_with(json!({"settings": {"port": 30000, "token": TOKEN}}));
        upgrade(&mut again, home.path());
        assert_eq!(
            std::fs::read_to_string(data_dir(home.path()).join(upgrade::GSI_FILE)).unwrap(),
            json!({"port": 23731, "token": TOKEN}).to_string()
        );
    }

    /// 以前关过的推送：开关去掉、各记一笔（成了哪条自带的自动化、到哪关）；开着的只去掉、不记。没有 CS2 那一项什么都不改。
    #[test]
    fn the_old_push_switches_leave_notes_when_they_were_off() {
        let home = tempfile::tempdir().unwrap();
        let mut off = settings_with(json!({"settingsVersion": 1, "pushes": {
            "bomb": false, "bomb-ten": false, "match-point": false, "halftime": true, "match-end": false
        }}));
        let (changed, notes) = upgrade(&mut off, home.path());
        assert!(changed);
        let want: Vec<String> = PUSH_OFF_NOTES
            .iter()
            .filter(|(id, _)| *id != "halftime")
            .map(|(_, note)| note.to_string())
            .collect();
        assert_eq!(notes, want);
        assert!(off.plugins[ID].pushes.is_empty());
        for (id, note) in PUSH_OFF_NOTES {
            assert!(note.contains("自带的自动化"), "{id}");
            assert!(note.contains("「自动化」页"), "{id}");
        }
        let mut on = settings_with(json!({"settingsVersion": 1, "pushes": {"bomb": true}}));
        assert_eq!(upgrade(&mut on, home.path()), (true, Vec::new()));
        let mut fresh = Settings::default();
        assert_eq!(upgrade(&mut fresh, home.path()), (false, Vec::new()));
        assert!(fresh.plugins.is_empty());
    }

    /// 写 cfg 前的备份搬进插件的数据目录；旧的不删；新的已经有了不覆盖；没有旧的什么都不写。
    #[test]
    fn the_cfg_backups_carry_over() {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join("plugins").join(ID).join("backups");
        std::fs::create_dir_all(&old).unwrap();
        let name = "gamestate_integration_kotone.cfg.1700000000000.bak";
        std::fs::write(old.join(name), "\"Someone\"\n{\n}\n").unwrap();
        upgrade(&mut Settings::default(), home.path());
        let data = data_dir(home.path());
        assert_eq!(
            std::fs::read_to_string(data.join("backups").join(name)).unwrap(),
            "\"Someone\"\n{\n}\n"
        );
        assert!(old.join(name).exists(), "旧文件不删");
        let empty = tempfile::tempdir().unwrap();
        upgrade(&mut Settings::default(), empty.path());
        assert!(!data_dir(empty.path()).exists());
    }
}
