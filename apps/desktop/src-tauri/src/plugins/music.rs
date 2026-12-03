//! 网易云音乐插件（ADR 034 / 068，走插件桥的内置插件，代码在 `plugins/music/`）在外壳这边的那一点：启动时的升级（ADR 072）。
//!
//! - 设置：0.1.x 的 `music` 段由本体读配置时原样挪进 `plugins.music.settings`；老插件表不照清单存（`settingsVersion` 0）。这里照
//!   插件的 [`upgrade::plan`] 换成清单 `[settings]` 第 1 版（音质恢复默认、音量照搬，都在“变了什么”里记一笔）。只跑一次。
//! - 以前的推送开关 `plugins.music.pushes.login`（玩家关过“登录过期”）：推送删了，成了自带的自动化“登录过期提醒”（默认开）。
//!   玩家关过的在“变了什么”里记一笔（[`PUSH_OFF_NOTE`]），开关本身不搬（自动化的实例这时还没记下来）。
//! - 以前推送记着的“这一次过期”（老插件目录 `<KOTONE_HOME>/plugins/music/login-push.json`，`{"key": "login:<编号>"}`）：照搬成
//!   插件的数据目录里的 [`login::FILE`]（`{"expiredAt": 编号}`），升级以后还没登录时还是同一次过期（卡片的 key 一样是
//!   `login:<编号>`）。旧文件不删；新的已经有了不覆盖。
//! - 登录凭据（凭据库里的 `music:netease`）名字没变，插件经宿主的 `secret` 读（`builtin::LEGACY_SECRETS`），这里不碰。

use std::path::{Path, PathBuf};

use kotone_core::settings::Settings;
use kotone_plugin_music::{login, upgrade, ID};
use serde_json::{json, Value};

/// 以前那条推送的 id（老清单 `[[pushes]]`）。
const OLD_PUSH: &str = "login";
/// 以前推送记着这一次过期的文件（老插件目录里）。
const OLD_EXPIRY: &str = "login-push.json";

/// 玩家关过以前的推送“登录过期”时记的一笔。
pub(crate) const PUSH_OFF_NOTE: &str = "网易云音乐的“登录过期”卡片成了自带的自动化“登录过期提醒”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉";

/// 插件的数据目录（插件桥给插件的，`HostConfig::home`）。
pub(crate) fn data_dir(home: &Path) -> PathBuf {
    home.join("plugins").join(ID).join("data")
}

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
pub(crate) fn upgrade(settings: &mut Settings, home: &Path) -> (bool, Vec<String>) {
    carry_expiry(home);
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

/// 以前推送记着的这一次过期照搬进插件的数据目录（见模块说明）。没有旧文件、读不懂、新的已经有了：什么都不做。
fn carry_expiry(home: &Path) {
    let old = home.join("plugins").join(ID).join(OLD_EXPIRY);
    let new = data_dir(home).join(login::FILE);
    if new.exists() {
        return;
    }
    let Some(at) = std::fs::read_to_string(&old)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| {
            v["key"]
                .as_str()
                .and_then(|key| key.strip_prefix("login:"))
                .and_then(|n| n.parse::<u64>().ok())
        })
    else {
        return;
    };
    let written = std::fs::create_dir_all(data_dir(home))
        .and_then(|()| std::fs::write(&new, json!({ "expiredAt": at }).to_string()));
    if let Err(error) = written {
        kotone_core::log::log(&format!(
            "升级（ADR 072）：网易云音乐以前记着的登录过期没搬过去：{error}"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings_with(entry: Value) -> Settings {
        let mut settings = Settings::default();
        settings
            .plugins
            .insert(ID.into(), serde_json::from_value(entry).unwrap());
        settings
    }

    /// 0.1 / rc 存的音乐设置（版本 0）：照插件的升级换成清单第 1 版（音质恢复默认、音量照搬，各记一笔），开关照旧；只跑一次。
    #[test]
    fn old_music_settings_become_version_one_once() {
        let home = tempfile::tempdir().unwrap();
        let mut settings = settings_with(json!({"enabled": false,
            "settings": {"quality": "lossless", "volume": 30, "trusted": true}}));
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(changed);
        assert_eq!(notes.len(), 2, "{notes:?}");
        let entry = &settings.plugins[ID];
        assert_eq!(entry.enabled, Some(false), "开关照旧");
        assert_eq!(entry.settings_version, upgrade::SETTINGS_VERSION);
        assert_eq!(
            Value::Object(entry.settings.clone()),
            json!({"volume": 30, "trusted": true})
        );
        let before = settings.plugins[ID].clone();
        assert_eq!(upgrade(&mut settings, home.path()), (false, Vec::new()));
        assert_eq!(settings.plugins[ID], before);
    }

    /// 以前关过“登录过期”的推送：开关去掉、记一笔（成了自带的自动化）；开着的只去掉、不记。没有网易云音乐那一项什么都不改。
    #[test]
    fn the_old_push_switch_leaves_a_note_when_it_was_off() {
        let home = tempfile::tempdir().unwrap();
        let mut off = settings_with(json!({"settingsVersion": 1, "pushes": {"login": false}}));
        assert_eq!(
            upgrade(&mut off, home.path()),
            (true, vec![PUSH_OFF_NOTE.to_string()])
        );
        assert!(off.plugins[ID].pushes.is_empty());
        let mut on = settings_with(json!({"settingsVersion": 1, "pushes": {"login": true}}));
        assert_eq!(upgrade(&mut on, home.path()), (true, Vec::new()));
        let mut fresh = Settings::default();
        assert_eq!(upgrade(&mut fresh, home.path()), (false, Vec::new()));
        assert!(fresh.plugins.is_empty());
    }

    /// 以前推送记着的这一次过期搬进插件的数据目录（同一个编号：升级以后还是同一张卡片）；新的已经有了不覆盖；旧文件不删。
    #[test]
    fn the_pending_expiry_carries_over() {
        let home = tempfile::tempdir().unwrap();
        let old_dir = home.path().join("plugins").join(ID);
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(old_dir.join(OLD_EXPIRY), r#"{"key":"login:1700000000000"}"#).unwrap();
        upgrade(&mut Settings::default(), home.path());
        let expiry = login::Expiry::load(Some(data_dir(home.path())));
        assert_eq!(expiry.pending(), Some(1_700_000_000_000));
        assert!(old_dir.join(OLD_EXPIRY).exists(), "旧文件不删");
        let new = data_dir(home.path()).join(login::FILE);
        assert_eq!(
            serde_json::from_str::<Value>(&std::fs::read_to_string(&new).unwrap()).unwrap(),
            json!({"expiredAt": 1_700_000_000_000u64})
        );
        // 新的已经有了：不覆盖
        std::fs::write(&new, r#"{"expiredAt":5}"#).unwrap();
        upgrade(&mut Settings::default(), home.path());
        assert_eq!(std::fs::read_to_string(&new).unwrap(), r#"{"expiredAt":5}"#);
        // 没有旧文件：什么都不写
        let empty = tempfile::tempdir().unwrap();
        upgrade(&mut Settings::default(), empty.path());
        assert!(!data_dir(empty.path()).exists());
    }
}
