//! 游戏库里的游戏（ADR 069 第 2 期）：怎么认（进程名）、怎么启动（启动路径）、图标，加上地基照着做的两个标记
//! （`needsElevatedInput`、`exclusiveFullscreen`）。认游戏、启动、图标、玩家自己加的游戏**唯一的来源**就是这里。
//!
//! - **自带的游戏**：`data/games.json`（和 `data/icons/` 里的图标），随插件升级；
//! - **玩家的**：插件数据目录（宿主分配的 `<KOTONE_HOME>/plugins/game-library/data`）里的 `games.json`：自带游戏上玩家改了的几项
//!   （只记改了的；去掉了的记 `removed`）、玩家自己加的游戏（全记），图标在旁边的 `icons/`。存在数据目录而不是插件设置：这是一列
//!   游戏、带图标文件，不是设置表单里的一个个字段（插件设置照 `FieldSpec` 一项一项给玩家改，也会进配置目录给她代调）。
//!
//! 发聊天的方法、热词、读聊天的区域（ADR 069 第 2 期下半，[`crate::chat`]）也记在同一个 `games.json` 里：自带游戏上玩家改了的
//! 按键整份记、热词只记加了删了哪些；“没对上游戏时”那一份记在 `defaultChat` / `defaultHotwords`。
//!
//! 插件自己（看进程、工具、页面）和外壳（经 crate 直接读，旧游戏中心、`game.*` 旧工具、游戏库关着时地基退回的数据）都用这一份；同一个
//! 进程里改文件时拿 [`WRITE`] 这把锁，每次读都读文件（文件很小），两边看到的总是一样的。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kotone_plugin::manifest::KeySequence;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chat::{self, GameChat, Region, ANY};

/// 玩家的那一份在数据目录里的文件名。
pub const FILE: &str = "games.json";
/// 玩家的图标在数据目录里的子目录。
pub const ICONS: &str = "icons";
/// 导出的小 JSON 的格式版本（`kotoneGame` 这一项）。
pub const EXPORT_VERSION: u32 = 1;

/// 同一个进程里改 `games.json` 的锁（插件和外壳是同一份代码、同一个进程）。
static WRITE: Mutex<()> = Mutex::new(());

const MAX_NAME: usize = 128;
const MAX_PROCESS_NAMES: usize = 64;
const MAX_PROCESS_NAME: usize = 260;
const MAX_LAUNCH_PATH: usize = 1024;
/// 导入的文件最大多大（小 JSON 和 `.kprofile` 里的 `profile.json`）。
pub const MAX_JSON_BYTES: u64 = 1024 * 1024;
/// 图标最大多大。
pub const MAX_ICON_BYTES: u64 = 2 * 1024 * 1024;
/// 页面交过来导入的文件最大多大（和 `.kprofile` 包的上限一样）。
pub const MAX_IMPORT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ICON_SIDE: u32 = 2048;

/// 游戏库里的一个游戏。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Game {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub process_names: Vec<String>,
    /// 玩家填的启动路径（程序、快捷方式或启动器链接）；空 = 按本机装了的游戏找（`find`）。
    #[serde(default)]
    pub launch_path: String,
    /// 图标文件名（[`Library::icon`] 拿字节）。
    #[serde(default)]
    pub icon: Option<String>,
    /// 可能以管理员身份运行：地基看到它在前面而 Kotone 不是管理员身份时提示（打字、按键会被 Windows 拦下）。
    #[serde(default = "yes")]
    pub needs_elevated_input: bool,
    /// 可能用独占全屏：地基看到它独占全屏时收起覆盖层、提示一次。
    #[serde(default = "yes")]
    pub exclusive_fullscreen: bool,
    /// 游戏库自带的（不是玩家加的）。
    #[serde(default)]
    pub builtin: bool,
    /// 读游戏聊天时只识别的那一块（没有 = 整窗）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_region: Option<Region>,
}

/// 标记缺省开着：Kotone 不知道一个游戏会不会这样时照旧检查（和有标记以前一样，地基对所有认得的游戏都查）。
fn yes() -> bool {
    true
}

impl Game {
    pub fn matches(&self, process: &str) -> bool {
        self.process_names
            .iter()
            .any(|p| p.eq_ignore_ascii_case(process))
    }

    /// 看进程用的那几项。
    pub fn known(&self) -> crate::watch::KnownGame {
        crate::watch::KnownGame {
            id: self.id.clone(),
            name: self.name.clone(),
            process_names: self.process_names.clone(),
            needs_elevated_input: self.needs_elevated_input,
            exclusive_fullscreen: self.exclusive_fullscreen,
            chat_region: self.chat_region,
        }
    }
}

/// 自带的游戏（`data/games.json`）。
pub fn builtin_games() -> Vec<Game> {
    let mut games: Vec<Game> =
        serde_json::from_str(include_str!("../data/games.json")).expect("data/games.json");
    for game in &mut games {
        game.builtin = true;
    }
    games
}

/// 自带的图标（随插件编进来）。
fn builtin_icon(name: &str) -> Option<&'static [u8]> {
    match name {
        "lol-kotone.webp" => Some(include_bytes!("../data/icons/lol-kotone.webp")),
        "dota2-kotone.webp" => Some(include_bytes!("../data/icons/dota2-kotone.webp")),
        _ => None,
    }
}

/// 玩家改一个游戏（游戏库的页面、导入）：名字、进程名、启动路径、图标。标记不在这里：照原来的，新游戏用默认。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Edit {
    pub id: String,
    pub name: String,
    pub process_names: Vec<String>,
    pub launch_path: String,
    /// 和现在的图标同名 = 不动；None = 去掉图标；别的名字不认（照原来的）。换图标给 [`Icon`]。
    pub icon: Option<String>,
}

/// 新图标：扩展名和字节（存之前验是不是这种图、尺寸合不合适）。
#[derive(Debug, Clone, Copy)]
pub struct Icon<'a> {
    pub extension: &'a str,
    pub bytes: &'a [u8],
}

/// 玩家那一份里的一条：自带游戏上改了的几项（没改的是 None），或者玩家自己加的游戏（都有）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    process_names: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch_path: Option<String>,
    /// `Some("")` = 去掉了图标（自带游戏上）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    needs_elevated_input: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exclusive_fullscreen: Option<bool>,
    /// 自带的游戏玩家去掉了（不再认）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    removed: bool,
    /// 发聊天的按键（整份；自带游戏上和自带的一样时不记）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat: Option<KeySequence>,
    /// 玩家加的热词。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hotwords_added: Vec<String>,
    /// 玩家删掉的自带热词。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hotwords_removed: Vec<String>,
    /// 读聊天时只识别的那一块。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chat_region: Option<Region>,
}

impl Entry {
    fn apply(&self, game: &mut Game) {
        if let Some(name) = &self.name {
            game.name = name.clone();
        }
        if let Some(processes) = &self.process_names {
            game.process_names = processes.clone();
        }
        if let Some(path) = &self.launch_path {
            game.launch_path = path.clone();
        }
        if let Some(icon) = &self.icon {
            game.icon = (!icon.is_empty()).then(|| icon.clone());
        }
        if let Some(on) = self.needs_elevated_input {
            game.needs_elevated_input = on;
        }
        if let Some(on) = self.exclusive_fullscreen {
            game.exclusive_fullscreen = on;
        }
        if self.chat_region.is_some() {
            game.chat_region = self.chat_region;
        }
    }

    /// 换掉认游戏那几项时留着的：聊天方法、热词、聊天区（不是 [`Edit`] 里的）。
    fn keep_chat_of(mut self, previous: Option<&Entry>) -> Self {
        if let Some(previous) = previous {
            self.chat = previous.chat.clone();
            self.hotwords_added = previous.hotwords_added.clone();
            self.hotwords_removed = previous.hotwords_removed.clone();
            self.chat_region = previous.chat_region;
        }
        self
    }

    /// 玩家自己加的游戏。
    fn custom(&self) -> Game {
        let mut game = Game {
            id: self.id.clone(),
            name: self.id.clone(),
            process_names: Vec::new(),
            launch_path: String::new(),
            icon: None,
            needs_elevated_input: true,
            exclusive_fullscreen: true,
            builtin: false,
            chat_region: None,
        };
        self.apply(&mut game);
        game
    }

    fn is_empty_override(&self) -> bool {
        *self
            == Entry {
                id: self.id.clone(),
                ..Entry::default()
            }
    }
}

/// `games.json`。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    /// 升级到 0.2.0 时从旧的游戏配置（`profiles/`）搬过了（只搬一次，ADR 072）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    imported_profiles: bool,
    /// 升级到 0.2.0 时从旧的游戏配置搬过聊天键、频道、热词了（第 1c 期加的，和上面分开记：只搬一次）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    imported_chat: bool,
    #[serde(default)]
    games: Vec<Entry>,
    /// 没对上游戏时那一份按键（和自带的一样时不记）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    default_chat: Option<KeySequence>,
    /// 没对上游戏时的热词（玩家加的；自带的没有）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    default_hotwords: Vec<String>,
}

/// 游戏库（自带的 + 玩家的）。
#[derive(Debug, Clone)]
pub struct Library {
    /// 数据目录；None = 只有自带的游戏，改不了（宿主没给数据目录时）。
    dir: Option<PathBuf>,
}

impl Library {
    /// 数据目录里的游戏库。
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: Some(dir.into()),
        }
    }

    /// 只有自带的游戏（没有数据目录）。
    pub fn builtin_only() -> Self {
        Self { dir: None }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn file(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(FILE))
    }

    fn load(&self) -> Stored {
        self.file()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn store(&self, stored: &Stored) -> Result<(), String> {
        let (Some(dir), Some(file)) = (self.dir.as_ref(), self.file()) else {
            return Err("游戏库没有数据目录，存不了".into());
        };
        std::fs::create_dir_all(dir).map_err(|e| format!("建游戏库的数据目录失败：{e}"))?;
        let text = serde_json::to_string_pretty(stored).map_err(|e| e.to_string())?;
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("写游戏库失败：{e}"))?;
        std::fs::rename(&tmp, &file).map_err(|e| format!("写游戏库失败：{e}"))
    }

    /// 读改写（拿着锁）。
    fn update<T>(
        &self,
        change: impl FnOnce(&mut Stored) -> Result<T, String>,
    ) -> Result<T, String> {
        let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
        let mut stored = self.load();
        let out = change(&mut stored)?;
        self.store(&stored)?;
        Ok(out)
    }

    /// 认得的全部游戏：自带的（玩家去掉的不算、改过的照改过的）在前，按 `data/games.json` 的顺序；玩家自己加的在后。
    pub fn games(&self) -> Vec<Game> {
        let stored = self.load();
        let mut out = Vec::new();
        for mut game in builtin_games() {
            match stored.games.iter().find(|e| e.id == game.id) {
                Some(entry) if entry.removed => continue,
                Some(entry) => entry.apply(&mut game),
                None => {}
            }
            out.push(game);
        }
        let builtin: BTreeSet<String> = builtin_games().into_iter().map(|g| g.id).collect();
        out.extend(
            stored
                .games
                .iter()
                .filter(|e| !builtin.contains(&e.id) && !e.removed)
                .map(Entry::custom),
        );
        out
    }

    pub fn get(&self, id: &str) -> Option<Game> {
        self.games().into_iter().find(|g| g.id == id)
    }

    /// 图标字节：玩家放的在数据目录里，自带的随插件编进来。
    pub fn icon(&self, id: &str) -> Option<Vec<u8>> {
        let name = self.get(id)?.icon?;
        let name = safe_icon_name(&name)?;
        if let Some(dir) = &self.dir {
            if let Ok(bytes) = std::fs::read(dir.join(ICONS).join(&name)) {
                return Some(bytes);
            }
        }
        builtin_icon(&name).map(<[u8]>::to_vec)
    }

    /// 改一个游戏（没有就加成玩家自己的游戏）；返回改完的样子。
    pub fn save(&self, edit: &Edit, icon: Option<Icon<'_>>) -> Result<Game, String> {
        check_edit(edit)?;
        let icon_file = match icon {
            Some(icon) => Some((
                format!("{}.{}", edit.id, check_icon(icon.extension, icon.bytes)?),
                icon.bytes,
            )),
            None => None,
        };
        let builtin = builtin_games().into_iter().find(|g| g.id == edit.id);
        let current = self.get(&edit.id);
        let icon_name = match (&icon_file, &edit.icon) {
            (Some((name, _)), _) => Some(name.clone()),
            (None, None) => None,
            // 同名不动；不认得的名字照原来的（去掉了的自带游戏照自带的）
            (None, Some(_)) => current
                .as_ref()
                .or(builtin.as_ref())
                .and_then(|g| g.icon.clone()),
        };
        if let Some((name, bytes)) = &icon_file {
            let dir = self
                .dir
                .as_ref()
                .ok_or("游戏库没有数据目录，存不了图标")?
                .join(ICONS);
            std::fs::create_dir_all(&dir).map_err(|e| format!("建图标目录失败：{e}"))?;
            std::fs::write(dir.join(name), bytes).map_err(|e| format!("存图标失败：{e}"))?;
        }
        let id = edit.id.clone();
        self.update(|stored| {
            let old = stored.games.iter().position(|e| e.id == id);
            let previous = old.map(|i| stored.games.remove(i));
            let entry = match &builtin {
                // 自带的：只记和自带的不一样的
                Some(base) => Entry {
                    id: id.clone(),
                    name: (edit.name != base.name).then(|| edit.name.clone()),
                    process_names: (edit.process_names != base.process_names)
                        .then(|| edit.process_names.clone()),
                    launch_path: (!edit.launch_path.is_empty()).then(|| edit.launch_path.clone()),
                    icon: (icon_name != base.icon).then(|| icon_name.clone().unwrap_or_default()),
                    needs_elevated_input: previous.as_ref().and_then(|p| p.needs_elevated_input),
                    exclusive_fullscreen: previous.as_ref().and_then(|p| p.exclusive_fullscreen),
                    removed: false,
                    ..Entry::default()
                }
                .keep_chat_of(previous.as_ref()),
                None => Entry {
                    id: id.clone(),
                    name: Some(edit.name.clone()),
                    process_names: Some(edit.process_names.clone()),
                    launch_path: Some(edit.launch_path.clone()),
                    icon: icon_name.clone(),
                    needs_elevated_input: previous.as_ref().and_then(|p| p.needs_elevated_input),
                    exclusive_fullscreen: previous.as_ref().and_then(|p| p.exclusive_fullscreen),
                    removed: false,
                    ..Entry::default()
                }
                .keep_chat_of(previous.as_ref()),
            };
            if builtin.is_none() || !entry.is_empty_override() {
                stored
                    .games
                    .insert(old.unwrap_or(stored.games.len()), entry);
            }
            Ok(())
        })?;
        self.get(&edit.id)
            .ok_or_else(|| format!("存了但读不回 {}", edit.id))
    }

    /// 导入一个游戏：游戏库里已经有这个 id 的（自带的也算，玩家去掉了的自带游戏恢复回来）就是改这个游戏（照文件里的名字、
    /// 进程名、启动路径；文件里没图标的照原来的图标），不另加一个；没有的加成玩家自己的游戏（`id` 是空的、不合规的换一个
    /// 新的）。`generic` 留给通用设置，不能当游戏；进程名已经是别的游戏的拒掉（同一个进程认成两个游戏会报两次“开了”）。
    pub fn import(&self, mut edit: Edit, icon: Option<Icon<'_>>) -> Result<Game, String> {
        if edit.id == RESERVED_ID {
            return Err(format!("「{RESERVED_ID}」留给通用设置，不能当游戏的 id"));
        }
        let games = self.games();
        let builtin = builtin_games().into_iter().find(|g| g.id == edit.id);
        let existing = games.iter().find(|g| g.id == edit.id).cloned().or(builtin);
        match existing {
            Some(current) => edit.icon = current.icon,
            None => {
                let taken: BTreeSet<String> = games
                    .iter()
                    .map(|g| g.id.clone())
                    .chain(self.load().games.into_iter().map(|e| e.id))
                    .chain([RESERVED_ID.to_string()])
                    .collect();
                if !valid_id(&edit.id) || taken.contains(&edit.id) {
                    edit.id = new_id(&taken);
                }
                edit.icon = None;
            }
        }
        if let Some((process, other)) = edit.process_names.iter().find_map(|p| {
            games
                .iter()
                .find(|g| g.id != edit.id && g.matches(p))
                .map(|g| (p, g))
        }) {
            return Err(format!(
                "进程名 {process} 已经是「{}」的了（{}），同一个进程不能认成两个游戏",
                other.name, other.id
            ));
        }
        self.save(&edit, icon)
    }

    /// 改一个游戏的两个兼容标记（ADR 069 第 4 期，玩家在游戏库的页面上逐个开关）：自带的游戏只记和自带数据不一样的。
    pub fn set_flags(
        &self,
        id: &str,
        needs_elevated_input: bool,
        exclusive_fullscreen: bool,
    ) -> Result<(), String> {
        if self.get(id).is_none() {
            return Err(format!("游戏库里没有 {id}"));
        }
        let builtin = builtin_games().into_iter().find(|g| g.id == id);
        self.update(|stored| {
            let at = match stored.games.iter().position(|e| e.id == id) {
                Some(at) => at,
                None => {
                    stored.games.push(Entry {
                        id: id.to_string(),
                        ..Entry::default()
                    });
                    stored.games.len() - 1
                }
            };
            let entry = &mut stored.games[at];
            match &builtin {
                Some(base) => {
                    entry.needs_elevated_input = (needs_elevated_input
                        != base.needs_elevated_input)
                        .then_some(needs_elevated_input);
                    entry.exclusive_fullscreen = (exclusive_fullscreen
                        != base.exclusive_fullscreen)
                        .then_some(exclusive_fullscreen);
                    if entry.is_empty_override() {
                        stored.games.remove(at);
                    }
                }
                None => {
                    entry.needs_elevated_input = Some(needs_elevated_input);
                    entry.exclusive_fullscreen = Some(exclusive_fullscreen);
                }
            }
            Ok(())
        })
    }

    /// 导入一个文件的内容（游戏库的页面在沙盒里，拿不到文件路径，只拿得到玩家选的文件的字节）：先写进数据目录里的临时文件，
    /// 再照 [`Library::import_file`] 导入，导完删掉临时文件。
    pub fn import_bytes(&self, bytes: &[u8]) -> Result<Game, String> {
        let dir = self.dir.as_ref().ok_or("游戏库没有数据目录，存不了")?;
        if bytes.len() as u64 > MAX_IMPORT_BYTES {
            return Err(format!("文件不能超过 {}MB", MAX_IMPORT_BYTES / 1024 / 1024));
        }
        std::fs::create_dir_all(dir).map_err(|e| format!("建游戏库的数据目录失败：{e}"))?;
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!("import-{}-{n}.tmp", std::process::id()));
        std::fs::write(&tmp, bytes).map_err(|e| format!("写临时文件失败：{e}"))?;
        let out = self.import_file(&tmp);
        let _ = std::fs::remove_file(&tmp);
        out
    }

    /// 去掉一个游戏：玩家自己加的删掉（连图标）；自带的不再认。
    pub fn remove(&self, id: &str) -> Result<(), String> {
        let builtin = builtin_games().iter().any(|g| g.id == id);
        let icon = self.get(id).and_then(|g| g.icon);
        self.update(|stored| {
            stored.games.retain(|e| e.id != id);
            if builtin {
                stored.games.push(Entry {
                    id: id.to_string(),
                    removed: true,
                    ..Entry::default()
                });
            }
            Ok(())
        })?;
        if !builtin {
            self.forget_icon(icon.as_deref());
        }
        Ok(())
    }

    /// 自带的游戏恢复原样（改过的、去掉的都恢复）。
    pub fn reset(&self, id: &str) -> Result<(), String> {
        if !builtin_games().iter().any(|g| g.id == id) {
            return Err(format!("{id} 不是游戏库自带的游戏"));
        }
        let icon = self.get(id).and_then(|g| g.icon);
        self.update(|stored| {
            stored.games.retain(|e| e.id != id);
            Ok(())
        })?;
        if icon.as_deref().is_some_and(|i| builtin_icon(i).is_none()) {
            self.forget_icon(icon.as_deref());
        }
        Ok(())
    }

    fn forget_icon(&self, icon: Option<&str>) {
        if let (Some(dir), Some(name)) = (&self.dir, icon.and_then(safe_icon_name)) {
            let _ = std::fs::remove_file(dir.join(ICONS).join(name));
        }
    }

    /// 导出成一个小 JSON：认游戏、启动，加上发聊天的方法 `chat`（插件标准的按键数据）、热词 `hotwords`（生效的整张表）、
    /// 读聊天的区域 `chatRegion`（有才写）。导入时不认得的项一律忽略。
    pub fn export(&self, id: &str) -> Result<Value, String> {
        let game = self.get(id).ok_or_else(|| format!("游戏库里没有 {id}"))?;
        let chat = self.chat(id).ok_or_else(|| format!("游戏库里没有 {id}"))?;
        let mut out = json!({
            "kotoneGame": EXPORT_VERSION,
            "id": game.id,
            "name": game.name,
            "processNames": game.process_names,
            "launchPath": game.launch_path,
            "chat": chat.keys,
            "hotwords": chat.hotwords,
        });
        if let Some(region) = chat.chat_region {
            out["chatRegion"] = json!(region);
        }
        Ok(out)
    }

    // ------------------------------------------------------------ 聊天方法、热词（ADR 069 第 2 期下半）

    /// 一个游戏现在的聊天方法、热词、聊天区（[`ANY`] = 没对上游戏时那一份；游戏库里没有这个游戏是 None）。玩家自己加的游戏没
    /// 设过按键时是没对上游戏时那一份（实际发的时候也是它）。
    pub fn chat(&self, id: &str) -> Option<GameChat> {
        let stored = self.load();
        let builtin = chat::builtin_chat();
        let any_keys = stored
            .default_chat
            .clone()
            .or_else(|| builtin.get(ANY).cloned())
            .expect("data/chat.json 里有 *");
        if id == ANY {
            return Some(GameChat {
                keys: any_keys,
                hotwords: stored.default_hotwords.clone(),
                removed_builtin_hotwords: Vec::new(),
                chat_region: None,
            });
        }
        let game = self.get(id)?;
        let entry = stored.games.iter().find(|e| e.id == id);
        let base_words = chat::builtin_hotwords(id);
        let (added, removed) = entry
            .map(|e| (e.hotwords_added.clone(), e.hotwords_removed.clone()))
            .unwrap_or_default();
        Some(GameChat {
            keys: entry
                .and_then(|e| e.chat.clone())
                .or_else(|| builtin.get(id).cloned())
                .unwrap_or(any_keys),
            hotwords: chat::effective_hotwords(&base_words, &added, &removed),
            removed_builtin_hotwords: removed,
            chat_region: game.chat_region,
        })
    }

    /// 写进状态表 `chat` 的那一份：每个有自己按键的游戏（自带的、玩家设过的）一份，加上 [`ANY`]。宿主照它给每个游戏登记一个
    /// `game_chat.send` 的方法（插件标准 `keys_in_state`）。
    pub fn chat_methods(&self) -> BTreeMap<String, KeySequence> {
        let stored = self.load();
        let builtin = chat::builtin_chat();
        let mut out = BTreeMap::new();
        for game in self.games() {
            let own = stored
                .games
                .iter()
                .find(|e| e.id == game.id)
                .and_then(|e| e.chat.clone())
                .or_else(|| builtin.get(&game.id).cloned());
            if let Some(keys) = own {
                out.insert(game.id, keys);
            }
        }
        if let Some(any) = self.chat(ANY) {
            out.insert(ANY.to_string(), any.keys);
        }
        out
    }

    /// 一个游戏的热词（[`ANY`] = 没对上游戏时；没有这个游戏是空的）。
    pub fn hotwords(&self, id: &str) -> Vec<String> {
        self.chat(id).map(|c| c.hotwords).unwrap_or_default()
    }

    /// 存一个游戏的聊天方法、热词（生效的整张表，游戏库自己算玩家加了、删了哪些）、聊天区。按键照插件标准的规矩查。
    pub fn save_chat(
        &self,
        id: &str,
        keys: &KeySequence,
        hotwords: &[String],
        chat_region: Option<Region>,
    ) -> Result<(), String> {
        chat::check_keys(keys)?;
        let hotwords = chat::tidy_hotwords(hotwords)?;
        if let Some(region) = &chat_region {
            region.check()?;
        }
        let builtin_keys = chat::builtin_keys(id);
        if id == ANY {
            return self.update(|stored| {
                stored.default_chat = (Some(keys) != builtin_keys.as_ref()).then(|| keys.clone());
                stored.default_hotwords = hotwords;
                Ok(())
            });
        }
        if self.get(id).is_none() {
            return Err(format!("游戏库里没有 {id}"));
        }
        let base_words = chat::builtin_hotwords(id);
        let (added, removed) = chat::hotword_changes(&base_words, &hotwords);
        let is_builtin = builtin_games().iter().any(|g| g.id == id);
        self.update(|stored| {
            let at = match stored.games.iter().position(|e| e.id == id) {
                Some(at) => at,
                None => {
                    stored.games.push(Entry {
                        id: id.to_string(),
                        ..Entry::default()
                    });
                    stored.games.len() - 1
                }
            };
            let entry = &mut stored.games[at];
            entry.chat = (!is_builtin || Some(keys) != builtin_keys.as_ref()).then(|| keys.clone());
            entry.hotwords_added = added;
            entry.hotwords_removed = removed;
            entry.chat_region = chat_region;
            if is_builtin && entry.is_empty_override() {
                stored.games.remove(at);
            }
            Ok(())
        })
    }

    /// 导入一个文件：导出的小 JSON，或者旧的 `.kprofile`（ZIP：`profile.json` + 图标）。能认的读进来（名字、进程名、启动路径、
    /// 图标，聊天键、频道、热词、聊天区），其余忽略。怎么算改、怎么算加见 [`Library::import`]；聊天键、热词先查过再导入，不对的
    /// 整个文件不导入。文件里没写聊天键 / 热词的，照游戏库里原来的。
    pub fn import_file(&self, path: &Path) -> Result<Game, String> {
        let (edit, icon, chat) = self.read_import(path)?;
        let icon = icon
            .as_ref()
            .map(|(extension, bytes)| Icon { extension, bytes });
        let game = self.import(edit, icon)?;
        if !chat.is_empty() {
            let current = self
                .chat(&game.id)
                .ok_or_else(|| format!("导入了但读不回 {}", game.id))?;
            self.save_chat(
                &game.id,
                chat.keys.as_ref().unwrap_or(&current.keys),
                chat.hotwords.as_deref().unwrap_or(&current.hotwords),
                chat.chat_region.or(current.chat_region),
            )?;
        }
        self.get(&game.id)
            .ok_or_else(|| format!("导入了但读不回 {}", game.id))
    }

    /// 读要导入的文件：认游戏那几项、图标、聊天那几项（查过了）。
    #[allow(clippy::type_complexity)]
    fn read_import(
        &self,
        path: &Path,
    ) -> Result<(Edit, Option<(String, Vec<u8>)>, ChatImport), String> {
        let mut head = [0u8; 4];
        {
            use std::io::Read as _;
            let mut file = std::fs::File::open(path)
                .map_err(|e| format!("打开 {} 失败：{e}", path.display()))?;
            let _ = file.read(&mut head);
        }
        if head.starts_with(b"PK") {
            let package = crate::kprofile::read(path)?;
            let chat = ChatImport::from_old(&package.chat)?;
            return Ok((package.edit, package.icon, chat));
        }
        let size = std::fs::metadata(path)
            .map_err(|e| format!("读 {} 失败：{e}", path.display()))?
            .len();
        if size > MAX_JSON_BYTES {
            return Err(format!("文件不能超过 {}KB", MAX_JSON_BYTES / 1024));
        }
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("读 {} 失败（要是 UTF-8 文本）：{e}", path.display()))?;
        let value: Value = serde_json::from_str(&text).map_err(|e| format!("不是 JSON：{e}"))?;
        let edit = edit_from_export(&value)?;
        let chat = ChatImport::from_export(&value)?;
        Ok((edit, None, chat))
    }

    /// 升级到 0.2.0（ADR 072 搬迁表“自己加的游戏”那一行，加上自带游戏玩家改过的启动路径 / 进程名 / 名字 / 图标、删掉的）：从旧的
    /// 游戏配置目录（`<KOTONE_HOME>/profiles`）搬进来。只搬一次（搬完在 `games.json` 记一笔）；返回给“0.2.0 变了什么”那一页的
    /// 几笔（None = 以前搬过了）。旧文件不动。
    ///
    /// 每一句在这里就说它算哪一类（[`kotone_plugin::upgrade_note::Said`]）。
    pub fn import_old_profiles(
        &self,
        profiles: &Path,
    ) -> Result<Option<Vec<kotone_plugin::upgrade_note::Said>>, String> {
        if self.load().imported_profiles {
            return Ok(None);
        }
        let mut notes = Vec::new();
        let mut files: Vec<PathBuf> = std::fs::read_dir(profiles)
            .map(|dir| {
                dir.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        let builtins = builtin_games();
        for game in &builtins {
            if profiles.join(format!(".{}-deleted", game.id)).exists() {
                self.remove(&game.id)?;
                // 照搬：删掉的照旧删着
                notes.push(kotone_plugin::upgrade_note::Said::carried(format!(
                    "你删掉的游戏「{}」在游戏库里也不再认（想要回来，在游戏库里恢复）",
                    game.name
                )));
            }
        }
        for file in files {
            let Some(old) = std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| serde_json::from_str::<OldProfile>(&text).ok())
            else {
                continue;
            };
            if old.id == OLD_GENERIC || !valid_id(&old.id) {
                continue;
            }
            let icon_bytes = old.icon.as_deref().and_then(|name| {
                let name = safe_icon_name(name)?;
                let bytes = std::fs::read(profiles.join("icons").join(&name)).ok()?;
                let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
                Some((extension, bytes))
            });
            match builtins.iter().find(|g| g.id == old.id) {
                Some(base) => {
                    if self.get(&base.id).is_none() {
                        continue; // 删掉了（上面）
                    }
                    let processes = tidy_processes(old.process_names.clone().unwrap_or_default());
                    let changed_processes =
                        old.process_names.is_some() && processes != base.process_names;
                    let changed_launch = !tidy_launch_path(&old.launch_path).is_empty();
                    let changed_name =
                        !old.display_name.trim().is_empty() && old.display_name.trim() != base.name;
                    let changed_icon =
                        old.icon.is_some() && old.icon != base.icon && icon_bytes.is_some();
                    if !(changed_processes || changed_launch || changed_name || changed_icon) {
                        continue;
                    }
                    let edit = Edit {
                        id: base.id.clone(),
                        name: if changed_name {
                            tidy_name(&old.display_name)
                        } else {
                            base.name.clone()
                        },
                        process_names: if changed_processes {
                            processes
                        } else {
                            base.process_names.clone()
                        },
                        launch_path: tidy_launch_path(&old.launch_path),
                        icon: base.icon.clone(),
                    };
                    let icon = changed_icon
                        .then_some(icon_bytes.as_ref())
                        .flatten()
                        .map(|(extension, bytes)| Icon { extension, bytes });
                    match self.save(&edit, icon).or_else(|_| self.save(&edit, None)) {
                        Ok(_) => {
                            let mut what = Vec::new();
                            if changed_launch {
                                what.push("启动路径");
                            }
                            if changed_processes {
                                what.push("进程名");
                            }
                            if changed_name {
                                what.push("名字");
                            }
                            if changed_icon {
                                what.push("图标");
                            }
                            notes.push(kotone_plugin::upgrade_note::Said::carried(format!(
                                "「{}」你改过的{}搬进了游戏库",
                                base.name,
                                what.join("、")
                            )));
                        }
                        Err(error) => notes.push(kotone_plugin::upgrade_note::Said::error(
                            format!("「{}」你改过的设置没搬进游戏库：{error}", base.name),
                        )),
                    }
                }
                None => {
                    let name = if old.display_name.trim().is_empty() {
                        old.id.clone()
                    } else {
                        tidy_name(&old.display_name)
                    };
                    // 旧的游戏配置收得比游戏库宽（进程名可以带路径）：整理成游戏库收的样子，别让整个游戏搬不进来
                    let edit = Edit {
                        id: old.id.clone(),
                        name: name.clone(),
                        process_names: tidy_processes(
                            old.process_names.clone().unwrap_or_default(),
                        ),
                        launch_path: tidy_launch_path(&old.launch_path),
                        icon: None,
                    };
                    let icon = icon_bytes
                        .as_ref()
                        .map(|(extension, bytes)| Icon { extension, bytes });
                    // 图标坏了的不带图标再试一次
                    match self.save(&edit, icon).or_else(|_| self.save(&edit, None)) {
                        Ok(_) => notes.push(kotone_plugin::upgrade_note::Said::carried(format!(
                            "你自己加的游戏「{name}」搬进了游戏库"
                        ))),
                        Err(error) => notes.push(kotone_plugin::upgrade_note::Said::error(
                            format!("你自己加的游戏「{name}」没搬进游戏库：{error}"),
                        )),
                    }
                }
            }
        }
        self.update(|stored| {
            stored.imported_profiles = true;
            Ok(())
        })?;
        Ok(Some(notes))
    }

    /// 升级到 0.2.0（ADR 072 搬迁表“聊天键、频道、控制台、延时、粘贴、热词”那一行，ADR 069 第 2 期下半）：从旧的游戏配置目录
    /// 搬聊天方法、热词、聊天区进来——自带游戏玩家改过的、玩家自己加的游戏的、“通用”的（进没对上游戏时那一份）。只搬一次（搬完
    /// 在 `games.json` 记 `importedChat`，和认游戏那几项分开记：第 1b 期已经搬过认游戏的也会搬这一次）；返回给“0.2.0 变了什么”
    /// 那一页的几笔（None = 以前搬过了）。旧文件不动。
    ///
    /// - 旧的等待收得宽（每个最多 5 秒）：压进插件标准的规矩（每个最多 2 秒、加起来少于 3 秒），压过的说一声；
    /// - 自带游戏的热词只记玩家加的（文件里有、自带的没有）和明说删掉的（`removedBuiltinHotwords`）：旧文件里缺的自带热词是
    ///   后来自带的加的，不算玩家删的；
    /// - 游戏库里没有的游戏（删掉了的自带游戏、没搬进来的自己加的游戏）不搬。
    ///
    /// 每一句在这里就说它算哪一类（[`kotone_plugin::upgrade_note::Said`]）：等待压过的算变化。
    pub fn import_old_chat(
        &self,
        profiles: &Path,
    ) -> Result<Option<Vec<kotone_plugin::upgrade_note::Said>>, String> {
        if self.load().imported_chat {
            return Ok(None);
        }
        let mut notes = Vec::new();
        let mut files: Vec<PathBuf> = std::fs::read_dir(profiles)
            .map(|dir| {
                dir.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        for file in files {
            let Some(old) = std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| serde_json::from_str::<OldProfile>(&text).ok())
            else {
                continue;
            };
            if !valid_id(&old.id) {
                continue;
            }
            let id = if old.id == OLD_GENERIC {
                ANY.to_string()
            } else {
                old.id.clone()
            };
            let Some(current) = self.chat(&id) else {
                continue;
            };
            let builtin = id == ANY || builtin_games().iter().any(|g| g.id == id);
            let name = if id == ANY {
                "通用（没对上游戏时）".to_string()
            } else {
                self.get(&id).map(|g| g.name).unwrap_or_else(|| id.clone())
            };
            let mut what = Vec::new();
            let mut clamped = false;
            let keys = match chat::keys_from_old(&old.chat) {
                Ok(Some((keys, was_clamped))) => {
                    let base = chat::builtin_keys(&id);
                    if !builtin || base.as_ref() != Some(&keys) {
                        what.push("聊天键和频道");
                        clamped = was_clamped;
                    }
                    keys
                }
                Ok(None) => current.keys.clone(),
                Err(error) => {
                    notes.push(kotone_plugin::upgrade_note::Said::error(format!(
                        "「{name}」的聊天键没搬进游戏库（{error}），照游戏库的"
                    )));
                    current.keys.clone()
                }
            };
            let hotwords = match &old.chat.hotwords {
                Some(words) => {
                    let words = chat::tidy_hotwords(words).unwrap_or_else(|_| {
                        words
                            .iter()
                            .map(|w| w.trim().to_string())
                            .filter(|w| {
                                !w.is_empty() && w.chars().count() <= chat::MAX_HOTWORD_CHARS
                            })
                            .take(chat::MAX_HOTWORDS)
                            .collect()
                    });
                    if builtin && id != ANY {
                        let base = chat::builtin_hotwords(&id);
                        let added: Vec<String> = words
                            .iter()
                            .filter(|w| !base.contains(w))
                            .cloned()
                            .collect();
                        let removed: Vec<String> = old
                            .chat
                            .removed_builtin_hotwords
                            .clone()
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|w| base.contains(w))
                            .collect();
                        if !added.is_empty() || !removed.is_empty() {
                            what.push("热词");
                        }
                        chat::effective_hotwords(&base, &added, &removed)
                    } else {
                        if !words.is_empty() {
                            what.push("热词");
                        }
                        words
                    }
                }
                None => current.hotwords.clone(),
            };
            let region = old.chat.chat_region.filter(|r| r.check().is_ok());
            if region.is_some() && id != ANY {
                what.push("聊天框区域");
            }
            if what.is_empty() {
                continue;
            }
            let region = if id == ANY {
                None
            } else {
                region.or(current.chat_region)
            };
            match self.save_chat(&id, &keys, &hotwords, region) {
                Ok(()) => {
                    let mut note = if builtin {
                        format!("「{name}」你改过的{}搬进了游戏库", what.join("、"))
                    } else {
                        format!("你自己加的游戏「{name}」的{}搬进了游戏库", what.join("、"))
                    };
                    if clamped {
                        note.push_str(&format!(
                            "（按键之间的等待超出了新的上限，压到了每个最多 {} 毫秒、加起来少于 {} 毫秒）",
                            chat::MAX_DELAY_MS,
                            chat::MAX_TOTAL_MS
                        ));
                    }
                    // 照搬；等待压过的算变化
                    notes.push(if clamped {
                        kotone_plugin::upgrade_note::Said::changed(note)
                    } else {
                        kotone_plugin::upgrade_note::Said::carried(note)
                    });
                }
                Err(error) => notes.push(kotone_plugin::upgrade_note::Said::error(format!(
                    "「{name}」的{}没搬进游戏库：{error}",
                    what.join("、")
                ))),
            }
        }
        self.update(|stored| {
            stored.imported_chat = true;
            Ok(())
        })?;
        Ok(Some(notes))
    }
}

/// 旧的游戏配置里“通用”那一份（不对应游戏，不搬；导入时也不能当游戏的 id）。
const RESERVED_ID: &str = "generic";
const OLD_GENERIC: &str = RESERVED_ID;

/// 旧的进程名整理成游戏库收的样子：带路径的取文件名，空的丢掉，重复的（不分大小写）只留一个，太长的丢掉，最多
/// [`MAX_PROCESS_NAMES`] 个。
fn tidy_processes(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let file = name.trim().rsplit(['/', '\\']).next().unwrap_or("").trim();
        if file.is_empty()
            || file.chars().count() > MAX_PROCESS_NAME
            || out.iter().any(|p| p.eq_ignore_ascii_case(file))
        {
            continue;
        }
        out.push(file.to_string());
    }
    out.truncate(MAX_PROCESS_NAMES);
    out
}

/// 旧的名字：去掉两头空白，太长的截短。
fn tidy_name(name: &str) -> String {
    name.trim().chars().take(MAX_NAME).collect()
}

/// 旧的启动路径：游戏库不收的（太长、换行）当没填。
fn tidy_launch_path(path: &str) -> String {
    let path = path.trim();
    if path.chars().count() > MAX_LAUNCH_PATH || path.contains(['\r', '\n', '\0']) {
        String::new()
    } else {
        path.to_string()
    }
}

/// 旧的游戏配置（`profiles/*.json`、`.kprofile` 里的 `profile.json`）里游戏库认的那几项；别的忽略。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OldProfile {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub process_names: Option<Vec<String>>,
    #[serde(default)]
    pub launch_path: String,
    #[serde(default)]
    pub icon: Option<String>,
    /// 聊天键、频道、热词、聊天区（第 1c 期起读）。
    #[serde(flatten)]
    pub chat: chat::OldChat,
}

/// 要导入的聊天那几项（没写的是 None：照游戏库里原来的）。
#[derive(Debug, Clone, Default)]
struct ChatImport {
    keys: Option<KeySequence>,
    hotwords: Option<Vec<String>>,
    chat_region: Option<Region>,
}

impl ChatImport {
    fn is_empty(&self) -> bool {
        self.keys.is_none() && self.hotwords.is_none() && self.chat_region.is_none()
    }

    /// 导出的小 JSON 里的 `chat`、`hotwords`、`chatRegion`（写了就要对）。
    fn from_export(value: &Value) -> Result<Self, String> {
        let keys = match value.get("chat") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let keys: KeySequence = serde_json::from_value(v.clone())
                    .map_err(|e| format!("chat（发聊天的按键）读不懂：{e}"))?;
                chat::check_keys(&keys).map_err(|e| format!("chat（发聊天的按键）不对：{e}"))?;
                Some(keys)
            }
        };
        let hotwords = match value.get("hotwords") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let words: Vec<String> = serde_json::from_value(v.clone())
                    .map_err(|e| format!("hotwords（热词）要是一列字：{e}"))?;
                Some(chat::tidy_hotwords(&words)?)
            }
        };
        let chat_region = match value.get("chatRegion") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let region: Region = serde_json::from_value(v.clone())
                    .map_err(|e| format!("chatRegion（聊天区）读不懂：{e}"))?;
                region.check()?;
                Some(region)
            }
        };
        Ok(Self {
            keys,
            hotwords,
            chat_region,
        })
    }

    /// 旧的 `.kprofile` 里的聊天键、频道、热词、聊天区（旧的收得宽：等待压进规矩，坏的频道去掉）。
    fn from_old(old: &chat::OldChat) -> Result<Self, String> {
        let keys = chat::keys_from_old(old)
            .map_err(|e| format!("旧配置里的聊天键不对：{e}"))?
            .map(|(keys, _)| keys);
        let hotwords = match &old.hotwords {
            Some(words) => Some(chat::tidy_hotwords(words)?),
            None => None,
        };
        let chat_region = old.chat_region.filter(|r| r.check().is_ok());
        Ok(Self {
            keys,
            hotwords,
            chat_region,
        })
    }
}

/// 导出的小 JSON → 玩家的游戏。
fn edit_from_export(value: &Value) -> Result<Edit, String> {
    let version = value.get("kotoneGame").and_then(Value::as_u64);
    if version.is_none() {
        return Err("不是游戏库导出的游戏（没有 kotoneGame）".into());
    }
    if version > Some(EXPORT_VERSION as u64) {
        return Err("这个游戏是更新的 Kotone 导出的，先升级 Kotone".into());
    }
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let name = text("name");
    if name.is_empty() {
        return Err("导出的游戏没有名字".into());
    }
    Ok(Edit {
        id: text("id"),
        name,
        process_names: value
            .get("processNames")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default(),
        launch_path: text("launchPath"),
        icon: None,
    })
}

/// 游戏 id：ASCII 字母、数字、连字符、下划线，1–64 个（和旧的游戏配置一样）。
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn new_id(taken: &BTreeSet<String>) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default();
    (0u32..)
        .map(|n| format!("game-{now}-{n}"))
        .find(|id| !taken.contains(id))
        .expect("总有一个没用过的")
}

fn check_edit(edit: &Edit) -> Result<(), String> {
    if !valid_id(&edit.id) {
        return Err(format!(
            "游戏 id 只能是 1–64 个 ASCII 字母、数字、连字符和下划线：{}",
            edit.id
        ));
    }
    let name = edit.name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(format!("游戏的名字要有，不能超过 {MAX_NAME} 个字"));
    }
    if edit.process_names.len() > MAX_PROCESS_NAMES {
        return Err(format!("进程名不能超过 {MAX_PROCESS_NAMES} 个"));
    }
    if edit.process_names.iter().any(|p| {
        p.trim().is_empty() || p.chars().count() > MAX_PROCESS_NAME || p.contains(['/', '\\'])
    }) {
        return Err("进程名要是程序文件名（例如 Game.exe），不能是空的、不能带路径".into());
    }
    if edit.launch_path.chars().count() > MAX_LAUNCH_PATH
        || edit.launch_path.contains(['\r', '\n', '\0'])
    {
        return Err(format!("启动路径不能超过 {MAX_LAUNCH_PATH} 个字，不能换行"));
    }
    Ok(())
}

/// 图标文件名只认字母数字、点、下划线、连字符（不许 `..`、分隔符）。
fn safe_icon_name(name: &str) -> Option<String> {
    (!name.is_empty()
        && name.len() <= 64
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')))
    .then(|| name.to_string())
}

/// 验图标：真的是 PNG / JPEG / WebP、和扩展名对得上、尺寸 1–2048。返回存的扩展名。
pub fn check_icon(extension: &str, bytes: &[u8]) -> Result<&'static str, String> {
    if bytes.len() as u64 > MAX_ICON_BYTES {
        return Err(format!("图标不能超过 {}KB", MAX_ICON_BYTES / 1024));
    }
    let (actual, (width, height)) = if bytes.len() >= 24
        && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && &bytes[12..16] == b"IHDR"
    {
        (
            "png",
            (
                u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
                u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
            ),
        )
    } else if let Some(size) = jpeg_size(bytes) {
        ("jpg", size)
    } else if let Some(size) = webp_size(bytes) {
        ("webp", size)
    } else {
        return Err("图标要是 PNG、JPEG 或 WebP 图片".into());
    };
    let extension = extension.to_ascii_lowercase();
    let same = match actual {
        "jpg" => extension == "jpg" || extension == "jpeg",
        other => extension == other,
    };
    if !same {
        return Err(format!("图标扩展名 .{extension} 和实际的 {actual} 对不上"));
    }
    if width == 0 || height == 0 || width > MAX_ICON_SIDE || height > MAX_ICON_SIDE {
        return Err(format!(
            "图标尺寸要在 1×1 到 {MAX_ICON_SIDE}×{MAX_ICON_SIDE} 之间，这张是 {width}×{height}"
        ));
    }
    Ok(actual)
}

// 下面两个照 kotone-core 的游戏配置导入（ADR 069 第 4 期删了）原样搬来：只读文件头拿尺寸。
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if !bytes.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut i = 2usize;
    while i + 1 < bytes.len() {
        if bytes[i] != 0xff {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xff {
            i += 1;
        }
        let marker = *bytes.get(i)?;
        i += 1;
        if marker == 0xd8 || marker == 0xd9 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        let length = u16::from_be_bytes([*bytes.get(i)?, *bytes.get(i + 1)?]) as usize;
        if length < 2 || i.checked_add(length)? > bytes.len() {
            return None;
        }
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) {
            if length < 7 {
                return None;
            }
            let height = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            return Some((width, height));
        }
        i += length;
    }
    None
}

fn webp_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" => {
            let width = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let height = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            Some((width, height))
        }
        b"VP8L" if bytes[20] == 0x2f => {
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8 " if bytes[23..26] == [0x9d, 0x01, 0x2a] => Some((
            u16::from_le_bytes([bytes[26], bytes[27]]) as u32 & 0x3fff,
            u16::from_le_bytes([bytes[28], bytes[29]]) as u32 & 0x3fff,
        )),
        _ => None,
    }
}
