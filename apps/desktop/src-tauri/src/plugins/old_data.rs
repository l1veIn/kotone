//! 走插件桥的内置插件启动时升级（ADR 072）里通用的搬法（第 4 步 9e-1 从各插件的外壳模块收拢）：只属于某个插件的东西（以前的
//! 推送 id 和关过时记的那一笔、老插件目录里要照搬的文件）由插件 crate 给纯数据（各插件的 `upgrade` 模块），外壳照这里搬，
//! 不写哪个游戏、哪个插件（锚点文件夹规矩 3）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 去掉以前的推送开关这一次的结果（[`drop_old_pushes`]）。
#[derive(Debug, Default, PartialEq)]
pub(crate) struct OldPushes {
    /// 开关去掉了（要存盘）。
    pub changed: bool,
    /// 关过的推送各记的那一笔（照插件给的表的顺序）。
    pub notes: Vec<kotone_core::upgrade::notes::Said>,
    /// 关过的推送 id（插件有关过时还要做的事，比如英雄联盟关过三选一的不截屏）。
    pub off: Vec<&'static str>,
}

/// 以前的推送开关（`plugins.<id>.pushes.*`，推送这个概念 ADR 068 收尾删了）：插件给的表（推送 id → 关过时记的一笔，插件的
/// `upgrade::PUSH_OFF_NOTES`）里有的去掉，关过的记那一笔；开关本身不搬（成了自带的自动化，实例这时还没记下来）。表里没有的
/// 不动。去掉以后就没有了，所以只记一次。
pub(crate) fn drop_old_pushes(
    pushes: &mut BTreeMap<String, bool>,
    table: &'static [(&'static str, &'static str)],
) -> OldPushes {
    let mut result = OldPushes::default();
    for (push, note) in table {
        if let Some(on) = pushes.remove(*push) {
            result.changed = true;
            if !on {
                // 推送关过的那一笔都算“恢复默认”：开关去掉了，成了自带的自动化、默认开（`upgrade_chain_tests` 逐句锁着）
                result
                    .notes
                    .push(kotone_core::upgrade::notes::Said::reset(*note));
                result.off.push(push);
            }
        }
    }
    result
}

/// 插件的数据目录（插件桥给插件的，`HostConfig::home`；在旧插件表时的数据目录 `<KOTONE_HOME>/plugins/<id>` 里面）。
pub(crate) fn data_dir(home: &Path, id: &str) -> PathBuf {
    old_dir(home, id).join("data")
}

/// 旧插件表时插件的目录 `<KOTONE_HOME>/plugins/<id>`。
pub(crate) fn old_dir(home: &Path, id: &str) -> PathBuf {
    home.join("plugins").join(id)
}

/// 老插件目录里的文件、文件夹（插件的 `upgrade::CARRIED`）照搬进插件的数据目录：没有的跳过；新的已经有了不覆盖；旧的不删。
/// 文件夹只复制里面一层的文件（以前的备份只有一层）。搬不过去的写进日志，不记“变了什么”。
pub(crate) fn carry_files(home: &Path, id: &str, names: &[&str]) {
    let old = old_dir(home, id);
    let new = data_dir(home, id);
    for name in names {
        let from = old.join(name);
        let to = new.join(name);
        if !from.exists() || to.exists() {
            continue;
        }
        if let Err(error) = std::fs::create_dir_all(&new).and_then(|()| copy(&from, &to)) {
            kotone_core::log::log(&format!(
                "升级（ADR 072）：插件 {id} 以前的 {name} 没搬过去：{error}"
            ));
        }
    }
}

/// 复制一个文件，或者一个文件夹里的文件（只一层）。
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

    const TABLE: &[(&str, &str)] = &[("a", "关过 a"), ("b", "关过 b")];

    /// 第 4 步 9e-1 审查：升级时给玩家看的“变了什么”的原文锁住（9e-1 从外壳挪进各插件 crate 的 `upgrade` 时逐字节对过；以后改了字
    /// 这里就挂，改字要先想清楚已经发出去的 rc 认不认）。期望值是 9e-1 以前（740891fd）外壳里那几份原文照同样的样本拼起来的
    /// FNV-1a 64：英雄联盟、CS2、原神、网易云、同传、游戏语音的推送关过的提示（“id、制表符、原文”），英雄联盟一键喊话搬键的五种提示。
    #[test]
    fn upgrade_notes_keep_their_wording() {
        use kotone_plugin_lol::upgrade::shout_notes;
        let mut lines: Vec<String> = Vec::new();
        for table in [
            kotone_plugin_lol::upgrade::PUSH_OFF_NOTES,
            crate::plugins::cs2::upgrade::PUSH_OFF_NOTES,
            crate::plugins::genshin::upgrade::PUSH_OFF_NOTES,
            kotone_plugin_music::upgrade::PUSH_OFF_NOTES,
            kotone_plugin_interpreter::upgrade::PUSH_OFF_NOTES,
            kotone_plugin_game_voice::upgrade::PUSH_OFF_NOTES,
        ] {
            lines.extend(table.iter().map(|(id, note)| format!("{id}\t{note}")));
        }
        lines.push(shout_notes::moved("对面闪现", "F1").into());
        lines.push(shout_notes::NO_AUTOMATION_INPUT.into());
        lines.push(shout_notes::run_refused("automation.run", "每次问").into());
        lines.push(
            shout_notes::turned_off(kotone_plugin_lol::tools::TOOL_SHOUT, true, "“甲”、“乙”")
                .into(),
        );
        lines.push(
            shout_notes::turned_off(kotone_plugin_lol::tools::TOOL_SHOUT, false, "“甲”").into(),
        );
        lines.push(shout_notes::not_moved("热键表刚被改过").into());
        assert_eq!(lines.len(), 26);
        let fnv = lines
            .join("\n")
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
            });
        // Phase 1：开黑语音显示名统一为“开黑语音”（原为“游戏语音”），重锁 FNV-1a 64
        assert_eq!(fnv, 0xea34_698e_0b56_2393, "升级提示的原文变了");
    }

    /// 表里有的去掉、关过的照表的顺序记；表里没有的不动；再跑一次什么都不改。
    #[test]
    fn old_pushes_are_dropped_and_the_ones_turned_off_noted_once() {
        let mut pushes: BTreeMap<String, bool> = [("b", false), ("a", true), ("other", false)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        let dropped = drop_old_pushes(&mut pushes, TABLE);
        assert!(dropped.changed);
        assert_eq!(dropped.notes, ["关过 b"]);
        assert_eq!(dropped.off, ["b"]);
        assert_eq!(pushes.keys().collect::<Vec<_>>(), ["other"]);
        assert_eq!(drop_old_pushes(&mut pushes, TABLE), OldPushes::default());
    }

    /// 文件和文件夹（一层）照搬；没有的跳过；新的已经有了不覆盖；旧的不删。
    #[test]
    fn old_files_are_carried_without_overwriting() {
        let home = tempfile::tempdir().unwrap();
        let old = old_dir(home.path(), "p");
        std::fs::create_dir_all(old.join("backups")).unwrap();
        std::fs::write(old.join("backups").join("x.cfg"), "x").unwrap();
        std::fs::write(old.join("one.json"), "old").unwrap();
        std::fs::write(old.join("two.json"), "old").unwrap();
        let data = data_dir(home.path(), "p");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("two.json"), "new").unwrap();
        carry_files(
            home.path(),
            "p",
            &["backups", "one.json", "two.json", "missing"],
        );
        assert_eq!(
            std::fs::read_to_string(data.join("backups").join("x.cfg")).unwrap(),
            "x"
        );
        assert_eq!(
            std::fs::read_to_string(data.join("one.json")).unwrap(),
            "old"
        );
        assert_eq!(
            std::fs::read_to_string(data.join("two.json")).unwrap(),
            "new"
        );
        assert!(!data.join("missing").exists());
        assert!(old.join("one.json").exists());
    }
}
