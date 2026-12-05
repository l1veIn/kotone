//! 升级到 0.2.0（ADR 072 搬迁表，ADR 068 第 4 步 4a）：以前存下的网易云音乐设置换成这个插件清单 `[settings]` 第 1 版。外壳启动时
//! 调（`crates/` 不依赖插件）。
//!
//! 0.1.x 把音乐设置存在 config.json 顶层的 `music` 段，本体读配置时已经原样挪进 `plugins.music.settings`
//! （`kotone_core::settings`，字段名 `quality`、`volume` 和清单一样）；老插件表不照清单存，`settingsVersion` 是 0（第 3 步 2b
//! 留给 068 的“版本 0 的迁格式”）。[`plan`] 照 ADR 072 “插件设置恢复默认、在‘变了什么’里列出来”：
//!
//! - **音质**（`quality`）：恢复默认（极高）。选过别的（标准、无损）记一笔，玩家照着在「设置」里改回去。
//! - **音量**（`volume`）：**照搬**（不恢复默认：调低过的音量恢复成 70 会让戴着耳机打游戏的玩家突然被吵到；待玩家定）。读不懂的
//!   丢掉（按默认）。
//! - 别的键（以前版本写的、程序不读的）去掉；Kotone 自己记的（`trusted` 这类保留名）不动。
//! - 版本写成清单的版本：只跑一次（再跑 `settingsVersion` 已经不是 0，什么都不改）。

use kotone_plugin::upgrade_note::Said;
use serde_json::{Map, Value};

use crate::app::{MusicSettings, DEFAULT_VOLUME, QUALITIES};

/// 清单 `[settings] version`（和 plugin.toml 一样，测试锁住）。
pub const SETTINGS_VERSION: u32 = 1;
/// 清单里的字段（短名）。
pub const QUALITY: &str = "quality";
pub const VOLUME: &str = "volume";

/// Kotone 自己记在插件设置里的（`kotone_plugin::naming::RESERVED_SETTING_IDS`）：不是插件的设置，升级不动。
const RESERVED: &[&str] = &["trusted"];

/// 以前的推送开关 `plugins.music.pushes.login`（“登录过期”）→ 玩家关过时“变了什么”里记的一笔。推送删了，成了自带的自动化
/// “登录过期提醒”（默认开），开关本身不搬（自动化的实例这时还没记下来）。外壳照通用的搬法去掉开关、记这一笔（第 4 步 9e-1 从
/// 外壳挪来，一字没改）。
pub const PUSH_OFF_NOTES: &[(&str, &str)] = &[(
    "login",
    "网易云音乐的“登录过期”卡片成了自带的自动化“登录过期提醒”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉",
)];

/// 以前推送记着“这一次过期”的文件（老插件目录 `<KOTONE_HOME>/plugins/music/` 里，`{"key": "login:<编号>"}`）。
pub const OLD_EXPIRY_FILE: &str = "login-push.json";

/// 以前推送记着的这一次过期 → 插件数据目录里 [`crate::login::FILE`] 的内容（`{"expiredAt": 编号}`）：升级以后还没登录时还是同一次
/// 过期（卡片的 key 一样是 `login:<编号>`）。读不懂的是 None。外壳照通用的搬法写（新的已经有了不覆盖，旧文件不删）。
pub fn expiry_from_old(old: &str) -> Option<String> {
    let at = serde_json::from_str::<Value>(old)
        .ok()?
        .get("key")?
        .as_str()?
        .strip_prefix("login:")?
        .parse::<u64>()
        .ok()?;
    Some(serde_json::json!({ "expiredAt": at }).to_string())
}

/// 升级这一次要做的。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// 存下的设置或版本改了：要存盘。
    pub changed: bool,
    /// 给“0.2.0 变了什么”那一页的几笔。
    pub notes: Vec<Said>,
}

/// 改写存下的设置（`plugins.music.settings`）和它的版本（`settingsVersion`），返回这一次要做的。版本已经不是 0 的什么都不改。
pub fn plan(version: &mut u32, stored: &mut Map<String, Value>) -> Plan {
    let mut plan = Plan::default();
    if *version != 0 {
        return plan;
    }
    let old = MusicSettings::from_settings(&Value::Object(stored.clone()));
    let had_quality = stored
        .get(QUALITY)
        .and_then(Value::as_str)
        .is_some_and(|q| q != QUALITIES[0].0);
    let had_volume = stored.get(VOLUME).and_then(Value::as_f64).is_some();
    stored.retain(|key, _| RESERVED.contains(&key.as_str()));
    if had_volume && old.volume != DEFAULT_VOLUME {
        stored.insert(VOLUME.into(), Value::from(old.volume));
        plan.notes.push(Said::carried(format!(
            "网易云音乐的音量照旧（{}）：现在在「插件」→「网易云音乐」→「设置」，也能在配置里搜 plugin.music",
            old.volume
        )));
    }
    if had_quality {
        let name = QUALITIES
            .iter()
            .find(|(value, _)| *value == old.quality())
            .map(|(_, name)| *name)
            .unwrap_or(old.quality.as_str());
        plan.notes.push(Said::reset(format!(
            "网易云音乐的音质恢复成默认的“极高”（以前选的是“{name}”）：要改回去在「插件」→「网易云音乐」→「设置」"
        )));
    }
    // 没存过任何设置（只有开关、推送开关）也写上版本：以后照清单迁
    *version = SETTINGS_VERSION;
    plan.changed = true;
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(version: u32, stored: Value) -> (u32, Map<String, Value>, Plan) {
        let mut version = version;
        let mut stored = stored.as_object().unwrap().clone();
        let plan = plan(&mut version, &mut stored);
        (version, stored, plan)
    }

    /// 0.1 / rc 存的（版本 0）：音质恢复默认并记一笔，音量照搬并记一笔，别的键去掉，Kotone 自己记的留着；版本写成 1；再跑一次
    /// 什么都不改（只跑一次）。
    #[test]
    fn version_zero_resets_quality_and_carries_volume_once() {
        let (version, settings, plan) = run(
            0,
            json!({"quality": "lossless", "volume": 12, "lastPlaylist": "1", "trusted": true}),
        );
        assert_eq!(version, SETTINGS_VERSION);
        assert_eq!(
            settings,
            json!({"volume": 12, "trusted": true})
                .as_object()
                .unwrap()
                .clone()
        );
        assert!(plan.changed);
        assert_eq!(plan.notes.len(), 2, "{:?}", plan.notes);
        assert!(plan.notes.iter().any(|n| n.contains("12")));
        assert!(plan.notes.iter().any(|n| n.contains("无损")));

        let mut again = settings.clone();
        let mut v = version;
        assert_eq!(super::plan(&mut v, &mut again), Plan::default());
        assert_eq!((v, again), (version, settings));
    }

    /// 默认值不写、不记；读不懂的丢掉；什么都没存过的只写版本。
    #[test]
    fn defaults_and_unreadable_values_leave_no_notes() {
        let (version, settings, plan) = run(0, json!({"quality": "exhigh", "volume": 70}));
        assert_eq!(version, 1);
        assert!(settings.is_empty());
        assert!(plan.notes.is_empty());
        assert!(plan.changed);

        let (_, settings, plan) = run(0, json!({"quality": 3, "volume": "loud"}));
        assert!(settings.is_empty());
        assert!(plan.notes.is_empty());

        let (version, settings, plan) = run(0, json!({}));
        assert_eq!(
            (version, settings.is_empty(), plan.changed),
            (1, true, true)
        );

        // 音量超了按上限
        let (_, settings, _) = run(0, json!({"volume": 300}));
        assert_eq!(
            settings,
            json!({"volume": 100}).as_object().unwrap().clone()
        );
    }
}
