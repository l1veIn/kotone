//! 原神插件（ADR 047 第 3 期 / 068，走插件桥的内置插件，代码在 `plugins/genshin/`）在外壳这边的那一点：启动时的升级（ADR 072）。
//!
//! - 设置：老插件表不照清单存（`settingsVersion` 0）。这里照插件的 [`upgrade::plan`] 换成清单 `[settings]` 第 1 版（BetterGI 的
//!   目录照搬、记一笔）。只跑一次。
//! - 以前的推送开关 `plugins.genshin.pushes.runs`（玩家关过“BetterGI 的运行”）：推送删了，成了自带的自动化“BetterGI 任务进度”
//!   （默认开）。玩家关过的在“变了什么”里记一笔（[`PUSH_OFF_NOTE`]），开关本身不搬（自动化的实例这时还没记下来）。
//! - 老插件目录 `<KOTONE_HOME>/plugins/genshin/` 里的接收端地址（`webhook.json`：端口和令牌）、运行记录（`runs.json`）、改 BetterGI
//!   配置前的备份（`backups/`）：照搬进插件的数据目录（`<KOTONE_HOME>/plugins/genshin/data/`）。令牌不变，BetterGI 里填好的通知
//!   地址照旧能用，卸载时的 cleanup 也找得到以前的备份。旧文件不删；新的已经有了不覆盖。

use std::path::{Path, PathBuf};

use kotone_core::settings::Settings;
use kotone_plugin_genshin::{upgrade, ID};

/// 以前那条推送的 id（老清单 `[[pushes]]`）。
const OLD_PUSH: &str = "runs";
/// 老插件目录里照搬进数据目录的文件、文件夹。
const CARRIED: &[&str] = &["webhook.json", "runs.json", "backups"];

/// 玩家关过以前的推送“BetterGI 的运行”时记的一笔。
pub(crate) const PUSH_OFF_NOTE: &str = "原神的“BetterGI 的运行”卡片成了自带的自动化“BetterGI 任务进度”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉";

/// 插件的数据目录（插件桥给插件的，`HostConfig::home`）。
pub(crate) fn data_dir(home: &Path) -> PathBuf {
    home.join("plugins").join(ID).join("data")
}

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
pub(crate) fn upgrade(settings: &mut Settings, home: &Path) -> (bool, Vec<String>) {
    carry_files(home);
    let Some(entry) = settings.plugins.get_mut(ID) else {
        return (false, Vec::new());
    };
    let plan = upgrade::plan(&mut entry.settings_version, &mut entry.settings);
    let mut changed = plan.changed;
    let mut notes = plan.notes;
    if let Some(on) = entry.pushes.remove(OLD_PUSH) {
        changed = true;
        if !on {
            notes.push(PUSH_OFF_NOTE.into());
        }
    }
    (changed, notes)
}

/// 老插件目录里的那几样照搬进插件的数据目录（见模块说明）。没有的跳过；新的已经有了不覆盖。
fn carry_files(home: &Path) {
    let old = home.join("plugins").join(ID);
    let new = data_dir(home);
    for name in CARRIED {
        let from = old.join(name);
        let to = new.join(name);
        if !from.exists() || to.exists() {
            continue;
        }
        if let Err(error) = std::fs::create_dir_all(&new).and_then(|()| copy(&from, &to)) {
            kotone_core::log::log(&format!(
                "升级（ADR 072）：原神插件以前的 {name} 没搬过去：{error}"
            ));
        }
    }
}

/// 复制一个文件，或者一个文件夹里的文件（备份只有一层）。
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            if entry.file_type()?.is_file() {
                std::fs::copy(entry.path(), to.join(entry.file_name()))?;
            }
        }
        Ok(())
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            (true, vec![PUSH_OFF_NOTE.to_string()])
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
