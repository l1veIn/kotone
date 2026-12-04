//! 英雄联盟插件（ADR 068，代码在 `plugins/lol/`，还在旧插件表里，8d 上插件桥）在外壳这边的那一点：启动时的升级（ADR 072）。
//!
//! - 第 4 步 8b-1：对局中的六个推送开关 `plugins.lol.pushes.*`（关键等级、出成装了、技能转好了、资源快刷了、对面阵亡、你阵亡时）
//!   推送删了，成了自带的自动化（默认开）。玩家关过的在“变了什么”里记一笔（[`PUSH_OFF_NOTES`]），开关本身不搬（和 CS2、原神
//!   一样：自动化的实例这时还没记下来）。剩下的五个（开局战绩、这局总结、今天的状态、选英雄、海克斯三选一）8b-2 再拆。

use kotone_core::settings::Settings;
use kotone_plugin_lol::ID;

/// 以前的推送（清单 `[[pushes]]` 的 id）→ 关过时记的一笔。
pub(crate) const PUSH_OFF_NOTES: &[(&str, &str)] = &[
    (
        "enemy-ult",
        "英雄联盟的“关键等级”现在是自带的自动化“对面大招好了”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉",
    ),
    (
        "enemy-item",
        "英雄联盟的“出成装了”现在是自带的自动化“出装提醒”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉，或者把“范围”调成只报关键装备",
    ),
    (
        "spell-ready",
        "英雄联盟的“技能转好了”现在是自带的自动化“召唤师技能转好”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉",
    ),
    (
        "objective",
        "英雄联盟的“资源快刷了”现在是自带的自动化“资源刷新提醒”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉",
    ),
    (
        "enemies-down",
        "英雄联盟的“对面阵亡”现在是自带的自动化“对面倒了一片”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉",
    ),
    (
        "my-death",
        "英雄联盟的“你阵亡时”卡片现在是自带的自动化“我阵亡时看对面装备”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉",
    ),
];

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
pub(crate) fn upgrade(settings: &mut Settings) -> (bool, Vec<String>) {
    let Some(entry) = settings.plugins.get_mut(ID) else {
        return (false, Vec::new());
    };
    let mut changed = false;
    let mut notes = Vec::new();
    for (push, note) in PUSH_OFF_NOTES {
        if let Some(on) = entry.pushes.remove(*push) {
            changed = true;
            if !on {
                notes.push((*note).into());
            }
        }
    }
    (changed, notes)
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

    /// 以前关过的对局中的推送：开关去掉、各记一笔（成了哪条自带的自动化、到哪关）；开着的只去掉、不记；还没拆的五个推送开关
    /// （8b-2）、插件开关、设置不动。没有英雄联盟那一项什么都不改；跑第二次什么都不改。
    #[test]
    fn the_in_game_push_switches_leave_notes_when_they_were_off() {
        let mut off = settings_with(
            json!({"enabled": true, "settings": {"opgg": false}, "pushes": {
                "enemy-ult": false, "enemy-item": false, "spell-ready": true, "objective": false,
                "enemies-down": false, "my-death": false, "opening": false, "summary": true
            }}),
        );
        let (changed, notes) = upgrade(&mut off);
        assert!(changed);
        let want: Vec<String> = PUSH_OFF_NOTES
            .iter()
            .filter(|(id, _)| *id != "spell-ready")
            .map(|(_, note)| note.to_string())
            .collect();
        assert_eq!(notes, want);
        let entry = &off.plugins[ID];
        assert_eq!(
            entry.pushes.keys().map(String::as_str).collect::<Vec<_>>(),
            ["opening", "summary"],
            "还没拆的五个 8b-2 再说"
        );
        assert_eq!(entry.enabled, Some(true));
        assert_eq!(
            Value::Object(entry.settings.clone()),
            json!({"opgg": false})
        );
        for (id, note) in PUSH_OFF_NOTES {
            assert!(note.contains("自带的自动化"), "{id}");
            assert!(note.contains("「自动化」页"), "{id}");
            assert!(note.starts_with("英雄联盟的"), "{id}");
        }
        assert_eq!(upgrade(&mut off), (false, Vec::new()), "只跑一次");
        let mut on = settings_with(json!({"pushes": {"enemy-item": true}}));
        assert_eq!(upgrade(&mut on), (true, Vec::new()));
        let mut fresh = Settings::default();
        assert_eq!(upgrade(&mut fresh), (false, Vec::new()));
        assert!(fresh.plugins.is_empty());
    }

    /// 记的那一笔里写的自动化名字就是插件带的那几条的名字（改了名字这里跟着改）。
    #[test]
    fn the_notes_name_the_bundled_automations() {
        for (id, note) in PUSH_OFF_NOTES {
            let (_, file) = kotone_plugin_lol::AUTOMATIONS
                .iter()
                .find(|(stem, _)| stem == id)
                .unwrap_or_else(|| panic!("{id} 没有自带的自动化"));
            let name = file
                .lines()
                .find_map(|l| l.strip_prefix("name = \""))
                .and_then(|l| l.strip_suffix('"'))
                .unwrap();
            assert!(note.contains(&format!("“{name}”")), "{id}：{note}");
        }
    }
}
