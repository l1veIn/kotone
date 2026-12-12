//! 设置升级到 0.2 清单的第 1 版（第 4 步 8d-2a；ADR 072 搬迁表，照 CS2 7a 的 `plan` 先例）：以前旧插件表存下的英雄联盟插件设置
//! （`plugins.lol.settings`，`settingsVersion` 是 0，键是 camelCase）换成清单 `[settings]` 第 1 版。纯函数：外壳 8d-2b 切到插件桥
//! 时启动时调（`crates/` 不依赖插件；宿主经桥只从第 1 版起迁，第 0 版不会交给插件的 `on_migrate`）。
//!
//! 以前存了几样（插件自己写的、外壳手画的设置页写的）：
//!
//! - **三选一时看画面**（`watchAugments` → 清单的 `watch_augments`，短名只能小写）：关过的照搬成关（8b-2 升级时“海克斯三选一”推送
//!   关着的已经写成 false、记过一笔，这里不再记）；开着的、没存过的按默认（开）。
//! - **数据来源的选择**（`sourceFor`，页面上点来源标签换的）、**不用下载识别模型**（`augmentOcrDeclined`）：玩家看不到，不进清单，
//!   放插件数据目录的 [`PREFS_FILE`]（键 `sourceFor`、`augment_ocr_declined`）。
//! - **操作客户端的偏好**（`autoAccept`、`acceptDelaySeconds`、`pick`、`ban`，嵌套的 camelCase，放不进 `[settings]`）：放插件数据目录
//!   的 [`CONTROL_FILE`]（原样，插件读的时候照 [`crate::control::ControlSettings`] 限一下秒数）。存过的在“变了什么”记一笔
//!   （[`CONTROL_KEPT_NOTE`]，照 CS2 / 原神的写法，8d-2b 审查）；数据开关“操作客户端”是插件开关（`plugins.lol.sources`），不在这里、
//!   升级不动。
//! - Kotone 自己记的（`trusted` 这类保留名）和外壳升级用的记号 `upgrade_shouts_checked`（[`SHOUTS_CHECKED`]，8b-3 起，外壳
//!   `plugins/lol.rs` 读）留在原处不动；别的键去掉。
//! - 版本写成清单的版本：只跑一次（再跑 `settingsVersion` 已经不是 0，什么都不改）。
//! - 先写数据目录里的文件，写成了才改设置和版本（[`upgrade`]）：写不成的照旧，下次启动再迁（8d-2a 审查后）。
//! - 旧数据目录里的缓存（卡片快照、统计、技能、图片）复制到插件桥的数据目录（[`carry_data`]，外壳 8d-2b 启动时调）。

use kotone_plugin::upgrade_note::{Kind, Said};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value};

/// 清单 `[settings] version`（和 plugin.toml 一样，测试锁住）。
pub const SETTINGS_VERSION: u32 = 1;
/// 清单里的字段（短名）：三选一时看画面。
pub const WATCH_AUGMENTS: &str = "watch_augments";
/// 以前存的键：三选一时看画面。
pub const OLD_WATCH_AUGMENTS: &str = "watchAugments";
/// 以前存的键：页面上选的数据来源（`{rift, mayhemAugments}`）。在 [`PREFS_FILE`] 里也叫这个。
pub const SOURCE_FOR: &str = "sourceFor";
/// 以前存的键：玩家说了不用下载本地文字识别模型。
pub const OLD_OCR_DECLINED: &str = "augmentOcrDeclined";
/// [`PREFS_FILE`] 里的键：玩家说了不用下载本地文字识别模型。
pub const OCR_DECLINED: &str = "augment_ocr_declined";
/// 以前存的键：操作客户端的偏好（[`crate::control::ControlSettings`]）。在 [`CONTROL_FILE`] 里也叫这些。
pub const CONTROL_KEYS: &[&str] = &["autoAccept", "acceptDelaySeconds", "pick", "ban"];
/// 外壳升级用的记号（一键喊话的热键改绑过了，第 4 步 8b-3）：留在设置里，外壳读。
pub const SHOUTS_CHECKED: &str = "upgrade_shouts_checked";
/// 插件数据目录里放不进清单的偏好（数据来源、不用下载识别模型）。
pub const PREFS_FILE: &str = "prefs.json";
/// 插件数据目录里操作客户端的偏好。
pub const CONTROL_FILE: &str = "control.json";

/// 以前 Kotone 自带的英雄联盟陪玩说明（（游戏 id，原文））：0.1.14 前后到 rc.17 自带的游戏配置 `crates/kotone-core/resources/profiles/lol.json`
/// 的 `companionNotes`（git 历史里只有这一版：d0409a26 加上，到 rc.17 1eb54bf3 没改过；0.1.13 还没有）。rc.17 启动时把自带的游戏配置
/// 连同它写到了 `<KOTONE_HOME>/profiles/lol.json`，升级时和它一样的不算玩家写的，不搬进她的记忆（ADR 072，第 4 步 10b，外壳的
/// `plugins::host::builtin::shipped_companion_notes` 用）。原样，一字不改。
pub const SHIPPED_COMPANION_NOTES: &[(&str, &str)] = &[(
    crate::ID,
    "聊天框在左下角。[队伍] / [Team] / 韩服 [팀] 前缀是队友，[全部] / [All] / 韩服 [전체] 是所有人（包括敌方）；名字后的英雄名在括号里。系统消息（击杀、龙、男爵）没有玩家名前缀。帮忙打字时默认发到队伍频道。",
)];

/// 存过操作客户端的偏好时记的一笔（偏好原样搬进 [`CONTROL_FILE`]，数据开关不动）。
/// [`CONTROL_KEPT_NOTE`] 算哪一类：照搬。
pub const CONTROL_KEPT_KIND: Kind = Kind::Carried;
pub const CONTROL_KEPT_NOTE: &str = "英雄联盟的自动接受对局、自动选 / 禁英雄的设置照旧，数据开关“操作客户端”照旧：现在都在「插件」→「英雄联盟」→「设置」";

// ---------------------------------------------------------------- 外壳照通用的搬法用的纯数据（第 4 步 9e-1 从外壳 `plugins/lol.rs` 挪来）

/// 以前的推送（清单 `[[pushes]]` 的 id，`plugins.lol.pushes.*`）→ 玩家关过时“变了什么”里记的一笔（从外壳挪来，一字没改）。8b-1 对局中
/// 的六个（关键等级、出成装了、技能转好了、资源快刷了、对面阵亡、你阵亡时）、8b-2 卡片那五个（开局战绩、这局总结、今天的状态、选英雄、
/// 海克斯三选一）：推送删了，成了自带的自动化（默认开），开关本身不搬（自动化的实例这时还没记下来）。英雄联盟一条推送都没有了，外壳把
/// 推送开关整个去掉（认不得的 id 也不留）。
pub const PUSH_OFF_NOTES: &[(&str, &str)] = &[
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
    (
        "opening",
        "英雄联盟的“开局战绩”现在是自带的自动化“加载时双方战绩”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉",
    ),
    (
        "summary",
        "英雄联盟的“这局总结”现在是自带的自动化“这局总结”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉",
    ),
    (
        "today",
        "英雄联盟的“今天的状态”现在是自带的自动化“今日胜负”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉",
    ),
    (
        "champ-select",
        "英雄联盟的“选英雄”卡片现在是自带的自动化“选英雄时强度和出装”（默认开）：你以前关过这张卡片，不想要的话在「自动化」页把它关掉",
    ),
    (
        "augment-pick",
        "英雄联盟的“海克斯三选一”现在是自带的自动化“海斗三选一”（默认开）：你以前关过它，不想要的话在「自动化」页把它关掉；三选一时看不看画面照你以前的（关着），在英雄联盟的设置里“三选一时看画面”打开",
    ),
];

/// 关过这一条推送（“海克斯三选一”）的，插件设置里“三选一时看画面”（[`OLD_WATCH_AUGMENTS`]，默认开）搬成关：以前关掉推送就不截屏
/// 识别，升级后照旧不截屏（8b-2，待玩家定：要不要改成只记一笔、照默认开）。玩家已经写了这一项的不动。
pub const WATCH_AUGMENTS_PUSH: &str = "augment-pick";

/// 0.2.3 的手动绑定可能指向事件处理程序。只把热键和轮盘改到单次识别，事件仍由原程序处理。
pub const MANUAL_AUGMENT_MOVE: (&str, &str) = ("augment-pick", crate::tools::MANUAL_AUGMENT);

/// 以前的四条一键喊话的命令 id（清单 `[[commands]]`，完整名 `<插件 id>.<命令 id>`）。第 4 步 8b-3 起就是自带的那四条自动化的文件名
/// （`automations/<命令 id>.luau`），完整名就是实例 id。外壳把绑在旧命令上的键改绑到同名的实例（ADR 072 搬迁表“英雄联盟一键喊话的
/// 键”那一行）。
pub const OLD_SHOUT_COMMANDS: [&str; 4] = [
    "shout-enemy-flash",
    "shout-enemy-records",
    "shout-ally-records",
    "shout-premade",
];

/// 已退役的选人阶段经客户端发聊天方法 id 后半段（完整为 `<插件 id>/<这个>`）：旧插件表的 `client` 和 8d-2b 时的 `chat_client`。
/// 选人阶段客户端发聊天已移除，升级时从 `gameMethods` 中清理这两项。
pub const OLD_CHAT_METHOD: &str = "client";
/// 见 [`OLD_CHAT_METHOD`]。
pub const CHAT_METHOD: &str = "chat_client";

/// 搬一键喊话的键时“变了什么”里记的几笔（外壳 `plugins/lol.rs` 照这些写；从外壳挪来，一字没改）。
///
/// 每一句在这里就说它算哪一类（[`Said`]，第 4 步 10b 审查）。
pub mod shout_notes {
    use kotone_plugin::upgrade_note::{Kind, Said};

    /// 一个键搬过来了：`name` 是那条自带的自动化的名字，`key` 是键。照搬。
    pub fn moved(name: &str, key: &str) -> Said {
        Said::carried(format!(
            "英雄联盟的一键喊话“{name}”现在是英雄联盟自带的自动化，键 {key} 照旧能按：「设置 → 热键」里那一行是“运行自动化「{name}」”，不想要就在「自动化」页把它关掉"
        ))
    }

    /// [`NO_AUTOMATION_INPUT`] 算哪一类：变化（要玩家去权限里打开才照旧）。
    pub const NO_AUTOMATION_INPUT_KIND: Kind = Kind::Changed;

    /// 搬过来的键以前能按、现在按不了：英雄联盟“允许自动化输入”关着（`chat()` 要往游戏里按键，按了会被拒）。
    pub const NO_AUTOMATION_INPUT: &str = "英雄联盟在「设置 → 权限」里设成了不允许自动化输入：搬过来的喊话键现在是运行英雄联盟自带的自动化，发队伍聊天要往游戏里按键，按了会被拒（以前的一键喊话不看这个开关）。要用就去「设置 → 权限」把英雄联盟的“允许自动化输入”打开";

    /// 搬过来的键以前能按、现在按不了：她那一行里运行自动化的工具 `tool` 设成了 `rule`（每次问 / 禁止），热键上没法问。
    /// 变化（要玩家去权限里改才照旧）。
    pub fn run_refused(tool: &str, rule: &str) -> Said {
        Said::changed(format!(
            "你在「设置 → 权限」里把 {tool}（运行自动化）设成了{rule}：搬过来的喊话键现在是运行自动化，热键上没法问，按了不会发（以前的一键喊话不看这条）。要用就去「设置 → 权限」把它改成允许"
        ))
    }

    /// 以前把调一键喊话的工具 `old_tool` 设成每次问 / 禁止的：四条实例先关着（`names` 是关掉的那几条，“「…」、「…」”）；`keys_moved`：
    /// 这次搬过来了键。
    /// 变化（先关着，要用自己打开）。
    pub fn turned_off(old_tool: &str, keys_moved: bool, names: &str) -> Said {
        let keys = if keys_moved {
            "绑的喊话键按了不发，"
        } else {
            ""
        };
        Said::changed(format!(
            "你以前在权限里把 {old_tool} 设成了每次问或禁止，{keys}她也喊不了。一键喊话现在是英雄联盟自带的自动化，开着的话按键和她都能直接发、不再经过这条权限，所以英雄联盟的{names}先关着；要用就在「自动化」页打开"
        ))
    }

    /// 这次没搬成（`why`），下次启动再搬。
    /// 出错。
    pub fn not_moved(why: &str) -> Said {
        Said::error(format!(
            "以前英雄联盟一键喊话的键这次没搬成（{why}）：下次打开 Kotone 再搬，在那之前按了没反应"
        ))
    }
}

/// Kotone 自己记在插件设置里的（`kotone_plugin::naming::RESERVED_SETTING_IDS`）和外壳的记号：不是插件的设置，升级不动。
const RESERVED: &[&str] = &["trusted", SHOUTS_CHECKED];

/// 升级这一次要做的（[`plan`] 算出来、还没动任何东西）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// 要改：存下的设置或版本变了，要存盘。false 时别的都不用看（版本已经不是 0）。
    pub changed: bool,
    /// 给“0.2.0 变了什么”那一页的几笔：存过操作客户端的偏好时 [`CONTROL_KEPT_NOTE`]（看画面关过的 8b-2 已经记过，不再记）。
    pub notes: Vec<Said>,
    /// 迁好以后的版本。
    pub version: u32,
    /// 迁好以后存的设置。
    pub settings: Map<String, Value>,
    /// 写进插件数据目录 [`PREFS_FILE`] 的（以前存过才有）。
    pub prefs: Option<Map<String, Value>>,
    /// 写进插件数据目录 [`CONTROL_FILE`] 的（以前存过才有）。
    pub control: Option<Map<String, Value>>,
}

/// 算这一次怎么迁（纯函数，不改任何东西）：存下的设置（`plugins.lol.settings`）是第 `version` 版。版本已经不是 0 的不迁
/// （`changed` 是 false）。
pub fn plan(version: u32, stored: &Map<String, Value>) -> Plan {
    if version != 0 {
        return Plan {
            version,
            settings: stored.clone(),
            ..Plan::default()
        };
    }
    let watch_off = stored.get(OLD_WATCH_AUGMENTS).and_then(Value::as_bool) == Some(false)
        || stored.get(WATCH_AUGMENTS).and_then(Value::as_bool) == Some(false);
    let mut prefs = Map::new();
    if let Some(source) = stored.get(SOURCE_FOR).filter(|v| v.is_object()) {
        prefs.insert(SOURCE_FOR.into(), source.clone());
    }
    if let Some(declined) = stored.get(OLD_OCR_DECLINED).filter(|v| v.is_boolean()) {
        prefs.insert(OCR_DECLINED.into(), declined.clone());
    }
    let control: Map<String, Value> = CONTROL_KEYS
        .iter()
        .filter_map(|key| Some((key.to_string(), stored.get(*key)?.clone())))
        .collect();
    let mut settings: Map<String, Value> = stored
        .iter()
        .filter(|(key, _)| RESERVED.contains(&key.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if watch_off {
        settings.insert(WATCH_AUGMENTS.into(), Value::Bool(false));
    }
    let notes = if control.is_empty() {
        Vec::new()
    } else {
        vec![Said::new(CONTROL_KEPT_KIND, CONTROL_KEPT_NOTE)]
    };
    // 没存过任何设置也写上版本：以后照清单迁
    Plan {
        changed: true,
        notes,
        version: SETTINGS_VERSION,
        settings,
        prefs: (!prefs.is_empty()).then_some(prefs),
        control: (!control.is_empty()).then_some(control),
    }
}

/// 迁（外壳 8d-2b 启动时调）：先把偏好写进插件数据目录 `dir`（[`write_data_files`]），写成了才改存下的设置和版本；写不成的回
/// 错误、什么都不改（偏好还在设置里，下次启动再迁）。版本已经不是 0 的什么都不做。
pub fn upgrade(
    dir: &Path,
    version: &mut u32,
    stored: &mut Map<String, Value>,
) -> std::io::Result<Plan> {
    let plan = plan(*version, stored);
    if !plan.changed {
        return Ok(plan);
    }
    write_data_files(dir, &plan)?;
    *version = plan.version;
    *stored = plan.settings.clone();
    Ok(plan)
}

/// 把 [`Plan`] 里的偏好写进插件数据目录（`dir`）：[`PREFS_FILE`]、[`CONTROL_FILE`]。那里已经有的文件不覆盖（插件桥上的插件
/// 写过的为准），返回写了哪几个。
pub fn write_data_files(dir: &Path, plan: &Plan) -> std::io::Result<Vec<&'static str>> {
    let mut written = Vec::new();
    for (file, values) in [(PREFS_FILE, &plan.prefs), (CONTROL_FILE, &plan.control)] {
        let Some(values) = values else {
            continue;
        };
        let path = dir.join(file);
        if path.exists() {
            continue;
        }
        write_object(&path, values)?;
        written.push(file);
    }
    Ok(written)
}

/// 读插件数据目录里的一个 JSON 对象文件：没有、读不了的是空的；有、但解析不了（不是 JSON 对象）的先改名成 `<文件>.bad`
/// （已经有的话 `.bad.1`、`.bad.2`……）、记一行日志，再当空的——不覆盖玩家的文件。
pub fn read_object(path: &Path) -> Map<String, Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Map::new();
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(map)) => map,
        _ => {
            let aside = set_aside(path);
            crate::log::log(&match &aside {
                Ok(to) => format!(
                    "lol: {} 解析不了，改名成 {} 留着，当没有",
                    path.display(),
                    to.display()
                ),
                Err(e) => format!(
                    "lol: {} 解析不了，也改不了名（{e}），当没有",
                    path.display()
                ),
            });
            Map::new()
        }
    }
}

/// 解析不了的文件改名留着（不覆盖已经留着的）。
fn set_aside(path: &Path) -> std::io::Result<PathBuf> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut to = path.with_file_name(format!("{name}.bad"));
    let mut n = 0;
    while to.exists() {
        n += 1;
        to = path.with_file_name(format!("{name}.bad.{n}"));
    }
    std::fs::rename(path, &to)?;
    Ok(to)
}

/// 写一个 JSON 对象文件：先写同目录的临时文件再改名（照素材缓存 `client/assets.rs`），写到一半断了不会留下半个文件。
pub fn write_object(path: &Path, values: &Map<String, Value>) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = dir.join(format!(
        "{name}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let written = std::fs::write(&tmp, Value::Object(values.clone()).to_string())
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// 旧插件表时插件的数据目录（外壳给的 `<KOTONE_HOME>/plugins/lol`）里要带到插件桥数据目录的：四张大卡片的快照、网上统计的缓存、
/// 英雄技能的缓存、页面图片的缓存。删了都能再生成，带过去免得升级后第一次打开要重新查。
pub const CARRIED: &[&str] = &["cards", "stats", "abilities", "asset-cache"];

/// 把旧数据目录 `old` 里的 [`CARRIED`] 复制到插件桥的数据目录 `new`（外壳 8d-2b 启动时调；照 CS2 / 原神搬 `backups/`）：只复制、
/// 不删旧的；新目录里已经有的文件不覆盖（一个一个文件看，子文件夹也照这样）。返回复制了几个文件；一个文件没复制成照样往下，
/// 最后回第一个错误。
pub fn carry_data(old: &Path, new: &Path) -> std::io::Result<usize> {
    let mut copied = 0;
    let mut first_error = None;
    for name in CARRIED {
        let from = old.join(name);
        if from.is_dir() {
            copy_missing(&from, &new.join(name), &mut copied, &mut first_error);
        }
    }
    match first_error {
        Some(e) => Err(e),
        None => Ok(copied),
    }
}

fn copy_missing(
    from: &Path,
    to: &Path,
    copied: &mut usize,
    first_error: &mut Option<std::io::Error>,
) {
    let entries = match std::fs::read_dir(from).and_then(|e| {
        std::fs::create_dir_all(to)?;
        Ok(e)
    }) {
        Ok(entries) => entries,
        Err(e) => {
            first_error.get_or_insert(e);
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let target = to.join(entry.file_name());
        match entry.file_type() {
            Ok(t) if t.is_dir() => copy_missing(&path, &target, copied, first_error),
            Ok(t) if t.is_file() => {
                if target.exists() {
                    continue;
                }
                match std::fs::copy(&path, &target) {
                    Ok(_) => *copied += 1,
                    Err(e) => {
                        first_error.get_or_insert(e);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("kotone-lol-upgrade-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// 以前存的全都有：看画面关过的照搬成关，来源、不用下载识别模型进 prefs.json，操作客户端的偏好原样进 control.json，保留名和
    /// 外壳的记号留着，别的去掉；版本写成 1。
    #[test]
    fn old_settings_move_to_the_manifest_and_the_data_files() {
        let dir = temp("all");
        let mut version = 0;
        let mut stored = map(json!({
            "watchAugments": false,
            "sourceFor": {"rift": "opgg", "mayhemAugments": "aramhex"},
            "augmentOcrDeclined": true,
            "autoAccept": true,
            "acceptDelaySeconds": 3,
            "pick": {"enabled": true, "champions": [157, 238], "lockIn": false, "delaySeconds": 5},
            "ban": {"enabled": false, "champions": [], "lockIn": true, "delaySeconds": 0},
            "trusted": true,
            "upgrade_shouts_checked": true,
            "somethingRemoved": 20
        }));
        let plan = upgrade(&dir, &mut version, &mut stored).unwrap();
        assert_eq!(version, SETTINGS_VERSION);
        assert!(plan.changed);
        // 8d-2b 审查：操作客户端的偏好照搬，记一笔（看画面关过的 8b-2 已经记过，不再记）
        assert_eq!(plan.notes, [CONTROL_KEPT_NOTE]);
        assert_eq!(
            stored,
            map(json!({"watch_augments": false, "trusted": true, "upgrade_shouts_checked": true}))
        );
        let prefs = map(json!({
            "sourceFor": {"rift": "opgg", "mayhemAugments": "aramhex"},
            "augment_ocr_declined": true
        }));
        let control = map(json!({
            "autoAccept": true,
            "acceptDelaySeconds": 3,
            "pick": {"enabled": true, "champions": [157, 238], "lockIn": false, "delaySeconds": 5},
            "ban": {"enabled": false, "champions": [], "lockIn": true, "delaySeconds": 0}
        }));
        assert_eq!(plan.prefs.as_ref(), Some(&prefs));
        assert_eq!(plan.control.as_ref(), Some(&control));
        assert_eq!(read_object(&dir.join(PREFS_FILE)), prefs);
        assert_eq!(read_object(&dir.join(CONTROL_FILE)), control);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 看画面开着的、没存过的按默认（不写）；什么都没存过也写上版本，不写文件。
    #[test]
    fn defaults_stay_defaults() {
        for old in [json!({"watchAugments": true}), json!({})] {
            let dir = temp("defaults");
            let mut version = 0;
            let mut stored = map(old);
            let plan = upgrade(&dir, &mut version, &mut stored).unwrap();
            assert_eq!(version, 1);
            assert!(plan.changed);
            assert!(stored.is_empty());
            assert_eq!((plan.prefs, plan.control), (None, None));
            assert!(plan.notes.is_empty(), "没存过操作客户端的偏好不记");
            assert!(!dir.exists(), "没有要写的不建目录");
        }
    }

    /// 只存过操作客户端的偏好（例如只开了自动接受）：原样进 control.json，记一笔说照旧、在哪儿（8d-2b 审查，照 CS2 / 原神）。
    #[test]
    fn kept_control_prefs_are_noted() {
        let dir = temp("control-note");
        let mut version = 0;
        let mut stored = map(json!({"autoAccept": true}));
        let plan = upgrade(&dir, &mut version, &mut stored).unwrap();
        assert_eq!(plan.notes, [CONTROL_KEPT_NOTE]);
        assert!(
            CONTROL_KEPT_NOTE.contains("自动接受")
                && CONTROL_KEPT_NOTE.contains("“操作客户端”照旧")
        );
        assert_eq!(
            read_object(&dir.join(CONTROL_FILE)),
            map(json!({"autoAccept": true}))
        );
        // 再跑一次什么都不记
        let again = upgrade(&dir, &mut version, &mut stored).unwrap();
        assert!(!again.changed && again.notes.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 只跑一次：版本已经不是 0 的不动。
    #[test]
    fn it_runs_once() {
        let dir = temp("once");
        let mut version = 1;
        let mut stored = map(json!({"watch_augments": false, "autoAccept": true}));
        let before = stored.clone();
        let plan = upgrade(&dir, &mut version, &mut stored).unwrap();
        assert!(!plan.changed);
        assert_eq!((version, stored), (1, before));
        assert!(!dir.exists());
    }

    /// 写不进数据目录：版本不变、设置里的偏好还在（下次启动再迁），回错误。
    #[test]
    fn nothing_changes_when_the_files_cannot_be_written() {
        let root = temp("unwritable");
        std::fs::create_dir_all(&root).unwrap();
        // 数据目录的位置上是一个文件：建不了目录
        let dir = root.join("data");
        std::fs::write(&dir, "not a folder").unwrap();
        let mut version = 0;
        let mut stored =
            map(json!({"sourceFor": {"rift": "opgg"}, "autoAccept": true, "watchAugments": false}));
        let before = stored.clone();
        assert!(upgrade(&dir, &mut version, &mut stored).is_err());
        assert_eq!(version, 0);
        assert_eq!(stored, before);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 写进数据目录：已经有的不覆盖；没有要写的不建文件。
    #[test]
    fn data_files_are_written_once() {
        let dir = temp("files");
        let plan = plan(
            0,
            &map(json!({"sourceFor": {"rift": "opgg"}, "autoAccept": true})),
        );
        assert_eq!(
            write_data_files(&dir, &plan).unwrap(),
            [PREFS_FILE, CONTROL_FILE]
        );
        assert_eq!(
            read_object(&dir.join(PREFS_FILE)),
            map(json!({"sourceFor": {"rift": "opgg"}}))
        );
        std::fs::write(dir.join(CONTROL_FILE), r#"{"autoAccept": false}"#).unwrap();
        std::fs::remove_file(dir.join(PREFS_FILE)).unwrap();
        assert_eq!(write_data_files(&dir, &plan).unwrap(), [PREFS_FILE]);
        assert_eq!(
            read_object(&dir.join(CONTROL_FILE)),
            map(json!({"autoAccept": false})),
            "已经有的不覆盖"
        );
        let empty = Plan::default();
        assert!(write_data_files(&dir.join("none"), &empty)
            .unwrap()
            .is_empty());
        assert!(!dir.join("none").exists());
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "临时文件改了名");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 解析不了的文件：改名成 .bad 留着（已经有 .bad 的往后编号），当空的；不覆盖。
    #[test]
    fn broken_files_are_set_aside() {
        let dir = temp("broken");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(PREFS_FILE);
        for (n, text) in ["{not json", "[1, 2]"].into_iter().enumerate() {
            std::fs::write(&file, text).unwrap();
            assert!(read_object(&file).is_empty());
            assert!(!file.exists());
            let aside = if n == 0 {
                dir.join("prefs.json.bad")
            } else {
                dir.join("prefs.json.bad.1")
            };
            assert_eq!(std::fs::read_to_string(&aside).unwrap(), text);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 旧数据目录里的卡片快照、统计和技能缓存、图片缓存复制过来：子文件夹也复制；新目录里已经有的不覆盖；旧的不删；别的不带。
    #[test]
    fn old_data_is_copied_not_moved() {
        let root = temp("carry");
        let (old, new) = (root.join("old"), root.join("new"));
        let write = |path: PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(old.join("cards").join("opening-42.json"), "old card");
        write(old.join("stats").join("qq101").join("tier.json"), "tier");
        write(old.join("abilities").join("157.json"), "yasuo");
        write(old.join("asset-cache").join("ab.png"), "png");
        write(old.join("asset-cache").join("kept.png"), "old png");
        write(old.join("settings.json"), "not carried");
        write(new.join("asset-cache").join("kept.png"), "new png");
        assert_eq!(carry_data(&old, &new).unwrap(), 4);
        assert_eq!(
            std::fs::read_to_string(new.join("stats").join("qq101").join("tier.json")).unwrap(),
            "tier"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("asset-cache").join("kept.png")).unwrap(),
            "new png",
            "已经有的不覆盖"
        );
        assert!(!new.join("settings.json").exists());
        assert!(
            old.join("cards").join("opening-42.json").exists(),
            "旧的不删"
        );
        assert_eq!(carry_data(&old, &new).unwrap(), 0, "再来一次什么都不复制");
        assert_eq!(carry_data(&root.join("missing"), &new).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 以前自带的陪玩说明（第 4 步 10b）：和 rc.17 写在磁盘上的自带游戏配置（游戏库测试夹具里原样拷来的那份）一字不差。
    #[test]
    fn shipped_companion_notes_are_the_rc_17_original() {
        let disk: Value = serde_json::from_str(include_str!(
            "../../game-library/tests/fixtures/old-profiles/lol.json"
        ))
        .unwrap();
        assert_eq!(disk["id"], crate::ID);
        assert_eq!(SHIPPED_COMPANION_NOTES.len(), 1);
        assert_eq!(SHIPPED_COMPANION_NOTES[0].0, crate::ID);
        assert_eq!(disk["companionNotes"], SHIPPED_COMPANION_NOTES[0].1);
    }
}
