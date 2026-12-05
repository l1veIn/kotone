//! 自动化的桌面执行器（docs/adr/013-automation-domain-model.md、ADR 045、演进计划 §12）。
//!
//! - 自动化只剩程序（ADR 045 D1）：执行记录由 core 的 [`AutomationScheduler`] 管（存盘、延迟、取消、错过不补、
//!   名额）；本模块是它的 [`ProgramLauncher`]：到点（或立即）启动一段 Luau 程序，结束时回报 `finish_program`。
//!   提醒也是程序（“晚一会儿开始、只说一句”，D3）。
//! - 每个程序在自己的线程里由 `kotone_script::run` 执行；宿主 [`DesktopHost`] 把白名单函数接到
//!   真实能力：按键、打字、鼠标、看屏幕交给地基·电脑操作那一份（`foundation/computer`，ADR 060：和她的
//!   `game.act` 同一个 `GameSession`、同一处发 `SendInput`、同一条截屏路），`ocr()` 用陪玩选定的 OCR 模型；`say` 排地基唯一的说话队列、`danmaku` 出弹幕（`foundation/output`，ADR 061），`card` / `line` 走推送那条路（卡片），`ask_player` 问玩家，
//!   `ask` 交给她（D2）。宿主不替程序加“成功了”的提示：要通知就在程序里写，不写就安静。
//! - **用不用游戏窗口看程序里写了什么**（D4，[`ProgramUses`]）。用到的只对下指令时的游戏窗口生效：安排执行时
//!   前台要是允许自动化输入的游戏、记下这个窗口（[`RunTarget`]）；到点时窗口已关闭、她在操作游戏就不启动；
//!   运行中按键、截图前先确认它在前台，不在就暂停等待；窗口关闭则结束；占名额（D5）、挡她操作游戏。
//!   没用到的不看前台、不绑窗口，不会因为窗口没了失败或被停，不挡她操作游戏；窗口函数在这种执行里一调用就报错。
//! - **按住的键一定会松开**：`key_down` 记账，程序结束（正常、出错、取消、超限）时全部 `key_up`。
//! - 停下（停止自动化热键、托盘、说“停下”、不带 id 的 `automation.stop`，D6）：运行中的全停；等待中的只取消
//!   绑了游戏窗口的，等待中的提醒留着。应用退出只停止运行中的程序，等待中的留到下次启动（过期则记为错过）。
//! - **程序里调工具**（ADR 046，[`ToolRules`]）：能调的范围、权限、插件开关和热键同一张表、同一份目录；要问的由玩家在
//!   「自动化」页确认一次（[`automation_confirm`]、“允许并保存”，只有 Kotone 窗口能写）。安排时查一遍：等你确认的、
//!   调不了的不运行（▶ 和热键说原因、她拿到错误、游戏事件和定时只记日志）；运行中每次 `tool()` 再判一次
//!   （[`program::DesktopHost`]）。对外的定义不带确认的原文，带每个工具现在的状态（`tools[]`、`needsConfirm`）。

pub(crate) mod bundled;
mod card_order;
pub(crate) mod config;
pub(crate) mod grants;
pub(crate) mod host_tools;
mod hotkeys;
pub(crate) mod live;
mod on_event;
mod on_when;
mod program;

pub use live::{LaunchesClosed, Programs};
// 热键碰到自动化的那两处（地基只调这两个函数，不碰自动化的 crate）
pub(crate) use hotkeys::{hotkeys_to_automations_in, saved_hotkey_state};
#[cfg(test)]
pub(crate) use program::program_chat_for_test;

pub use on_event::start as start_triggers;
pub use on_when::start as start_state_triggers;

use kotone_core::input_lock::{InputLock, ProgramPresence};
use kotone_core::upgrade::notes::Said;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kotone_agent::catalog::{Catalog, ToolEntry};
use kotone_agent::permissions::{program_callable, program_standing, Standing};
use kotone_core::bus::Event;
use kotone_core::catalog::Caller;
use kotone_core::hotkey_hold::ThisKey;
use kotone_core::output::DeliveryKind;
use kotone_core::settings::Settings;
use kotone_core::tools::{WindowIdentity, WindowInfo, WindowObserver};
use kotone_platform_windows::window_tools::WindowsWindowObserver;
use kotone_script::library::{
    self, validate_args, Automation, AutomationBody, AutomationDraft, AutomationLibrary, CreatedBy,
    ParamKind, ProgramUses,
};
use kotone_script::runs::{ProgramAction, ProgramReport, Run, RunStatus, RunTarget};
use kotone_script::schedule::{
    AutomationScheduler, ProgramLauncher, MAX_RUNNING_PROGRAMS, MAX_SOURCE_CHARS,
};
use kotone_script::triggers::{TriggerNotes, WhenCause};
use kotone_script::{Cancel, Limits, Outcome, ScriptHost};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use crate::foundation::computer::session::GameSession;
use program::DesktopHost;

/// 工具 `automation.runs` 最多返回的条数。
const MAX_LISTED_RUNS: usize = 50;

pub struct AutomationManager {
    /// 运行中的程序（[`live::Programs`]）。
    programs: Arc<Programs>,
    /// 已保存的自动化（`~/.kotone/automations.json`）。
    library: Result<Arc<AutomationLibrary>, String>,
}

impl AutomationManager {
    pub fn open() -> Self {
        let library =
            AutomationLibrary::open(kotone_core::settings::kotone_dir().join("automations.json"))
                .map(Arc::new);
        match &library {
            Ok(library) => {
                let _ = shared_library().set(library.clone());
            }
            Err(e) => kotone_core::log::log(&format!("automation library unavailable: {e}")),
        }
        Self {
            programs: Arc::default(),
            library,
        }
    }
}

pub(crate) fn library(app: &AppHandle) -> Result<Arc<AutomationLibrary>, String> {
    app.state::<AutomationManager>().library.clone()
}

/// 进程里那一份自动化库（[`AutomationManager::open`] 打开时记下）：热键表算“这个键按了做得成做不成”时只有设置在手
/// （`hotkey_bind::state`），从这里查自动化。还没打开（测试）时是 None。
fn shared_library() -> &'static std::sync::OnceLock<Arc<AutomationLibrary>> {
    static LIBRARY: std::sync::OnceLock<Arc<AutomationLibrary>> = std::sync::OnceLock::new();
    &LIBRARY
}

/// 已保存的自动化（进程里那一份库；还没打开时 None）。
pub(crate) fn saved_get(id: &str) -> Option<Automation> {
    shared_library().get().and_then(|library| library.get(id))
}

/// 热键表里有没有键指向这条自动化（升级时算“在用的”，[`retire_builtins`]）。三种写法都认：运行一条自动化（`automation: id`，
/// ADR 063）；以前调工具的 `saved.<id>`；以前调 `automation.run` 带 `args.id`（这两种自定义热键的表单认不出来，热键原样留着，
/// 按下照样跑这一条）。
pub(crate) fn bound_to_a_hotkey(settings: &Settings, id: &str) -> bool {
    settings.hotkeys.bindings.iter().any(|binding| {
        let direct = binding
            .0
            .get(kotone_core::hotkey_custom::AUTOMATION_FIELD)
            .and_then(Value::as_str)
            == Some(id);
        let by_tool = match binding.tool() {
            Some("automation.run") => {
                binding
                    .args()
                    .and_then(|a| a.get("id"))
                    .and_then(Value::as_str)
                    == Some(id)
            }
            Some(tool) => tool.strip_prefix("saved.") == Some(id),
            None => false,
        };
        direct || by_tool
    })
}

/// 启动时（ADR 067 第 5 期、ADR 072 搬迁表“本体自带的 9 条”那一行；ADR 069 第 4 期、071 第 3 期）：自动化库的升级（和升级链测试同一份，
/// `startup::upgrade::automations`）。
///
/// - 本体不再内置任何自动化，以前装进玩家库里的那几条处理一次——改过参数、开着、绑了热键的变成玩家写的自动化，没碰过的去掉，现在由
///   内置插件带的（英雄联盟的两条）把玩家的开关、改过的参数带到插件实例上（规矩在 `kotone_script::upgrade::retire_builtin`）。只做一次
///   （库里记着的 `builtin` 那一列处理完就清掉）；存盘失败记一笔出错，下次启动再来。
/// - 游戏中心删了，它发的 `game.*` 不会再发生。玩家写的自动化里拿它们当触发的，和游戏库的事件一一对应的（游戏开了、关了、切到前台、
///   切到后台）照游戏库给的对照表改写（`kotone_plugin_game_library::upgrade::RENAMED_EVENTS`，本体不写插件的事件名），标“已按新名字
///   改写”；没有对应的（阶段变了、一局开始 / 结束，ADR 069：游戏库不再合成阶段和局）**不改**，记一笔“这条触发不会再发生”（ADR 072 没写，
///   按保守做，待玩家定）。第 4 步 6c（ADR 071 第 3 期）是另一次搬迁（[`upgrade_library`]）：同传删掉的“同传翻好一句”
///   （`kotone_plugin_interpreter::upgrade::RETIRED_EVENTS`：和新的“听到一句”数据对不上）同样不改、记一笔，说现在用什么。每一次搬迁
///   各做一次（跑过 069 那一次的库照样补 071 这一次）。
///
/// 记的几笔写进日志和 `upgrade-notes.json`。
pub fn upgrade_on_start(app: &AppHandle) {
    let Ok(library) = library(app) else {
        return;
    };
    let settings = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    let home = kotone_core::settings::kotone_dir();
    crate::startup::upgrade::guarded(&home, crate::startup::upgrade::STEP_AUTOMATIONS, || {
        crate::startup::upgrade::automations(&home, &library, &settings)
    });
}

/// [`upgrade_on_start`] 的几次搬迁（ADR 069 第 4 期、ADR 071 第 3 期，`kotone_core::upgrade::MIGRATION_*`）：各做一次，
/// 返回这一回要记的几笔（做过的不再记）。存盘失败的那一次只记日志，下次启动再来。
pub(crate) fn upgrade_library(
    library: &AutomationLibrary,
    bindings: &[kotone_core::hotkey_bindings::Binding],
) -> Vec<Said> {
    use kotone_core::upgrade::{
        removed_tool_hotkey_notes_in, MIGRATION_068_8B, MIGRATION_069_4, MIGRATION_071_3,
    };
    use kotone_script::library::Migration;
    let game_gone = retired_game_events();
    let interpreter_gone =
        |kind: &str| kotone_plugin_interpreter::upgrade::RETIRED_EVENTS.contains(&kind);
    let widened = |pattern: &str| {
        pattern.ends_with(".*")
            && kotone_core::bus::type_matches(pattern, kotone_plugin_interpreter::EVENT_HEARD)
    };
    // 第 4 步 8b-1：英雄联盟 8a 起报得更多的两种事件（[`kotone_plugin_lol::WIDENED_EVENTS`]）——写着它们、或者写着盖得住它们的
    // 通配（`lol.*`）的；全部（`*`）不算
    let lol_widened = |pattern: &str| pattern != "*" && !lol_widened_in(pattern).is_empty();
    let migrations = [
        Migration {
            id: MIGRATION_069_4,
            renames: kotone_plugin_game_library::upgrade::RENAMED_EVENTS,
            gone: &game_gone,
            widened: &|_| false,
        },
        Migration {
            id: MIGRATION_071_3,
            renames: &[],
            gone: &interpreter_gone,
            widened: &widened,
        },
        Migration {
            id: MIGRATION_068_8B,
            renames: &[],
            gone: &|_| false,
            widened: &lol_widened,
        },
    ];
    let mut notes = Vec::new();
    for migration in &migrations {
        match library.migrate(migration) {
            Ok(Some(done)) => {
                let widened_note: &dyn Fn(&str, &[String]) -> String =
                    if migration.id == MIGRATION_068_8B {
                        &lol_widened_note
                    } else {
                        &interpreter_widened_note
                    };
                notes.extend(migration_notes(&done, widened_note));
                // 热键表里绑了这一次删掉的工具的：不删、不登记，记一笔（和改写触发同一次，只记一次）
                notes.extend(removed_tool_hotkey_notes_in(bindings, migration.id));
            }
            Ok(None) => {}
            Err(e) => kotone_core::log::log(&format!(
                "自动化升级（{}）：触发里的旧事件名没改写完，下次启动再来：{e}",
                migration.id
            )),
        }
    }
    notes.extend(stale_settings_notes(library));
    notes
}

/// 第 4 步 10c：程序里用 `settings.update` 写 0.2.0 不认的设置（挪走的输出项、删掉的设置、插件以前的推送开关）的自动化各记一笔，
/// 写明该改成什么。**程序不改写**（补丁可能是算出来的，照字改写怕改错；运行时 `stale_setting_in_patch` 照样拒，玩家照着改）。
/// 只做一次（[`kotone_core::upgrade::MIGRATION_072_STALE_SETTINGS`]）；热键搬来的 `hotkey-*` 在热键那一步另记（那一步在这之后）。
fn stale_settings_notes(library: &AutomationLibrary) -> Vec<Said> {
    use kotone_core::upgrade::{
        stale_settings_in_source, stale_settings_note, MIGRATION_072_STALE_SETTINGS,
        STALE_FIX_IN_AUTOMATION,
    };
    match library.scan_once(MIGRATION_072_STALE_SETTINGS, &stale_settings_in_source) {
        Ok(Some(found)) => found
            .iter()
            .map(|(name, fixes)| {
                // 变化：程序没改，照着改才照旧
                stale_settings_note(&format!("自动化「{name}」"), fixes, STALE_FIX_IN_AUTOMATION)
            })
            .collect(),
        Ok(None) => Vec::new(),
        Err(e) => {
            kotone_core::log::log(&format!(
                "自动化升级（{MIGRATION_072_STALE_SETTINGS}）：没存上，下次启动再看：{e}"
            ));
            Vec::new()
        }
    }
}

/// 这个事件触发（名字或通配）盖得住 8a 起报得更多的哪几种英雄联盟事件（[`kotone_plugin_lol::WIDENED_EVENTS`]）。
fn lol_widened_in(pattern: &str) -> Vec<&'static kotone_plugin_lol::Widened> {
    kotone_plugin_lol::WIDENED_EVENTS
        .iter()
        .filter(|w| kotone_core::bus::type_matches(pattern, w.event))
        .collect()
}

/// 第 4 步 6c：写着 `interpreter.*` 的，现在也会在同传听到一句时跑。
fn interpreter_widened_note(name: &str, patterns: &[String]) -> String {
    format!(
        "自动化「{name}」的触发 {} 现在也会在同传听到一句（{}）时跑：同传重做了，以前没有这件事。触发没改，不想要的话去「自动化」页改",
        patterns.join("、"),
        kotone_plugin_interpreter::EVENT_HEARD
    )
}

/// 第 4 步 8b-1：写着英雄联盟的等级、装备事件（[`kotone_plugin_lol::WIDENED_EVENTS`]，或盖得住它们的通配）的，现在跑得更多了；
/// 附上照以前的范围怎么改：玩家自己写的自动化的程序只拿得到声明过的参数（事件里同名的字段填进去，
/// [`library::event_args`]），所以先说加哪几个参数，再说程序开头加的那一句（8b-1 审查）。
fn lol_widened_note(name: &str, patterns: &[String]) -> String {
    let mut kinds: Vec<&kotone_plugin_lol::Widened> = Vec::new();
    for pattern in patterns {
        for widened in lol_widened_in(pattern) {
            if !kinds.iter().any(|k| k.event == widened.event) {
                kinds.push(widened);
            }
        }
    }
    let what: Vec<String> = kinds
        .iter()
        .map(|w| {
            let params: Vec<String> = w
                .params
                .iter()
                .map(|(param, kind)| {
                    let kind = if *kind == "boolean" { "开关" } else { "文字" };
                    format!("{param}（{kind}）")
                })
                .collect();
            format!(
                "{}：{}（照以前的范围：先给它加参数 {}——事件里同名的字段会填进去，已经有的不用再加，然后在程序开头加一句 {}）",
                w.event,
                w.more,
                params.join("、"),
                w.guard
            )
        })
        .collect();
    format!(
        "自动化「{name}」的触发 {} 现在跑得更多了——{}。触发写不出这样的条件，没改；不想要的话去「自动化」页改程序",
        patterns.join("、"),
        what.join("；")
    )
}

/// 一次搬迁要记的几笔（热键的另记）。`widened_note`：写着这一次起会多匹配到的事件的那一条怎么说（自动化名字，那几个触发）。
fn migration_notes(
    done: &kotone_script::library::EventRenames,
    widened_note: &dyn Fn(&str, &[String]) -> String,
) -> Vec<Said> {
    let mut notes = Vec::new();
    for (name, renamed) in &done.renamed {
        let pairs: Vec<String> = renamed
            .iter()
            .map(|(old, new)| format!("{old} → {new}"))
            .collect();
        // 变化：触发改了写法
        notes.push(Said::changed(format!(
            "自动化「{name}」的触发已按新名字改写（游戏中心删了，游戏开了、关了这些事改由游戏库发）：{}",
            pairs.join("、")
        )));
    }
    notes.extend(gone_event_notes(&done.gone));
    for (name, patterns) in &done.widened {
        // 变化：跑得比以前多，要的话自己改
        notes.push(Said::changed(widened_note(name, patterns)));
    }
    for (name, tools) in &done.tools_gone {
        let gone: Vec<String> = tools
            .iter()
            .filter_map(|t| kotone_core::upgrade::removed_tool_note(t))
            .collect();
        // 去掉了的：工具没了
        notes.push(Said::reset(format!(
            "自动化「{name}」的程序里调的 {}，程序没改，跑到那一句会出错：去「自动化」页改",
            gone.join("；")
        )));
    }
    for name in &done.reads_elapsed {
        // 变化：数换了名字（旧名照旧带着）
        notes.push(Said::changed(format!(
            "自动化「{name}」的程序读了 elapsedSeconds：游戏库的“游戏关了”里这个数现在叫 playedSeconds（elapsedSeconds 照旧带着、同一个数，以后可能去掉）；一局结束的那个不会再有。程序没改"
        )));
    }
    notes
}

/// 游戏中心删了以后不会再发生的事件（ADR 069 第 4 期那一次搬迁）：本体事件目录里没有插件认领的 `game.*`，和通配 `game.*`。
fn retired_game_events() -> impl Fn(&str) -> bool {
    let retired: Vec<String> = kotone_core::catalog::EventCatalog::generic()
        .entries()
        .iter()
        .filter(|e| e.plugin.is_none())
        .map(|e| e.spec.kind.clone())
        .filter(|kind| kind.starts_with("game."))
        .collect();
    // 前缀（`game.*`）也算：一个对应不上
    move |kind: &str| retired.iter().any(|k| k == kind) || kind == "game.*"
}

/// 升级时认作不会再发生的事件（两次搬迁合起来：[`retired_game_events`] 和同传删掉的
/// `kotone_plugin_interpreter::upgrade::RETIRED_EVENTS`；测试用）。
#[cfg(test)]
pub(crate) fn retired_events() -> impl Fn(&str) -> bool {
    let game = retired_game_events();
    move |kind: &str| {
        game(kind) || kotone_plugin_interpreter::upgrade::RETIRED_EVENTS.contains(&kind)
    }
}

/// 触发里有不会再发生的事件的自动化各记一笔（[`rename_retired_events`]）：游戏中心的、同传的分开说为什么、现在用什么。
pub(crate) fn gone_event_notes(gone: &[(String, Vec<String>)]) -> Vec<Said> {
    let mut notes = Vec::new();
    for (name, events) in gone {
        let (interpreter, game): (Vec<&str>, Vec<&str>) = events
            .iter()
            .map(String::as_str)
            .partition(|e| kotone_plugin_interpreter::upgrade::RETIRED_EVENTS.contains(e));
        if !game.is_empty() {
            // 去掉了的：这件事不会再有
            notes.push(Said::reset(format!(
                "自动化「{name}」的触发里的 {} 不会再发生（游戏中心删了，游戏库不再报阶段和一局；各游戏插件有自己的事件），触发没改",
                game.join("、")
            )));
        }
        if !interpreter.is_empty() {
            // 同传插件说的那一类（重做了、现在用什么）
            notes.push(Said::new(
                crate::startup::upgrade::kind_from_plugin(
                    kotone_plugin_interpreter::upgrade::RETIRED_EVENT_KIND,
                ),
                format!(
                    "自动化「{name}」的触发里的 {} 不会再发生（{}），触发没改",
                    interpreter.join("、"),
                    kotone_plugin_interpreter::upgrade::RETIRED_EVENT_NOTE
                ),
            ));
        }
    }
    notes
}

/// 调度器的程序执行端口。
pub struct Launcher {
    pub app: AppHandle,
}

impl ProgramLauncher for Launcher {
    fn launch(&self, run: &Run) -> Result<(), String> {
        launch(&self.app, run)
    }

    fn stop(&self, run_id: &str, reason: &str) {
        let manager = self.app.state::<AutomationManager>();
        if manager.programs.stop_one(run_id, reason) {
            kotone_core::log::log(&format!("automation {run_id}: stop ({reason})"));
        }
    }
}

fn scheduler(app: &AppHandle) -> Result<Arc<AutomationScheduler>, String> {
    app.try_state::<crate::companion::assistant::AssistantRuntime>()
        .ok_or("自动化调度器尚未就绪")?
        .scheduler
        .clone()
}

fn target_label(window: &WindowInfo) -> String {
    match &window.process_name {
        Some(process) => format!("{} ({process})", window.title),
        None => window.title.clone(),
    }
}

/// 模板图片目录（内容寻址：`<sha256>.png`）。
fn images_dir() -> std::path::PathBuf {
    kotone_core::settings::kotone_dir().join("automation-images")
}

/// 模板图片上限：边长与文件大小。
const MAX_IMAGE_SIDE: u32 = 512;
const MAX_IMAGE_BYTES: usize = 512 * 1024;

/// 把提交的 `{png: base64}` 存成内容寻址文件，换成 `{image: <sha256>}`；已是引用的原样返回。
fn store_image(value: &Value) -> Result<Value, String> {
    let Some(b64) = value.get("png").and_then(Value::as_str) else {
        return Ok(value.clone());
    };
    if value.as_object().is_some_and(|o| o.len() != 1) {
        return Err("图片只能写成 {png: base64}".into());
    }
    let bytes = kotone_tools::image::decode_base64(b64.trim())
        .map_err(|e| format!("图片不是合法的 base64：{e}"))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!("图片超过 {} KB", MAX_IMAGE_BYTES / 1024));
    }
    kotone_tools::image::decode_png(&bytes, MAX_IMAGE_SIDE)?;
    let id = kotone_tools::image::sha256_hex(&bytes);
    let path = images_dir().join(format!("{id}.png"));
    if !path.exists() {
        std::fs::create_dir_all(images_dir()).map_err(|e| format!("创建图片目录失败：{e}"))?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, &bytes).map_err(|e| format!("保存图片失败：{e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("保存图片失败：{e}"))?;
    }
    Ok(json!({"image": id}))
}

/// 草稿里 image 参数的缺省值、或运行入参里的图片：`{png}` → 引用。
fn store_draft_images(draft: &mut AutomationDraft) -> Result<(), String> {
    for spec in &mut draft.params {
        if spec.kind == ParamKind::Image {
            if let Some(default) = &spec.default {
                spec.default = Some(store_image(default)?);
            }
        }
    }
    Ok(())
}

fn store_arg_images(
    params: &[kotone_script::library::ParamSpec],
    args: &serde_json::Map<String, Value>,
) -> Result<serde_json::Map<String, Value>, String> {
    let mut out = args.clone();
    for spec in params.iter().filter(|p| p.kind == ParamKind::Image) {
        if let Some(value) = args.get(&spec.name) {
            out.insert(spec.name.clone(), store_image(value)?);
        }
    }
    Ok(out)
}

/// 执行记录的对外形状（工具、界面与事件）。`with_source = false` 时省略程序源码。触发它的游戏事件对外只露
/// `type` 和 `game`（ADR 045 D8：整份事件只在 `ask()` 交给她时附上）。
pub fn run_json(run: &Run, with_source: bool) -> Value {
    let mut value = serde_json::to_value(run).unwrap_or(Value::Null);
    if let Some(action) = value.get_mut("action").and_then(Value::as_object_mut) {
        if !with_source {
            action.remove("source");
        }
        if let Some(event) = action.get_mut("event") {
            *event = json!({"type": event["type"], "game": event["game"]});
        }
        // 发起方随执行记录存盘（第二批审查后），不对外
        action.remove("initiators");
    }
    value
}

/// 等待中、运行中与最近的执行记录（含提醒）。
pub fn list(app: &AppHandle) -> Result<Value, String> {
    let runs = scheduler(app)?.runs();
    let running = runs
        .iter()
        .filter(|r| r.bound_to_window() && r.status == RunStatus::Running)
        .count();
    let pending = runs
        .iter()
        .filter(|r| r.status == RunStatus::Pending)
        .count();
    Ok(json!({
        "running": running,
        "pending": pending,
        "maxRunning": MAX_RUNNING_PROGRAMS,
        "runs": runs.iter().take(MAX_LISTED_RUNS).map(|r| run_json(r, true)).collect::<Vec<_>>(),
    }))
}

/// 当前前台窗口作为目标（不能是 Kotone 自己）。
pub(crate) fn foreground_target_info() -> Result<(RunTarget, WindowInfo), String> {
    let window = WindowsWindowObserver
        .foreground_window()
        .map_err(|e| format!("找不到前台窗口：{e}"))?
        .ok_or("当前没有前台窗口：请先切到游戏再启动自动化")?;
    if window.identity.pid == std::process::id() {
        return Err("前台是 Kotone 自己的窗口：请先切到游戏再启动自动化".into());
    }
    let target = RunTarget {
        handle: window.identity.handle,
        pid: window.identity.pid,
        process_started_at: window.identity.process_started_at,
        label: target_label(&window),
    };
    Ok((target, window))
}

/// 要安排的一段程序（临时写的，或来自已保存的自动化）。
pub struct ProgramRequest<'a> {
    pub name: &'a str,
    pub source: &'a str,
    pub automation_id: Option<String>,
    pub args: serde_json::Map<String, Value>,
}

/// 查程序（长度、语法），交回要跑的那份：去掉末尾的空白和开头那一行前面的空格，**开头的空行留着**——插件带的自动化在程序前面
/// 补了和说明一样多的空行（ADR 067 第 2 期审查），报错的行号要和插件文件里的对得上。
fn check_source(source: &str) -> Result<&str, String> {
    let trimmed = source.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_SOURCE_CHARS {
        return Err(format!("自动化内容为空或超过 {MAX_SOURCE_CHARS} 字"));
    }
    let kept = source
        .trim_end()
        .trim_start_matches(|c: char| c.is_whitespace() && c != '\n');
    kotone_script::check_syntax(kept).map_err(|e| format!("自动化语法错误：{e}"))?;
    Ok(kept)
}

// ---------- 程序里调的工具（ADR 046 D1–D3、D9） ----------

/// 确认：工具 → 确认时它的副作用（[`Automation::confirmed`]）。
type Confirmed = BTreeMap<String, Vec<String>>;

/// 程序里调的一个工具现在怎么样。界面上“会调用：…”那一行、安排时的检查、每次 `tool()` 用同一个判断（[`ToolRules`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ToolState {
    /// 能调。
    Ready,
    /// 要玩家在「自动化」页点“允许”（保存的自动化）：这个工具会做什么（权限的原因）。
    Confirm(String),
    /// 插件带的自动化（ADR 067 第 3 期）：要玩家在插件页或「设置 → 权限」里确认（原因里写着去哪）。
    PluginConfirm(String),
    /// 插件或它要的数据开关关着：说要打开哪个。
    Off(String),
    /// 调不了：不在程序能调的范围（D2）、权限里禁止、只读模式、找不到、临时程序遇到要确认的。
    Blocked(String),
}

impl ToolState {
    /// 给界面的 `state`。
    fn word(&self) -> &'static str {
        match self {
            ToolState::Ready => "ready",
            ToolState::Confirm(_) | ToolState::PluginConfirm(_) => "confirm",
            ToolState::Off(_) => "off",
            ToolState::Blocked(_) => "blocked",
        }
    }

    /// 给界面的 `reason`（能调的是空的）。
    fn reason(&self) -> &str {
        match self {
            ToolState::Ready => "",
            ToolState::Confirm(r)
            | ToolState::PluginConfirm(r)
            | ToolState::Off(r)
            | ToolState::Blocked(r) => r,
        }
    }

    /// 不运行 / 调不了时交给发起方的一句（带上是哪个工具）。
    fn refusal(&self, tool: &str) -> String {
        match self {
            ToolState::Ready => String::new(),
            ToolState::Confirm(reason) => {
                format!("要先在「自动化」页点“允许”，才能调用 {tool}（{reason}）")
            }
            ToolState::PluginConfirm(reason) => format!("{tool}：{reason}"),
            ToolState::Off(reason) | ToolState::Blocked(reason) if reason.contains(tool) => {
                reason.clone()
            }
            ToolState::Off(reason) | ToolState::Blocked(reason) => format!("{tool}：{reason}"),
        }
    }
}

/// 判断程序里调的工具用的那一刻的规则：玩家的权限（含整体模式）、插件和数据开关、能绑的工具目录（和热键同一份，
/// [`crate::foundation::hotkey_bind::catalog`]）。一次判断建一个（只读内存）。
pub(crate) struct ToolRules {
    settings: Settings,
    catalog: Catalog,
    /// 插件带的自动化（ADR 067 第 3 期）：按那个插件的一行判（插件 id、这一刻的权限表），不借她那一行。None = 别的作者。
    plugin: Option<(String, kotone_core::permissions::Table)>,
}

impl ToolRules {
    pub(crate) fn of(settings: Settings) -> Self {
        let catalog = crate::foundation::hotkey_bind::catalog(&settings);
        Self {
            settings,
            catalog,
            plugin: None,
        }
    }

    /// 已经有设置和工具目录时（热键表一行一行算，`hotkeys::automation_state`）。
    pub(crate) fn from_parts(settings: Settings, catalog: Catalog) -> Self {
        Self {
            settings,
            catalog,
            plugin: None,
        }
    }

    /// 这段程序是插件带的（调用方的作者是插件）：照这一刻存着的权限表里那个插件的一行判（[`Self::for_plugin`]）。别的照旧。
    pub(crate) fn for_caller(self, caller: &Caller) -> Self {
        match grants::plugin_of(caller) {
            Some(plugin) => {
                let plugin = plugin.to_string();
                self.for_plugin(
                    &plugin,
                    kotone_core::permissions::store::table().into_table(),
                )
            }
            None => self,
        }
    }

    /// 这条自动化是插件带的（实例）：照那个插件的一行判（这一刻存着的表）。别的照旧。
    pub(crate) fn for_automation(self, automation: &Automation) -> Self {
        match &automation.instance {
            Some(instance) => {
                let plugin = instance.plugin.clone();
                self.for_plugin(
                    &plugin,
                    kotone_core::permissions::store::table().into_table(),
                )
            }
            None => self,
        }
    }

    /// 按插件带的自动化那一行判（`table` 是那一刻的权限表；测试直接给）。
    pub(crate) fn for_plugin(
        mut self,
        plugin: &str,
        table: kotone_core::permissions::Table,
    ) -> Self {
        self.plugin = Some((plugin.to_string(), table));
        self
    }

    /// 能调的工具目录里的这一条（和程序里 `tool()` 同一份）。
    pub(crate) fn catalog_entry(&self, tool: &str) -> Option<&ToolEntry> {
        self.catalog.get(tool)
    }

    /// 工具的显示名（[`Self::title`]）。
    pub(crate) fn title_of(&self, tool: &str) -> String {
        self.title(tool)
    }

    /// [`Self::of`]，照给定的能力目录（测试：删掉目录里一条，程序里就找不到它）。
    #[cfg(test)]
    pub(crate) fn with_catalog(
        settings: Settings,
        capabilities: &kotone_core::catalog::CapabilityCatalog,
    ) -> Self {
        let catalog = crate::foundation::hotkey_bind::catalog_from(&settings, capabilities);
        Self {
            settings,
            catalog,
            plugin: None,
        }
    }

    pub(crate) fn now(app: &AppHandle) -> Self {
        Self::of(
            app.state::<crate::SharedState>()
                .settings
                .read()
                .unwrap()
                .clone(),
        )
    }

    /// 这个工具现在能不能调：能调交回它的条目，不能调交回为什么（[`ToolState`]，不会是 `Ready`）。
    /// `confirmed`：保存的自动化是 `Some(它的确认)`，临时程序是 None（只能调不用确认的，D3）。
    pub(crate) fn entry(
        &self,
        tool: &str,
        confirmed: Option<&Confirmed>,
    ) -> Result<&ToolEntry, ToolState> {
        let plugin = self.plugin.as_ref().map(|(p, t)| (p.as_str(), t));
        self.entry_as(tool, confirmed, plugin)
    }

    /// [`Self::entry`]，插件带的自动化照 `plugin`（插件 id、权限表）判。
    fn entry_as(
        &self,
        tool: &str,
        confirmed: Option<&Confirmed>,
        plugin: Option<(&str, &kotone_core::permissions::Table)>,
    ) -> Result<&ToolEntry, ToolState> {
        let Some(entry) = self.catalog.get(tool) else {
            return Err(self.missing(tool));
        };
        program_callable(entry).map_err(ToolState::Blocked)?;
        if let Some((plugin, table)) = plugin {
            return plugin_tool_state(plugin, table, entry).map(|()| entry);
        }
        let policy = &self.settings.agent.permissions;
        let seen: Option<Vec<&str>> = confirmed
            .and_then(|map| map.get(tool))
            .map(|effects| effects.iter().map(String::as_str).collect());
        match program_standing(policy, entry, seen.as_deref(), confirmed.is_some()) {
            Standing::Run => Ok(entry),
            Standing::Confirm { reason } => Err(ToolState::Confirm(reason)),
            // 临时程序遇到要确认的：program_standing 已经说清楚了（先存起来让玩家允许）
            Standing::Refused { reason }
                if confirmed.is_none()
                    && matches!(
                        program_standing(policy, entry, None, true),
                        Standing::Confirm { .. }
                    ) =>
            {
                Err(ToolState::Blocked(reason))
            }
            Standing::Refused { reason } => Err(ToolState::Blocked(format!(
                "{reason}：去「设置 → 权限」里改"
            ))),
        }
    }

    /// 目录里没有：分清插件关着、数据开关关着、第三方插件没连上、根本没有（和热键同一套说法）。
    fn missing(&self, tool: &str) -> ToolState {
        // 删掉了、不会再回来的（`kotone_core::upgrade::REMOVED_TOOLS`，例如第 4 步 6c 的 `interpreter.show`）：说清楚没了、现在用
        // 什么（和热键同一句，`hotkey_bind::custom_state`）
        if let Some(note) = kotone_core::upgrade::removed_tool_note(tool) {
            return ToolState::Blocked(note);
        }
        let page_only = crate::plugins::plugins::owner(tool)
            .and_then(|p| p.tools().into_iter().find(|t| t.name == tool))
            .is_some_and(|spec| !spec.for_model());
        if page_only {
            return ToolState::Blocked(format!("{tool} 只给插件的页面用，程序里调不了"));
        }
        // 走插件桥的内置插件：清单 `visible_to` 里没有 automation 的
        if !crate::plugins::host::builtin::audiences()
            .sees(tool, kotone_plugin::manifest::Audience::Automation)
        {
            return ToolState::Blocked(format!("{tool} 不给自动化用，程序里调不了"));
        }
        if let Some(reason) = crate::foundation::hotkey_bind::sources_off(&self.settings, tool) {
            return ToolState::Off(reason);
        }
        match crate::foundation::hotkey_bind::owner_of(&self.settings, tool) {
            Some((name, false)) => ToolState::Off(format!(
                "「{name}」插件关着（在左侧栏的「插件」里可以打开）"
            )),
            Some((name, true)) => ToolState::Blocked(format!(
                "「{name}」现在没有 {tool} 这个工具（第三方插件还没连上，或者更新以后去掉了）"
            )),
            None => ToolState::Blocked(format!(
                "找不到工具 {tool}（插件没装或被删了，或者名字写错了）"
            )),
        }
    }

    pub(crate) fn state(&self, tool: &str, confirmed: Option<&Confirmed>) -> ToolState {
        self.entry(tool, confirmed)
            .map_or_else(|state| state, |_| ToolState::Ready)
    }

    /// 显示名：工具说明的第一句（和「设置 → 热键」的“加一个”同一个；插件关着时照插件登记的说明），没有就用名字。
    fn title(&self, tool: &str) -> String {
        let description = self
            .catalog
            .get(tool)
            .map(|e| e.description.clone())
            .or_else(|| {
                crate::plugins::plugins::owner(tool)
                    .and_then(|p| p.tools().into_iter().find(|t| t.name == tool))
                    .map(|t| t.description)
            })
            .unwrap_or_default();
        let title = crate::foundation::hotkey_bind::title_of(&description);
        if title.is_empty() {
            tool.to_string()
        } else {
            title
        }
    }

    /// 界面上“会调用：…”那一行（D9）：程序里每个工具（按出现的先后）现在怎么样。
    /// 插件带的自动化（实例）照那个插件的一行（ADR 067 第 3 期：要确认的去插件页或「设置 → 权限」）。
    pub(crate) fn lines(&self, automation: &Automation) -> Vec<ToolLine> {
        if let (None, Some(instance)) = (&self.plugin, &automation.instance) {
            let table = kotone_core::permissions::store::table().into_table();
            return library::tools_called(automation.action.source())
                .unwrap_or_default()
                .into_iter()
                .map(|name| ToolLine {
                    title: self.title(&name),
                    state: self
                        .entry_as(
                            &name,
                            Some(&automation.confirmed),
                            Some((&instance.plugin, &table)),
                        )
                        .map_or_else(|state| state, |_| ToolState::Ready),
                    name,
                })
                .collect();
        }
        self.lines_of(automation.action.source(), &automation.confirmed)
            .unwrap_or_default()
    }

    /// 一段程序（保存的自动化的确认是 `confirmed`）里每个工具现在怎么样；工具名不是直接写的返回原因。
    fn lines_of(&self, source: &str, confirmed: &Confirmed) -> Result<Vec<ToolLine>, String> {
        Ok(library::tools_called(source)?
            .into_iter()
            .map(|name| ToolLine {
                title: self.title(&name),
                state: self.state(&name, Some(confirmed)),
                name,
            })
            .collect())
    }

    /// 安排之前查一遍（D1、D3）：工具名要直接写（临时程序也是）；等你确认的、调不了的都不运行（免得只做一半：
    /// 话说了、歌没放），原因交给发起方。
    pub(crate) fn check(&self, source: &str, confirmed: Option<&Confirmed>) -> Result<(), String> {
        let problems: Vec<String> = library::tools_called(source)?
            .iter()
            .filter_map(|tool| {
                self.entry(tool, confirmed)
                    .err()
                    .map(|state| state.refusal(tool))
            })
            .collect();
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("；"))
        }
    }

    /// 玩家点“允许”时记下的（D3）：程序里现在要确认的工具 → 它这时的副作用。不用确认的、调不了的不记。
    pub(crate) fn to_confirm(&self, source: &str) -> Confirmed {
        let policy = &self.settings.agent.permissions;
        library::tools_called(source)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|tool| {
                let entry = self.catalog.get(&tool)?;
                matches!(
                    program_standing(policy, entry, None, true),
                    Standing::Confirm { .. }
                )
                .then(|| (tool, entry.side_effects.clone()))
            })
            .collect()
    }
}

/// 插件带的自动化调这个工具（ADR 067 第 3 期）：照那个插件的一行——只读的、内置插件的直接调；第三方动本机 / 动游戏 / 对外的要玩家
/// 在插件页或「设置 → 权限」里确认过（确认记在那一行，副作用多了要重新确认）；没点过“好”的什么都调不了。
fn plugin_tool_state(
    plugin: &str,
    table: &kotone_core::permissions::Table,
    entry: &ToolEntry,
) -> Result<(), ToolState> {
    let caller = Caller::automation(
        format!("{plugin}.tool"),
        kotone_core::catalog::Author::Plugin {
            id: plugin.to_string(),
        },
    );
    let empty = Value::Object(Default::default());
    let request = kotone_agent::permissions::request(entry, &empty);
    let seen = table.plugin_confirmed(plugin, &entry.name);
    match table.program_standing(&caller, &request, seen.as_deref(), true) {
        Standing::Run => Ok(()),
        Standing::Confirm { reason } => Err(ToolState::PluginConfirm(reason)),
        Standing::Refused { reason } => Err(ToolState::Blocked(reason)),
    }
}

/// 程序里调的一个工具在界面上的一行（D9）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolLine {
    pub name: String,
    pub title: String,
    pub state: ToolState,
}

impl ToolLine {
    fn json(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "state": self.state.word(),
            "reason": self.state.reason(),
        })
    }
}

fn scheduled_json(run: &Run, target: Option<&str>) -> Value {
    json!({
        "status": if run.status == RunStatus::Running { "started" } else { "scheduled" },
        "id": run.id,
        "target": target,
        "dueAtUnixMs": run.due_at_ms,
    })
}

/// 安排一段程序；`due_at_ms` 不晚于现在就立即启动。程序里用到游戏窗口（[`ProgramUses`]，ADR 045 D4）时目标是
/// **现在**的前台窗口（要是允许自动化输入的游戏）；没用到的不看前台、不绑窗口（返回的 `target` 为 null）。
///
/// 临时程序（她和外部 Agent 的 `automation.run {source}`）只能调不用确认的工具（ADR 046 D3）。
pub fn start(
    app: &AppHandle,
    caller: &Caller,
    request: ProgramRequest<'_>,
    due_at_ms: u64,
) -> Result<Value, String> {
    schedule(app, caller, request, None, Cause::default(), due_at_ms)
}

/// [`start`]，带上保存的自动化对这份程序的确认（`confirmed`，临时程序是 None）和触发它的游戏事件（按事件触发的执行：
/// 随执行记录保存，`ask()` 交给她时附上，ADR 045 D8）。程序里调的工具先查一遍（[`ToolRules::check`]）：等你确认的、
/// 调不了的不安排，原因交给发起方。
/// 这一次是怎么来的（随执行记录存）：游戏事件触发的带事件，状态条件触发的带条件（ADR 075 第 3 期），热键触发的带这个键；
/// 手动、定时、她调的都没有。
#[derive(Default)]
pub(crate) struct Cause {
    pub event: Option<Event>,
    pub when: Option<WhenCause>,
    pub hotkey: Option<ThisKey>,
    /// 怎么发起的（[`kotone_script::runs::StartedFrom`]：只有插件页面上刚点的那一次是 `PageClick`，[`run_saved_from_page`]）。
    pub started: kotone_script::runs::StartedFrom,
    /// 发起方（收尾小修 11e，[`ProgramAction::initiators`]）：[`schedule`] 照谁调的算（[`initiators_of`]）。
    pub initiators: Vec<Caller>,
}

impl Cause {
    /// 热键触发的这一次（[`run_saved_by_hotkey`]）：带着这个键；不是页面上点的。
    pub(crate) fn hotkey(key: ThisKey) -> Self {
        Self {
            hotkey: Some(key),
            ..Self::default()
        }
    }

    /// 玩家刚在插件页面上点了、页面跑的这一次（[`run_saved_from_page`]）。
    pub(crate) fn page_click() -> Self {
        Self {
            started: kotone_script::runs::StartedFrom::PageClick,
            ..Self::default()
        }
    }
}

fn schedule(
    app: &AppHandle,
    caller: &Caller,
    request: ProgramRequest<'_>,
    confirmed: Option<&Confirmed>,
    mut cause: Cause,
    due_at_ms: u64,
) -> Result<Value, String> {
    // 这条程序自己算谁（临时程序还没有执行记录 id，先用占位的；谁写的照实）
    let program = program::caller_of(app, request.automation_id.as_deref(), "new-run", caller);
    // 发起方（收尾小修 11e）：她、外部 Agent 跑的记下来；程序里再跑别的，接着带外面那次的。发起方那一行现在就不让的第二档
    // 输出：不排，原因直接交回给调的那一个（她、外部 Agent 看到“你那一行……”）
    cause.initiators = initiators_checked(
        caller,
        || scheduler(app).map(|s| s.runs()).unwrap_or_default(),
        &kotone_core::permissions::store::table(),
        request.source,
    )?;
    let kotone_own = grants::kotone_own(&program);
    let action = prepare(
        request,
        confirmed,
        cause,
        &program,
        kotone_own,
        ToolRules::now(app),
        &kotone_core::permissions::store::table(),
        foreground_target_info,
    )?;
    let label = action.target.as_ref().map(|t| t.label.clone());
    let run = scheduler(app)?.schedule_program(caller, action, due_at_ms)?;
    Ok(scheduled_json(&run, label.as_deref()))
}

/// 安排之前的那几道（[`schedule`] 和状态条件触发的 [`when_action`] 共用；不依赖 AppHandle）：程序先检查；程序里调的工具照
/// `rules`（这条程序的作者那一行）查一遍（等你确认的、调不了的不排）；插件带的自动化自己按键要授权（`table`，ADR 067 第 3 期）；
/// 用到游戏窗口的绑前台（`foreground`，前台要是允许自动化输入的游戏）。排得上的给要交给调度器的那一份。
#[allow(clippy::too_many_arguments)]
fn prepare(
    request: ProgramRequest<'_>,
    confirmed: Option<&Confirmed>,
    cause: Cause,
    program: &Caller,
    kotone_own: bool,
    rules: ToolRules,
    table: &kotone_core::permissions::Table,
    foreground: impl FnOnce() -> Result<(RunTarget, WindowInfo), String>,
) -> Result<ProgramAction, String> {
    let Cause {
        event,
        when,
        hotkey,
        started,
        initiators,
    } = cause;
    let source = check_source(request.source)?;
    if !library::tools_called(source)?.is_empty() {
        rules.for_caller(program).check(source, confirmed)?;
    }
    // 插件带的自动化自己按键、点鼠标：第三方要玩家确认过（ADR 067 第 3 期）
    grants::input_allowed(table, program, source)?;
    let players_voice = program::players_voice(
        kotone_own && grants::speaks_as_player(program),
        hotkey.is_some(),
    );
    let target = run_target(source, players_voice, foreground, |process| {
        crate::foundation::computer::input_allowed(program, process)
    })?;
    Ok(ProgramAction {
        name: request.name.to_string(),
        source: source.to_string(),
        automation_id: request.automation_id,
        args: request.args,
        target,
        event,
        hotkey,
        when,
        started,
        initiators,
    })
}

/// [`schedule`] 安排前那一道（不依赖 AppHandle，第二批审查后抽出来、测试直接调）：算出这一次的发起方（[`initiators_of`]），
/// 发起方那一行现在就不让的第二档输出直接拒（[`grants::initiators_allow`]）。`running` 只在调的是一段程序（程序里再
/// `automation.run`）时才去拿（第二批审查：以前每次安排都把全部执行记录复制一份）；没有发起方的直接放行。
pub(crate) fn initiators_checked(
    caller: &Caller,
    running: impl FnOnce() -> Vec<kotone_script::runs::Run>,
    table: &kotone_core::permissions::Table,
    source: &str,
) -> Result<Vec<Caller>, String> {
    let initiators = match caller {
        Caller::Automation { .. } => initiators_of(caller, &running()),
        _ => initiators_of(caller, &[]),
    };
    if initiators.is_empty() {
        return Ok(initiators);
    }
    grants::initiators_allow(table, caller, &initiators, source)?;
    Ok(initiators)
}

/// 这一次运行的发起方（收尾小修 11e，玩家 2026-12-05 定的 #3，锚点原则 7；[`ProgramAction::initiators`]）：
///
/// - 伙伴（前台、后台的事）、外部 Agent 调 `automation.run`（她的 `saved.*` 也走这里）：就是它；
/// - 一段程序里 `tool("automation.run")`（`caller` 是那段程序 [`Caller::Automation`]）：接着带正在跑的那段程序的发起方——
///   `running` 里还在跑、是这条自动化（临时程序认执行记录 id）的那几次，发起方合在一起（同一条同时跑着几次时都算上，只会更严）；
/// - 玩家（热键、页面上点的、「自动化」页 ▶）、地基（事件、定时、状态条件）、旧的直接调工具的热键：没有。
pub(crate) fn initiators_of(caller: &Caller, running: &[kotone_script::runs::Run]) -> Vec<Caller> {
    match caller {
        Caller::Companion { .. } | Caller::ExternalAgent { .. } => vec![caller.clone()],
        Caller::Automation { id, .. } if id != kotone_core::catalog::HOTKEY_AUTOMATION => {
            let mut out: Vec<Caller> = Vec::new();
            for run in running {
                if run.status != kotone_script::runs::RunStatus::Running {
                    continue;
                }
                let program = run.program();
                let same = match &program.automation_id {
                    Some(saved) => saved == id,
                    None => run.id == *id,
                };
                if !same {
                    continue;
                }
                for who in &program.initiators {
                    if !out.contains(who) {
                        out.push(who.clone());
                    }
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

/// 这次运行绑哪个窗口：玩家自己的语音输入（`players_voice`，[`program::players_voice`]）用到窗口的只有 `chat()` 的不绑、
/// 不看前台（`chat()` 照 0.1 语音输入的规矩发，前台是什么窗就往哪发，ADR 070 第 2 期）；别的照 [`window_target`]。
fn run_target(
    source: &str,
    players_voice: bool,
    foreground: impl FnOnce() -> Result<(RunTarget, WindowInfo), String>,
    input_allowed: impl FnOnce(Option<&str>) -> Result<(), String>,
) -> Result<Option<RunTarget>, String> {
    if players_voice && ProgramUses::window_only_for_chat(source) {
        return Ok(None);
    }
    window_target(source, foreground, input_allowed)
}

/// 用到游戏窗口的程序（[`ProgramUses::of`]：窗口函数、`tool("game.act")`）安排时绑前台窗口：前台要是允许自动化输入的游戏
/// （权限表里这个游戏的“允许自动化输入”，ADR 014 第 5 步、ADR 059；到点执行时还会再查一次）。不用的不绑。
fn window_target(
    source: &str,
    foreground: impl FnOnce() -> Result<(RunTarget, WindowInfo), String>,
    input_allowed: impl FnOnce(Option<&str>) -> Result<(), String>,
) -> Result<Option<RunTarget>, String> {
    if !ProgramUses::of(source).window {
        return Ok(None);
    }
    let (target, window) = foreground()?;
    input_allowed(window.process_name.as_deref())?;
    Ok(Some(target))
}

/// 运行一个已保存的自动化：校验入参 → 算延迟（声明了 `delay_seconds` 的晚这么多秒开始，和 `due_at_ms` 相加，
/// 合计不超过 7 天由调度器查，ADR 045 D7）→ 按程序里写了什么决定绑不绑窗口（[`start`]）。
pub fn run_saved(
    app: &AppHandle,
    caller: &Caller,
    id: &str,
    args: &serde_json::Map<String, Value>,
    due_at_ms: u64,
) -> Result<Value, String> {
    run_saved_on(app, caller, id, args, Cause::default(), due_at_ms)
}

/// [`run_saved`]，玩家刚（3 秒内）在这个插件的页面上点了、页面跑它自带的这一条（[`grants::page_run`]）：记
/// `StartedFrom::PageClick`（里面的 `ask()` 替玩家说，[`program::asks_for_player`]）。
pub(crate) fn run_saved_from_page(
    app: &AppHandle,
    caller: &Caller,
    id: &str,
    args: &serde_json::Map<String, Value>,
) -> Result<Value, String> {
    run_saved_on(app, caller, id, args, Cause::page_click(), 0)
}

/// [`run_saved`]，由热键触发：这一次带着“这个键”（ADR 063：程序里 `wait_release()` / `held()` / `pressed()`）。
pub fn run_saved_by_hotkey(
    app: &AppHandle,
    caller: &Caller,
    id: &str,
    args: &serde_json::Map<String, Value>,
    due_at_ms: u64,
    key: ThisKey,
) -> Result<Value, String> {
    run_saved_on(app, caller, id, args, Cause::hotkey(key), due_at_ms)
}

/// 热键上一次的那条执行（`id`）还在跑（[`kotone_script::runs::still_running`]：带延迟还在等着的不算，找不到的不算）。
pub fn run_running(app: &AppHandle, id: &str) -> bool {
    let status = scheduler(app)
        .ok()
        .and_then(|scheduler| scheduler.get(id))
        .map(|run| run.status);
    kotone_script::runs::still_running(status)
}

fn run_saved_on(
    app: &AppHandle,
    caller: &Caller,
    id: &str,
    args: &serde_json::Map<String, Value>,
    cause: Cause,
    due_at_ms: u64,
) -> Result<Value, String> {
    let automation = library(app)?
        .get(id)
        .ok_or_else(|| format!("找不到自动化 {id}"))?;
    instance_runs(&automation)?;
    let args = match (&automation.instance, &cause.event) {
        // 插件带的自动化由事件触发（ADR 067 第 2 期审查）：参数（玩家调的值）加上事件 data 的全部字段，同名的以参数为准
        (Some(_), Some(event)) => library::instance_event_args(&automation.params, event)?,
        _ => validate_args(
            &automation.params,
            &store_arg_images(&automation.params, args)?,
        )?,
    };
    let due = due_at_ms.saturating_add(library::delay_ms(&automation.params, &args));
    schedule(
        app,
        caller,
        ProgramRequest {
            name: &automation.name,
            source: automation.action.source(),
            automation_id: Some(automation.id.clone()),
            args,
        },
        Some(&automation.confirmed),
        cause,
        due,
    )
}

/// 插件带的自动化（实例，ADR 067 第 2 期）现在跑不跑得了：关着的、插件关着的、第三方插件要等授权的（第 3 期）一律不跑——不管是
/// 触发、定时、热键、▶ 还是她、外部 Agent 调的。普通自动化总是 Ok。
fn instance_runs(automation: &Automation) -> Result<(), String> {
    let Some(instance) = &automation.instance else {
        return Ok(());
    };
    if let Some(code) = &instance.blocked {
        return Err(bundled::Blocked::reason(code, &instance.plugin_name));
    }
    if !instance.enabled {
        return Err(format!(
            "「{}」关着：先在「自动化」页或插件的设置里打开它",
            automation.name
        ));
    }
    Ok(())
}

/// ▶ 要不要先倒数（让玩家切到游戏）：只有用到游戏窗口的才要（ADR 045 D9）。
fn needs_countdown(automation: &Automation) -> bool {
    automation.action.uses().window
}

/// 游戏事件触发时 `mode`（single / restart / queued）管不管这个自动化：只管用到游戏窗口的；不用窗口的每次触发都跑
/// （和以前的播报一样，ADR 045 D8）。
fn mode_applies(automation: &Automation) -> bool {
    automation.action.uses().window
}

/// 这个自动化还没结束的程序执行。
fn open_program_runs(app: &AppHandle, id: &str) -> Vec<String> {
    let Ok(scheduler) = scheduler(app) else {
        return Vec::new();
    };
    scheduler
        .runs()
        .into_iter()
        .filter(|r| r.status.is_open())
        .filter(|r| {
            matches!(&r.action, kotone_script::runs::RunAction::Program(p)
                if p.automation_id.as_deref() == Some(id))
        })
        .map(|r| r.id)
        .collect()
}

/// 游戏事件触发（ADR 036 D6、ADR 045 D8）：和事件 `data` 字段同名的参数自动填上（事件是函数的输入，
/// [`library::event_args`]）；事件随执行记录保存（程序里的 `ask()` 连同事件一起交给她）。用到游戏窗口的程序还在跑时
/// 按 `mode` 处理；不用窗口的每次触发都跑。
pub fn run_on_event(app: &AppHandle, fire: &kotone_script::triggers::Fire) {
    use kotone_script::triggers::RunMode;
    let Some(automation) = library(app).ok().and_then(|l| l.get(&fire.automation)) else {
        return;
    };
    let id = automation.id.clone();
    kotone_core::log::log(&format!(
        "automation {id}: 游戏事件 {} 触发（{}）",
        fire.event.kind,
        fire.event.game_id()
    ));
    let args = library::event_args(&automation.params, &fire.event);
    let event = fire.event.clone();
    let mode = automation.on.as_ref().map(|t| t.mode()).unwrap_or_default();
    let running = if mode_applies(&automation) {
        open_program_runs(app, &id)
    } else {
        Vec::new()
    };
    if !running.is_empty() {
        match mode {
            RunMode::Single => {
                kotone_core::log::log(&format!("automation {id}: 还在跑，这次不管（single）"));
                return;
            }
            RunMode::Restart => {
                if let Ok(scheduler) = scheduler(app) {
                    for run in &running {
                        let _ = scheduler.cancel_with_reason(run, "游戏事件重新触发");
                    }
                }
            }
            RunMode::Queued => {
                // 跑完一个再跑下一个（最多等 30 分钟，和单次程序的上限一样）
                let app = app.clone();
                let _ = std::thread::Builder::new()
                    .name("kotone-automation-queued".into())
                    .spawn(move || {
                        let deadline = std::time::Instant::now() + Duration::from_secs(1800);
                        while !open_program_runs(&app, &id).is_empty() {
                            if std::time::Instant::now() >= deadline {
                                return;
                            }
                            std::thread::sleep(Duration::from_secs(1));
                        }
                        run_event_now(&app, &id, &args, event);
                    });
                return;
            }
        }
    }
    run_event_now(app, &id, &args, event);
}

fn run_event_now(app: &AppHandle, id: &str, args: &serde_json::Map<String, Value>, event: Event) {
    let now = kotone_core::clock::now_ms();
    // 事件来了由地基启动（发起方是 Kotone；自动化自己是谁写的看定义）
    let cause = Cause {
        event: Some(event),
        ..Cause::default()
    };
    if let Err(e) = run_saved_on(app, &Caller::Kotone, id, args, cause, now) {
        kotone_core::log::log(&format!("automation {id}: 游戏事件触发的运行失败：{e}"));
    }
}

/// 状态条件触发（`on.when`，ADR 075 第 3 期）：条件刚成立（满 `for_secs`）时运行一次，和游戏事件触发同样的几道（[`when_action`]：
/// 插件带的实例跑不跑得了、程序里的工具要不要你确认、插件按键的授权、窗口）；执行记录里带着是哪个命名空间的哪条条件
/// （[`ProgramAction::when`]）。用到游戏窗口的程序还在跑时这次不管（single，和事件触发的默认一样）；不用窗口的每次都跑。
pub fn run_on_when(app: &AppHandle, fire: &kotone_script::triggers::WhenFire) {
    let Some(automation) = library(app).ok().and_then(|l| l.get(&fire.automation)) else {
        return;
    };
    let id = automation.id.clone();
    kotone_core::log::log(&format!(
        "automation {id}: 状态条件触发（{}：{}{}）",
        fire.cause.state,
        fire.cause.when,
        if fire.cause.for_secs > 0 {
            format!("，满 {} 秒", fire.cause.for_secs)
        } else {
            String::new()
        }
    ));
    if mode_applies(&automation) && !open_program_runs(app, &id).is_empty() {
        kotone_core::log::log(&format!("automation {id}: 还在跑，这次不管（single）"));
        return;
    }
    let scheduled = when_action(
        &automation,
        fire,
        ToolRules::now(app),
        &kotone_core::permissions::store::table(),
        foreground_target_info,
    )
    .and_then(|(action, delay)| {
        let due = kotone_core::clock::now_ms().saturating_add(delay);
        // 状态变了由地基启动（发起方是 Kotone；自动化自己是谁写的看定义）
        scheduler(app)?.schedule_program(&Caller::Kotone, action, due)
    });
    if let Err(e) = scheduled {
        kotone_core::log::log(&format!("automation {id}: 状态条件触发的运行失败：{e}"));
    }
}

/// 状态条件触发的这一次要排的执行和要晚多少毫秒开始（不依赖 AppHandle：[`run_on_when`] 和测试共用）：插件带的实例关着、插件
/// 关着、第三方插件要等授权的不排（[`instance_runs`]）；参数照缺省值（状态条件不带数据）；然后和别的运行同样的几道（[`prepare`]：
/// 程序里要你确认的工具没确认不排、插件按键要授权、用到窗口的绑前台）。排得上的带着 `when`（执行记录里看得出是哪个条件）。
pub(crate) fn when_action(
    automation: &Automation,
    fire: &kotone_script::triggers::WhenFire,
    rules: ToolRules,
    table: &kotone_core::permissions::Table,
    foreground: impl FnOnce() -> Result<(RunTarget, WindowInfo), String>,
) -> Result<(ProgramAction, u64), String> {
    instance_runs(automation)?;
    let args = validate_args(&automation.params, &serde_json::Map::new())?;
    let delay = library::delay_ms(&automation.params, &args);
    let program = Caller::automation(&automation.id, program::author_of(automation));
    let action = prepare(
        ProgramRequest {
            name: &automation.name,
            source: automation.action.source(),
            automation_id: Some(automation.id.clone()),
            args,
        },
        Some(&automation.confirmed),
        Cause {
            when: Some(fire.cause.clone()),
            ..Cause::default()
        },
        &program,
        // 状态条件触发的不是热键触发的：不会是玩家自己的语音输入
        false,
        rules,
        table,
        foreground,
    )?;
    Ok((action, delay))
}

/// 定时运行的自动化（类似 crontab）：每 20 秒看一次上次检查以来有没有到点的；
/// Kotone 没开时错过的不补（与调度器“错过不补”一致）。
pub fn start_schedules(app: &AppHandle) {
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("kotone-automation-schedule".into())
        .spawn(move || {
            let mut last = kotone_core::clock::now_ms();
            loop {
                std::thread::sleep(Duration::from_secs(20));
                let now = kotone_core::clock::now_ms();
                for automation in saved_list(&app) {
                    let Some(schedule) = automation.schedule.as_ref().filter(|s| s.enabled) else {
                        continue;
                    };
                    let Ok(cron) = kotone_script::schedule::cron::Cron::parse(&schedule.cron)
                    else {
                        continue;
                    };
                    if !kotone_script::schedule::cron::due_between(&cron, last, now) {
                        continue;
                    }
                    kotone_core::log::log(&format!(
                        "automation {}: scheduled run ({})",
                        automation.id, schedule.cron
                    ));
                    if let Err(e) =
                        run_saved(&app, &Caller::Kotone, &automation.id, &schedule.args, now)
                    {
                        kotone_core::log::log(&format!(
                            "automation {}: scheduled run failed: {e}",
                            automation.id
                        ));
                    }
                }
                last = now;
            }
        });
}

/// 她的提醒工具：“晚一会儿开始、只说一句”的程序（core 的 `schedule_reminder`，ADR 045 D3），不绑游戏窗口：
/// Kotone 自己在前台时也能安排，到点时游戏关了照样提醒。`delivery` 为空时用助手的默认方式。
pub fn schedule_reminder(
    app: &AppHandle,
    caller: &Caller,
    conversation: Option<&str>,
    text: String,
    delivery: Vec<DeliveryKind>,
    delay_seconds: u64,
) -> Result<Value, String> {
    let delivery = if delivery.is_empty() {
        app.state::<crate::SharedState>()
            .settings
            .read()
            .unwrap()
            .output
            .default_delivery
            .clone()
    } else {
        delivery
    };
    let due = kotone_core::clock::now_ms() + delay_seconds.saturating_mul(1_000);
    let run = scheduler(app)?.schedule_reminder(caller, conversation, &text, &delivery, due)?;
    Ok(scheduled_json(&run, None))
}

/// 已保存的自动化（按名字排序；库不可用时为空）。
pub fn saved_list(app: &AppHandle) -> Vec<Automation> {
    library(app).map(|l| l.list()).unwrap_or_default()
}

/// 定义的对外形状；`with_source = false`（列表）时省略程序源码。后端按源码算好的 `usesWindow`（用到游戏窗口：
/// ▶ 先倒数、要切到游戏）和 `asks`（会叫她，每次花一次 AI 调用）一起给（ADR 045 D9）。确认的原文（`confirmed`）不往外给
/// （ADR 046：外部 Agent 原样抄回 `automation.save` 会被拒），每个工具现在怎么样见 [`describe`] 加的 `tools[]`。
pub fn automation_json(automation: &Automation, with_source: bool) -> Value {
    let uses = automation.action.uses();
    let mut value = serde_json::to_value(automation).unwrap_or(Value::Null);
    if let Some(object) = value.as_object_mut() {
        if !with_source {
            if let Some(action) = object.get_mut("action").and_then(Value::as_object_mut) {
                action.remove("source");
            }
            // 插件带的自动化的整个文件（说明 + 程序）也只在看一条时给
            if let Some(instance) = object.get_mut("instance").and_then(Value::as_object_mut) {
                instance.remove("file");
            }
        }
        object.remove("confirmed");
        // 插件带的自动化（实例）：谁带来的看 `instance`，不给 `createdBy`（ADR 067 第 2 期审查）
        if automation.instance.is_some() {
            object.remove("createdBy");
        }
        object.insert("usesWindow".into(), json!(uses.window));
        object.insert("asks".into(), json!(uses.asks));
    }
    value
}

/// [`automation_json`] 加上程序里调的工具（ADR 046 D9）：`tools: [{name, title, state, reason}]`（`state` 是
/// `ready` / `confirm` / `off` / `blocked`，按程序里出现的先后），`needsConfirm`（有要玩家在「自动化」页点“允许”的）。
/// 界面、工具 `automation.get` / `list` / `save` 都是这个形状。
fn describe(automation: &Automation, with_source: bool, rules: &ToolRules) -> Value {
    let mut value = automation_json(automation, with_source);
    if let Some(object) = value.as_object_mut() {
        add_tools(object, &rules.lines(automation));
    }
    value
}

/// `tools[]` 和 `needsConfirm`（[`describe`]、编辑器的 [`automation_tools`] 同一个形状）。
fn add_tools(object: &mut serde_json::Map<String, Value>, lines: &[ToolLine]) {
    object.insert(
        "tools".into(),
        json!(lines.iter().map(ToolLine::json).collect::<Vec<_>>()),
    );
    object.insert(
        "needsConfirm".into(),
        json!(lines
            .iter()
            .any(|l| matches!(l.state, ToolState::Confirm(_)))),
    );
}

/// 编辑器里“会调用：…”那一行（ADR 046 D9）：照编辑器里现在这份程序（还没存）算，`{tools, needsConfirm, error}`，存的
/// 按钮照 `needsConfirm` 写“保存”还是“允许并保存”。`confirmed` 是正在改的那个自动化存着的确认：程序和存着的一样才算数
/// （存的时候程序一变，确认就作废）。工具名不是直接写的：`tools` 为空，`error` 说清楚（这样存不进来）。
fn preview(source: &str, stored: Option<&Automation>, rules: &ToolRules) -> Value {
    let confirmed = stored
        .filter(|a| a.action.source().trim() == source.trim())
        .map(|a| a.confirmed.clone())
        .unwrap_or_default();
    let (lines, error) = match rules.lines_of(source, &confirmed) {
        Ok(lines) => (lines, None),
        Err(error) => (Vec::new(), Some(error)),
    };
    let mut object = serde_json::Map::new();
    add_tools(&mut object, &lines);
    object.insert("error".into(), json!(error));
    Value::Object(object)
}

/// 保存（新建或按 id 覆盖）；程序先检查语法。游戏事件触发按合并后的事件目录校验（插件登记的也认得）；
/// 触发里的事现在不会发生时（例如英雄联盟插件关着）照常保存，结果里多一项 `triggerNotes` 说清楚（原则 21）；
/// 开了一局一次或冷却、程序又读了事件填的参数时也在 `triggerNotes` 里提醒一句（[`library::trigger_hints`]，不拦）。
/// 程序里调了要确认的工具时，结果的 `needsConfirm` 是 true（她存的：告诉玩家去「自动化」页点“允许”，ADR 046 D9）。
pub fn save(app: &AppHandle, draft: AutomationDraft, by: CreatedBy) -> Result<Value, String> {
    let (saved, notes) = store(app, draft, by)?;
    Ok(saved_json(&saved, &notes, &ToolRules::now(app)))
}

/// 保存结果的形状：[`describe`]（带源码），有关于触发的提醒时加 `triggerNotes`（现在不会发生的事、条件写在程序里
/// 会白白用掉次数和冷却）。
fn saved_json(saved: &Automation, notes: &[String], rules: &ToolRules) -> Value {
    let mut value = describe(saved, true, rules);
    if let (false, Some(object)) = (notes.is_empty(), value.as_object_mut()) {
        object.insert("triggerNotes".into(), json!(notes));
    }
    value
}

/// 存下草稿（[`save`] 和「自动化」页的保存共用）：返回存好的定义和关于触发的提醒（[`saved_json`] 的 `triggerNotes`）。
fn store(
    app: &AppHandle,
    mut draft: AutomationDraft,
    by: CreatedBy,
) -> Result<(Automation, Vec<String>), String> {
    let AutomationBody::Program(program) = &mut draft.action;
    program.source = check_source(&program.source)?.to_string();
    store_draft_images(&mut draft)?;
    let events = {
        let settings = app
            .state::<crate::SharedState>()
            .settings
            .read()
            .unwrap()
            .clone();
        crate::foundation::bus::event_catalog(&settings)
    };
    let saved = library(app)?.save(draft, by, &events)?;
    // 「自动化」页订阅总线上的 `automation.saved` 刷新（ADR 057 第 3 期；以前另发 `kotone://automations-updated`）
    crate::foundation::bus::publish_kotone(
        "automation.saved",
        json!({"id": saved.id, "name": saved.name}),
    );
    let mut notes = match &saved.on {
        Some(kotone_script::triggers::Trigger::Event(on)) => events.notes(on),
        // 状态条件触发（ADR 075 第 3 期审查）：照保存这一刻的快照求一次，交给 on.when 的线程当初始状态（保存以后、装上以前
        // 变真的照样触发），求不出来、已经成立的各提醒一句；然后马上叫醒线程对表
        Some(kotone_script::triggers::Trigger::State(_)) => {
            on_when::saved(&saved, kotone_core::state::global())
        }
        None => Vec::new(),
    };
    notes.extend(library::trigger_hints(&saved, &events));
    on_when::wake();
    hotkeys_follow(app);
    switches_follow(app);
    Ok((saved, notes))
}

/// 自动化存了、删了、允许了、确认作废了：运行它的热键按了做得成做不成可能变了（`hotkeys::automation_state`，ADR 063
/// 第 2 期审查后：做不成的不登记、键照常给游戏），重新算一遍谁登记。表里没有运行自动化的热键什么都不做。
fn hotkeys_follow(app: &AppHandle) {
    let Some(state) = app.try_state::<crate::SharedState>() else {
        return;
    };
    let settings = state.settings.read().unwrap().clone();
    let runs_automations = settings.hotkeys.bindings.iter().any(|b| {
        matches!(
            b.action(),
            Some(kotone_core::hotkey_custom::Action::Automation { .. })
        )
    });
    if !runs_automations {
        return;
    }
    if let Some(manager) = app.try_state::<crate::foundation::hotkey::HotkeyManager>() {
        manager.apply_app_hotkeys(&settings);
    }
}

/// 自带自动化开关通知（收尾小修 11f，锚点原则 5）：自动化库每次变了（「自动化」页开关、`config.set` 和它的撤销、`automation.delete`
/// 关掉实例、改源码复制、升级时重新交一遍、卸掉插件）以后，把每个插件带的每条自动化在不在用交给插件宿主
/// （[`follow_switches`]），宿主和上一次比，变了才通知那个插件。和 [`hotkeys_follow`] 一起调。
fn switches_follow(app: &AppHandle) {
    let Some(host) = crate::plugins::host::host() else {
        return;
    };
    let Some(library) = app
        .try_state::<AutomationManager>()
        .and_then(|m| m.library.clone().ok())
    else {
        return;
    };
    follow_switches(host, &library);
}

/// [`switches_follow`] 的那一半（不要 `AppHandle`，测试直接调）：库里现在装着的插件，每个交一份全量
/// （[`AutomationLibrary::plugin_switches`]）。宿主里有、库里没有它带的自动化的插件不交（宿主没说过，插件当都开着）。
pub(crate) fn follow_switches(host: &kotone_plugin::host::PluginHost, library: &AutomationLibrary) {
    let all = library.plugin_switches();
    for id in host.ids() {
        if let Some(switches) = all.get(&id) {
            host.set_automation_switches(&id, switches.clone());
        }
    }
}

/// 配置目录用（ADR 073 第 3 期）：自动化库里现在装着的插件带的自动化的参数（目录项）和每个实例改过的值。库还没打开（测试、
/// 打开失败）时是空的。
pub(crate) fn config_parts(
    app: &AppHandle,
) -> (
    Vec<kotone_core::config::registry::Entry>,
    serde_json::Map<String, Value>,
) {
    match app
        .try_state::<AutomationManager>()
        .and_then(|m| m.library.clone().ok())
    {
        Some(library) => (library.config_entries(), library.changed_params()),
        None => Default::default(),
    }
}

/// 配置目录用（收尾小修 11c）：现在装着的插件带的每条自动化开不开（实例 id → true/false）。库还没打开时是空的（开关照默认读）。
pub(crate) fn config_switches(app: &AppHandle) -> serde_json::Map<String, Value> {
    app.try_state::<AutomationManager>()
        .and_then(|m| m.library.clone().ok())
        .map(|library| library.switches())
        .unwrap_or_default()
}

pub fn get(app: &AppHandle, id: &str) -> Result<Value, String> {
    let rules = ToolRules::now(app);
    library(app)?
        .get(id)
        .map(|a| describe(&a, true, &rules))
        .ok_or_else(|| format!("找不到自动化 {id}"))
}

pub fn list_saved(app: &AppHandle) -> Result<Value, String> {
    let list = library(app)?.list();
    let now = kotone_core::clock::now_ms();
    let rules = ToolRules::now(app);
    Ok(json!({
        "automations": list.iter().map(|a| {
            let mut value = describe(a, false, &rules);
            // 定时的下一次（界面显示“下次 08:00”）
            let next = a.schedule.as_ref().filter(|s| s.enabled)
                .and_then(|s| kotone_script::schedule::cron::Cron::parse(&s.cron).ok())
                .and_then(|cron| kotone_script::schedule::cron::next_run_ms(&cron, now));
            if let (Some(next), Some(object)) = (next, value.as_object_mut()) {
                object.insert("nextRunAtMs".into(), json!(next));
            }
            value
        }).collect::<Vec<_>>(),
        "max": kotone_script::library::MAX_AUTOMATIONS,
    }))
}

/// 删掉一条普通自动化。插件带的自动化（实例，ADR 067 第 2 期）删不掉：**删就是关**，返回 false。
pub fn delete(app: &AppHandle, id: &str) -> Result<bool, String> {
    let library = library(app)?;
    if library.is_instance(id) {
        set_instance(app, id, Some(false), None)?;
        return Ok(false);
    }
    let deleted = library.delete(id)?;
    if deleted {
        // 「自动化」页订阅总线上的 `automation.deleted` 刷新
        crate::foundation::bus::publish_kotone("automation.deleted", json!({"id": id}));
        hotkeys_follow(app);
        switches_follow(app);
    }
    Ok(deleted)
}

/// 开关插件带的自动化、改它的参数（ADR 067 第 2 期；「自动化」页、插件页、工具 `automation.set_params`）。返回改好的样子（[`describe`]，
/// 带源码）。
pub fn set_instance(
    app: &AppHandle,
    id: &str,
    enabled: Option<bool>,
    params: Option<&serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    let updated = library(app)?.set_instance(id, enabled, params)?;
    let _ = app.emit("kotone://automations-updated", ());
    hotkeys_follow(app);
    switches_follow(app);
    Ok(describe(&updated, true, &ToolRules::now(app)))
}

/// 记下这段程序可以调现在要确认的工具（[`ToolRules::to_confirm`]；核对的是 `automation` 这份程序，期间被改了就不认）。
/// 没有要确认的什么都不写。
fn confirm_tools(
    app: &AppHandle,
    automation: &Automation,
    rules: &ToolRules,
) -> Result<Automation, String> {
    let map = rules.to_confirm(automation.action.source());
    if map.is_empty() {
        return Ok(automation.clone());
    }
    let confirmed = library(app)?.confirm(&automation.id, automation.action.source(), map)?;
    let _ = app.emit("kotone://automations-updated", ());
    hotkeys_follow(app);
    switches_follow(app);
    kotone_core::log::log(&format!(
        "automation {}: 玩家允许了 {}",
        confirmed.id,
        confirmed
            .confirmed
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join("、")
    ));
    Ok(confirmed)
}

/// 第三方插件的配置变了、删掉了（`plugins::host::third_party::forget_rules`）：自动化上对它的工具的确认也作废（ADR 046 D3，
/// 和热键一样）。`prefix` 带点（`demo.`）。
pub fn forget_confirmations(app: &AppHandle, prefix: &str) {
    let Some(manager) = app.try_state::<AutomationManager>() else {
        return;
    };
    let Ok(library) = &manager.library else {
        return;
    };
    match library.forget_confirmations(prefix) {
        Ok(true) => {
            kotone_core::log::log(&format!("automation: 清掉了对 {prefix}* 的确认"));
            let _ = app.emit("kotone://automations-updated", ());
            hotkeys_follow(app);
            switches_follow(app);
        }
        Ok(false) => {}
        Err(error) => {
            kotone_core::log::log(&format!("automation: 对 {prefix}* 的确认没清掉：{error}"))
        }
    }
}

/// 程序和她操作游戏（`game.act`）互斥，由输入锁保证（ADR 060 第 2 期；以前两边各查各的）：绑了游戏窗口的程序在跑时
/// 登记在锁上，`game.act` 马上失败（说法和以前一样）；她正在操作游戏时不启动。不用窗口的（正在说一句、在等 `ask` 交给她的）
/// 不登记：它们不按键，不该挡她操作游戏（ADR 045 D4）。登记的是“这段程序算谁”（`owner`）：程序自己 `tool("game.act")` 不被
/// 自己挡（ADR 060 第 3 期）。
fn occupy(
    lock: &Arc<InputLock>,
    bound: bool,
    owner: Caller,
) -> Result<Option<ProgramPresence>, String> {
    if !bound {
        return Ok(None);
    }
    lock.start_program(owner)
        .map(Some)
        .map_err(|_| "正在替你操作游戏，自动化没有启动（不能同时按键）".into())
}

/// 绑了窗口的执行到点时：她没在操作游戏（[`occupy`]）、窗口还在、这个游戏允许自动化输入。返回窗口会话和在锁上的登记。
fn bind_window(
    app: &AppHandle,
    target: &RunTarget,
    owner: Caller,
) -> Result<(GameSession, ProgramPresence), String> {
    let presence = occupy(
        &crate::foundation::game_chat::input_lock(app),
        true,
        owner.clone(),
    )?
    .expect("绑了窗口的一定登记");
    let identity = WindowIdentity {
        handle: target.handle,
        pid: target.pid,
        process_started_at: target.process_started_at,
    };
    let window = WindowsWindowObserver
        .inspect(&identity)
        .map_err(|_| format!("游戏窗口已关闭（{}），自动化没有启动", target.label))?;
    crate::foundation::computer::input_allowed(&owner, window.process_name.as_deref())?;
    Ok((GameSession::new(identity), presence))
}

/// 调度器到点（或立即）调用：绑了窗口的先确认窗口还在（[`bind_window`]），不绑的直接开始；然后在新线程里运行程序。
fn launch(app: &AppHandle, run: &Run) -> Result<(), String> {
    let program = run.program();
    let (session, presence) = match &program.target {
        Some(target) => {
            let (session, presence) = bind_window(app, target, program::program_caller(app, run))?;
            (Some(session), Some(Arc::new(presence)))
        }
        None => (None, None),
    };
    let id = run.id.clone();
    let cancel = Cancel::default();
    let released = Arc::new(AtomicBool::new(false));
    let host = Arc::new(DesktopHost::new(
        app.clone(),
        session,
        presence.clone(),
        cancel.clone(),
        run,
    ));
    let session = host.session();
    let programs = app.state::<AutomationManager>().programs.clone();
    // 停下正在做时，要操作游戏的不开始（ADR 062）
    programs.start(
        id.clone(),
        live::Live {
            cancel: cancel.clone(),
            end_reason: None,
            _presence: presence,
            session: session.clone(),
            released: released.clone(),
        },
    )?;
    let thread_app = app.clone();
    let thread_id = id.clone();
    let code = program.source.clone();
    let args = program.args.clone();
    let panic_app = app.clone();
    let panic_id = id.clone();
    let end = live::RunEnd {
        programs: programs.clone(),
        id: id.clone(),
        session,
        released,
        // 程序线程 panic：执行记录补一条“出错”（不然一直是“运行中”）
        on_panic: Some(Box::new(move || {
            if let Ok(scheduler) = scheduler(&panic_app) {
                let _ = scheduler.finish_program(
                    &panic_id,
                    RunStatus::Failed,
                    Some("程序线程出错".into()),
                    None,
                );
            }
        })),
    };
    let spawned = std::thread::Builder::new()
        .name(format!("kotone-automation-{id}"))
        .spawn(move || {
            // 收尾（松开按着的键、从运行中拿掉）在 `end` 丢掉时做，线程 panic 也做
            let end = end;
            let report = kotone_script::run_with_args(
                &code,
                &args,
                host.clone() as Arc<dyn ScriptHost>,
                Limits::default(),
                cancel,
            );
            end.release();
            kotone_core::log::log(&format!(
                "automation {thread_id}: {:?} keys={} {}ms",
                report.outcome, report.keys, report.duration_ms
            ));
            // 读停止原因时只短暂持有自己的锁，回报调度器时不持有（ProgramLauncher 的约定）；
            // 记录写完才从运行中拿掉（`end` 丢掉时），应用退出时据此等待“键已松开、记录已写”。
            let end_reason = end.programs.end_reason(&thread_id);
            let gone = host.window_gone();
            let (status, message, outcome) = match &report.outcome {
                Outcome::Finished => (RunStatus::Finished, None, "finished"),
                Outcome::Cancelled => (
                    RunStatus::Cancelled,
                    end_reason.or_else(|| gone.then(|| "游戏窗口已关闭".to_string())),
                    "stopped",
                ),
                Outcome::LimitReached(m) => (RunStatus::Failed, Some(m.clone()), "limit"),
                Outcome::Error(m) => (RunStatus::Failed, Some(m.clone()), "error"),
            };
            let summary = ProgramReport {
                outcome: outcome.into(),
                keys: u32::try_from(report.keys).unwrap_or(u32::MAX),
                duration_ms: report.duration_ms,
                log: report.log,
            };
            if let Ok(scheduler) = scheduler(&thread_app) {
                if let Err(e) = scheduler.finish_program(&thread_id, status, message, Some(summary))
                {
                    kotone_core::log::log(&format!("automation {thread_id}: record failed: {e}"));
                }
            }
        });
    if let Err(e) = spawned {
        // 线程没起来：闭包连同 `end` 一起丢掉了（已从运行中拿掉）
        programs.remove(&id);
        return Err(format!("无法启动自动化线程：{e}"));
    }
    Ok(())
}

/// 取消 / 停止一条执行（`id`，提醒也可以）；`id = None` 是停下（ADR 045 D6）：运行中的全停，等待中的只取消
/// 绑了游戏窗口的（等待中的提醒留着，单条在「自动化」页取消）。返回涉及的条数。
pub fn stop(app: &AppHandle, id: Option<&str>, reason: &str) -> usize {
    let Ok(scheduler) = scheduler(app) else {
        return 0;
    };
    let result = match id {
        Some(id) => scheduler.cancel_with_reason(id, reason).map(usize::from),
        None => scheduler.stop_programs(reason),
    };
    match result {
        Ok(n) => {
            if n > 0 {
                kotone_core::log::log(&format!("automation: stopped {n} ({reason})"));
            }
            n
        }
        Err(e) => {
            kotone_core::log::log(&format!("automation: stop failed: {e}"));
            0
        }
    }
}

/// 运行中的程序（“停下”关门、置位取消、等它们松键用，ADR 062；还没建好时 None）。
pub fn programs(app: &AppHandle) -> Option<Arc<Programs>> {
    app.try_state::<AutomationManager>()
        .map(|manager| manager.programs.clone())
}

/// 接到调度器上：程序执行端口与结束事件。
pub fn attach(app: &AppHandle) {
    let Ok(scheduler) = scheduler(app) else {
        return;
    };
    let handle = app.clone();
    scheduler.set_on_finished(Arc::new(move |run: &Run| {
        crate::foundation::bus::publish_kotone("automation.finished", run_json(run, false));
        crate::companion::agent::on_run_finished(&handle, run);
    }));
    scheduler.set_launcher(Arc::new(Launcher { app: app.clone() }));
}

/// 应用退出等程序线程收尾（松开按住的键、写结束记录）的最长时间。
const SHUTDOWN_WAIT: Duration = Duration::from_millis(1_500);

/// 应用退出：只停止运行中的程序，等待中的留给下次启动（过期则记为错过）。
/// 进程在本函数返回后就会结束，所以要等各线程松开按住的键、写完记录（有上限）。
pub fn shutdown(app: &AppHandle) {
    let Some(manager) = app.try_state::<AutomationManager>() else {
        return;
    };
    let count = manager.programs.cancel_all("Kotone 退出");
    if count == 0 {
        return;
    }
    let deadline = Instant::now() + SHUTDOWN_WAIT;
    while manager.programs.len() > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let left = manager.programs.len();
    kotone_core::log::log(&format!(
        "automation: stopped {count} at exit, {left} did not finish in time"
    ));
}

#[tauri::command]
pub fn automation_runs(app: AppHandle) -> Result<Value, String> {
    list(&app)
}

/// 设置页的列表：和工具 `automation.list` 一样，另加新建时选的模板（说一句 / 放一行字 / 让她做 / 空白程序，
/// ADR 045 D9；界面按 id 取文案）。
#[tauri::command]
pub fn automation_saved_list(app: AppHandle) -> Result<Value, String> {
    let mut value = list_saved(&app)?;
    value["templates"] = json!(library::templates());
    Ok(value)
}

#[tauri::command]
pub fn automation_get(app: AppHandle, id: String) -> Result<Value, String> {
    get(&app, &id)
}

/// 「自动化」页保存（创建者记为用户），返回存好的定义（[`describe`] 的形状，带 `tools[]`、`needsConfirm`）。
/// `confirm` = 玩家点了“允许并保存”（ADR 046 D3、D9）：存好以后照刚存的这份程序记下要确认的工具（[`confirm_tools`]）；
/// 不传当 false。改了程序的，存的时候就要再点一次“允许并保存”（存的时候确认已经作废了）。
#[tauri::command]
pub fn automation_save(
    app: AppHandle,
    draft: AutomationDraft,
    confirm: Option<bool>,
) -> Result<Value, String> {
    let (saved, notes) = store(&app, draft, CreatedBy::User)?;
    let rules = ToolRules::now(&app);
    let saved = if confirm.unwrap_or(false) {
        confirm_tools(&app, &saved, &rules)
            .map_err(|error| format!("已经存了，但没允许成：{error}"))?
    } else {
        saved
    };
    Ok(saved_json(&saved, &notes, &rules))
}

/// 「自动化」页列表上点“允许”（ADR 046 D3）：`source` 是玩家看到的那份程序，和现在存的不一样（这期间被她、外部 Agent
/// 或另一个窗口改了）就不认。返回确认后的定义（带源码）。
///
/// **确认只有这条路和“允许并保存”（[`automation_save`] 带 `confirm`）能写**（以前热键也有一条确认命令，ADR 063 删了）：
/// 是 Kotone 窗口的命令，不进工具服务（她和外部 Agent 调不到）；插件的页面在回环代理的另一个源里，没有 Kotone 的命令可调；
/// `automation.save` 的草稿带 `confirmed` 直接拒。
#[tauri::command]
pub fn automation_confirm(app: AppHandle, id: String, source: String) -> Result<Value, String> {
    let automation = library(&app)?
        .get(&id)
        .ok_or_else(|| format!("找不到自动化 {id}"))?;
    if automation.action.source().trim() != source.trim() {
        return Err("程序刚被改过，请重新看一遍".into());
    }
    let rules = ToolRules::now(&app);
    let confirmed = confirm_tools(&app, &automation, &rules)?;
    Ok(describe(&confirmed, true, &rules))
}

/// 编辑器里程序下面那一行（[`preview`]）：`source` 是编辑器里现在的程序，`id` 是正在改的那个自动化（新建的不传）。
#[tauri::command]
pub fn automation_tools(app: AppHandle, source: String, id: Option<String>) -> Value {
    let stored = id.and_then(|id| library(&app).ok()?.get(&id));
    preview(&source, stored.as_ref(), &ToolRules::now(&app))
}

#[tauri::command]
pub fn automation_delete(app: AppHandle, id: String) -> Result<bool, String> {
    delete(&app, &id)
}

/// 「自动化」页、插件页上开关插件带的自动化、调它的参数（ADR 067 第 2 期）：`params` 是短名 → 值（null = 恢复默认），放不进的整份
/// 不改。返回改好的样子（和 [`automation_get`] 一样）。
#[tauri::command]
pub fn automation_instance_set(
    app: AppHandle,
    id: String,
    enabled: Option<bool>,
    params: Option<serde_json::Map<String, Value>>,
) -> Result<Value, String> {
    set_instance(&app, &id, enabled, params.as_ref())
}

/// 从某个插件带的自动化复制出来的普通自动化（卸载那个插件时问玩家留不留，ADR 067 第 2 期）：`[{id, name}]`。
#[tauri::command]
pub fn automation_plugin_copies(app: AppHandle, plugin: String) -> Result<Value, String> {
    Ok(json!(library(&app)?
        .copies_of(&plugin)
        .iter()
        .map(|a| json!({"id": a.id, "name": a.name}))
        .collect::<Vec<_>>()))
}

/// 卸载插件以后（ADR 067 第 2 期）：它的实例全部去掉；`keep_copies` 是 false（玩家选了不留）时连复制出来的普通自动化也删。
pub(crate) fn plugin_removed(app: &AppHandle, plugin: &str, keep_copies: bool) {
    match library(app).and_then(|library| library.remove_plugin(plugin, !keep_copies)) {
        Ok(dropped) => {
            for id in dropped {
                crate::foundation::bus::publish_kotone("automation.deleted", json!({"id": id}));
            }
            let _ = app.emit("kotone://automations-updated", ());
            hotkeys_follow(app);
            switches_follow(app);
        }
        Err(why) => kotone_core::log::log(&format!("卸载插件 {plugin} 时自动化没清干净：{why}")),
    }
}

/// 设置页“运行”（▶）：点按钮时前台是 Kotone 自己，所以用到游戏窗口的先倒数 `switch_seconds` 秒
/// （1–30，让用户切到游戏），再以那时的前台窗口为目标运行（返回 `{status: "countdown", seconds}`）；入参先校验，
/// 错了立即返回。倒数后的失败（例如前台仍是 Kotone）用语音 / 弹幕告诉用户。
/// 不用游戏窗口的直接排上（ADR 045 D9），返回 `{status: "started" | "scheduled", id, target: null, dueAtUnixMs}`。
#[tauri::command]
pub fn automation_run_saved(
    app: AppHandle,
    id: String,
    args: serde_json::Map<String, Value>,
    switch_seconds: u64,
) -> Result<Value, String> {
    let automation = library(&app)?
        .get(&id)
        .ok_or_else(|| format!("找不到自动化 {id}"))?;
    let stored = store_arg_images(&automation.params, &args)?;
    validate_args(&automation.params, &stored)?;
    if !needs_countdown(&automation) {
        return run_saved(
            &app,
            &Caller::Player,
            &id,
            &stored,
            kotone_core::clock::now_ms(),
        );
    }
    // 等你确认的、调不了的不用倒数就说（ADR 046 D3）；倒数完安排时还会再查一次
    ToolRules::now(&app)
        .for_automation(&automation)
        .check(automation.action.source(), Some(&automation.confirmed))?;
    let seconds = switch_seconds.clamp(1, 30);
    std::thread::Builder::new()
        .name("kotone-automation-countdown".into())
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds));
            if let Err(error) = run_saved(
                &app,
                &Caller::Player,
                &id,
                &stored,
                kotone_core::clock::now_ms(),
            ) {
                kotone_core::log::log(&format!("automation {id}: ui run failed: {error}"));
                let app2 = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = crate::foundation::output::deliver::deliver(
                        &app2,
                        format!("自动化没能运行：{error}"),
                        Vec::new(),
                        crate::foundation::output::deliver::By::kotone(),
                    )
                    .await;
                });
            }
        })
        .map_err(|e| format!("无法开始倒数：{e}"))?;
    Ok(json!({"status": "countdown", "seconds": seconds}))
}

#[tauri::command]
pub fn automation_stop(app: AppHandle, id: Option<String>) -> usize {
    stop(&app, id.as_deref(), "用户停止")
}

#[cfg(test)]
mod builtin_tests;
#[cfg(test)]
mod computer_record;
#[cfg(test)]
mod cs2_tests;
#[cfg(test)]
mod game_voice_tests;
#[cfg(test)]
mod genshin_tests;
#[cfg(test)]
mod initiator_tests;
#[cfg(test)]
mod interpreter_tests;
#[cfg(test)]
mod lol_shout_tests;
#[cfg(test)]
mod lol_tests;
#[cfg(test)]
mod match_recap_tests;
#[cfg(test)]
mod music_tests;
#[cfg(test)]
mod upgrade_chain_tests;
#[cfg(test)]
mod voice_input_tests;
#[cfg(test)]
mod tests {
    use super::*;

    /// 照一个样子（`kotone-script/templates/*.luau` 和代码里的几个）存下来的自动化。以前本体装进玩家库里的提醒、按键连点类
    /// （ADR 067 第 5 期起是样子）就是这样。
    fn from_template(id: &str) -> Automation {
        let t = library::templates()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap_or_else(|| panic!("没有样子 {id}"));
        serde_json::from_value(json!({
            "id": format!("auto-{id}"), "name": t.name, "description": t.description, "params": t.params,
            "action": {"kind": "program", "source": t.source},
            "createdBy": "user", "createdAtMs": 0, "updatedAtMs": 0,
        }))
        .unwrap()
    }

    /// 按键连点类的七个样子（以前本体装的那七条按键程序）。
    const KEY_TEMPLATES: &[&str] = &[
        "key-repeat",
        "auto-click",
        "hold-key",
        "key-sequence",
        "chat-repeat",
        "text-then-key",
        "color-then-key",
    ];

    /// 执行记录对外只露触发事件的 `type` 和 `game`（ADR 045 D8）：事件里别人起的名字只在 `ask()` 交给她时附上；
    /// 不绑窗口的 `target` 是 null。
    #[test]
    fn run_json_shows_only_the_type_and_game_of_the_event() {
        let run: Run = serde_json::from_value(json!({
            "id": "run-7", "sessionId": "event", "createdAtMs": 1, "dueAtMs": 1, "status": "running",
            "action": {
                "kind": "program", "name": "拿龙", "source": "say(\"拿龙了\")",
                "automationId": "a-1", "args": {"killer": "某人"},
                "event": {"id": "e-1", "type": "lol.dragon", "game": "lol", "match": "m-1", "time": 5,
                          "source": "lol/live-client", "data": {"killer": "某人"}},
            },
        }))
        .unwrap();
        let value = run_json(&run, false);
        let action = &value["action"];
        assert_eq!(
            action["event"],
            json!({"type": "lol.dragon", "game": "lol"})
        );
        assert!(action.get("source").is_none());
        assert_eq!(action["target"], Value::Null);
        assert_eq!(action["automationId"], "a-1");
        assert!(run_json(&run, true)["action"]["source"].is_string());
        // 没有事件的（手动、热键、定时、提醒）不多出一项
        let mut manual = run.clone();
        let kotone_script::runs::RunAction::Program(program) = &mut manual.action;
        program.event = None;
        assert!(run_json(&manual, true)["action"].get("event").is_none());
        assert!(run_json(&manual, true)["action"].get("when").is_none());
    }

    /// ADR 075 第 3 期：状态条件触发的执行记录里看得出是哪个条件触发的（`when {state, when, forSecs}`，存盘读回一样）。
    #[test]
    fn run_json_shows_which_state_condition_triggered_it() {
        let run: Run = serde_json::from_value(json!({
            "id": "run-9", "sessionId": "when", "createdAtMs": 1, "dueAtMs": 1, "status": "running",
            "action": {
                "kind": "program", "name": "钱够了", "source": "say(\"钱够了\")", "automationId": "a-2",
                "when": {"state": "farm", "when": "me.gold >= 3000", "forSecs": 3},
            },
        }))
        .unwrap();
        let kotone_script::runs::RunAction::Program(program) = &run.action;
        assert_eq!(
            program.when,
            Some(kotone_script::triggers::WhenCause {
                state: "farm".into(),
                when: "me.gold >= 3000".into(),
                for_secs: 3
            })
        );
        assert_eq!(
            run_json(&run, false)["action"]["when"],
            json!({"state": "farm", "when": "me.gold >= 3000", "forSecs": 3})
        );
        assert!(run_json(&run, false)["action"].get("event").is_none());
        let back: Run = serde_json::from_value(serde_json::to_value(&run).unwrap()).unwrap();
        assert_eq!(back, run);
    }

    /// ADR 057：跑完时发的 `automation.finished` 就是这条记录（`run_json`，省略源码），每个字段都在事件目录里登记了
    /// （开发模式下总线照目录查）：她发起的带 `conversation`，事件触发的带 `event`，有摘要的带 `report`。
    #[test]
    fn a_finished_run_fits_the_automation_finished_schema() {
        let run: Run = serde_json::from_value(json!({
            "id": "run-8", "caller": {"kind": "companion", "background": false},
            "conversation": "agent:c-1", "createdAtMs": 1, "dueAtMs": 1, "status": "finished",
            "message": "好了", "startedAtMs": 1, "finishedAtMs": 2,
            "report": {"outcome": "finished", "keys": 0, "durationMs": 1, "log": []},
            "action": {
                "kind": "program", "name": "拿龙", "source": "say(\"拿龙了\")",
                "automationId": "a-1", "args": {},
                "event": {"type": "game.started", "source": {"kind": "plugin", "id": "game-library"},
                          "timeMs": 5, "game": "lol"},
            },
        }))
        .unwrap();
        assert_eq!(run.conversation.as_deref(), Some("agent:c-1"));
        let data = run_json(&run, false);
        assert!(data.get("conversation").is_some());
        let info = kotone_core::catalog::EventCatalog::generic()
            .info("automation.finished")
            .unwrap();
        info.check_data("automation.finished", &data).unwrap();
        let bus = kotone_core::bus::Bus::default().checking_schema(true);
        let event = kotone_core::bus::Event::new("automation.finished", Caller::Kotone);
        assert!(bus
            .publish(kotone_core::bus::Event { data, ..event })
            .is_ok());
    }

    /// 界面要的 `usesWindow` / `asks` 由后端按源码算好（ADR 045 D9）；模板（样子）界面按 id 取文案。以前用本体装的提醒、突破口、
    /// 连发看，ADR 067 第 5 期起用同样程序的样子（突破口和“让她做”一样是一句 `ask(…)`）。
    #[test]
    fn automations_say_whether_they_use_the_game_window_and_ask_her() {
        let remind = automation_json(&from_template("remind-later"), false);
        assert_eq!(
            (remind["usesWindow"].clone(), remind["asks"].clone()),
            (json!(false), json!(false))
        );
        assert!(remind["action"].get("source").is_none(), "列表不带源码");
        let scout = automation_json(&from_template("ask"), true);
        assert_eq!(
            (scout["usesWindow"].clone(), scout["asks"].clone()),
            (json!(false), json!(true))
        );
        assert!(scout["action"]["source"]
            .as_str()
            .unwrap()
            .starts_with("ask("));
        let keys = automation_json(&from_template("key-repeat"), false);
        assert_eq!(
            (keys["usesWindow"].clone(), keys["asks"].clone()),
            (json!(true), json!(false))
        );

        let templates = json!(library::templates());
        let ids: Vec<&str> = templates
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            [
                "say",
                "push",
                "ask",
                "blank",
                "remind-later",
                "key-repeat",
                "auto-click",
                "hold-key",
                "key-sequence",
                "chat-repeat",
                "text-then-key",
                "color-then-key",
                "onedragon-push"
            ]
        );
        for t in templates.as_array().unwrap() {
            for key in ["name", "description", "params", "source"] {
                assert!(t.get(key).is_some(), "{key}");
            }
        }
    }

    /// ADR 067 第 5 期升级：有热键指向以前内置的那一条，就算玩家在用（留下来变成玩家的）。
    #[test]
    fn an_automation_on_a_hotkey_counts_as_in_use() {
        let mut settings = Settings::default();
        assert!(!bound_to_a_hotkey(&settings, "builtin-key-repeat"));
        settings
            .hotkeys
            .bindings
            .push(kotone_core::hotkey_bindings::Binding(json!({
                "key": "F8",
                (kotone_core::hotkey_custom::AUTOMATION_FIELD): "builtin-key-repeat"
            })));
        assert!(bound_to_a_hotkey(&settings, "builtin-key-repeat"));
        assert!(!bound_to_a_hotkey(&settings, "builtin-auto-click"));
        // 以前调工具的两种写法（自定义热键的表单认不出来、原样留着的）也算
        settings
            .hotkeys
            .bindings
            .push(kotone_core::hotkey_bindings::Binding(
                json!({"key": "F9", "tool": "saved.builtin-auto-click"}),
            ));
        assert!(bound_to_a_hotkey(&settings, "builtin-auto-click"));
        settings.hotkeys.bindings.push(kotone_core::hotkey_bindings::Binding(json!({
            "key": "F10", "tool": "automation.run", "args": {"id": "builtin-lol-scout-on-loading"}
        })));
        assert!(bound_to_a_hotkey(&settings, "builtin-lol-scout-on-loading"));
        // 调别的工具、args.id 不是它的不算
        settings
            .hotkeys
            .bindings
            .push(kotone_core::hotkey_bindings::Binding(json!({
                "key": "F11", "tool": "automation.run", "args": {"id": "auto-7"}
            })));
        settings
            .hotkeys
            .bindings
            .push(kotone_core::hotkey_bindings::Binding(
                json!({"key": "F12", "tool": "lol.scout", "args": {"id": "builtin-hold-key"}}),
            ));
        assert!(!bound_to_a_hotkey(&settings, "builtin-hold-key"));
        assert!(!bound_to_a_hotkey(&settings, "auto"));
    }

    /// 测试清单 22、23：▶ 只对用到游戏窗口的先倒数；游戏事件触发的 `mode` 只管用到游戏窗口的，不用窗口的
    /// （提醒、只说话的、叫她的）每次触发都跑。
    #[test]
    fn only_programs_that_use_the_game_window_count_down_and_follow_the_mode() {
        for id in KEY_TEMPLATES {
            let a = from_template(id);
            assert!(needs_countdown(&a) && mode_applies(&a), "{id}");
        }
        for id in ["remind-later", "ask"] {
            let a = from_template(id);
            assert!(!needs_countdown(&a) && !mode_applies(&a), "{id}");
        }
    }

    /// 测试清单 17：正在跑的提醒、在等 `ask` 的程序不挡她操作游戏（`game.act`）；绑了窗口的才挡。ADR 060 第 2 期起由输入锁
    /// 保证（[`occupy`]）：不绑窗口的不在锁上登记，绑了的登记着时她拿锁马上失败，程序结束（登记放掉）后照常。
    #[test]
    fn only_programs_bound_to_the_game_window_block_her_from_acting() {
        use kotone_core::input_lock::{InputHolder, InputUse, LockError};
        let lock = InputLock::new();
        let her = || InputHolder::new(Caller::companion(), InputUse::GameAct { actions: 1 });
        let owner = || Caller::automation("连发", kotone_core::catalog::Author::Player);
        let reminder = occupy(&lock, false, owner()).unwrap();
        let asking = occupy(&lock, false, owner()).unwrap();
        assert!(
            reminder.is_none() && asking.is_none(),
            "提醒、在等 ask 的不挡"
        );
        assert!(lock.acquire_for(her()).is_ok());
        let bound = occupy(&lock, true, owner()).unwrap();
        assert!(bound.is_some());
        assert_eq!(
            lock.acquire_for(her()).unwrap_err(),
            LockError::ProgramRunning
        );
        drop(bound);
        let acting = lock.acquire_for(her()).unwrap();
        let other = lock.clone();
        let refused = std::thread::spawn(move || occupy(&other, true, owner()).err())
            .join()
            .unwrap();
        assert_eq!(
            refused.as_deref(),
            Some("正在替你操作游戏，自动化没有启动（不能同时按键）")
        );
        drop(acting);
    }

    /// ADR 060 第 3 期审查后：只用 `tool("game.act")` 的程序安排时也绑前台窗口——前台要是允许自动化输入的游戏（不允许就不安排，
    /// 原因照实交回）；只调别的工具的不看前台。
    #[test]
    fn a_program_that_only_calls_game_act_needs_an_allowed_game_in_front() {
        let source = "tool('game.act', { observationId = 'look-1', actions = {} })";
        let target = || RunTarget {
            handle: 42,
            pid: 7,
            process_started_at: None,
            label: "英雄联盟 (League of Legends.exe)".into(),
        };
        let window = || WindowInfo {
            identity: WindowIdentity {
                handle: 42,
                pid: 7,
                process_started_at: None,
            },
            title: "League of Legends".into(),
            class_name: String::new(),
            process_name: Some("League of Legends.exe".into()),
            visible: true,
            minimized: false,
            cloaked: false,
            foreground: true,
            client_rect: None,
            monitor_rect: None,
            dpi: None,
        };
        let asked = std::cell::RefCell::new(Vec::new());
        let bound = window_target(
            source,
            || Ok((target(), window())),
            |process| {
                asked.borrow_mut().push(process.map(str::to_string));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(bound, Some(target()));
        assert_eq!(
            *asked.borrow(),
            [Some("League of Legends.exe".to_string())],
            "查了这个游戏允不允许自动化输入"
        );
        let refused = window_target(
            source,
            || Ok((target(), window())),
            |_| {
                Err(
                    "「英雄联盟」设置为不允许自动化输入，自动化没有启动（去「设置 → 权限」里改）"
                        .into(),
                )
            },
        )
        .unwrap_err();
        assert!(refused.contains("不允许自动化输入"), "{refused}");
        let no_game = window_target(
            source,
            || Err("前台是 Kotone 自己的窗口：请先切到游戏再启动自动化".into()),
            |_| Ok(()),
        )
        .unwrap_err();
        assert!(no_game.contains("先切到游戏"), "{no_game}");
        // ADR 061 第 4 期审查后：只读游戏聊天的程序一样绑前台的游戏窗口、前台不是游戏就不安排
        let read = "local r = tool('game_chat.read') if r:has('gg') then log('有人说 gg') end";
        assert_eq!(
            window_target(read, || Ok((target(), window())), |_| Ok(())).unwrap(),
            Some(target())
        );
        assert!(window_target(
            read,
            || Err("前台是 Kotone 自己的窗口：请先切到游戏再启动自动化".into()),
            |_| Ok(()),
        )
        .unwrap_err()
        .contains("先切到游戏"));
        // 只调别的工具：不看前台
        assert_eq!(
            window_target(
                "tool('game.state')",
                || panic!("不该看前台"),
                |_| panic!("不该查")
            )
            .unwrap(),
            None
        );
    }

    // ---------- ADR 046：程序里调工具 ----------

    /// 存进一个临时的库（事件目录照默认设置合并）。本体的代码里不写插件登记的事件名（kotone-core 的
    /// tests/event_boundaries.rs），要事件触发的测试用假想的 demo 游戏：目录里多登记一种 `demo.death`。
    pub(super) fn saved(draft: Value) -> (tempfile::TempDir, AutomationLibrary, Automation) {
        let dir = tempfile::tempdir().unwrap();
        let library = AutomationLibrary::open(dir.path().join("automations.json")).unwrap();
        let mut events = crate::foundation::bus::event_catalog(&Settings::default());
        events
            .add(kotone_core::catalog::CatalogEntry {
                spec: kotone_core::catalog::EventSpec {
                    kind: "demo.death".into(),
                    label: "有英雄阵亡".into(),
                    data: BTreeMap::new(),
                    needs: Vec::new(),
                    untrusted: false,
                    external: true,
                    starts_match: false,
                },
                adapter: "demo".into(),
                plugin: Some(("demo".into(), "示例".into())),
                games: vec!["demo".into()],
                off: None,
                version: kotone_core::catalog::FIRST_VERSION,
                external: true,
                triggers: true,
            })
            .unwrap();
        let draft: AutomationDraft = serde_json::from_value(draft).unwrap();
        let automation = library.save(draft, CreatedBy::Companion, &events).unwrap();
        (dir, library, automation)
    }

    fn program(source: &str) -> Value {
        json!({"name": "调工具", "action": {"kind": "program", "source": source}})
    }

    fn states(rules: &ToolRules, automation: &Automation) -> Vec<(String, &'static str)> {
        rules
            .lines(automation)
            .into_iter()
            .map(|l| (l.name, l.state.word()))
            .collect()
    }

    /// 测试清单 10、13、D9：界面上“会调用：…”每个工具现在怎么样——放歌默认能调；改设置要确认（`needsConfirm`）；
    /// 结果不可信又只读的、往游戏里打字的、找不到的调不了（读游戏聊天例外，ADR 061 第 4 期）。对外的形状不带确认的原文。
    #[test]
    fn each_tool_a_program_calls_shows_whether_it_is_ready() {
        let (_dir, library, automation) = saved(program(
            "tool('music.player', { action = 'play' }) tool('settings.update', { patch = {} })\n\
             tool('lol.scout') tool('game_chat.send', { text = 'gg' }) tool('nobody.thing')\n\
             tool('ocr.recognize') tool('game_chat.read')",
        ));
        let rules = ToolRules::of(Settings::default());
        assert_eq!(
            states(&rules, &automation),
            [
                ("music.player".to_string(), "ready"),
                ("settings.update".to_string(), "confirm"),
                ("lol.scout".to_string(), "blocked"),
                ("game_chat.send".to_string(), "blocked"),
                ("nobody.thing".to_string(), "blocked"),
                ("ocr.recognize".to_string(), "blocked"),
                // ADR 061 第 4 期：读游戏聊天程序里能调（影响只读，拿到的是不透明的句柄）
                ("game_chat.read".to_string(), "ready"),
            ]
        );
        let value = describe(&automation, true, &rules);
        assert_eq!(value["needsConfirm"], true);
        let tools = value["tools"].as_array().unwrap();
        assert!(tools[0]["title"].as_str().unwrap().starts_with("放歌"));
        assert_eq!(tools[0]["reason"], "");
        assert_eq!(tools[1]["reason"], "会修改设置");
        assert!(tools[2]["reason"].as_str().unwrap().contains("别人写的字"));
        assert!(tools[3]["reason"].as_str().unwrap().contains("chat()"));
        assert!(tools[4]["reason"].as_str().unwrap().contains("找不到"));
        assert_eq!(tools[4]["title"], "nobody.thing", "没有显示名就用名字");
        for key in ["name", "title", "state", "reason"] {
            assert!(tools[0].get(key).is_some(), "{key}");
        }

        // 玩家点“允许”：只记要确认的那个，记的是它这时的副作用；之后就能调了，对外也看不到 confirmed
        let map = rules.to_confirm(automation.action.source());
        assert_eq!(
            map.keys().collect::<Vec<_>>(),
            ["settings.update"],
            "不用确认的、调不了的不记"
        );
        let confirmed = library
            .confirm(&automation.id, automation.action.source(), map)
            .unwrap();
        assert_eq!(states(&rules, &confirmed)[1].1, "ready");
        let value = describe(&confirmed, false, &rules);
        assert_eq!(value["needsConfirm"], false);
        assert!(value.get("confirmed").is_none(), "确认的原文不往外给");
        assert!(value["action"].get("source").is_none());
        assert!(automation_json(&confirmed, true).get("confirmed").is_none());
    }

    /// D3：插件关着、数据开关关着是 `off`（说要打开哪个）；只读模式、权限里禁止是 `blocked`（说去「权限」里改）。
    #[test]
    fn switched_off_plugins_and_permissions_say_what_to_change() {
        let (_dir, _library, automation) = saved(program(
            "tool('lol.match') tool('music.player', { action = 'play' })",
        ));
        let line = |settings: Settings, index: usize| {
            ToolRules::of(settings).lines(&automation)[index].clone()
        };
        let mut settings = Settings::default();
        assert_eq!(
            line(settings.clone(), 0).state,
            ToolState::Ready,
            "这一局的数据是可信的"
        );
        settings
            .plugins
            .entry("lol".into())
            .or_default()
            .sources
            .insert("client".into(), false);
        assert!(matches!(
            line(settings.clone(), 0).state,
            ToolState::Off(r) if r.contains("“读客户端数据”")
        ));
        settings.plugins.get_mut("lol").unwrap().enabled = Some(false);
        let off = line(settings.clone(), 0);
        assert!(matches!(&off.state, ToolState::Off(r) if r.contains("插件关着")));
        assert_eq!(off.state.word(), "off");
        assert_ne!(off.title, "lol.match", "插件关着也有显示名");

        let mut settings = Settings::default();
        settings.agent.permissions.mode = kotone_core::agent::Mode::ReadOnly;
        assert!(matches!(
            line(settings.clone(), 1).state,
            ToolState::Blocked(r) if r.contains("只读模式") && r.contains("「设置 → 权限」")
        ));
        let mut settings = Settings::default();
        settings
            .agent
            .permissions
            .rules
            .insert("music.player".into(), kotone_core::agent::Rule::Deny);
        assert!(matches!(
            line(settings, 1).state,
            ToolState::Blocked(r) if r.contains("禁止")
        ));
    }

    /// 测试清单 11、13：安排之前查一遍——等你确认的不运行（说去「自动化」页点允许）；临时程序只能调允许的；工具名
    /// 不是直接写的、调不了的不运行，原因里带着是哪个工具。
    #[test]
    fn nothing_runs_while_a_tool_waits_for_confirmation_or_cannot_be_called() {
        let rules = ToolRules::of(Settings::default());
        let none = Confirmed::new();
        let asks = "tool('settings.update', { patch = {} })";
        let error = rules.check(asks, Some(&none)).unwrap_err();
        assert!(
            error.contains("「自动化」页") && error.contains("settings.update"),
            "{error}"
        );
        let confirmed: Confirmed = rules.to_confirm(asks);
        assert!(rules.check(asks, Some(&confirmed)).is_ok());
        // 临时程序（她和外部 Agent 的 automation.run {source}）：要确认的就是不能调，确认了也不算
        let temp = rules.check(asks, None).unwrap_err();
        assert!(temp.contains("临时程序"), "{temp}");
        assert!(rules
            .check("tool('music.player', { action = 'play' })", None)
            .is_ok());
        assert!(rules
            .check("tool(args.name)", None)
            .unwrap_err()
            .contains("直接写工具名"));
        assert!(rules
            .check(
                "say('好') tool('game_chat.send', { text = 'gg' })",
                Some(&none)
            )
            .unwrap_err()
            .contains("game_chat.send"));
        // 工具后来多了副作用：要重新确认
        let mut stale = confirmed.clone();
        stale.insert("settings.update".into(), Vec::new());
        assert!(rules.check(asks, Some(&stale)).is_err());
        assert!(rules.check("say('只说一句')", None).is_ok());
    }

    /// D3、D9：编辑器照还没存的程序算“会调用：…”——程序没改，存着的确认算数（直接“保存”）；改了程序，要再点一次
    /// “允许并保存”；新建的、工具名不是直接写的说清楚。只给插件页面用的工具调不了。
    #[test]
    fn the_editor_previews_the_program_being_written() {
        let source = "tool('settings.update', { patch = {} })";
        let (_dir, library, automation) = saved(program(source));
        let rules = ToolRules::of(Settings::default());
        let confirmed = library
            .confirm(&automation.id, source, rules.to_confirm(source))
            .unwrap();
        let same = preview(&format!("{source}\n"), Some(&confirmed), &rules);
        assert_eq!(
            (same["needsConfirm"].clone(), same["error"].clone()),
            (json!(false), Value::Null)
        );
        assert_eq!(same["tools"][0]["state"], "ready");
        let edited = preview(&format!("{source}\nsay('好')"), Some(&confirmed), &rules);
        assert_eq!(edited["needsConfirm"], true, "改了程序要重新允许");
        assert_eq!(preview(source, None, &rules)["needsConfirm"], true);
        let bad = preview("tool(args.name)", None, &rules);
        assert!(bad["error"].as_str().unwrap().contains("直接写工具名"));
        assert_eq!(bad["tools"], json!([]));
        let page = preview("tool('music.state')", None, &rules);
        assert_eq!(page["tools"][0]["state"], "blocked");
        assert!(page["tools"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("页面"));
    }
}
