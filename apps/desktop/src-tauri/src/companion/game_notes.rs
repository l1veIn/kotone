//! 升级到 0.2.0（ADR 072 搬迁表 `companion_notes` 那一行，ADR 069 第 2 期下半）：旧的游戏配置里玩家写的“陪玩说明”搬进她的
//! 游戏记忆 `memory/games/<游戏 id>.md`，放在最前面一条。这是伙伴那一块的事（她的记忆），不在游戏库插件里。
//!
//! - 只搬一次（搬完在工作区的 `memory/` 下记一个标记，里面是搬过的游戏 id）；
//! - 一份数据（审查）：搬过的游戏，旧「游戏」页这一栏只读（“去角色页「记忆」改”），读聊天的结果、陪玩状态不再带游戏配置里的
//!   说明（[`moved`]），她的回合照“有记忆就不附”；
//! - 不覆盖：记忆里原来有的一条不动，说明放在它们前面；已经有同样一条的不再加；加了超过游戏记忆的上限就不搬、说一声；
//! - 只搬玩家写的：和以前自带的说明一样的不搬（英雄联盟自带的那句随英雄联盟插件重做时进插件的技能，ADR 068）；
//! - 记几笔给“0.2.0 变了什么”那一页。
//!
//! 第 1e 期删旧的游戏配置以前，她的回合在这个游戏没有记忆时照旧附上游戏配置里的说明（`agent/context.rs`）；搬了以后记忆里
//! 有了，就不再附（不会重复）。

use std::collections::BTreeSet;
use std::path::Path;

use kotone_agent::workspace::{valid_game_id, Workspace, GAME_LIMIT};
use serde::Deserialize;

/// 搬过了的标记（工作区 `memory/` 下）。
const MARKER: &str = ".companion-notes-imported";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldProfile {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    companion_notes: String,
}

/// 工作区（`<KOTONE_HOME>/agent/workspace`）。
fn workspace_dir() -> std::path::PathBuf {
    kotone_core::settings::kotone_dir()
        .join("agent")
        .join("workspace")
}

/// 启动时搬一次（`<KOTONE_HOME>/profiles` → `<KOTONE_HOME>/agent/workspace`）。
pub(crate) fn upgrade() {
    let home = kotone_core::settings::kotone_dir();
    let notes = import_old_notes(&home.join("profiles"), &workspace_dir(), builtin_note);
    for note in &notes {
        kotone_core::log::log(&format!("升级（ADR 072）：{note}"));
    }
    crate::foundation::hotkey_bind::remember_upgrade_notes(&notes);
}

/// 以前自带的陪玩说明：kotone-core 自带的游戏配置里按 id 查（外壳不写游戏 id；过渡，第 1e 期随旧的游戏配置删）。
fn builtin_note(id: &str) -> Option<String> {
    kotone_core::profile::builtin_by_id(id).map(|p| p.companion_notes)
}

/// 陪玩说明已经搬进她的游戏记忆的游戏（升级时搬过的、记忆里本来就有这一条的）。没搬过是空的。
pub(crate) fn moved() -> BTreeSet<String> {
    moved_in(&workspace_dir())
}

/// 游戏配置里的陪玩说明，搬进了她的游戏记忆的游戏不再给（一份数据：在记忆里改，读聊天的结果、陪玩状态不带旧的那份）。
pub(crate) fn notes_of(profile: &kotone_core::profile::GameProfile) -> String {
    if profile.companion_notes.is_empty() || moved().contains(&profile.id) {
        return String::new();
    }
    profile.companion_notes.clone()
}

/// [`moved`]：这个工作区。
pub(crate) fn moved_in(workspace: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(workspace.join("memory").join(MARKER))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 从旧的游戏配置目录搬玩家写的陪玩说明进工作区的游戏记忆。返回给“变了什么”那一页的几笔（搬过了的、没东西可搬的是空的）。
pub(crate) fn import_old_notes(
    profiles: &Path,
    workspace: &Path,
    builtin: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    let marker = workspace.join("memory").join(MARKER);
    if marker.exists() {
        return Vec::new();
    }
    let ws = Workspace::new(workspace.to_path_buf());
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(profiles)
        .map(|dir| {
            dir.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    let mut out = Vec::new();
    let mut moved = BTreeSet::new();
    for file in files {
        let Some(old) = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str::<OldProfile>(&text).ok())
        else {
            continue;
        };
        let note = old
            .companion_notes
            .split(['\r', '\n'])
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if note.is_empty() {
            continue;
        }
        let default = builtin(&old.id).unwrap_or_default();
        if note == default.split_whitespace().collect::<Vec<_>>().join(" ")
            || note == default.trim()
        {
            continue;
        }
        let name = if old.display_name.trim().is_empty() {
            old.id.clone()
        } else {
            old.display_name.trim().to_string()
        };
        if !valid_game_id(&old.id) {
            out.push(format!(
                "「{name}」的陪玩说明没搬进她的游戏记忆：游戏 id「{}」不能当记忆的文件名",
                old.id
            ));
            continue;
        }
        let file = format!("games/{}", old.id);
        let current = ws.read_file(&file).unwrap_or_default();
        if current
            .lines()
            .any(|l| l.trim().strip_prefix("- ").map(str::trim) == Some(note.as_str()))
        {
            moved.insert(old.id.clone());
            continue;
        }
        let text = prepend(&current, &old.id, &note);
        if text.chars().count() > GAME_LIMIT {
            out.push(format!(
                "「{name}」的陪玩说明没搬进她的游戏记忆：加上去超过 {GAME_LIMIT} 字（原来的记忆没动）"
            ));
            continue;
        }
        match ws.write_file(&file, &text) {
            Ok(()) => {
                moved.insert(old.id.clone());
                out.push(format!(
                    "「{name}」的陪玩说明搬进了她的游戏记忆（放在最前面一条）"
                ));
            }
            Err(error) => out.push(format!("「{name}」的陪玩说明没搬进她的游戏记忆：{error}")),
        }
    }
    let marked = serde_json::to_string(&moved).unwrap_or_else(|_| "[]".into());
    if let Err(error) = std::fs::create_dir_all(workspace.join("memory"))
        .and_then(|()| std::fs::write(&marker, marked))
    {
        kotone_core::log::log(&format!("升级：没记下陪玩说明搬过了：{error}"));
    }
    out
}

/// 说明放在记忆最前面一条（标题之后、原来第一条之前）；原来没有记忆的写一份新的。
fn prepend(current: &str, id: &str, note: &str) -> String {
    if current.trim().is_empty() {
        return format!("# 游戏记忆：{id}\n\n- {note}\n");
    }
    let mut out = String::new();
    let mut placed = false;
    for line in current.lines() {
        if !placed && line.trim_start().starts_with("- ") {
            out.push_str(&format!("- {note}\n"));
            placed = true;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !placed {
        if !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str(&format!("- {note}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, id: &str, notes: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join(format!("{id}.json")),
            serde_json::json!({"id": id, "displayName": id.to_uppercase(), "companionNotes": notes})
                .to_string(),
        )
        .unwrap();
    }

    /// ADR 072 搬迁表 `companion_notes`：玩家写的说明进她的游戏记忆最前面一条；原来的记忆不动；和自带的一样的不搬；只搬一次。
    /// 隔离的 KOTONE_HOME（临时目录），不碰真的 `~/.kotone`。
    #[test]
    fn player_notes_go_to_the_head_of_her_game_memory_once() {
        let home = tempfile::tempdir().unwrap();
        let profiles = home.path().join("profiles");
        let workspace = home.path().join("agent").join("workspace");
        // 英雄联盟：玩家改过说明；Dota 2：和自带的一样；mine：自己加的游戏，原来就有记忆；Bad：id 当不了文件名
        write(&profiles, "lol", "聊天框在右下角\n记得报闪现");
        write(&profiles, "dota2", "自带的说明");
        write(&profiles, "mine", "我的游戏的说明");
        write(&profiles, "Bad", "坏的");
        write(&profiles, "empty", "  ");
        let ws = Workspace::new(workspace.clone());
        ws.write_file(
            "games/mine",
            "# 游戏记忆：mine\n\n- 原来的一条\n- 原来的第二条\n",
        )
        .unwrap();
        let builtin = |id: &str| match id {
            "lol" => Some("聊天框在左下角".to_string()),
            "dota2" => Some("自带的说明".to_string()),
            _ => None,
        };
        let notes = import_old_notes(&profiles, &workspace, builtin);
        assert_eq!(
            ws.read_file("games/lol").unwrap(),
            "# 游戏记忆：lol\n\n- 聊天框在右下角 记得报闪现\n"
        );
        assert_eq!(
            ws.read_file("games/mine").unwrap(),
            "# 游戏记忆：mine\n\n- 我的游戏的说明\n- 原来的一条\n- 原来的第二条\n"
        );
        assert!(ws.game_memory("dota2").unwrap_or_default().is_empty());
        assert_eq!(notes.len(), 3, "{notes:#?}");
        // 搬过的游戏记着（旧页面只读、读聊天结果不再带说明）；和自带的一样的、搬不了的不算
        assert_eq!(
            moved_in(&workspace).into_iter().collect::<Vec<_>>(),
            ["lol", "mine"]
        );
        assert!(notes
            .iter()
            .any(|n| n.contains("BAD") && n.contains("不能当")));
        // 只搬一次：玩家后来在记忆里删了这一条，不会再搬回来
        ws.write_file("games/lol", "# 游戏记忆：lol\n\n").unwrap();
        assert!(import_old_notes(&profiles, &workspace, builtin).is_empty());
        assert_eq!(ws.read_file("games/lol").unwrap(), "# 游戏记忆：lol\n\n");
    }

    /// 超过游戏记忆的上限：不搬，原来的不动。
    #[test]
    fn a_note_that_does_not_fit_is_left_out() {
        let home = tempfile::tempdir().unwrap();
        let profiles = home.path().join("profiles");
        let workspace = home.path().join("agent").join("workspace");
        write(&profiles, "mine", &"字".repeat(GAME_LIMIT));
        let notes = import_old_notes(&profiles, &workspace, |_| None);
        assert!(notes[0].contains("没搬"), "{notes:?}");
        assert!(Workspace::new(workspace)
            .game_memory("mine")
            .unwrap_or_default()
            .is_empty());
    }
}
