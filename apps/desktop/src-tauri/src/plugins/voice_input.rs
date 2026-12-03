//! 语音输入插件（ADR 070，走插件桥的内置插件，代码在 `plugins/voice-input/`）在外壳这边的那一点：启动时的升级（ADR 072）。
//!
//! 0.1 的文字处理（`postProcessing`）和识别记录（`history`）是本体的设置，读配置时原样挪进插件自己的设置
//! （`plugins.voice-input.settings`，`kotone_core::settings` 的 `RETIRED_VOICE_INPUT_IN_PLUGIN`）。这里照插件的
//! [`kotone_plugin_voice_input::upgrade::plan`] 换成插件的设置（文字处理恢复默认、识别记录记几条照旧），再把以前的识别记录
//! （`~/.kotone/history/`，或者玩家选的文件夹）复制一份到插件的数据目录——原来的不删（玩家的数据，ADR 072）。

use std::path::{Path, PathBuf};

use kotone_core::settings::Settings;
use kotone_plugin_voice_input::{records, upgrade, ID};

/// 插件的识别记录目录：`<KOTONE_HOME>/plugins/voice-input/data/records`（插件桥给插件的数据目录，`HostConfig::home`）。
pub(crate) fn records_dir(home: &Path) -> PathBuf {
    records::records_dir(&home.join("plugins").join(ID).join("data"))
}

/// 以前的识别记录默认在哪（0.1 的 `history.dir` 空着时）：`~/.kotone/history`。
fn old_records_dir(home: &Path) -> PathBuf {
    home.join("history")
}

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
///
/// 以前的记录只复制一次（插件记录目录里的 [`records::IMPORTED_MARK`]，玩家清空了记录也不会再复制回来）。自定义的记录目录
/// 复制成以前一直留在设置里（复制失败下次启动再试，失败的原因写进“变了什么”和日志，ADR 072）；那个文件夹这会儿找不到
/// （移动硬盘没插）只记日志、下次再找。默认的 `~/.kotone/history/` 不在就是没用过，记下“复制过”不再找。
pub(crate) fn upgrade(settings: &mut Settings, home: &Path) -> (bool, Vec<String>) {
    let mut notes = Vec::new();
    let mut changed = false;
    let mut custom = None;
    if let Some(entry) = settings.plugins.get_mut(ID) {
        let plan = upgrade::plan(&mut entry.settings);
        changed = plan.changed;
        notes = plan.notes;
        custom = plan.old_records;
    }
    let old = custom.clone().unwrap_or_else(|| old_records_dir(home));
    let new = records_dir(home);
    let done = match records::import_old(&old, &new) {
        Ok(records::OldRecords::Copied(count)) => {
            kotone_core::log::log(&format!(
                "升级（ADR 072）：以前的 {count} 条识别记录复制进了语音输入插件（原来的 {} 没动）",
                old.display()
            ));
            if custom.is_some() {
                notes.push(format!(
                    "识别记录不再放在自己选的文件夹里：以前的 {count} 条记录（连录音）复制了一份到 Kotone 的数据目录（原来的 {} 没动，不要了可以自己删）",
                    old.display()
                ));
            }
            true
        }
        Ok(records::OldRecords::Done | records::OldRecords::Nothing) => true,
        Ok(records::OldRecords::Missing) if custom.is_none() => {
            // 默认的目录不在：没用过语音输入，没有要复制的
            if let Err(error) = records::mark_imported(&new) {
                kotone_core::log::log(&format!("升级（ADR 072）：{error}"));
            }
            true
        }
        Ok(records::OldRecords::Missing) => {
            kotone_core::log::log(&format!(
                "升级（ADR 072）：以前选的识别记录文件夹 {} 这会儿找不到，下次启动再复制",
                old.display()
            ));
            false
        }
        Err(error) => {
            kotone_core::log::log(&format!(
                "升级（ADR 072）：以前的识别记录没复制成（下次启动再试）：{error}"
            ));
            notes.push(format!(
                "以前的识别记录（{}）这次没复制成：{error}。下次打开 Kotone 会再试，原来的记录没动",
                old.display()
            ));
            false
        }
    };
    if done {
        if let Some(entry) = settings.plugins.get_mut(ID) {
            changed |= upgrade::forget_old_records_dir(&mut entry.settings);
        }
    }
    (changed, notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings_with(stored: serde_json::Value) -> Settings {
        let mut settings = Settings::default();
        settings.plugins.entry(ID.into()).or_default().settings =
            stored.as_object().unwrap().clone();
        settings
    }

    /// ADR 070 第 1 期验收（升级）：0.1 的文字处理改过的恢复默认、记一笔；识别记录记几条照旧；以前的记录复制一份进插件的数据
    /// 目录、原来的不删，再启动不再复制（玩家清空了也不再复制）。
    #[test]
    fn old_settings_and_records_move_into_the_plugin() {
        let home = tempfile::tempdir().unwrap();
        let old = old_records_dir(home.path());
        std::fs::create_dir_all(old.join("audio")).unwrap();
        let line = json!({"sessionId": "s1", "ts": "2026-11-01T00:00:00.000Z", "engineId": "e",
            "finalText": "好", "audioMs": 1, "outcome": "sent"});
        std::fs::write(old.join("history.jsonl"), format!("{line}\n")).unwrap();
        std::fs::write(old.join("audio").join("s1.wav"), b"RIFF").unwrap();
        let mut settings = settings_with(json!({
            "postProcessing": {"enabled": true, "pipelines": [{"id": "mine", "steps": [
                {"id": "x", "processorId": "writing.openai-compat", "config": {}}]}]},
            "history": {"mode": "off", "maxRecords": 1000}
        }));
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(changed);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("文字处理"));
        assert_eq!(
            settings.plugins[ID].settings,
            *json!({"records": "不记录"}).as_object().unwrap()
        );
        let new = records_dir(home.path());
        let copied = records::list_in(&new).unwrap();
        assert_eq!(copied.len(), 1);
        assert_eq!(copied[0].session_id, "s1");
        assert!(new.join("audio").join("s1.wav").is_file());
        assert!(old.join("history.jsonl").is_file(), "原来的不删");
        assert!(old.join("audio").join("s1.wav").is_file());
        // 玩家清空了记录（记录文件不在了）、再启动：设置不再改，0.1 的旧记录和录音不会被复制回来（隐私）
        records::clear_in(&new).unwrap();
        assert!(!new.join("records.jsonl").exists());
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(!changed && notes.is_empty());
        assert!(records::list_in(&new).unwrap().is_empty());
        assert!(!new.join("records.jsonl").exists());
        assert!(!new.join("audio").join("s1.wav").exists());
    }

    /// 0.1 里自己选的记录文件夹：复制没成以前一直留在设置里，失败写进“变了什么”，下次启动再试；成了才说“复制了一份”、
    /// 去掉它。
    #[test]
    fn a_custom_records_dir_is_kept_until_the_copy_works() {
        let home = tempfile::tempdir().unwrap();
        let custom = tempfile::tempdir().unwrap();
        let line = json!({"sessionId": "s1", "ts": "2026-11-01T00:00:00.000Z", "engineId": "e",
            "finalText": "好", "audioMs": 1, "outcome": "sent"});
        std::fs::write(custom.path().join("history.jsonl"), format!("{line}\n")).unwrap();
        let dir = custom.path().to_string_lossy().to_string();
        let mut settings = settings_with(json!({"history": {"mode": "capped", "dir": dir}}));
        // 插件的记录目录那里是个文件：复制不了
        let new = records_dir(home.path());
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&new, b"x").unwrap();
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(changed);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("没复制成"), "{notes:?}");
        assert!(!notes[0].contains("复制了一份"), "{notes:?}");
        assert_eq!(
            settings.plugins[ID].settings,
            *json!({"history": {"dir": dir}}).as_object().unwrap(),
            "复制成以前还记得从哪复制"
        );
        // 下次启动：能写了，复制成了才说、才去掉
        std::fs::remove_file(&new).unwrap();
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(changed);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("复制了一份"), "{notes:?}");
        assert!(settings.plugins[ID].settings.is_empty());
        assert_eq!(records::list_in(&new).unwrap().len(), 1);
        assert!(custom.path().join("history.jsonl").is_file(), "原来的不删");
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(!changed && notes.is_empty());
        assert_eq!(records::list_in(&new).unwrap().len(), 1);
    }

    /// 自己选的文件夹这会儿找不到（移动硬盘没插）：不算复制过，留着下次再找，不往“变了什么”里写。
    #[test]
    fn a_missing_custom_dir_is_tried_again_later() {
        let home = tempfile::tempdir().unwrap();
        let gone = home.path().join("gone");
        let dir = gone.to_string_lossy().to_string();
        let mut settings = settings_with(json!({"history": {"mode": "capped", "dir": dir}}));
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(changed && notes.is_empty(), "{notes:?}");
        assert!(!records_dir(home.path())
            .join(records::IMPORTED_MARK)
            .exists());
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(!changed && notes.is_empty());
        assert_eq!(
            settings.plugins[ID].settings,
            *json!({"history": {"dir": dir}}).as_object().unwrap()
        );
    }

    /// 没有旧东西：什么都不改，不新建插件的设置；默认的旧目录不在，记下“复制过”，以后不再找。
    #[test]
    fn nothing_old_changes_nothing() {
        let home = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        let (changed, notes) = upgrade(&mut settings, home.path());
        assert!(!changed && notes.is_empty());
        assert!(!settings.plugins.contains_key(ID));
        let new = records_dir(home.path());
        assert!(new.join(records::IMPORTED_MARK).is_file());
        assert!(!new.join("records.jsonl").exists());
    }
}
