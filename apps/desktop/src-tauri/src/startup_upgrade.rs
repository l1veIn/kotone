//! 启动时的升级链（ADR 072，第 4 步 10b）：`lib.rs` 的 setup 和外壳的升级链测试（`automation::upgrade_chain_tests`）调的是**同一份**
//! 代码。每一步的参数是 `KOTONE_HOME`、设置仓库、自动化库、插件桥的宿主、权限表……（启动时是进程里那一份，测试是临时目录里的），
//! 要 `AppHandle` 的事（通知界面、重新登记热键）留在 `*_on_start` / `automation::bundled::refresh` 那一层。
//!
//! 先后（就是 `lib.rs` 的先后）：
//! 1. [`backup`]（读配置以前）、[`config`]（读完）：0.2 以前的配置先备份，再跑设置那几样迁移、写 `configVersion: 2`
//!    （`kotone_core::upgrade::to_0_2`）；
//! 2. [`game_library`]：游戏库从旧的游戏配置搬；
//! 3. [`companion_notes`]：写给她的游戏说明进她的记忆（以前 Kotone 自带的说明不搬）；
//! 4. [`permissions`]：权限表第一次从原来的地方导入；
//! 5. [`automations`]：以前内置的自动化处理一次、改了名的事件改写；
//! 6. [`instances`]：插件桥的宿主起来以后，插件带的自动化记成实例、内置插件登记的钩子（语音输入搬键、英雄联盟搬喊话键）、
//!    给新实例绑默认键（[`bind_default_keys`]）；
//! 7. [`hotkeys`]：热键只剩两种。
//!
//! **第 6、7 步的先后是定的**（10b）：以前第 6 步由 `automation::bundled::refresh_soon` 放到另一个线程，`lib.rs` 不等它就跑第 7 步，
//! 两步都改热键表（第 7 步发现热键表被改过就这次不搬、下次启动再搬），先后看线程。现在启动时第 6 步在 setup 里同步跑完，再跑第 7 步；
//! 之后插件起来了、状态变了还会在另一个线程重新交（那时内置插件的实例都已经记下，钩子没有要搬的了），第 7 步碰上热键表刚被改过就
//! 当场再读再算（最多三次），不再留到下次启动。
//!
//! 每一步自己记着做过没有（版本号只管“备份”和“这是不是一次 0.2 升级”）。一步出错（返回错误、或者崩了）只记一笔（日志和
//! `upgrade-notes.json`，`kind: error`，同一句只记一次）、照样往下走，Kotone 照样起来（[`guarded`]）。

use std::path::Path;

use kotone_core::connection::SecretStore;
use kotone_core::hotkey_table::GameChatKeys;
use kotone_core::known_games::KnownGame;
use kotone_core::settings::{Settings, SettingsRepository};
use kotone_core::upgrade::notes::{self as upgrade_notes, Note, Said};
use kotone_plugin::host::PluginHost;
use kotone_plugin_game_library::library::Library;
use kotone_script::library::AutomationLibrary;

pub(crate) use kotone_core::upgrade::notes::{
    STEP_AUTOMATIONS, STEP_BACKUP, STEP_COMPANION_NOTES, STEP_GAME_LIBRARY, STEP_HOTKEYS,
    STEP_INSTANCES, STEP_PERMISSIONS, STEP_ROLES, STEP_SETTINGS,
};

/// 内置插件说的那一类（`kotone_plugin::upgrade_note::Kind`，插件 crate 不依赖本体）→ 本体的。
pub(crate) fn kind_from_plugin(kind: kotone_plugin::upgrade_note::Kind) -> upgrade_notes::Kind {
    upgrade_notes::Kind::from_name(kind.name()).unwrap_or(upgrade_notes::Kind::Changed)
}

/// 内置插件写的一句（带着它说的那一类）→ 本体的 [`Said`]。
pub(crate) fn from_plugin(said: kotone_plugin::upgrade_note::Said) -> Said {
    Said::new(kind_from_plugin(said.kind), said.what)
}

/// [`from_plugin`] 一串。
pub(crate) fn from_plugin_all(notes: Vec<kotone_plugin::upgrade_note::Said>) -> Vec<Said> {
    notes.into_iter().map(from_plugin).collect()
}

/// 跑一步：这一步崩了（panic）不让 Kotone 起不来——记一笔出错（[`failed`]），返回 None。
pub(crate) fn guarded<T>(home: &Path, step: &str, run: impl FnOnce() -> T) -> Option<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
        Ok(value) => Some(value),
        Err(panic) => {
            let why = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "（没有说原因）".into());
            failed(
                home,
                step,
                &format!("{}这一步出错了", step_name(step)),
                &why,
            );
            None
        }
    }
}

/// 这一步出错了：记一笔（日志、`upgrade-notes.json` 的 `kind: error`）。每次启动都会再试，同一句只记一次。
pub(crate) fn failed(home: &Path, step: &str, what: &str, why: &str) {
    // 备份出错以后版本号照样写上、以后不再备份：照实说，不说“下次再试”
    let what = if step == STEP_BACKUP {
        format!("升级时{what}，没有备份成（升级照常做完了，以后不会再自动备份）")
    } else {
        format!("升级时{what}，这次没做完（其余照常，下次启动再试）")
    };
    let note = Note::failed(step, &what, why);
    upgrade_notes::write_logged(home, &upgrade_notes::unseen(home, &[note]));
}

fn step_name(step: &str) -> String {
    upgrade_notes::STEPS
        .iter()
        .find(|(id, _)| *id == step)
        .map(|(_, name)| format!("“{name}”"))
        .unwrap_or_else(|| step.to_string())
}

/// 第 1 步之前、**读配置以前**：0.2 以前的配置先把 `KOTONE_HOME` 备份（`kotone_core::upgrade::backup_before_reading`：读配置这一步
/// 就会写盘）。备份交给 [`config`] 记。
pub(crate) fn backup(home: &Path) -> Option<kotone_core::upgrade::backup::Backup> {
    guarded(home, STEP_BACKUP, || {
        kotone_core::upgrade::backup_before_reading(
            &home.join("config.json"),
            &crate::foundation::models_cmd::disk_available_space,
        )
    })
    .flatten()
}

/// 第 1 步：设置（见模块说明）。`backup` 是读配置以前 [`backup`] 做的。返回给“变了什么”的几笔（备份那一笔另外交回），都已经记进
/// `upgrade-notes.json`（备份那一笔在最前面）。
pub(crate) fn config(
    home: &Path,
    settings: &mut Settings,
    backup: Option<kotone_core::upgrade::backup::Backup>,
    secrets: &dyn SecretStore,
) -> (Vec<Said>, Option<kotone_core::upgrade::backup::Backup>) {
    let path = home.join("config.json");
    // 迁移在拷贝上做：崩了（`guarded` 接住、记一笔）设置一点不动、不写版本号，下次启动整个再跑（`to_0_2`）
    let up = kotone_core::upgrade::to_0_2(&path, settings, backup, |settings| {
        guarded(home, STEP_SETTINGS, || {
            super::upgrade_settings(settings, home, secrets)
        })
        .ok_or_else(|| "设置迁移崩了".to_string())
    });
    if let Some(backup) = &up.backup {
        upgrade_notes::write_logged(home, &[Note::backup(backup)]);
    }
    if let Some(error) = &up.save_error {
        failed(home, STEP_SETTINGS, "设置迁移完没能存盘", error);
    }
    upgrade_notes::remember(home, STEP_SETTINGS, &up.notes);
    (up.notes, up.backup)
}

/// 游戏库的数据目录：宿主给插件分配的 `<KOTONE_HOME>/plugins/<id>/data`。
pub(crate) fn game_library_dir(home: &Path) -> std::path::PathBuf {
    home.join("plugins")
        .join(kotone_plugin_game_library::ID)
        .join("data")
}

/// 语音输入插件的数据目录：宿主给插件分配的 `<KOTONE_HOME>/plugins/<id>/data`。
pub(crate) fn voice_input_dir(home: &Path) -> std::path::PathBuf {
    home.join("plugins")
        .join(kotone_plugin_voice_input::ID)
        .join("data")
}

/// 阶段 3B（ADR 072）：把 0.1.x 旧 `profiles/*.json` 里的聊天键、频道、自定义热词迁移进 `voice-input` 的 `profiles.json`
/// （只迁一次，记在数据目录里，旧目录不删）。没迁完的记一笔出错，下次启动再试。
pub(crate) fn voice_input_profiles(home: &Path) -> Vec<Said> {
    let profiles = home.join("profiles");
    let data = voice_input_dir(home);
    match kotone_plugin_voice_input::profiles::import_old_profiles(&profiles, &data) {
        Ok(Some(moved)) => {
            if !moved.is_empty() {
                kotone_core::log::log(&format!(
                    "升级（ADR 072）：语音输入已迁移旧游戏方案配置（{} 项说明）",
                    moved.len()
                ));
            }
            from_plugin_all(moved)
        }
        Ok(None) => Vec::new(),
        Err(error) => {
            failed(
                home,
                STEP_GAME_LIBRARY,
                "语音输入从旧的游戏配置搬聊天键、频道、热词",
                &error,
            );
            Vec::new()
        }
    }
}

/// 第 2 步：游戏库从旧的游戏配置目录（`<KOTONE_HOME>/profiles`，不删）搬自己加的游戏、改过的几项，再搬聊天键、频道、热词（各只搬
/// 一次，游戏库在自己的数据里记着）。没搬完的记一笔出错，下次启动再搬。
pub(crate) fn game_library(home: &Path) -> (Library, Vec<Said>) {
    let library = Library::open(game_library_dir(home));
    let profiles = home.join("profiles");
    let mut notes = Vec::new();
    match library.import_old_profiles(&profiles) {
        Ok(Some(moved)) => notes.extend(from_plugin_all(moved)),
        Ok(None) => {}
        Err(error) => failed(
            home,
            STEP_GAME_LIBRARY,
            "游戏库从旧的游戏配置搬自己加的游戏",
            &error,
        ),
    }
    match library.import_old_chat(&profiles) {
        Ok(Some(moved)) => notes.extend(from_plugin_all(moved)),
        Ok(None) => {}
        Err(error) => failed(
            home,
            STEP_GAME_LIBRARY,
            "游戏库从旧的游戏配置搬聊天键、频道、热词",
            &error,
        ),
    }
    upgrade_notes::remember(home, STEP_GAME_LIBRARY, &notes);
    (library, notes)
}

/// 第 3 步：旧的游戏配置里玩家写的陪玩说明并进她的游戏记忆（`companion::game_notes`）；和以前 Kotone 自带的说明一样的不搬、不记
/// （自带的原文由内置插件的 crate 给，`plugins::host::builtin::shipped_companion_notes`）。
pub(crate) fn companion_notes(home: &Path) -> Vec<Said> {
    let notes = crate::companion::game_notes::import_old_notes(
        &home.join("profiles"),
        &home.join("agent").join("workspace"),
        crate::plugins::host::builtin::shipped_companion_notes,
    );
    upgrade_notes::remember(home, STEP_COMPANION_NOTES, &notes);
    notes
}

/// 她原来的名字和头像（设置 `agent.identity`）记进她的角色卡（`companion::roles::migrate_in`，只做一次）。崩了、写不进去只记一笔。
pub(crate) fn roles(
    home: &Path,
    workspace: &kotone_agent::workspace::Workspace,
    settings: &Settings,
) {
    // 崩了的（None）`guarded` 已经记过一笔
    if let Some(Err(error)) = guarded(home, STEP_ROLES, || {
        crate::companion::roles::migrate_in(workspace, settings)
    }) {
        failed(home, STEP_ROLES, "她原来的名字和头像没记进角色卡", &error);
    }
}

/// 第 4 步：权限表（ADR 059）——第一次从原来的地方导入（她的权限、旧游戏配置里的两个开关、`browser-sites.json`，旧文件不删），
/// 以后以表为准，她那一行照设置刷新。返回这一刻的表（这一步崩了记一笔出错，None）。
pub(crate) fn permissions(
    home: &Path,
    settings: &Settings,
    games: &[KnownGame],
) -> Option<kotone_core::permissions::Table> {
    guarded(home, STEP_PERMISSIONS, || {
        kotone_core::permissions::store::current_in(home, &settings.agent.permissions, games)
            .into_table()
    })
}

/// 第 5 步：以前装进玩家库里的内置自动化处理一次（ADR 067 第 5 期，规矩在 `kotone_script::upgrade::retire_builtin`），再改写改了名的
/// 事件、记删掉的工具（ADR 069 第 4 期、071 第 3 期，`automation::upgrade_library`）。各只做一次。
pub(crate) fn automations(
    home: &Path,
    library: &AutomationLibrary,
    settings: &Settings,
) -> Vec<Said> {
    use kotone_script::upgrade::{retire_builtin, retire_notes, RetireContext};
    let mut notes = Vec::new();
    // 第 4 步 8d-2b：英雄联盟搬上了插件桥，这时宿主还没起来——从内置插件表编进来的清单和文件读（和宿主交的同一份）
    let bundles = crate::automation::bundled::builtin_bridge_bundles(settings);
    let on_a_hotkey = |id: &str| crate::automation::bound_to_a_hotkey(settings, id);
    let plugins: Vec<&str> = bundles.iter().map(|b| b.plugin.as_str()).collect();
    let context = RetireContext {
        bundles: &bundles,
        plugins: &plugins,
        on_a_hotkey: &on_a_hotkey,
    };
    match library.retire_builtins(&|id, before| retire_builtin(id, before, &context)) {
        Ok(Some(done)) => notes.extend(retire_notes(&done, &bundles)),
        Ok(None) => {}
        Err(error) => failed(
            home,
            STEP_AUTOMATIONS,
            "以前内置的自动化没处理完",
            &error.to_string(),
        ),
    }
    notes.extend(crate::automation::upgrade_library(
        library,
        &settings.hotkeys.bindings,
    ));
    upgrade_notes::remember(home, STEP_AUTOMATIONS, &notes);
    notes
}

/// 内置插件登记的钩子（`plugins::host::builtin::after_instances_in`）要用的东西：启动时、每次重新交插件带的自动化时是进程里那一份，
/// 测试是临时目录里的。
pub(crate) struct HookContext<'a> {
    /// `KOTONE_HOME`（记“变了什么”、改权限表那一行）。
    pub home: &'a Path,
    pub repo: &'a SettingsRepository,
    pub library: &'a AutomationLibrary,
    /// 这一刻的权限表。
    pub table: &'a dyn Fn() -> kotone_core::permissions::Table,
    /// 往游戏里按的键（新写的热键查冲突，和设置页保存同一个查法；`foundation::hotkey_table_cmd::game_chat_keys`）。
    pub game_keys: &'a [GameChatKeys],
    /// 认得的游戏（改权限表那一行时带上）。
    pub games: &'a [KnownGame],
    /// 这个插件是 Kotone 自己带、在 Kotone 进程里跑的。
    pub in_process: &'a dyn Fn(&str) -> bool,
}

/// 一个钩子做完的样子。
#[derive(Debug, Default)]
pub(crate) struct HookOutcome {
    /// 搬的是哪个插件的键（日志用）。
    pub plugin: &'static str,
    /// 不要给它绑新装默认键的实例。
    pub no_default: Vec<String>,
    /// 给“变了什么”的几笔（已经记进 `upgrade-notes.json` 和日志，同一句只记一次；测试看）。
    #[cfg_attr(not(test), allow(dead_code))]
    pub notes: Vec<Said>,
    /// 存上了的设置（界面、热键登记跟着它）。
    pub saved: Option<Settings>,
}

/// 第 6 步这一次的结果。
#[derive(Debug, Default)]
pub(crate) struct Instances {
    /// 要给新实例绑的默认键（钩子说不绑的去掉了）。
    pub default_keys: Vec<crate::automation::bundled::DefaultKey>,
    pub hooks: Vec<HookOutcome>,
}

impl Instances {
    /// 钩子记的几笔（按先后）。
    #[cfg(test)]
    pub fn notes(&self) -> Vec<Said> {
        self.hooks.iter().flat_map(|h| h.notes.clone()).collect()
    }
}

/// 第 6 步：插件带的自动化交给自动化库记成实例（`automation::bundled::refresh_keyed_at`），再跑内置插件登记的钩子，算出要绑的默认键。
/// 启动时、之后每次重新交（`automation::bundled::refresh`）都是它。
pub(crate) fn instances(
    context: &HookContext<'_>,
    host: Option<&PluginHost>,
    settings: &dyn Fn() -> Settings,
    events: &dyn Fn(&Settings) -> kotone_core::catalog::EventCatalog,
) -> Result<Instances, String> {
    let (_, keys) = crate::automation::bundled::refresh_keyed_at(
        context.home,
        context.games,
        context.table,
        host,
        context.library,
        settings,
        events,
        &|| {},
    )?;
    let hooks = crate::plugins::host::builtin::after_instances_in(context);
    let no_default: Vec<String> = hooks.iter().flat_map(|h| h.no_default.clone()).collect();
    Ok(Instances {
        default_keys: crate::automation::bundled::except(keys, &no_default),
        hooks,
    })
}

/// 给新建的实例绑默认键时热键表里加的那一条（已经有绑这条自动化的、键是空的不加）：`{key, automation, press, id}`。
pub(crate) fn default_key_binding(
    settings: &Settings,
    key: &crate::automation::bundled::DefaultKey,
) -> Option<Vec<kotone_core::hotkey_bindings::Binding>> {
    let (automation, key, press) = key;
    let already = settings.hotkeys.bindings.iter().any(|b| {
        b.0.get("automation").and_then(serde_json::Value::as_str) == Some(automation.as_str())
    });
    if already || key.trim().is_empty() {
        return None;
    }
    let mut bindings = settings.hotkeys.bindings.clone();
    bindings.push(kotone_core::hotkey_bindings::Binding(serde_json::json!({
        "key": key,
        "automation": automation,
        "press": press,
        "id": kotone_core::hotkey_custom::new_id(&settings.hotkeys),
    })));
    Some(bindings)
}

/// 第 6 步最后：给新实例绑默认键（[`default_key_binding`]），每一条一次设置事务，和别的热键冲突（`conflict(之前, 之后)`，设置页保存的
/// 那个查法）的不绑、记日志（玩家可以在热键页自己绑）。启动时外面那一层走 `settings_cmd::update_settings_from_backend`（同一个冲突
/// 查法，另外重新登记热键、通知界面，`automation::bundled::bind_default_keys`）；测试走这里。
#[cfg(test)]
pub(crate) fn bind_default_keys(
    repo: &SettingsRepository,
    keys: &[crate::automation::bundled::DefaultKey],
    conflict: &dyn Fn(&Settings, &Settings) -> Option<String>,
) {
    for key in keys {
        let _ = repo.update(|next| {
            let Some(bindings) = default_key_binding(next, key) else {
                return Ok(());
            };
            let before = next.clone();
            next.hotkeys.bindings = bindings;
            next.sync_hotkey_mirrors();
            match conflict(&before, next) {
                Some(why) => Err(why),
                None => Ok(()),
            }
        });
    }
}

/// 热键表刚被改过（第 7 步当场再试）。
const CHANGED: &str = "热键表刚被改过";

/// 第 7 步：热键只剩两种（ADR 063 第 2 期，规矩在 `kotone_script::upgrade::two_kinds_of_hotkeys`）——以前的“调一个工具”“打开一个页面”
/// 热键各生成一条玩家写的自动化、键指向它，启停本地识别的热键丢掉。先存自动化（自动化库没收的热键换回原来的，下次启动再搬），再存
/// 热键表；读完以后热键表又被改过（另一个线程重新交插件带的自动化时绑了默认键……）就当场再读再算，最多三次。返回记的几笔和存好的
/// 设置（没什么要改的是空的、None）。
pub(crate) fn hotkeys(
    home: &Path,
    repo: &SettingsRepository,
    library: &AutomationLibrary,
) -> (Vec<Said>, Option<Settings>) {
    let mut why = String::new();
    for _ in 0..3 {
        let settings = repo.snapshot();
        let catalog = crate::foundation::hotkey_bind::catalog(&settings);
        let program =
            |tool: &str| crate::foundation::hotkey_bind::program_kind(&settings, &catalog, tool);
        let (bindings, notes) = match crate::automation::hotkeys_to_automations_in(
            library,
            &settings.hotkeys,
            &program,
        ) {
            Ok(Some(upgrade)) => upgrade,
            Ok(None) => return (Vec::new(), None),
            Err(error) => {
                why = error;
                break;
            }
        };
        let before = settings.hotkeys.clone();
        let saved = repo.update(|next| {
            if next.hotkeys != before {
                return Err(CHANGED.into());
            }
            next.hotkeys.bindings = bindings;
            next.sync_hotkey_mirrors();
            Ok(())
        });
        match saved {
            Ok(saved) => {
                upgrade_notes::remember(home, STEP_HOTKEYS, &notes);
                return (notes, Some(saved));
            }
            Err(error) if error == CHANGED => why = error,
            Err(error) => {
                why = error;
                break;
            }
        }
    }
    failed(home, STEP_HOTKEYS, "以前的热键没存上", &why);
    (Vec::new(), None)
}
