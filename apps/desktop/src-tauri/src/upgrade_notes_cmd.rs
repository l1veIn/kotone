//! “0.2.0 变了什么”那一页（ADR 072“搬完告诉玩家”，第 4 步 10c）的命令：读记下的几笔（`upgrade-notes.json`，`kind` 已补齐，
//! 页面直接按 `kind` 分组）、记“知道了”（`upgrade-notes-seen.json`）、打开备份文件夹。只有 Kotone 窗口调，不进工具服务。

use std::path::{Path, PathBuf};

use kotone_core::upgrade::backup;
use kotone_core::upgrade::notes as upgrade_notes;
use serde_json::{json, Value};

/// 备份文件夹（在的话）：`backup-before-0.2/`；复制完了还没改成名的是 `.partial`（下次启动改名）。都不在是 None。
fn backup_dir(home: &Path) -> Option<PathBuf> {
    [backup::DIR, backup::PARTIAL]
        .into_iter()
        .map(|name| home.join(name))
        .find(|dir| dir.is_dir())
}

/// 那一页要的：`notes`（记下的每一笔，`[{atMs, what, kind, step?, path?, error?}]`）、`seen`（点过“知道了”没有）、`backupDir`
/// （备份文件夹，不在是 null）、`home`（Kotone 的数据文件夹：要回旧版本时备份复制回哪里）。新装的 `notes` 是空的。
pub(crate) fn upgrade_notes_in(home: &Path) -> Value {
    json!({
        "notes": upgrade_notes::read(home),
        "seen": upgrade_notes::seen(home),
        "backupDir": backup_dir(home).map(|dir| dir.display().to_string()),
        "home": home.display().to_string(),
    })
}

#[tauri::command]
pub(crate) fn upgrade_notes_get() -> Value {
    upgrade_notes_in(&kotone_core::settings::kotone_dir())
}

/// 玩家点了“知道了”：以后不再自动打开那一页。
#[tauri::command]
pub(crate) fn upgrade_notes_dismiss() -> Result<(), String> {
    upgrade_notes::mark_seen(&kotone_core::settings::kotone_dir())
}

/// 在资源管理器里打开备份文件夹（不收路径：只开 Kotone 数据文件夹里的那一个）。
#[tauri::command]
pub(crate) fn upgrade_notes_open_backup() -> Result<(), String> {
    let home = kotone_core::settings::kotone_dir();
    let dir = backup_dir(&home).ok_or_else(|| "备份文件夹不在了".to_string())?;
    crate::open_in_file_manager(&dir)
}

/// 在资源管理器里打开 Kotone 数据文件夹（回到旧版时直接定位，不用玩家手动找路径）。
#[tauri::command]
pub(crate) fn upgrade_notes_open_home() -> Result<(), String> {
    let home = kotone_core::settings::kotone_dir();
    if !home.is_dir() {
        return Err("数据文件夹不在了".to_string());
    }
    crate::open_in_file_manager(&home)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 新装：没有记下的、没有备份；升级过的：几笔照文件给、备份文件夹在（没改成名的 `.partial` 也算）；点了“知道了”以后 `seen`。
    #[test]
    fn the_page_gets_notes_backup_and_seen() {
        let home = tempfile::tempdir().unwrap();
        let fresh = upgrade_notes_in(home.path());
        assert_eq!(fresh["notes"], json!([]));
        assert_eq!(fresh["seen"], false);
        assert_eq!(fresh["backupDir"], Value::Null);

        std::fs::create_dir_all(home.path().join(backup::PARTIAL)).unwrap();
        assert_eq!(
            upgrade_notes_in(home.path())["backupDir"],
            home.path().join(backup::PARTIAL).display().to_string()
        );
        std::fs::create_dir_all(home.path().join(backup::DIR)).unwrap();
        upgrade_notes::remember(
            home.path(),
            upgrade_notes::STEP_HOTKEYS,
            &[upgrade_notes::Said::reset("启停本地识别的热键去掉了")],
        );
        let upgraded = upgrade_notes_in(home.path());
        assert_eq!(upgraded["notes"][0]["kind"], "reset");
        assert_eq!(upgraded["notes"][0]["step"], "hotkeys");
        assert_eq!(
            upgraded["backupDir"],
            home.path().join(backup::DIR).display().to_string()
        );
        assert_eq!(upgraded["home"], home.path().display().to_string());
        assert_eq!(upgraded["seen"], false);
        upgrade_notes::mark_seen(home.path()).unwrap();
        assert_eq!(upgrade_notes_in(home.path())["seen"], true);
    }
}
