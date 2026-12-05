//! 给“0.2.0 变了什么”那一页记的几笔（ADR 072“搬完告诉玩家”）：`<KOTONE_HOME>/upgrade-notes.json`。
//!
//! 文件是一个数组，一笔一项，接着往后加。第 2–4 步各期写的是 `{atMs, what}`；第 4 步 10b 起**只加不改**地多了几个可选字段
//! （以前写的那几项照旧读得懂，读的时候 `kind` 照 `what` 补上）：
//!
//! | 字段 | 是什么 |
//! |---|---|
//! | `atMs` | 记的时候（毫秒） |
//! | `what` | 给玩家看的那句话 |
//! | `kind` | 这一笔算哪一类（[`Kind`]）：`carried` 照搬了的、`reset` 恢复了默认的（含去掉了的）、`changed` 别的变化（换了地方、改了写法、要去点一下）、`backup` 备份在哪、`error` 出错了 |
//! | `step` | 哪一步记的（[`STEPS`] 里的名字），以前写的没有 |
//! | `path` | 备份文件夹（`kind` 是 `backup`，或备份没做完的 `error`） |
//! | `error` | 出错的原因（`kind` 是 `error`） |

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 文件名（`KOTONE_HOME` 下）。
pub const FILE: &str = "upgrade-notes.json";

/// 玩家在“0.2.0 变了什么”那一页点过“知道了”（第 4 步 10c）：`<KOTONE_HOME>/upgrade-notes-seen.json`（`{"seenAtMs": …}`）。只看这个
/// 文件在不在：在就不再自动打开那一页（「关于」里照样能再看）。单放一个文件、不进 `config.json`：它不是设置（配置目录、她的
/// `config.set` 都不该看到它），也不碰 `upgrade-notes.json` 的格式（那是一个数组）。
pub const SEEN_FILE: &str = "upgrade-notes-seen.json";

/// 玩家点过“知道了”没有（[`SEEN_FILE`]）。
pub fn seen(home: &Path) -> bool {
    home.join(SEEN_FILE).is_file()
}

/// 记下玩家点了“知道了”（[`SEEN_FILE`]；再点一次只改时间）。
pub fn mark_seen(home: &Path) -> Result<(), String> {
    let bytes =
        serde_json::to_vec_pretty(&serde_json::json!({ "seenAtMs": crate::clock::now_ms() }))
            .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    std::fs::write(home.join(SEEN_FILE), bytes).map_err(|e| e.to_string())
}

/// 升级链各步的名字（`step` 字段；按启动时的先后）。
pub const STEPS: &[(&str, &str)] = &[
    (STEP_BACKUP, "升级以前的备份"),
    (STEP_SETTINGS, "设置（config.json 里的各样迁移）"),
    (STEP_GAME_LIBRARY, "游戏库从旧的游戏配置搬"),
    (STEP_COMPANION_NOTES, "写给她的游戏说明进她的记忆"),
    (STEP_PERMISSIONS, "权限表从原来的地方导入"),
    (STEP_AUTOMATIONS, "以前内置的自动化、改了名的事件"),
    (STEP_INSTANCES, "插件带的自动化记成实例，内置插件搬键"),
    (STEP_HOTKEYS, "热键只剩两种"),
    (STEP_ROLES, "她原来的名字和头像记进角色卡"),
];
pub const STEP_BACKUP: &str = "backup";
pub const STEP_SETTINGS: &str = "settings";
pub const STEP_GAME_LIBRARY: &str = "game-library";
pub const STEP_COMPANION_NOTES: &str = "companion-notes";
pub const STEP_PERMISSIONS: &str = "permissions";
pub const STEP_AUTOMATIONS: &str = "automations";
pub const STEP_INSTANCES: &str = "instances";
pub const STEP_HOTKEYS: &str = "hotkeys";
pub const STEP_ROLES: &str = "roles";

/// 一笔算哪一类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// 照搬了的（键、自动化、设置照旧，搬到了新地方也照旧能用）。
    Carried,
    /// 恢复了默认的、去掉了的、不会再有的。
    Reset,
    /// 别的变化：换了写法、要玩家去哪里点一下才照旧。
    Changed,
    /// 备份在哪。
    Backup,
    /// 出错了（没搬成、没存上、哪一步崩了）。
    Error,
}

impl Kind {
    /// 照 `upgrade-notes.json` 里的写法（`carried` / `reset` / `changed` / `backup` / `error`）认；认不得是 None。内置插件的说法
    /// （`kotone_plugin::upgrade_note::Kind::name`）照它对上。
    pub fn from_name(name: &str) -> Option<Self> {
        serde_json::from_value(Value::String(name.to_string())).ok()
    }
}

/// 一句话和它算哪一类：**写这句话的地方就说它算哪一类**（第 4 步 10b 审查：不再照说法猜，[`kind_of`] 只给以前写的、没有 `kind`
/// 的旧条目补）。当字符串用（`Deref<Target = str>`、和 `&str` / `String` 比、`join`），以前拿 `Vec<String>` 写的断言照旧成立。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub kind: Kind,
    pub what: String,
}

impl Said {
    pub fn new(kind: Kind, what: impl Into<String>) -> Self {
        Self {
            kind,
            what: what.into(),
        }
    }

    pub fn carried(what: impl Into<String>) -> Self {
        Self::new(Kind::Carried, what)
    }

    pub fn reset(what: impl Into<String>) -> Self {
        Self::new(Kind::Reset, what)
    }

    pub fn changed(what: impl Into<String>) -> Self {
        Self::new(Kind::Changed, what)
    }

    pub fn error(what: impl Into<String>) -> Self {
        Self::new(Kind::Error, what)
    }
}

impl std::ops::Deref for Said {
    type Target = str;
    fn deref(&self) -> &str {
        &self.what
    }
}

impl std::borrow::Borrow<str> for Said {
    fn borrow(&self) -> &str {
        &self.what
    }
}

impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.what)
    }
}

impl PartialEq<str> for Said {
    fn eq(&self, other: &str) -> bool {
        self.what == other
    }
}

impl PartialEq<&str> for Said {
    fn eq(&self, other: &&str) -> bool {
        self.what == *other
    }
}

impl PartialEq<String> for Said {
    fn eq(&self, other: &String) -> bool {
        &self.what == other
    }
}

impl PartialEq<Said> for &str {
    fn eq(&self, other: &Said) -> bool {
        *self == other.what
    }
}

impl From<Said> for String {
    fn from(said: Said) -> String {
        said.what
    }
}

impl PartialEq<Said> for String {
    fn eq(&self, other: &Said) -> bool {
        *self == other.what
    }
}

/// 一笔。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    #[serde(default)]
    pub at_ms: u64,
    pub what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<Kind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Note {
    /// 一句话（写它的地方说的 `kind`）。
    pub fn said(step: &str, said: &Said) -> Self {
        Self {
            at_ms: crate::clock::now_ms(),
            what: said.what.clone(),
            kind: Some(said.kind),
            step: Some(step.to_string()),
            path: None,
            error: None,
        }
    }

    /// 出错的一笔：`what` 给玩家看，`error` 是原因。
    pub fn failed(step: &str, what: &str, error: &str) -> Self {
        Self {
            error: Some(error.to_string()),
            ..Self::said(step, &Said::error(what))
        }
    }

    /// 备份的一笔（[`super::backup::Backup`]）：备份好了、以前就有是 `backup`，没备份完整是 `error`，都带备份文件夹。
    pub fn backup(backup: &super::backup::Backup) -> Self {
        let error = backup.error();
        Self {
            kind: Some(if error.is_some() {
                Kind::Error
            } else {
                Kind::Backup
            }),
            path: Some(backup.path().display().to_string()),
            error,
            ..Self::said(STEP_BACKUP, &Said::new(Kind::Backup, backup.note()))
        }
    }
}

/// 以前写的、没有 `kind` 的旧条目算哪一类（[`read`] 补上；第 2–4 步各期写的那些话照它们的说法分）。新记的每一句在写它的地方就带着
/// `kind`（[`Said`]），不走这里：
/// - 出错：没搬成、没建成、没存上、没复制成……
/// - 恢复默认：恢复了默认、“你以前关过……默认开”、没改过的删了、去掉了、这个工具没了、不会再发生；
/// - 别的变化：要去哪里点“允许”、改成了新写法 / 新名字、旧的不再自动……；
/// - 其余算照搬（“照旧”“搬进了”“搬到”）。
pub fn kind_of(what: &str) -> Kind {
    const ERROR: &[&str] = &[
        "没搬成",
        "没建成",
        "没存上",
        "没复制成",
        "没搬进",
        "没写进",
        "没备份完整",
        "没能",
    ];
    const RESET: &[&str] = &[
        "恢复了默认",
        "恢复默认",
        "你以前关过",
        "你没改过",
        "去掉了",
        "这个工具没了",
        "不会再发生",
    ];
    const CHANGED: &[&str] = &["点“允许”", "点允许", "改写", "新名字", "换成了"];
    if ERROR.iter().any(|m| what.contains(m)) {
        Kind::Error
    } else if RESET.iter().any(|m| what.contains(m)) {
        Kind::Reset
    } else if CHANGED.iter().any(|m| what.contains(m)) {
        Kind::Changed
    } else {
        Kind::Carried
    }
}

/// 读这个 `KOTONE_HOME` 里记着的（读不懂的项跳过；以前写的没有 `kind` 的照 [`kind_of`] 补上）。
pub fn read(home: &Path) -> Vec<Note> {
    raw(home)
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Note>(v).ok())
        .map(|mut n| {
            if n.kind.is_none() {
                n.kind = Some(kind_of(&n.what));
            }
            n
        })
        .collect()
}

fn raw(home: &Path) -> Vec<Value> {
    std::fs::read_to_string(home.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// 接着往后记（原来的项原样留着）。没有要记的不碰文件。
pub fn append(home: &Path, notes: &[Note]) -> Result<(), String> {
    if notes.is_empty() {
        return Ok(());
    }
    let mut all = raw(home);
    for note in notes {
        all.push(serde_json::to_value(note).map_err(|e| e.to_string())?);
    }
    let bytes = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    std::fs::write(home.join(FILE), bytes).map_err(|e| e.to_string())
}

/// `notes` 里这个 `KOTONE_HOME` 还没记过的（`what` 一样就算记过；同一次里重复的只留一个）。
pub fn unseen(home: &Path, notes: &[Note]) -> Vec<Note> {
    let known = raw(home);
    let mut fresh: Vec<Note> = Vec::new();
    for note in notes {
        let seen = known
            .iter()
            .any(|n| n.get("what").and_then(Value::as_str) == Some(note.what.as_str()));
        if !seen && !fresh.iter().any(|f| f.what == note.what) {
            fresh.push(note.clone());
        }
    }
    fresh
}

/// 记几句话（`step` 记的），写日志；存不上只记日志。
pub fn remember(home: &Path, step: &str, whats: &[Said]) {
    let notes: Vec<Note> = whats.iter().map(|w| Note::said(step, w)).collect();
    write_logged(home, &notes);
}

/// [`remember`]，已经记过的同一句不再记（每次启动都会再试的那几笔，例如没搬成的原因）。
pub fn remember_once(home: &Path, step: &str, whats: &[Said]) {
    let notes: Vec<Note> = whats.iter().map(|w| Note::said(step, w)).collect();
    write_logged(home, &unseen(home, &notes));
}

/// 记这几笔（已经组好的，例如备份、出错），写日志；存不上只记日志。
pub fn write_logged(home: &Path, notes: &[Note]) {
    for note in notes {
        crate::log::log(&format!(
            "升级（ADR 072，{}）：{}",
            note.step.as_deref().unwrap_or("-"),
            note.what
        ));
    }
    if let Err(error) = append(home, notes) {
        crate::log::log(&format!("升级：没记下“变了什么”：{error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 以前写的 `{atMs, what}` 照旧读得懂（`kind` 照说法补上），接着往后记时原样留着；新记的多了 `kind`、`step`，备份那一笔带文件夹。
    #[test]
    fn old_entries_stay_and_new_ones_carry_kind_step_and_path() {
        let home = tempfile::tempdir().unwrap();
        let old = serde_json::json!([{"atMs": 5, "what": "说话键 CapsLock（按住说话）照旧"}]);
        std::fs::write(
            home.path().join(FILE),
            serde_json::to_vec_pretty(&old).unwrap(),
        )
        .unwrap();
        remember(
            home.path(),
            STEP_HOTKEYS,
            &[Said::reset("对局复盘的开关恢复了默认（开）")],
        );
        let backup = super::super::backup::Backup::Made {
            path: home.path().join(super::super::backup::DIR),
            files: 3,
        };
        write_logged(home.path(), &[Note::backup(&backup)]);
        let raw: Vec<Value> =
            serde_json::from_slice(&std::fs::read(home.path().join(FILE)).unwrap()).unwrap();
        assert_eq!(raw[0], old[0], "以前的那一项一字不改");
        assert_eq!(raw[1]["kind"], "reset");
        assert_eq!(raw[1]["step"], STEP_HOTKEYS);
        assert!(raw[1].get("path").is_none() && raw[1].get("error").is_none());
        assert_eq!(raw[2]["kind"], "backup");
        assert_eq!(raw[2]["step"], STEP_BACKUP);
        assert_eq!(
            raw[2]["path"],
            home.path().join("backup-before-0.2").display().to_string()
        );
        let notes = read(home.path());
        assert_eq!(notes[0].kind, Some(Kind::Carried), "以前的照说法补上");
        assert_eq!(notes[0].step, None);
        assert_eq!(notes.len(), 3);
    }

    /// “知道了”单记在 [`SEEN_FILE`]：记之前没有、记了以后有，`upgrade-notes.json` 一字不动。
    #[test]
    fn seen_is_its_own_file_and_leaves_the_notes_alone() {
        let home = tempfile::tempdir().unwrap();
        remember(home.path(), STEP_HOTKEYS, &[Said::carried("说话键照旧")]);
        let before = std::fs::read(home.path().join(FILE)).unwrap();
        assert!(!seen(home.path()));
        mark_seen(home.path()).unwrap();
        assert!(seen(home.path()));
        mark_seen(home.path()).unwrap();
        assert!(seen(home.path()));
        assert_eq!(std::fs::read(home.path().join(FILE)).unwrap(), before);
        let raw: Value =
            serde_json::from_slice(&std::fs::read(home.path().join(SEEN_FILE)).unwrap()).unwrap();
        assert!(raw["seenAtMs"].as_u64().is_some());
    }

    /// 同一句只记一次（每次启动都会再试、再说一遍的那几笔）。
    #[test]
    fn remember_once_skips_what_is_already_there() {
        let home = tempfile::tempdir().unwrap();
        let why = Said::error("英雄联盟一键喊话的键没搬成：刚被改过");
        remember_once(home.path(), STEP_INSTANCES, &[why.clone(), why.clone()]);
        remember_once(home.path(), STEP_INSTANCES, std::slice::from_ref(&why));
        let notes = read(home.path());
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].kind, Some(Kind::Error));
    }

    /// 出错的一笔：`kind` 是 `error`，带原因；备份没做完整也是 `error`，带文件夹和原因。
    #[test]
    fn failures_are_errors_with_a_reason() {
        let note = Note::failed(STEP_GAME_LIBRARY, "游戏库这一步出错了", "拒绝访问");
        assert_eq!(note.kind, Some(Kind::Error));
        assert_eq!(note.error.as_deref(), Some("拒绝访问"));
        let failed = super::super::backup::Backup::Failed {
            path: "D:/k/backup-before-0.2".into(),
            files: 1,
            errors: vec!["a.json：被占着".into()],
        };
        let note = Note::backup(&failed);
        assert_eq!(note.kind, Some(Kind::Error));
        assert_eq!(note.path.as_deref(), Some("D:/k/backup-before-0.2"));
        assert_eq!(note.error.as_deref(), Some("a.json：被占着"));
        assert_eq!(note.step.as_deref(), Some(STEP_BACKUP));
    }
}
