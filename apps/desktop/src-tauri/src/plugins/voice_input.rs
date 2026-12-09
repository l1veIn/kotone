//! 语音输入插件（ADR 070，走插件桥的内置插件，代码在 `plugins/voice-input/`）在外壳这边的那一点：启动时的升级（ADR 072）。
//!
//! 这些升级步骤只属于语音输入，但要在宿主启动、插件桥起来以前改玩家的设置和热键表：是 ADR 072 一次性升级的**长期例外**
//! （`crates/kotone-core/tests/no_game_ids.rs` 文件头写着），0.3 不再认 rc.17 时删。只属于语音输入的表（“变了什么”的那九条
//! 原文：识别记录复制了 / 没复制成、频道切换和文字处理的键、语音输入的方式……，和旧条目上能去掉的字段）第 4 步 9e-2 挪进了
//! `kotone_plugin_voice_input::upgrade`（`notes`、`STRIPPABLE`），和英雄联盟、CS2 那几个一样外壳只引用。
//!
//! 0.1 的文字处理（`postProcessing`）和识别记录（`history`）是本体的设置，读配置时原样挪进插件自己的设置
//! （`plugins.voice-input.settings`，`kotone_core::settings` 的 `RETIRED_VOICE_INPUT_IN_PLUGIN`）。这里照插件的
//! [`kotone_plugin_voice_input::upgrade::plan`] 换成插件的设置（文字处理恢复默认、识别记录记几条照旧），再把以前的识别记录
//! （`~/.kotone/history/`，或者玩家选的文件夹）复制一份到插件的数据目录——原来的不删（玩家的数据，ADR 072）。
//!
//! 说话键和另外四个键（第 4 步 2c，ADR 072 搬迁表“说话键（含方式）和频道切换、重发、文字处理的键”那一行）：插件带的自动化记成
//! 实例以后（`automation::bundled::refresh`，在给新实例绑默认键以前）照插件的 [`upgrade::hotkeys`] 搬（[`move_old_hotkeys`]）。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kotone_core::hotkey_bindings::Binding;
use kotone_core::settings::{Settings, SettingsRepository};
use kotone_plugin_voice_input::{records, upgrade, ID};
use kotone_script::library::AutomationLibrary;
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter, Manager};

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
pub(crate) fn upgrade(
    settings: &mut Settings,
    home: &Path,
) -> (bool, Vec<kotone_core::upgrade::notes::Said>) {
    let mut notes = Vec::new();
    let mut changed = false;
    let mut custom = None;
    if let Some(entry) = settings.plugins.get_mut(ID) {
        let plan = upgrade::plan(&mut entry.settings);
        changed = plan.changed;
        notes = crate::startup::upgrade::from_plugin_all(plan.notes);
        custom = plan.old_records;
    }
    let old = custom.clone().unwrap_or_else(|| old_records_dir(home));
    let new = records_dir(home);
    let done = match records::import_old(&old, &new) {
        Ok(records::OldRecords::Copied(count)) => {
            kotone_core::log::log(&format!(
                "升级（ADR 072）：以前的 {count} 条识别记录复制进了语音输入法插件（原来的 {} 没动）",
                old.display()
            ));
            if custom.is_some() {
                notes.push(crate::startup::upgrade::from_plugin(
                    upgrade::notes::records_copied(count, &old.display().to_string()),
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
            notes.push(crate::startup::upgrade::from_plugin(
                upgrade::notes::records_not_copied(&old.display().to_string(), &error.to_string()),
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

/// 搬键这一次的结果（[`move_old_hotkeys_in`]）。
#[derive(Debug, Default)]
pub(crate) struct Moved {
    /// 不要给它绑新装默认键的实例（`voice-input.talk`：旧的说话键搬过来了，或者以前就没绑）。搬成了的记在插件设置里
    /// （[`upgrade::NO_DEFAULT_MARK`]），以后每次都从那里读（几次刷新交错也不会补绑 CapsLock）；没搬成的不压（新装的 CapsLock
    /// 照绑，下次启动搬的时候当成没碰过的换掉）。
    pub no_default: Vec<String>,
    /// 给“0.2.0 变了什么”的几笔。
    pub notes: Vec<kotone_plugin::upgrade_note::Said>,
    /// 存上了：存好的设置（界面、热键登记跟着它）。
    pub saved: Option<Settings>,
    /// 这次搬过来键的附带自动化（`voice-input.<id>`，“语音输入”不算）：0.1 里这些键按了就生效，升级以后照旧（[`migrated_confirmations`]）。
    pub migrated: Vec<String>,
}

/// “刚被改过”时当场再试几次。
const ATTEMPTS: usize = 3;

/// 同一时间只搬一次（插件状态一变就重新交一遍自带的自动化，几次可能一起来）。
fn moving() -> &'static Mutex<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    &LOCK
}

/// 搬说话键和另外四个键（ADR 072 那一行；规矩在插件的 [`upgrade::hotkeys`]）。插件块登记的“附带自动化记成实例以后”的钩子
/// （`plugins::host::builtin::after_instances_in`，`startup::upgrade::instances` 在给新实例绑默认键以前调；启动时和升级链测试是同一份）：
/// 交回不要绑默认键的实例、记的几笔（写进日志和 `upgrade-notes.json`，同一句不重复记）、存好的设置。只做一次（搬完的旧条目、旧字段去掉）。
/// 搬过来键的附带自动化当成玩家确认过：要在插件页确认的工具写进权限表语音输入那一行（[`migrated_confirmations`]，只限 Kotone 自带、
/// 在 Kotone 进程里跑的这个插件）。
pub(crate) fn move_old_hotkeys(
    context: &crate::startup::upgrade::HookContext<'_>,
) -> crate::startup::upgrade::HookOutcome {
    let conflict = |before: &Settings, after: &Settings| {
        crate::foundation::hotkey_table_cmd::new_conflict(before, after, context.game_keys)
    };
    let mut moved = move_old_hotkeys_in(context.repo, context.library, &conflict, &|| {});
    if (context.in_process)(ID) && !moved.migrated.is_empty() {
        let rules = crate::automation::ToolRules::of(context.repo.snapshot())
            .for_plugin(ID, (context.table)());
        let grant = |tools: &[(String, Vec<String>)]| {
            kotone_core::permissions::store::set_plugin_automations_in(
                context.home,
                ID,
                |row| {
                    if !row.builtin {
                        return Err("不是 Kotone 自带的插件".into());
                    }
                    for (tool, side_effects) in tools {
                        row.tools.insert(tool.clone(), side_effects.clone());
                    }
                    Ok(())
                },
                context.games,
            )
            .map(|_| ())
        };
        confirm_migrated(&rules, context.library, &mut moved, &grant);
    }
    let notes = crate::startup::upgrade::from_plugin_all(moved.notes);
    kotone_core::upgrade::notes::remember_once(
        context.home,
        crate::startup::upgrade::STEP_INSTANCES,
        &notes,
    );
    crate::startup::upgrade::HookOutcome {
        plugin: "语音输入法",
        no_default: moved.no_default,
        notes,
        saved: moved.saved,
    }
}

/// 把要确认的工具（工具，副作用）写进权限表语音输入那一行（[`confirm_migrated`]）。
pub(crate) type Grant<'a> = dyn Fn(&[(String, Vec<String>)]) -> Result<(), String> + 'a;

/// 搬过来的附带键当成玩家确认过（[`migrated_confirmations`] 交给 `grant` 写进权限表那一行），记一笔写成了没有。**就绪了**（搬过来的
/// 附带自动化找得到、程序读得出、调的每个工具照现在的规矩都能调，要在插件页确认的那几个也已经写成功）才把那几笔里“第一次按之前要去
/// 确认一次”的后半句去掉；有关着的、禁止的、要在「自动化」页允许的，或者读不出来的，不替玩家确认、那几笔照原样（第 4 步 10c 审查）。
pub(crate) fn confirm_migrated(
    rules: &crate::automation::ToolRules,
    library: &AutomationLibrary,
    moved: &mut Moved,
    grant: &Grant<'_>,
) {
    // 有调不了的（关着、禁止、要在「自动化」页允许、读不出来）：不替玩家确认，那几笔照原样（“按了就生效”说不上）
    if !migrated_callable(rules, library, &moved.migrated) {
        return;
    }
    let tools = migrated_confirmations(rules, library, &moved.migrated);
    if !tools.is_empty() {
        match grant(&tools) {
            Ok(()) => moved.notes.push(kotone_plugin::upgrade_note::Said::new(
                upgrade::notes::KEYS_CONFIRMED_KIND,
                upgrade::notes::KEYS_CONFIRMED,
            )),
            Err(why) => {
                moved.notes.push(upgrade::notes::keys_need_confirming(&why));
                return;
            }
        }
    }
    drop_confirm_first(&mut moved.notes);
}

/// 搬过来键的附带自动化（`ids`）都找得到、程序读得出，调的每个工具照现在的规矩（`rules`）都能调，或者只差在插件页确认
/// （[`migrated_confirmations`] 会替玩家写上）。
fn migrated_callable(
    rules: &crate::automation::ToolRules,
    library: &AutomationLibrary,
    ids: &[String],
) -> bool {
    use crate::automation::ToolState;
    ids.iter().all(|id| {
        let Some(automation) = library.get(id) else {
            return false;
        };
        let Ok(tools) = kotone_script::library::tools_called(automation.action.source()) else {
            return false;
        };
        tools.iter().all(|tool| {
            matches!(
                rules.state(tool, Some(&automation.confirmed)),
                ToolState::Ready | ToolState::PluginConfirm(_)
            )
        })
    })
}

/// 搬过来的附带键已经按了就生效时，记的那几笔去掉“第一次按之前要去确认一次”那半句（[`upgrade::notes::CONFIRM_FIRST`]；插件里的原文
/// 不改，只改升级这一路记下的说法，第 4 步 10c）。
fn drop_confirm_first(notes: &mut [kotone_plugin::upgrade_note::Said]) {
    for note in notes {
        if let Some(kept) = note.what.strip_suffix(upgrade::notes::CONFIRM_FIRST) {
            note.what = kept.to_string();
        }
    }
}

/// 升级搬过来键的附带自动化（`ids`）里，照现在的规矩（`rules`，按语音输入那一行判）还要在插件页确认的工具和它们的副作用：
/// 写进权限表那一行就当玩家确认过（和插件页点“确认”写的一样）。
pub(crate) fn migrated_confirmations(
    rules: &crate::automation::ToolRules,
    library: &AutomationLibrary,
    ids: &[String],
) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for id in ids {
        let Some(automation) = library.get(id) else {
            continue;
        };
        let Ok(tools) = kotone_script::library::tools_called(automation.action.source()) else {
            continue;
        };
        for tool in tools {
            let confirm = matches!(
                rules.state(&tool, Some(&automation.confirmed)),
                crate::automation::ToolState::PluginConfirm(_)
            );
            if confirm && !out.iter().any(|(t, _)| *t == tool) {
                let side_effects = rules
                    .catalog_entry(&tool)
                    .map(|e| e.side_effects.iter().map(|s| s.to_string()).collect())
                    .unwrap_or_default();
                out.push((tool, side_effects));
            }
        }
    }
    out
}

/// 热键表直接在设置事务里换了（不走补丁那条路：要去掉插件设置里的旧字段）：照存好的重新登记一遍（和“听”就绪变了时一样，拿着
/// “听”的配置锁）。自己加的（运行自动化）随应用登记的那部分由 `automation::bundled::refresh` 最后的 `hotkeys_follow` 跟上。
/// `plugin`：搬的是哪个插件的键（只写进日志；英雄联盟的一键喊话也用它，`plugins::lol::move_shout_hotkeys`）。
pub(crate) fn register_again(app: &AppHandle, state: &crate::SharedState, plugin: &str) {
    let (Some(hearing), Some(hotkeys)) = (
        app.try_state::<crate::foundation::hearing::HearingManager>(),
        app.try_state::<crate::foundation::hotkey::HotkeyManager>(),
    ) else {
        return;
    };
    let _configuration = hearing.configuration_guard();
    let settings = state.settings.read().unwrap().clone();
    if let Err(e) = hotkeys.register_with_settings(app, &settings) {
        kotone_core::log::log(&format!(
            "升级（ADR 072）：搬完{plugin}的键，重新登记热键失败：{e}"
        ));
    }
    let _ = app.emit(
        "kotone://input-config",
        json!({ "assistantHotkey": settings.call_hotkey() }),
    );
}

/// 插件设置里记着的“升级定过、不绑新装默认键”的实例（[`upgrade::NO_DEFAULT_MARK`]）。
fn marked(settings: &Settings) -> Vec<String> {
    settings
        .plugins
        .get(ID)
        .and_then(|entry| entry.settings.get(upgrade::NO_DEFAULT_MARK))
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// 一次存的结果。
enum Saving {
    Saved(Box<Settings>, Vec<kotone_plugin::upgrade_note::Said>),
    /// 读完以后热键表或语音输入的设置被别处改过：再读一遍再来。
    Changed,
    /// 过不了自己加的热键的规矩（[`kotone_core::hotkey_bindings::HotkeysConfig::validate_custom`]）。
    Invalid(String),
    Failed(String),
}

/// [`move_old_hotkeys`] 的本体（不要 `AppHandle`，测试直接调）：照插件的计划改“语音输入”的 `mode` 参数（玩家在新版里改过的不改），
/// 再在一次设置事务里换热键表、去掉旧字段、记下不绑默认键的实例。新写的键逐条查冲突（`conflict(之前, 之后)`，和设置页保存同一个
/// 查法），冲突的不绑、记一笔。存不上时：刚被改过的当场再读再试（最多 [`ATTEMPTS`] 次）；过不了热键规矩的去掉带过来的名字、id
/// 再试一次；还不行就这次不搬、记一笔，不压新装的默认键。`between`：读完、存之前调一下（只给测试在中间改设置）。
pub(crate) fn move_old_hotkeys_in(
    repo: &SettingsRepository,
    library: &AutomationLibrary,
    conflict: &dyn Fn(&Settings, &Settings) -> Option<String>,
    between: &dyn Fn(),
) -> Moved {
    let _one = moving().lock().unwrap_or_else(|p| p.into_inner());
    let mut strip = false;
    let mut why = String::new();
    for _ in 0..ATTEMPTS + 1 {
        let before = repo.snapshot();
        let mut no_default = marked(&before);
        let stored = before
            .plugins
            .get(ID)
            .map(|entry| entry.settings.clone())
            .unwrap_or_default();
        let bindings: Vec<Value> = before
            .hotkeys
            .bindings
            .iter()
            .map(|b| b.0.clone())
            .collect();
        let has = |automation: &str| library.get(&format!("{ID}.{automation}")).is_some();
        let Some(mut plan) = upgrade::hotkeys(&stored, &bindings, &has) else {
            return Moved {
                no_default,
                ..Moved::default()
            };
        };
        let mut notes = plan.notes.clone();
        if strip {
            for at in &plan.added {
                if let Some(object) = plan.bindings[*at].as_object_mut() {
                    for field in upgrade::STRIPPABLE {
                        if let Some(old) = object.remove(*field) {
                            notes.push(upgrade::notes::field_dropped(
                                object.get("key").and_then(Value::as_str).unwrap_or(""),
                                field,
                                &old,
                            ));
                        }
                    }
                }
            }
        }
        set_talk_mode(library, plan.talk_mode, &mut notes);
        between();
        match save(repo, &before, &plan, conflict) {
            Saving::Saved(saved, refused) => {
                notes.extend(refused);
                for id in &plan.no_default {
                    if !no_default.contains(id) {
                        no_default.push(id.clone());
                    }
                }
                let migrated = plan
                    .added
                    .iter()
                    .filter_map(|at| plan.bindings[*at].get("automation")?.as_str())
                    .filter(|id| *id != format!("{ID}.{}", upgrade::TALK))
                    .filter(|id| {
                        saved
                            .hotkeys
                            .bindings
                            .iter()
                            .any(|b| b.0.get("automation").and_then(Value::as_str) == Some(id))
                    })
                    .map(str::to_string)
                    .fold(Vec::new(), |mut all, id| {
                        if !all.contains(&id) {
                            all.push(id);
                        }
                        all
                    });
                return Moved {
                    no_default,
                    notes,
                    saved: Some(*saved),
                    migrated,
                };
            }
            Saving::Changed => why = upgrade::notes::CHANGED_ELSEWHERE.into(),
            Saving::Invalid(error) if !strip => {
                strip = true;
                why = error;
            }
            Saving::Invalid(error) | Saving::Failed(error) => {
                why = error;
                break;
            }
        }
    }
    kotone_core::log::log(&format!(
        "升级（ADR 072）：语音输入法的键没搬成，下次启动再搬：{why}"
    ));
    Moved {
        // 没搬成：不压新装的 CapsLock（下次搬的时候它算没碰过的，换成旧的说话键）
        no_default: marked(&repo.snapshot()),
        notes: vec![upgrade::notes::not_moved(&why)],
        ..Moved::default()
    }
}

/// 方式写进“语音输入”的参数：先写它（设置这一步存不上时下次再来，参数已经是这个值，不会当成玩家改过的）。玩家在新版里改过的不改。
fn set_talk_mode(
    library: &AutomationLibrary,
    mode: Option<&str>,
    notes: &mut Vec<kotone_plugin::upgrade_note::Said>,
) {
    let Some(mode) = mode else {
        return;
    };
    let id = format!("{ID}.{}", upgrade::TALK);
    let Some(view) = library.get(&id).and_then(|a| a.instance) else {
        return;
    };
    let now = view.values.get("mode").and_then(Value::as_str);
    if now == Some(mode) {
        return;
    }
    if view.changed.iter().any(|c| c == "mode") {
        notes.push(upgrade::notes::mode_kept(now.unwrap_or(""), mode));
        return;
    }
    let mut params = Map::new();
    params.insert("mode".into(), json!(mode));
    if let Err(why) = library.set_instance(&id, None, Some(&params)) {
        notes.push(upgrade::notes::mode_not_written(mode, &why.to_string()));
    }
}

/// 照计划在一次设置事务里换热键表、去掉旧字段、记下不绑默认键的实例（[`move_old_hotkeys_in`]）。
fn save(
    repo: &SettingsRepository,
    before: &Settings,
    plan: &upgrade::HotkeyPlan,
    conflict: &dyn Fn(&Settings, &Settings) -> Option<String>,
) -> Saving {
    let name_of = |binding: &Value| {
        let target = binding
            .get("automation")
            .and_then(Value::as_str)
            .and_then(|a| a.strip_prefix(ID))
            .and_then(|a| a.strip_prefix('.'))
            .unwrap_or("");
        upgrade::OLD_COMMANDS
            .iter()
            .find(|(_, t, ..)| *t == target)
            .map_or(target, |(_, _, _, name)| *name)
            .to_string()
    };
    let mut refused = Vec::new();
    let mut changed = false;
    let mut invalid = None;
    let saved = repo.update(|next| {
        let now_stored = next.plugins.get(ID).map(|e| &e.settings);
        if next.hotkeys != before.hotkeys
            || now_stored != before.plugins.get(ID).map(|e| &e.settings)
        {
            changed = true;
            return Err("刚被改过".into());
        }
        let previous = next.clone();
        // 先放不是这次新写的，再一条一条加新写的：和之前比多了冲突的不要
        let mut accepted = vec![true; plan.bindings.len()];
        let table = |accepted: &[bool]| -> Vec<Binding> {
            plan.bindings
                .iter()
                .zip(accepted)
                .filter(|(_, ok)| **ok)
                .map(|(b, _)| Binding(b.clone()))
                .collect()
        };
        for at in &plan.added {
            accepted[*at] = false;
        }
        for at in &plan.added {
            accepted[*at] = true;
            let mut candidate = previous.clone();
            candidate.hotkeys.bindings = table(&accepted);
            if let Some(why) = conflict(&previous, &candidate) {
                accepted[*at] = false;
                let binding = &plan.bindings[*at];
                refused.push(upgrade::notes::key_refused(
                    &name_of(binding),
                    binding.get("key").and_then(Value::as_str).unwrap_or(""),
                    &why,
                ));
            }
        }
        // 新写的补上 id（自己加的条目都有 id，热键页照它改）；旧条目上带过来的照留
        let mut hotkeys = next.hotkeys.clone();
        hotkeys.bindings = table(&accepted);
        let mut position = 0;
        for (at, binding) in plan.bindings.iter().enumerate() {
            if !accepted[at] {
                continue;
            }
            if plan.added.contains(&at) && binding.get("id").is_none() {
                let id = kotone_core::hotkey_custom::new_id(&hotkeys);
                if let Some(object) = hotkeys.bindings[position].0.as_object_mut() {
                    object.insert("id".into(), json!(id));
                }
            }
            position += 1;
        }
        next.hotkeys.bindings = hotkeys.bindings;
        next.sync_hotkey_mirrors();
        // 和设置页保存同一道检查（自己加的热键的规矩）
        if let Err(error) = next.hotkeys.validate_custom() {
            invalid = Some(error.clone());
            return Err(error);
        }
        // 0.1.x / rc.17 老用户原本绑过语音输入热键：升级后保留语音输入插件开启（新装用户仍默认关闭，由引导按需开启）
        if !plan.added.is_empty() {
            next.plugins
                .entry(ID.into())
                .or_default()
                .enabled
                .get_or_insert(true);
        }
        if let Some(entry) = next.plugins.get_mut(ID) {
            for field in &plan.drop_fields {
                entry.settings.remove(field);
            }
            // 不绑新装默认键的记下来（以后每次刷新都从这里读）
            let mut mark = marked(&previous);
            for id in &plan.no_default {
                if !mark.contains(id) {
                    mark.push(id.clone());
                }
            }
            if !mark.is_empty() {
                entry
                    .settings
                    .insert(upgrade::NO_DEFAULT_MARK.into(), json!(mark));
            }
        }
        Ok(())
    });
    match saved {
        Ok(saved) => Saving::Saved(Box::new(saved), refused),
        Err(_) if changed => Saving::Changed,
        Err(_) if invalid.is_some() => Saving::Invalid(invalid.unwrap_or_default()),
        Err(error) => Saving::Failed(error),
    }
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

    /// 第 4 步 9e-2：升级时“变了什么”的那九笔和搬键时能去掉的字段从外壳挪进了插件 crate（`upgrade::notes`、
    /// `upgrade::STRIPPABLE`），原文锁住（照 `plugins/old_data.rs` 的 `upgrade_notes_keep_their_wording`）。期望值是 9e-2 以前
    /// （12cc5a93）外壳里那几处原文照同样的样本拼起来的 FNV-1a 64；以后改了字这里就挂，改字要先想清楚已经发出去的 rc 认不认。
    #[test]
    fn upgrade_notes_keep_their_wording() {
        use upgrade::notes;
        let lines: [String; 12] = [
            notes::records_copied(3, "D:\\旧").into(),
            notes::records_not_copied("D:\\旧", "拒绝访问").into(),
            notes::KEYS_CONFIRMED.to_string(),
            notes::keys_need_confirming("不是 Kotone 自带的插件").into(),
            notes::field_dropped("F2", "label", &json!("太长的名字")).into(),
            notes::field_dropped("F2", "id", &json!(7)).into(),
            notes::mode_kept("一直听", "按住说话").into(),
            notes::mode_not_written("录音笔", "没有这条").into(),
            notes::key_refused("切换频道", "Shift+CapsLock", "和呼叫键冲突").into(),
            notes::not_moved(notes::CHANGED_ELSEWHERE).into(),
            notes::CHANGED_ELSEWHERE.to_string(),
            upgrade::STRIPPABLE.join(","),
        ];
        let fnv = lines
            .join("\n")
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
            });
        // Phase 1：语音输入法显示名统一为“语音输入法”（原为“语音输入”），重锁 FNV-1a 64
        assert_eq!(fnv, 0x1a0b_5057_0a3a_dc39, "升级提示的原文变了");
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
