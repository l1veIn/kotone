//! 启动时的自动化库升级迁移：退役旧内置自动化、改写旧事件名、扫描过时设置键与生成升级说明。

use kotone_core::upgrade::notes::Said;
use kotone_script::library::AutomationLibrary;
use tauri::{AppHandle, Manager};

use super::library;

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
/// [`kotone_script::library::event_args`]），所以先说加哪几个参数，再说程序开头加的那一句（8b-1 审查）。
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

/// 触发里有不会再发生的事件的自动化各记一笔（[`upgrade_library`]）：游戏中心的、同传的分开说为什么、现在用什么。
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
