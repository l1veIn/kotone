//! 英雄联盟插件（ADR 068，代码在 `plugins/lol/`，第 4 步 8d-2b 搬上插件桥）在外壳这边的那一点：启动时的升级（ADR 072）。
//!
//! 这些升级步骤只属于英雄联盟，但要在宿主启动、插件桥起来以前改玩家的设置和热键表，插件自己做不了：是 ADR 072 一次性升级的
//! **长期例外**（`crates/kotone-core/tests/no_game_ids.rs` 文件头写着），0.3 不再认 rc.17 时删。第 4 步 9e-1 起插件特有的数据
//! （“变了什么”的原文、旧推送 / 旧命令 / 旧方法的 id、`SHOUTS_CHECKED`）由插件的 `kotone_plugin_lol::upgrade` 导出，这里只引用；
//! 步骤本身（[`move_shout_hotkeys_in`]、`moved_but_stopped`、`drop_retired_chat_method`、`carry_data_once`……）这一期不挪。
//!
//! - 第 4 步 8b-1：对局中的六个推送开关 `plugins.lol.pushes.*`（关键等级、出成装了、技能转好了、资源快刷了、对面阵亡、你阵亡时）
//!   推送删了，成了自带的自动化（默认开）。玩家关过的在“变了什么”里记一笔（插件的 `upgrade::PUSH_OFF_NOTES`），开关本身不搬（和 CS2、原神
//!   一样：自动化的实例这时还没记下来）。
//! - 第 4 步 8b-2：剩下的五个（开局战绩、这局总结、今天的状态、选英雄、海克斯三选一）也成了自带的自动化（默认开），关过的同样记一笔；
//!   推送开关 `plugins.lol.pushes` 整个去掉（英雄联盟一条推送都没有了，认不得的也不留）。关过“海克斯三选一”的，插件设置
//!   `watchAugments`（三选一时看不看画面，默认开）搬成关：以前关掉推送就不截屏识别，升级后照旧不截屏（待玩家定：要不要改成只记一笔、
//!   照默认开）。
//! - 第 4 步 8b-3：四条一键喊话（以前清单 `[[commands]]` 的热键预设 `lol.shout-*`）成了自带的自动化，实例 id 和以前命令的完整名
//!   一样（热键触发）。绑在旧命令上的键改绑到同名的实例（[`move_shout_hotkeys`]，ADR 072 搬迁表“英雄联盟一键喊话的键”那一行），
//!   键、`when` 照搬，只做一次（旧条目换掉了，再启动没有可搬的），每个键记一笔；搬过来以后按不了的两种（英雄联盟不允许自动化输入、
//!   `automation.run` 设成每次问 / 禁止）各记一笔。没绑过键的热键表不动（实例默认开，玩家要用时在「设置 → 热键」加一个“运行
//!   自动化”）。以前把 `lol.shout` 设成每次问 / 禁止的，四条实例都先关着（第一次看到它们时看一次，记在插件设置的
//!   [`SHOUTS_CHECKED`]）：开着的话她用 `automation.run` 也能直接发（8b-3 审查）。
//! - 第 4 步 8d-2b：搬上插件桥（[`upgrade_to_bridge`]）。宿主只从清单第 1 版起迁（第 0 版是“没存过”，和旧插件表存的分不开），
//!   所以旧插件表存的设置（第 0 版，camelCase）由这里照插件的 `upgrade::upgrade` 换成第 1 版（“三选一时看画面” → 清单的
//!   `watch_augments`；数据来源、不用下载识别模型、操作客户端的偏好写进插件数据目录的 `prefs.json` / `control.json`），写不成的
//!   什么都不改、下次启动再迁；[`SHOUTS_CHECKED`] 留在原处。旧数据目录（`<KOTONE_HOME>/plugins/lol`）里的卡片快照、统计缓存、
//!   技能缓存、图片缓存在插件桥的数据目录（它里面的 `data/`）还没有时复制一次（只复制、不删旧的）。
//! - 第 4 步 9e-1：只属于英雄联盟的数据（以前的推送 id 和关过时记的那几笔、三选一那一条、四条喊话的旧命令 id、选人阶段发聊天的
//!   旧方法 id、搬喊话键时记的那几笔的说法）是插件 crate 给的（`kotone_plugin_lol::upgrade`），外壳照通用的搬法
//!   （[`super::old_data`]）和这里的步骤搬。

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kotone_core::hotkey_bindings::Binding;
use kotone_core::settings::{Settings, SettingsRepository};
use kotone_plugin_lol::upgrade::{self, shout_notes};
use kotone_plugin_lol::ID;
use kotone_script::library::AutomationLibrary;
use serde_json::json;

/// 启动时的升级（`kotone_core::upgrade::upgrade_on_start` 的那一段）：设置改了没有、给玩家的“变了什么”。
pub(crate) fn upgrade(settings: &mut Settings) -> (bool, Vec<kotone_core::upgrade::notes::Said>) {
    let Some(entry) = settings.plugins.get_mut(ID) else {
        return (false, Vec::new());
    };
    let pushes = super::old_data::drop_old_pushes(&mut entry.pushes, upgrade::PUSH_OFF_NOTES);
    let mut changed = pushes.changed;
    // 8b-2：以前关掉三选一的推送就不截屏识别，照旧不截屏（待玩家定）
    if pushes.off.contains(&upgrade::WATCH_AUGMENTS_PUSH)
        && !entry.settings.contains_key(upgrade::OLD_WATCH_AUGMENTS)
    {
        entry
            .settings
            .insert(upgrade::OLD_WATCH_AUGMENTS.into(), false.into());
    }
    // 8b-2：英雄联盟一条推送都没有了，开关整个去掉（认不得的 id 也不留）
    if !entry.pushes.is_empty() {
        entry.pushes.clear();
        changed = true;
    }
    (changed, pushes.notes)
}

/// 插件的数据目录（插件桥给插件的，`HostConfig::home`；在旧插件表时的数据目录 `<KOTONE_HOME>/plugins/lol` 里面）。
pub(crate) fn data_dir(home: &Path) -> PathBuf {
    super::old_data::data_dir(home, ID)
}

/// 搬上插件桥的那一段升级（见模块说明，第 4 步 8d-2b）：设置改了没有、给玩家的“变了什么”（存过操作客户端的偏好时记一笔“照旧”，
/// `kotone_plugin_lol::upgrade::CONTROL_KEPT_NOTE`；关过三选一的 8b-2 已经记过）。版本已经不是 0 的、没有英雄联盟那一项的不动设置。
pub(crate) fn upgrade_to_bridge(
    settings: &mut Settings,
    home: &Path,
) -> (bool, Vec<kotone_core::upgrade::notes::Said>) {
    carry_data_once(home);
    let dropped = drop_retired_chat_method(&mut settings.game_methods);
    let Some(entry) = settings.plugins.get_mut(ID) else {
        return (dropped, Vec::new());
    };
    match upgrade::upgrade(
        &data_dir(home),
        &mut entry.settings_version,
        &mut entry.settings,
    ) {
        Ok(plan) => (
            plan.changed || dropped,
            crate::startup::upgrade::from_plugin_all(plan.notes),
        ),
        Err(error) => {
            kotone_core::log::log(&format!(
                "升级（ADR 072）：英雄联盟的设置这次没迁成，下次启动再迁：{error}"
            ));
            (dropped, Vec::new())
        }
    }
}

/// 清理已退役的选人阶段客户端发聊天方法 id（`lol/client` 与 `lol/chat_client`）：
/// 玩家以前在 `gameMethods` 里给某个游戏的 `game_chat.send` 选过这两项的，直接移除（空表一并清掉）。
/// 只认发聊天这个入口，再跑一次什么都不改。
fn drop_retired_chat_method(choices: &mut kotone_core::output::method::MethodChoices) -> bool {
    let retired = [
        format!("{ID}/{}", upgrade::OLD_CHAT_METHOD),
        format!("{ID}/{}", upgrade::CHAT_METHOD),
    ];
    let mut changed = false;
    choices.retain(|_, entries| {
        if entries
            .get(kotone_core::output::method::GAME_CHAT_SEND)
            .is_some_and(|id| retired.iter().any(|r| r == id))
        {
            entries.remove(kotone_core::output::method::GAME_CHAT_SEND);
            changed = true;
        }
        !entries.is_empty()
    });
    changed
}

/// 旧数据目录里的缓存复制到插件桥的数据目录：只在那里还没有时做一次（插件桥上的插件跑过就有了）。
fn carry_data_once(home: &Path) {
    let new = data_dir(home);
    let old = super::old_data::old_dir(home, ID);
    if new.exists() || !old.is_dir() {
        return;
    }
    match upgrade::carry_data(&old, &new) {
        Ok(0) => {}
        Ok(n) => kotone_core::log::log(&format!(
            "升级（ADR 072）：英雄联盟以前的缓存带过去了 {n} 个文件"
        )),
        Err(error) => kotone_core::log::log(&format!(
            "升级（ADR 072）：英雄联盟以前的缓存有的没带过去（删了也能再生成）：{error}"
        )),
    }
}

/// 以前的四条命令的完整名 = 四条实例的 id（`<插件 id>.<命令 id>`）。
pub(crate) fn shouts() -> Vec<String> {
    upgrade::OLD_SHOUT_COMMANDS
        .iter()
        .map(|id| format!("{ID}.{id}"))
        .collect()
}

/// 以前调一键喊话的工具（它的权限设成每次问 / 禁止时，以前绑的喊话键按不了）。
const OLD_SHOUT_TOOL: &str = kotone_plugin_lol::tools::TOOL_SHOUT;

/// 插件设置里记着“一键喊话的权限看过了”（[`move_shout_hotkeys_in`] 第一次看到四条实例都在时看一次 [`shout_was_refused`]，
/// 记下以后不再看：玩家之后在新版里改权限、开关这四条都不会被这里改回去）。和语音输入的 `upgrade_no_default_key` 一样是升级用的
/// 记号，不给界面；键名插件 crate 给（插件的设置升级不动它）。
pub(crate) use upgrade::SHOUTS_CHECKED;

/// 运行自动化的工具：她那一行里它设成每次问 / 禁止时，绑在自动化上的键按不了（热键上没法问，`hotkey_bind::state`）。
const RUN_AUTOMATION: &str = "automation.run";

/// 搬一键喊话的键这一次的结果（[`move_shout_hotkeys_in`]）。
#[derive(Debug, Default)]
pub(crate) struct MovedShouts {
    /// 给“0.2.0 变了什么”的几笔。
    pub notes: Vec<kotone_plugin::upgrade_note::Said>,
    /// 存上了：存好的设置（界面、热键登记跟着它）。
    pub saved: Option<Settings>,
    /// 搬过来的键：（实例 id，键）（测试看）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub moved: Vec<(String, String)>,
    /// 这一次关掉的实例（以前 `lol.shout` 设成每次问 / 禁止的，四条都关；测试看）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub turned_off: Vec<String>,
}

/// 同一时间只搬一次（插件状态一变就重新交一遍自带的自动化，几次可能一起来）。
fn moving() -> &'static Mutex<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    &LOCK
}

/// 旧命令那一条（`{key, command: "lol.shout-…", when?}`）→ 运行同名实例、按一下（`{key, automation, press: "tap", when?, id}`）。
/// 键、什么时候管用（`when`）照搬；玩家起过的名字（`label`）有就带上。
fn retarget(old: &Binding, instance: &str, id: &str) -> Binding {
    let mut fresh = json!({"key": old.key(), "automation": instance, "press": "tap"});
    for field in ["when", "label"] {
        if let Some(value) = old.0.get(field).filter(|v| v.as_str() != Some("")) {
            fresh[field] = value.clone();
        }
    }
    fresh["id"] = json!(id);
    Binding(fresh)
}

/// 玩家在权限里把 `lol.shout` 设成了每次问 / 禁止：以前绑的喊话键按不了（热键上没法问，ADR 063），她也喊不了。
///
/// 读的是**这一刻**设置里的规则：ADR 072 的升级入口要是在这之前把权限恢复默认，这里就看不到了——搬键（插件块的“实例记下以后”
/// 的钩子）得在恢复默认以前，或者改成读升级前的备份（交接给 8d / 072）。
pub(crate) fn shout_was_refused(settings: &Settings) -> bool {
    matches!(
        settings.agent.permissions.rules.get(OLD_SHOUT_TOOL),
        Some(kotone_core::agent::Rule::Ask | kotone_core::agent::Rule::Deny)
    )
}

/// 一键喊话的权限看过了没有（[`SHOUTS_CHECKED`]）。
fn shouts_checked(settings: &Settings) -> bool {
    settings
        .plugins
        .get(ID)
        .and_then(|entry| entry.settings.get(SHOUTS_CHECKED))
        .and_then(serde_json::Value::as_bool)
        == Some(true)
}

/// 搬过来的键以前能按、现在按不了的两种（以前的预设走 `lol.shout`，不看这两样）：给“变了什么”各记一笔，写去哪改。
fn moved_but_stopped(
    settings: &Settings,
    table: &kotone_core::permissions::Table,
) -> Vec<kotone_plugin::upgrade_note::Said> {
    let mut notes = Vec::new();
    // 英雄联盟“允许自动化输入”关着：`chat()` 要往游戏里按键，按了会被拒（游戏 id 和插件 id 一样）
    if table
        .games
        .get(ID)
        .is_some_and(|game| !game.automation_input)
    {
        notes.push(kotone_plugin::upgrade_note::Said::new(
            shout_notes::NO_AUTOMATION_INPUT_KIND,
            shout_notes::NO_AUTOMATION_INPUT,
        ));
    }
    // 她那一行里“运行自动化”设成每次问 / 禁止：绑在自动化上的键按不了
    let run = match settings.agent.permissions.rules.get(RUN_AUTOMATION) {
        Some(kotone_core::agent::Rule::Ask) => Some("每次问"),
        Some(kotone_core::agent::Rule::Deny) => Some("禁止"),
        _ => None,
    };
    if let Some(rule) = run {
        notes.push(shout_notes::run_refused(RUN_AUTOMATION, rule));
    }
    notes
}

/// 0.2.3 把事件处理程序也列在了手动触发列表中。仅换手动引用，不碰自动化库、
/// 数据开关或用户填写的名称、参数、按法。子轮盘的叶子和根动作是两种类型。
fn retarget_augment_inputs(settings: &mut Settings, from: &str, to: &str) -> bool {
    use kotone_core::hotkey_custom::{Action, AUTOMATION_FIELD};
    use kotone_core::radial::{RadialAction, RadialLeafAction};

    let mut changed = false;
    for binding in &mut settings.hotkeys.bindings {
        if matches!(binding.action(), Some(Action::Automation { id, .. }) if id == from) {
            binding.0[AUTOMATION_FIELD] = json!(to);
            changed = true;
        }
    }
    let menu = &mut settings.radial_menu;
    let mut replace = |id: &mut String| {
        if id.trim() == from {
            to.clone_into(id);
            changed = true;
        }
    };
    for set in std::iter::once(&mut menu.default_set).chain(menu.game_sets.values_mut()) {
        for slot in &mut set.slots {
            match &mut slot.action {
                RadialAction::Automation { id, .. } => replace(id),
                RadialAction::Submenu { slots, .. } => {
                    for sub in slots {
                        if let RadialLeafAction::Automation { id, .. } = &mut sub.action {
                            replace(id);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    changed
}

/// [`move_shout_hotkeys`] 的本体（不要 `AppHandle`，测试直接调；`table` 是这一刻的权限表）：
/// - 热键表里绑在旧命令 `lol.shout-*` 上的键，在一次设置事务里原地换成运行同名实例（[`retarget`]，补上 `id`）；键是空的旧条目
///   直接去掉。这一次还没有那条实例的（插件带的自动化没读进来）原样留着，下次再搬。换完过一遍自己加的热键的规矩（和设置页保存
///   同一道），过不了就这次不搬、记一笔。键不变，不另查冲突（以前就是这个键；撞了的热键页照样标红）。搬过来的键以前能按、现在
///   按不了的（[`moved_but_stopped`]）各记一笔。
/// - 四条实例都在时看一次（[`SHOUTS_CHECKED`]，和搬键同一次存）：以前 `lol.shout` 设成每次问 / 禁止的（[`shout_was_refused`]），
///   **四条都关掉**（不管绑没绑键）、记一笔——开着的话按键、她和外部 Agent 的 `automation.run` 都直接发，不再经过那条权限
///   （插件自带的自动化调本插件的工具照插件那一行，ADR 067）。
pub(crate) fn move_shout_hotkeys_in(
    repo: &SettingsRepository,
    library: &AutomationLibrary,
    table: &kotone_core::permissions::Table,
) -> MovedShouts {
    let _one = moving().lock().unwrap_or_else(|p| p.into_inner());
    let shouts = shouts();
    let ready = |binding: &Binding| -> Option<String> {
        let command = binding.command_name()?;
        (shouts.iter().any(|s| s == command)
            && library.get(command).is_some_and(|a| a.instance.is_some()))
        .then(|| command.to_string())
    };
    let mut before = repo.snapshot();
    let (old, new) = upgrade::MANUAL_AUGMENT_MOVE;
    let old = format!("{ID}.{old}");
    let new = format!("{ID}.{new}");
    // 两条都还在、确实是这个插件带的才搬。目标关闭时也保留其关闭状态，不自动开启。
    let move_augment = [&old, &new].iter().all(|id| {
        library
            .get(id)
            .and_then(|a| a.instance)
            .is_some_and(|i| i.plugin == ID)
    }) && retarget_augment_inputs(&mut before, &old, &new);
    let all_there = shouts
        .iter()
        .all(|s| library.get(s).is_some_and(|a| a.instance.is_some()));
    let check = all_there && !shouts_checked(&before);
    if !check && !move_augment && !before.hotkeys.bindings.iter().any(|b| ready(b).is_some()) {
        return MovedShouts::default();
    }
    let mut moved: Vec<(String, String)> = Vec::new();
    let mut refused = false;
    let mut invalid = None;
    let saved = repo.update(|next| {
        moved.clear();
        if move_augment {
            retarget_augment_inputs(next, &old, &new);
        }
        // 看这一次存进去的那一份（读的那一刻以后又改过的照新的）
        refused = check && !shouts_checked(next) && shout_was_refused(next);
        let mut kept = Vec::new();
        for binding in std::mem::take(&mut next.hotkeys.bindings) {
            match ready(&binding) {
                Some(_) if binding.key().trim().is_empty() => {}
                Some(instance) => {
                    let key = binding.key().to_string();
                    kept.push(binding);
                    moved.push((instance, key));
                }
                None => kept.push(binding),
            }
        }
        next.hotkeys.bindings = kept;
        // 原地换（补 id 要看已经有的 id，一条一条换）
        for at in 0..next.hotkeys.bindings.len() {
            let Some(instance) = ready(&next.hotkeys.bindings[at]) else {
                continue;
            };
            let id = kotone_core::hotkey_custom::new_id(&next.hotkeys);
            next.hotkeys.bindings[at] = retarget(&next.hotkeys.bindings[at], &instance, &id);
        }
        next.sync_hotkey_mirrors();
        if let Err(error) = next.hotkeys.validate_custom() {
            invalid = Some(error.clone());
            return Err(error);
        }
        if check {
            // 第一次建英雄联盟这一项（0.1.13 的配置里没有）时写上插件现在的设置版本：不然下次启动“搬上插件桥”那一步当它是旧插件表存的
            // 第 0 版，再迁一次、补写版本（第 4 步 10b 修的，链测试锁着）
            next.plugins
                .entry(ID.into())
                .or_insert_with(|| kotone_core::settings::PluginConfig {
                    settings_version: upgrade::SETTINGS_VERSION,
                    ..Default::default()
                })
                .settings
                .insert(SHOUTS_CHECKED.into(), json!(true));
        }
        Ok(())
    });
    let name = |id: &str| {
        library
            .get(id)
            .map(|a| a.name)
            .unwrap_or_else(|| id.to_string())
    };
    match saved {
        Ok(saved) => {
            let mut notes: Vec<kotone_plugin::upgrade_note::Said> = moved
                .iter()
                .map(|(id, key)| shout_notes::moved(&name(id), key))
                .collect();
            if !moved.is_empty() && !refused {
                notes.extend(moved_but_stopped(&saved, table));
            }
            let mut turned_off = Vec::new();
            if refused {
                for id in &shouts {
                    match library.set_instance(id, Some(false), None) {
                        Ok(_) => turned_off.push(id.clone()),
                        Err(why) => kotone_core::log::log(&format!(
                            "升级（ADR 072）：英雄联盟的“{}”没关上：{why}",
                            name(id)
                        )),
                    }
                }
                if !turned_off.is_empty() {
                    let names: Vec<String> = turned_off
                        .iter()
                        .map(|id| format!("“{}”", name(id)))
                        .collect();
                    notes.push(shout_notes::turned_off(
                        OLD_SHOUT_TOOL,
                        !moved.is_empty(),
                        &names.join("、"),
                    ));
                }
            }
            MovedShouts {
                notes,
                saved: Some(saved),
                moved,
                turned_off,
            }
        }
        Err(why) => {
            let why = invalid.unwrap_or(why);
            kotone_core::log::log(&format!(
                "升级（ADR 072）：英雄联盟一键喊话的键没搬成，下次启动再搬：{why}"
            ));
            MovedShouts {
                notes: vec![shout_notes::not_moved(&why)],
                ..MovedShouts::default()
            }
        }
    }
}

/// 搬一键喊话的键（ADR 072 搬迁表“英雄联盟一键喊话的键”那一行，规矩在 [`move_shout_hotkeys_in`]）。插件块登记的“附带自动化
/// 记成实例以后”的钩子（`plugins::host::builtin::after_instances_in`；启动时和升级链测试是同一份，权限表是 `context.table` 这一刻的）：
/// 英雄联盟的四条没有新装默认键。记的几笔写进日志和 `upgrade-notes.json`（同一句不重复记）。
pub(crate) fn move_shout_hotkeys(
    context: &crate::startup::upgrade::HookContext<'_>,
) -> crate::startup::upgrade::HookOutcome {
    let moved = move_shout_hotkeys_in(context.repo, context.library, &(context.table)());
    let notes = crate::startup::upgrade::from_plugin_all(moved.notes);
    kotone_core::upgrade::notes::remember_once(
        context.home,
        crate::startup::upgrade::STEP_INSTANCES,
        &notes,
    );
    crate::startup::upgrade::HookOutcome {
        plugin: "英雄联盟一键喊话",
        no_default: Vec::new(),
        notes,
        saved: moved.saved,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // 第 4 步 9e-1 从外壳挪进插件 crate 的数据（一字没改）
    use kotone_plugin_lol::upgrade::{OLD_WATCH_AUGMENTS as WATCH_AUGMENTS, PUSH_OFF_NOTES};
    use serde_json::Value;

    fn settings_with(entry: Value) -> Settings {
        let mut settings = Settings::default();
        settings
            .plugins
            .insert(ID.into(), serde_json::from_value(entry).unwrap());
        settings
    }

    /// 以前关过的推送（8b-1 对局中的六个，8b-2 卡片那五个）：开关去掉、各记一笔（成了哪条自带的自动化、到哪关）；开着的只去掉、
    /// 不记；8b-2 起推送开关整个去掉（认不得的 id 也去掉）。插件开关、别的设置不动。没有英雄联盟那一项什么都不改；跑第二次什么都不改。
    #[test]
    fn the_in_game_push_switches_leave_notes_when_they_were_off() {
        let mut off = settings_with(
            json!({"enabled": true, "settings": {"opgg": false}, "pushes": {
                "enemy-ult": false, "enemy-item": false, "spell-ready": true, "objective": false,
                "enemies-down": false, "my-death": false, "opening": false, "summary": true,
                "today": false, "champ-select": false, "augment-pick": true, "gone": false
            }}),
        );
        let (changed, notes) = upgrade(&mut off);
        assert!(changed);
        let want: Vec<String> = PUSH_OFF_NOTES
            .iter()
            .filter(|(id, _)| !["spell-ready", "summary", "augment-pick"].contains(id))
            .map(|(_, note)| note.to_string())
            .collect();
        assert_eq!(notes, want);
        let entry = &off.plugins[ID];
        assert!(entry.pushes.is_empty(), "推送开关整个去掉");
        assert_eq!(entry.enabled, Some(true));
        assert_eq!(
            Value::Object(entry.settings.clone()),
            json!({"opgg": false}),
            "三选一的推送开着：看画面照默认"
        );
        for (id, note) in PUSH_OFF_NOTES {
            assert!(note.contains("自带的自动化"), "{id}");
            assert!(note.contains("「自动化」页"), "{id}");
            assert!(note.starts_with("英雄联盟的"), "{id}");
        }
        assert_eq!(upgrade(&mut off), (false, Vec::new()), "只跑一次");
        let mut on = settings_with(json!({"pushes": {"enemy-item": true}}));
        assert_eq!(upgrade(&mut on), (true, Vec::new()));
        let mut fresh = Settings::default();
        assert_eq!(upgrade(&mut fresh), (false, Vec::new()));
        assert!(fresh.plugins.is_empty());
    }

    /// 8b-2：关过“海克斯三选一”的，三选一时看画面搬成关（以前关掉推送就不截屏识别）、记一笔；玩家已经写了这一项的不动。
    #[test]
    fn augment_pick_off_turns_watching_off() {
        let mut off = settings_with(json!({"pushes": {"augment-pick": false}}));
        let (changed, notes) = upgrade(&mut off);
        assert!(changed);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("海斗三选一") && notes[0].contains("三选一时看画面"));
        let entry = &off.plugins[ID];
        assert_eq!(entry.settings[WATCH_AUGMENTS], false);
        assert!(entry.pushes.is_empty());
        let mut set = settings_with(
            json!({"settings": {"watchAugments": true}, "pushes": {"augment-pick": false}}),
        );
        upgrade(&mut set);
        assert_eq!(set.plugins[ID].settings[WATCH_AUGMENTS], true, "写过的不动");
        assert_eq!(upgrade(&mut off), (false, Vec::new()), "只跑一次");
    }

    /// 第 4 步 8d-2b 搬上插件桥：旧插件表存的设置（第 0 版）换成清单第 1 版，偏好写进插件数据目录；只跑一次；写不成的不改设置
    /// （下次启动再迁）；旧数据目录里的缓存在插件数据目录还没有时带过去一次。都在临时目录里。
    #[test]
    fn old_settings_move_to_the_bridge_once() {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join("plugins").join(ID);
        std::fs::create_dir_all(old.join("cards")).unwrap();
        std::fs::write(old.join("cards").join("opening-1.json"), "{}").unwrap();
        std::fs::create_dir_all(old.join("stats")).unwrap();
        std::fs::write(old.join("stats").join("tier.json"), "[]").unwrap();
        let mut settings = settings_with(
            json!({"enabled": true, "sources": {"control": true}, "settings": {
                "watchAugments": false, "autoAccept": true, "pick": ["Ahri"],
                "sourceFor": {"rift": "opgg"}, "augmentOcrDeclined": true,
                "upgrade_shouts_checked": true
            }}),
        );
        let (changed, notes) = upgrade_to_bridge(&mut settings, home.path());
        assert!(changed);
        // 8d-2b 审查：操作客户端的偏好照搬，在“变了什么”记一笔（照 CS2 / 原神）；数据开关不动
        assert_eq!(notes, [kotone_plugin_lol::upgrade::CONTROL_KEPT_NOTE]);
        let entry = &settings.plugins[ID];
        assert_eq!(
            entry.sources.get("control"),
            Some(&true),
            "数据开关“操作客户端”照旧"
        );
        assert_eq!(
            entry.settings_version,
            kotone_plugin_lol::upgrade::SETTINGS_VERSION
        );
        assert_eq!(
            Value::Object(entry.settings.clone()),
            json!({"watch_augments": false, "upgrade_shouts_checked": true})
        );
        let data = data_dir(home.path());
        let read = |name: &str| -> Value {
            serde_json::from_str(&std::fs::read_to_string(data.join(name)).unwrap()).unwrap()
        };
        assert_eq!(
            read("control.json"),
            json!({"autoAccept": true, "pick": ["Ahri"]})
        );
        assert_eq!(
            read("prefs.json"),
            json!({"sourceFor": {"rift": "opgg"}, "augment_ocr_declined": true})
        );
        assert!(data.join("cards").join("opening-1.json").is_file());
        assert!(data.join("stats").join("tier.json").is_file());
        assert!(
            old.join("cards").join("opening-1.json").is_file(),
            "旧的不删"
        );
        // 只跑一次：版本不是 0 了；数据目录有了不再带
        std::fs::write(old.join("cards").join("opening-2.json"), "{}").unwrap();
        assert_eq!(
            upgrade_to_bridge(&mut settings, home.path()),
            (false, Vec::new())
        );
        assert!(!data.join("cards").join("opening-2.json").exists());
        // 没有英雄联盟那一项：什么都不改
        let mut fresh = Settings::default();
        assert_eq!(
            upgrade_to_bridge(&mut fresh, home.path()),
            (false, Vec::new())
        );
        assert!(fresh.plugins.is_empty());

        // 写不成（数据目录的位置是个文件）：设置、版本都不改，下次再迁
        let broken = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(broken.path().join("plugins").join(ID)).unwrap();
        std::fs::write(data_dir(broken.path()), "不是目录").unwrap();
        let mut stuck = settings_with(json!({"settings": {"autoAccept": true}}));
        assert_eq!(
            upgrade_to_bridge(&mut stuck, broken.path()),
            (false, Vec::new())
        );
        assert_eq!(stuck.plugins[ID].settings_version, 0);
        assert_eq!(
            Value::Object(stuck.plugins[ID].settings.clone()),
            json!({"autoAccept": true})
        );
    }

    /// 阶段 3A：已退役的选人阶段客户端发聊天方法 id（`lol/client` 与 `lol/chat_client`）在 `gameMethods` 里一律清理；
    /// 只认发聊天这个入口，别的游戏、别的入口、别的方法不动；清完后变空的游戏条目一并移除；再跑一次什么都不改。
    #[test]
    fn retired_champ_select_method_ids_are_dropped() {
        use kotone_core::output::method::{GAME_CHAT_READ, GAME_CHAT_SEND};
        let home = tempfile::tempdir().unwrap();
        let mut settings = Settings {
            game_methods: serde_json::from_value(json!({
                "lol": {GAME_CHAT_SEND: "lol/client", GAME_CHAT_READ: "screen"},
                "lol-tw": {GAME_CHAT_SEND: "lol/chat_client"},
                "cs2": {GAME_CHAT_SEND: "game-library/keys"},
                "other": {GAME_CHAT_READ: "lol/client"}
            }))
            .unwrap(),
            ..Settings::default()
        };
        assert!(settings.plugins.is_empty());
        let (changed, notes) = upgrade_to_bridge(&mut settings, home.path());
        assert!(changed);
        assert!(notes.is_empty(), "选方法的界面还没有，不记");
        assert_eq!(
            serde_json::to_value(&settings.game_methods).unwrap(),
            json!({
                "lol": {GAME_CHAT_READ: "screen"},
                "cs2": {GAME_CHAT_SEND: "game-library/keys"},
                "other": {GAME_CHAT_READ: "lol/client"}
            })
        );
        let before = settings.game_methods.clone();
        assert_eq!(
            upgrade_to_bridge(&mut settings, home.path()),
            (false, Vec::new())
        );
        assert_eq!(settings.game_methods, before);
    }

    /// 记的那一笔里写的自动化名字就是插件带的那几条的名字（改了名字这里跟着改）。
    #[test]
    fn the_notes_name_the_bundled_automations() {
        for (id, note) in PUSH_OFF_NOTES {
            let (_, file) = kotone_plugin_lol::AUTOMATIONS
                .iter()
                .find(|(file, _)| file.strip_suffix(".luau") == Some(*id))
                .unwrap_or_else(|| panic!("{id} 没有自带的自动化"));
            let name = file
                .lines()
                .find_map(|l| l.strip_prefix("name = \""))
                .and_then(|l| l.strip_suffix('"'))
                .unwrap();
            assert!(note.contains(&format!("“{name}”")), "{id}：{note}");
        }
    }

    // ------------------------------------------------------------ 8b-3：一键喊话的键搬到自带的自动化

    /// 自动化库：英雄联盟带的自动化记成实例（照启动时那样；8d-2b 以前从旧插件表读，8d-2b 起从插件桥的宿主读）。
    fn library_in(dir: &std::path::Path, settings: &Settings) -> AutomationLibrary {
        let library = AutomationLibrary::open(dir.join("automations.json")).unwrap();
        let bundles = crate::automation::bundled::tests::builtin_bundles_for(settings, &table());
        library.set_bundles(bundles).unwrap();
        library
    }

    fn repo_with(dir: &std::path::Path, bindings: Value) -> SettingsRepository {
        let mut settings = Settings::default();
        settings.hotkeys.bindings = serde_json::from_value(bindings).unwrap();
        settings.sync_hotkey_mirrors();
        SettingsRepository::new_at(
            std::sync::Arc::new(std::sync::RwLock::new(settings)),
            dir.join("config.json"),
        )
    }

    /// 这一刻的权限表（默认：英雄联盟允许自动化输入）。
    fn table() -> kotone_core::permissions::Table {
        kotone_core::permissions::Table::default()
    }

    fn checked(repo: &SettingsRepository) -> bool {
        shouts_checked(&repo.snapshot())
    }

    fn bindings(repo: &SettingsRepository) -> Vec<Value> {
        repo.snapshot()
            .hotkeys
            .bindings
            .into_iter()
            .map(|b| b.0)
            .collect()
    }

    /// 以前的四条命令就是英雄联盟带的四条自动化的实例 id（文件名照旧）。
    #[test]
    fn the_old_commands_name_the_bundled_shouts() {
        assert_eq!(shouts()[0], "lol.shout-enemy-flash");
        for id in shouts() {
            let stem = id.strip_prefix("lol.").unwrap();
            assert!(
                kotone_plugin_lol::AUTOMATIONS
                    .iter()
                    .any(|(file, text)| file.strip_suffix(".luau") == Some(stem)
                        && text.contains("hotkey = { press = \"tap\" }")),
                "{id}"
            );
        }
    }

    #[test]
    fn only_manual_augment_references_move_in_place_once() {
        let dir = tempfile::tempdir().unwrap();
        let repo = repo_with(
            dir.path(),
            json!([
                {"key":"F8","id":"pick","automation":"lol.augment-pick","args":{"speak":false},
                 "when":"game:lol","label":"看看","press":"tap"},
                {"key":"F9","id":"other","automation":"other.augment-pick"}
            ]),
        );
        let before = repo.update(|settings| {
            let plugin = settings.plugins.entry(ID.into()).or_default();
            plugin.enabled = Some(false);
            plugin.settings.insert(SHOUTS_CHECKED.into(), true.into());
            plugin.settings.insert(upgrade::WATCH_AUGMENTS.into(), false.into());
            settings.radial_menu = serde_json::from_value(json!({
                "enabled": false,
                "defaultSet": {"slots":[
                    {"label":"我的选择","icon":"eye","action":{"type":"automation","id":"lol.augment-pick","args":{"speak":false}}},
                    {"action":{"type":"ask","text":"lol.augment-pick"}}
                ]},
                "gameSets":{"lol":{"slots":[
                    {"action":{"type":"submenu","title":"自定义","slots":[
                        {"action":{"type":"automation","id":"lol.augment-pick"}},
                        {"action":{"type":"automation","id":"lol.shout-premade"}}
                    ]}},
                    {"action":{"type":"automation","id":"lol.augment-pick"}}
                ]}}
            })).unwrap();
            Ok(())
        }).unwrap();
        let library = library_in(dir.path(), &before);
        let old = library.get("lol.augment-pick").unwrap();
        let scan = library
            .set_instance("lol.augment-scan", Some(false), None)
            .unwrap();
        let after = move_shout_hotkeys_in(&repo, &library, &table())
            .saved
            .unwrap();
        let mut expected = serde_json::to_value(&before.radial_menu).unwrap();
        for pointer in [
            "/defaultSet/slots/0/action/id",
            "/gameSets/lol/slots/0/action/slots/0/action/id",
            "/gameSets/lol/slots/1/action/id",
        ] {
            *expected.pointer_mut(pointer).unwrap() = json!("lol.augment-scan");
        }
        assert_eq!(serde_json::to_value(&after.radial_menu).unwrap(), expected);
        let mut expected = before.hotkeys;
        expected.bindings[0].0["automation"] = json!("lol.augment-scan");
        assert_eq!(after.hotkeys, expected);
        assert_eq!(after.plugins[ID].enabled, Some(false));
        assert_eq!(after.plugins[ID].settings, before.plugins[ID].settings);
        assert_eq!(library.get(&old.id).unwrap().on, old.on);
        assert!(!library.get(&scan.id).unwrap().instance.unwrap().enabled);
        assert!(move_shout_hotkeys_in(&repo, &library, &table())
            .saved
            .is_none());
    }

    /// 验收（ADR 072 搬迁表“英雄联盟一键喊话的键”）：绑在旧命令上的键改绑到同名实例（按一下），键、`when`、玩家起的名字照搬，
    /// 补上 id，位置不变；别的热键不动；没绑过的什么都不加；每个键记一笔；跑第二次什么都不改（只一次）。搬完的那一条按热键页
    /// 的规矩是“运行自动化”、能按（实例默认开）。
    #[test]
    fn bound_shout_keys_move_to_the_automations_once() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_in(dir.path(), &Settings::default());
        let repo = repo_with(
            dir.path(),
            json!([
                {"key": "Ctrl+`", "command": "kotone.call"},
                {"key": "F7", "command": "lol.shout-enemy-flash", "when": "game:lol"},
                {"key": "Alt+F1", "automation": "auto-1", "press": "tap", "id": "h1"},
                {"key": "F8", "command": "lol.shout-premade", "label": "开黑"},
                {"key": "", "command": "lol.shout-ally-records"},
                {"key": "F9", "command": "lol.shout-nope"}
            ]),
        );
        let moved = move_shout_hotkeys_in(&repo, &library, &table());
        assert!(moved.saved.is_some());
        assert_eq!(
            moved.moved,
            [
                ("lol.shout-enemy-flash".to_string(), "F7".to_string()),
                ("lol.shout-premade".to_string(), "F8".to_string()),
            ]
        );
        let after = bindings(&repo);
        assert_eq!(after.len(), 5, "空键的旧条目去掉，别的都在：{after:?}");
        assert_eq!(after[0], json!({"key": "Ctrl+`", "command": "kotone.call"}));
        assert_eq!(after[1]["key"], "F7");
        assert_eq!(after[1]["automation"], "lol.shout-enemy-flash");
        assert_eq!(after[1]["press"], "tap");
        assert_eq!(after[1]["when"], "game:lol");
        assert!(after[1].get("command").is_none());
        let id = after[1]["id"].as_str().unwrap();
        assert!(!id.is_empty() && id != "h1");
        assert_eq!(
            after[2],
            json!({"key": "Alt+F1", "automation": "auto-1", "press": "tap", "id": "h1"})
        );
        assert_eq!(after[3]["automation"], "lol.shout-premade");
        assert_eq!(after[3]["label"], "开黑");
        assert_ne!(after[3]["id"], after[1]["id"]);
        assert_eq!(
            after[4],
            json!({"key": "F9", "command": "lol.shout-nope"}),
            "认不得的不动"
        );
        assert_eq!(moved.notes.len(), 2, "{:?}", moved.notes);
        assert!(moved.notes[0].contains("“喊对面闪现”") && moved.notes[0].contains("F7"));
        assert!(moved.notes[1].contains("“喊开黑情况”") && moved.notes[1].contains("F8"));
        for note in &moved.notes {
            assert!(
                note.contains("「自动化」页") && note.contains("「设置 → 热键」"),
                "{note}"
            );
        }
        // 搬过来的这一条在热键表里是运行自动化：配置的规矩过得了，存盘的也是这样
        let saved = kotone_core::settings::load_from(&dir.path().join("config.json"));
        assert_eq!(
            saved.hotkeys.bindings[1].0["automation"],
            "lol.shout-enemy-flash"
        );
        saved.hotkeys.validate_custom().unwrap();
        // 第二次：没有可搬的
        let again = move_shout_hotkeys_in(&repo, &library, &table());
        assert!(again.saved.is_none() && again.notes.is_empty() && again.moved.is_empty());
        assert_eq!(bindings(&repo), after);
    }

    /// 没绑过喊话键的：热键表一个字不动、不记；只记下“一键喊话的权限看过了”（[`SHOUTS_CHECKED`]，实例默认开，没有键，按不到）。
    /// 再启动不再看、不再存。
    #[test]
    fn nothing_moves_when_no_shout_key_was_bound() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_in(dir.path(), &Settings::default());
        let table = json!([{"key": "Ctrl+`", "command": "kotone.call"}]);
        let repo = repo_with(dir.path(), table.clone());
        let moved = move_shout_hotkeys_in(&repo, &library, &self::table());
        assert!(moved.notes.is_empty() && moved.moved.is_empty() && moved.turned_off.is_empty());
        assert!(moved.saved.is_some(), "记下看过了");
        assert!(checked(&repo));
        assert_eq!(Value::Array(bindings(&repo)), table);
        for id in shouts() {
            assert!(library.get(&id).unwrap().instance.unwrap().enabled, "{id}");
        }
        std::fs::remove_file(dir.path().join("config.json")).unwrap();
        let again = move_shout_hotkeys_in(&repo, &library, &self::table());
        assert!(again.saved.is_none() && again.notes.is_empty());
        assert!(!dir.path().join("config.json").exists(), "再启动不存");
    }

    /// 这一次还没有那条实例（插件带的自动化没读进来）：旧条目原样留着，下次再搬。
    #[test]
    fn keys_wait_until_the_instances_exist() {
        let dir = tempfile::tempdir().unwrap();
        let empty = AutomationLibrary::open(dir.path().join("automations.json")).unwrap();
        let table = json!([{"key": "F7", "command": "lol.shout-enemy-flash"}]);
        let repo = repo_with(dir.path(), table.clone());
        let moved = move_shout_hotkeys_in(&repo, &empty, &self::table());
        assert!(moved.saved.is_none() && moved.moved.is_empty());
        assert_eq!(Value::Array(bindings(&repo)), table);
        // 插件关着时实例也在（标“插件关着”）：照搬，键指向它（插件打开就能按）
        let mut off = Settings::default();
        off.plugins.entry(ID.into()).or_default().enabled = Some(false);
        let library = library_in(dir.path(), &off);
        let moved = move_shout_hotkeys_in(&repo, &library, &self::table());
        assert_eq!(moved.moved.len(), 1);
        assert_eq!(bindings(&repo)[0]["automation"], "lol.shout-enemy-flash");
    }

    /// 以前在权限里把 `lol.shout` 设成每次问 / 禁止的：以前绑的喊话键按了不发（热键上没法问）、她也喊不了。搬过来以后照旧：
    /// **四条**实例都关掉（不只是搬了键的：开着的话她用 `automation.run` 也能直接发，8b-3 审查）、记一笔（玩家要用在「自动化」页
    /// 打开）。设成允许、没设的照默认开。
    #[test]
    fn a_refused_shout_tool_keeps_all_four_shouts_off() {
        for (rule, off) in [
            (Some(kotone_core::agent::Rule::Ask), true),
            (Some(kotone_core::agent::Rule::Deny), true),
            (Some(kotone_core::agent::Rule::Allow), false),
            (None, false),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let library = library_in(dir.path(), &Settings::default());
            let repo = repo_with(
                dir.path(),
                json!([
                    {"key": "F7", "command": "lol.shout-enemy-flash"},
                    {"key": "F8", "command": "lol.shout-enemy-flash"}
                ]),
            );
            if let Some(rule) = rule {
                repo.update(|s| {
                    s.agent
                        .permissions
                        .rules
                        .insert(OLD_SHOUT_TOOL.into(), rule);
                    Ok(())
                })
                .unwrap();
            }
            let moved = move_shout_hotkeys_in(&repo, &library, &table());
            assert_eq!(moved.moved.len(), 2);
            let enabled = |id: &str| library.get(id).unwrap().instance.unwrap().enabled;
            for id in shouts() {
                assert_eq!(enabled(&id), !off, "{rule:?} {id}：搬没搬键都一样");
            }
            assert_eq!(moved.turned_off.len(), if off { 4 } else { 0 });
            let note = moved.notes.iter().find(|n| n.contains("lol.shout 设成了"));
            assert_eq!(note.is_some(), off, "{rule:?} {:?}", moved.notes);
            if let Some(note) = note {
                assert_eq!(note.matches("“喊对面闪现”").count(), 1, "只写一次：{note}");
                assert!(
                    note.contains("“喊开黑情况”") && note.contains("她也喊不了"),
                    "{note}"
                );
                assert!(note.contains("绑的喊话键按了不发"), "{note}");
                assert!(note.contains("「自动化」页"), "{note}");
            }
        }
    }

    /// 没绑过喊话键、以前把 `lol.shout` 设成禁止的：四条照样先关着（她喊不了的照旧喊不了），热键表不动。只看一次：玩家之后在
    /// 「自动化」页打开一条，再启动不会又关掉；之后才把 `lol.shout` 设成禁止的（新版里）也不再看。
    #[test]
    fn a_refused_shout_tool_turns_the_shouts_off_once_even_without_keys() {
        let dir = tempfile::tempdir().unwrap();
        let library = library_in(dir.path(), &Settings::default());
        let table = json!([{"key": "Ctrl+`", "command": "kotone.call"}]);
        let repo = repo_with(dir.path(), table.clone());
        repo.update(|s| {
            s.agent
                .permissions
                .rules
                .insert(OLD_SHOUT_TOOL.into(), kotone_core::agent::Rule::Deny);
            Ok(())
        })
        .unwrap();
        let moved = move_shout_hotkeys_in(&repo, &library, &self::table());
        assert!(moved.moved.is_empty());
        assert_eq!(moved.turned_off, shouts());
        let [note] = moved.notes.as_slice() else {
            panic!("{:?}", moved.notes)
        };
        assert!(
            note.contains("她也喊不了") && !note.contains("绑的喊话键"),
            "{note}"
        );
        assert_eq!(Value::Array(bindings(&repo)), table);
        let flash = &shouts()[0];
        library.set_instance(flash, Some(true), None).unwrap();
        let again = move_shout_hotkeys_in(&repo, &library, &self::table());
        assert!(again.saved.is_none() && again.notes.is_empty() && again.turned_off.is_empty());
        assert!(
            library.get(flash).unwrap().instance.unwrap().enabled,
            "玩家打开的不再关"
        );

        // 新装（没有那条规则）：看过、记下；之后才设成禁止的不再关
        let dir = tempfile::tempdir().unwrap();
        let library = library_in(dir.path(), &Settings::default());
        let repo = repo_with(dir.path(), table);
        assert!(move_shout_hotkeys_in(&repo, &library, &self::table())
            .turned_off
            .is_empty());
        repo.update(|s| {
            s.agent
                .permissions
                .rules
                .insert(OLD_SHOUT_TOOL.into(), kotone_core::agent::Rule::Deny);
            Ok(())
        })
        .unwrap();
        let later = move_shout_hotkeys_in(&repo, &library, &self::table());
        assert!(later.turned_off.is_empty() && later.notes.is_empty());
        assert!(library.get(flash).unwrap().instance.unwrap().enabled);
    }

    /// 搬过来的键以前能按、现在按不了的两种（以前的预设走 `lol.shout`，不看这两样，8b-3 审查）：英雄联盟在「设置 → 权限」里不允许
    /// 自动化输入（`chat()` 要按键）、她那一行里 `automation.run` 设成每次问 / 禁止（热键上没法问）——各记一笔、写去哪改。没搬键
    /// 的不记（没有以前能按的键）。
    #[test]
    fn moved_keys_that_stop_working_say_where_to_change_it() {
        let input_off: kotone_core::permissions::Table = serde_json::from_value(json!({
            "games": {"lol": {"name": "League of Legends", "automationInput": false}}
        }))
        .unwrap();
        for (run, games, input, run_note) in [
            (None, table(), false, None),
            (None, input_off.clone(), true, None),
            (
                Some(kotone_core::agent::Rule::Ask),
                table(),
                false,
                Some("每次问"),
            ),
            (
                Some(kotone_core::agent::Rule::Deny),
                input_off,
                true,
                Some("禁止"),
            ),
            (Some(kotone_core::agent::Rule::Allow), table(), false, None),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let library = library_in(dir.path(), &Settings::default());
            let repo = repo_with(
                dir.path(),
                json!([{"key": "F7", "command": "lol.shout-enemy-flash"}]),
            );
            if let Some(rule) = run {
                repo.update(|s| {
                    s.agent
                        .permissions
                        .rules
                        .insert(RUN_AUTOMATION.into(), rule);
                    Ok(())
                })
                .unwrap();
            }
            let moved = move_shout_hotkeys_in(&repo, &library, &games);
            assert_eq!(moved.moved.len(), 1);
            let input_note = moved.notes.iter().find(|n| n.contains("不允许自动化输入"));
            assert_eq!(input_note.is_some(), input, "{run:?} {:?}", moved.notes);
            if let Some(note) = input_note {
                assert!(
                    note.contains("「设置 → 权限」") && note.contains("“允许自动化输入”"),
                    "{note}"
                );
            }
            let run_found = moved.notes.iter().find(|n| n.contains("automation.run"));
            assert_eq!(
                run_found.is_some(),
                run_note.is_some(),
                "{run:?} {:?}",
                moved.notes
            );
            if let (Some(note), Some(word)) = (run_found, run_note) {
                assert!(note.contains(&format!("设成了{word}")), "{note}");
                assert!(
                    note.contains("「设置 → 权限」") && note.contains("改成允许"),
                    "{note}"
                );
            }
            assert_eq!(
                moved.notes.len(),
                1 + input as usize + run_note.is_some() as usize
            );
        }
        // 没绑键：不记这两笔
        let dir = tempfile::tempdir().unwrap();
        let library = library_in(dir.path(), &Settings::default());
        let repo = repo_with(dir.path(), json!([]));
        repo.update(|s| {
            s.agent
                .permissions
                .rules
                .insert(RUN_AUTOMATION.into(), kotone_core::agent::Rule::Deny);
            Ok(())
        })
        .unwrap();
        assert!(move_shout_hotkeys_in(&repo, &library, &table())
            .notes
            .is_empty());
    }

    /// 对拍（第 4 步 8d-1）：英雄联盟插件自己找进程、读命令行（`kotone_plugin_lol::system`，从 kotone-platform-windows 搬过去的）
    /// 和外壳这边原来那两段给的一样（看的是跑着测试的这个程序自己，不碰英雄联盟的客户端）。
    #[cfg(windows)]
    #[test]
    fn the_plugin_sees_processes_like_the_shell() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_string();
        let ours = kotone_plugin_lol::system::pids_by_name(&name);
        assert!(ours.contains(&std::process::id()), "{name}");
        assert_eq!(
            ours,
            kotone_platform_windows::app_audio::pids_by_name(&name)
        );
        assert_eq!(
            kotone_plugin_lol::system::pids_by_name("kotone-no-such-process.exe"),
            kotone_platform_windows::app_audio::pids_by_name("kotone-no-such-process.exe")
        );
        let pid = std::process::id();
        let line = kotone_plugin_lol::system::command_line(pid);
        assert!(line.is_some());
        assert_eq!(
            line,
            kotone_platform_windows::process_cmdline::command_line(pid)
        );
        assert_eq!(
            kotone_plugin_lol::system::command_line(u32::MAX),
            kotone_platform_windows::process_cmdline::command_line(u32::MAX)
        );
    }

    /// 英雄联盟插件自己算的本地日期（今天的状态按本地的哪一天算）和 Kotone 给 DeepSeek 的日期提示（逗号前面那段）一样（8d-1 以前
    /// 插件直接用它的）。第 4 步 8d-2b 插件不再依赖 kotone-core，这条从插件（`watcher/auto_cards/today.rs`）原样搬过来。
    #[test]
    fn the_plugin_local_date_matches_the_core_date() {
        for ms in [
            0,
            1,
            1_764_086_400_000,
            1_764_115_199_999,
            1_764_115_200_000,
            1_800_000_000_000,
        ] {
            let core = kotone_core::agent::reminder_date(ms as u64);
            assert_eq!(
                kotone_plugin_lol::local_date_for_test(ms),
                core.split(',').next().unwrap(),
                "{ms}"
            );
        }
        assert_eq!(
            kotone_plugin_lol::local_date_for_test(-5),
            kotone_plugin_lol::local_date_for_test(0)
        );
    }
}
