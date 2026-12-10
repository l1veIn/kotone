//! 插件自带的自动化在外壳的接线（ADR 067 第 2 期）：从插件桥的宿主拿每个插件的 `automations/*.luau`（宿主只管从哪儿读，
//! `kotone_plugin::host::automations`），交给自动化那一块解释（`kotone_script::bundled::parse`）、按合并后的事件目录查触发，
//! 连同“现在能不能跑”交给自动化库记实例（`AutomationLibrary::set_bundles`）。
//!
//! 什么时候重新交一遍（[`refresh_soon`]）：启动时插件桥起来以后、插件的状态变了（装上、连上、升级后重启……）、设置里插件的开关
//! 变了、第三方插件加了或删了。
//!
//! 能不能跑（[`Blocked`]）：
//! - 插件关着：它的实例都不跑；
//! - **第三方插件**（新宿主里不是进程内的，含开发配置装的 `hello`）：玩家在它的插件页弹出来的说明里点过“好”（ADR 067 第 3 期，
//!   权限表“插件带的自动化”那一行的 `accepted`）才跑；没点过的给 `NeedsPermission`，界面写“要先在插件页点‘好’”（术语表不让界面
//!   说“授权”）。点过以后每一样输出、工具能不能用由权限表那一行判（`super::grants`）；
//! - Kotone 自己带的、进程内的插件：照现在的调度和触发跑（第 4 步内置插件迁来以后就是它们）。
//!
//! 以前还有一条给**旧插件表里的内置插件**的路（编译进插件的 `Plugin::automations`，ADR 067 第 5 期）：第 4 步 8d-2b 起表空了，
//! ADR 068 收尾（第 9c 期）连表一起删了。内置插件都在插件桥的宿主里，带的自动化和第三方的一样从宿主拿。

use kotone_core::catalog::EventCatalog;
use kotone_core::settings::Settings;
use kotone_plugin::host::PluginHost;
use kotone_script::bundled::{parse, PluginBundle};
use tauri::{AppHandle, Emitter, Manager};

/// 实例现在为什么不跑（[`PluginBundle::blocked`] 里存的是这个代号，界面按它取文案）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// 插件关着。
    PluginOff,
    /// 第三方插件带的：玩家还没在它的插件页弹出来的说明里点“好”（ADR 067 第 3 期）。
    NeedsPermission,
}

impl Blocked {
    pub fn code(self) -> &'static str {
        match self {
            Blocked::PluginOff => "pluginOff",
            Blocked::NeedsPermission => "needsPermission",
        }
    }

    /// 运行被拒时回给调用方的话（她、外部 Agent、热键、▶）。
    pub fn reason(code: &str, plugin: &str) -> String {
        match code {
            "pluginOff" => format!("「{plugin}」插件关着，它带的自动化不跑"),
            "needsPermission" => format!(
                "「{plugin}」是第三方插件：它带的自动化要先在插件页弹出来的说明里点“好”才会运行"
            ),
            other => format!("「{plugin}」带的自动化现在不能跑（{other}）"),
        }
    }
}

/// 这个插件的实例现在能不能跑：插件关着不跑；第三方插件玩家在弹窗里点过“好”（ADR 067 第 3 期，权限表那一行的 `accepted`）才跑。
/// 照这一刻存着的表（运行时走 [`bundles_in`] → [`bundles_with`]，这里给测试）。
#[cfg(test)]
pub fn blocked(host: &PluginHost, plugin: &str, settings: &Settings) -> Option<Blocked> {
    blocked_by(
        host,
        plugin,
        settings,
        &kotone_core::permissions::store::table(),
    )
}

/// [`blocked`]，照给的这张权限表（测试）。
pub(crate) fn blocked_by(
    host: &PluginHost,
    plugin: &str,
    settings: &Settings,
    table: &kotone_core::permissions::Table,
) -> Option<Blocked> {
    // 玩家没动过开关：走插件桥的内置插件照它那一行的 enabled_by_default（第 4 步 3b：游戏语音是第一个默认关的，以前这里一律
    // 算开，它没开时它带的实例会当成能跑），第三方算开——和新宿主、插件页同一个
    let by_default = crate::plugins::host::builtin::enabled_by_default(plugin).unwrap_or(true);
    if !settings.plugin_enabled(plugin, by_default) {
        return Some(Blocked::PluginOff);
    }
    let accepted = table
        .plugin_automations
        .get(plugin)
        .is_some_and(|row| row.accepted);
    if host.transport(plugin) != Some("in_process") && !accepted {
        return Some(Blocked::NeedsPermission);
    }
    None
}

/// 宿主里每个插件带的自动化（读得进来、触发对得上事件目录的；读不进来的那一条跳过、写日志）。不带自动化的插件不在里面。
#[cfg(test)]
pub fn bundles_in(
    host: &PluginHost,
    settings: &Settings,
    events: &EventCatalog,
) -> Vec<PluginBundle> {
    bundles_with(
        host,
        settings,
        events,
        &kotone_core::permissions::store::table(),
    )
}

/// [`bundles_in`]，能不能跑照给的这张权限表（测试）。
#[cfg(test)]
pub(crate) fn bundles_with(
    host: &PluginHost,
    settings: &Settings,
    events: &EventCatalog,
    table: &kotone_core::permissions::Table,
) -> Vec<PluginBundle> {
    bundles_noted(
        host,
        settings,
        events,
        table,
        &kotone_core::permissions::store::note_plugin,
    )
}

/// 权限表“插件带的自动化”那一行记下名字、是不是 Kotone 自己带的、清单里声明的工具（`permissions::store::note_plugin` 那几个参数）。
type NotePlugin<'a> = &'a dyn Fn(&str, &str, bool, Vec<String>);

/// [`bundles_with`]，权限表那一行记在哪由 `note` 定（启动时、升级链测试里是这个 `KOTONE_HOME` 的表，[`refresh_keyed_at`]）。
fn bundles_noted(
    host: &PluginHost,
    settings: &Settings,
    events: &EventCatalog,
    table: &kotone_core::permissions::Table,
    note: NotePlugin<'_>,
) -> Vec<PluginBundle> {
    let mut out = Vec::new();
    for id in host.ids() {
        let Some(manifest) = host.manifest(&id) else {
            continue;
        };
        // 权限表“插件带的自动化”那一行记下名字、是不是 Kotone 自己带的、清单里声明的工具（ADR 067 第 3 期；玩家改的不动）。
        // 不带自动化的第三方插件也有一行（只有第一档：点了“好”它才能问玩家）
        note(
            &id,
            &manifest.name,
            host.transport(&id) == Some("in_process"),
            declared_tools(&manifest),
        );
        let files = host.automation_files(&id);
        if files.is_empty() {
            continue;
        }
        let mut automations = read_files(
            &manifest,
            files.into_iter().map(|file| (file.stem, file.text)),
            events,
        );
        attach_dependencies(&mut automations, &id, Some(host), settings);
        out.push(PluginBundle {
            plugin: id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            blocked: blocked_by(host, &id, settings, table).map(|b| b.code().to_string()),
            automations,
        });
    }
    out
}

/// 一个插件带的自动化文件（（文件名，文字或读不了的原因））照插件桥那一套读：说明块、触发按事件目录查；用热键触发的要在清单里
/// 声明热键资源（和 `plugin validate` 一样）。读不进来的那一条跳过、写日志。最多 [`kotone_script::bundled::MAX_PER_PLUGIN`] 条。
pub(crate) fn read_files(
    manifest: &kotone_plugin::Manifest,
    files: impl IntoIterator<Item = (String, Result<String, String>)>,
    events: &EventCatalog,
) -> Vec<kotone_script::bundled::Bundled> {
    let id = &manifest.id;
    let hotkey_declared = manifest
        .resources
        .iter()
        .any(|r| r.kind == kotone_plugin::manifest::ResourceKind::Hotkey);
    let mut automations = Vec::new();
    for (stem, text) in files
        .into_iter()
        .take(kotone_script::bundled::MAX_PER_PLUGIN)
    {
        let parsed = text
            .and_then(|text| parse(id, &stem, &text, hotkey_declared))
            .and_then(|mut bundled| {
                if let Some(on) = &bundled.on {
                    bundled.on = Some(kotone_script::triggers::validate_on(
                        on,
                        events,
                        &kotone_script::when::LuauConditions::default(),
                    )?);
                }
                Ok(bundled)
            });
        match parsed {
            Ok(bundled) => automations.push(bundled),
            Err(why) => kotone_core::log::log(&format!(
                "插件 {id} 带的自动化 automations/{stem}.luau 没读进来：{why}"
            )),
        }
    }
    automations
}

/// 走插件桥的内置插件带的自动化，不经宿主（[`crate::plugins::host::builtin::BUILTINS`] 编进来的清单和文件，和启动后宿主交的
/// 同一份）：启动早期宿主还没起来时用——[`super::retire_builtins`] 把以前本体内置的英雄联盟那两条搬到插件实例上（第 4 步 8d-2b
/// 英雄联盟搬上插件桥以前从旧插件表拿，那条路 ADR 068 收尾删了）。触发按“本体的事件 + 这些插件清单登记的事件”查（[`bridge_events`]）。
/// 插件关着的标“插件关着”（[`Blocked::PluginOff`]）；它们是 Kotone 自己带的，不用等玩家点“好”。只读，不写权限表。
pub(crate) fn builtin_bridge_bundles(settings: &Settings) -> Vec<PluginBundle> {
    let events = bridge_events(settings);
    crate::plugins::host::builtin::BUILTINS
        .iter()
        .filter(|b| !b.automations.is_empty())
        .filter_map(|b| {
            let manifest = kotone_plugin::Manifest::from_toml(b.manifest).ok()?;
            let mut automations = read_files(
                &manifest,
                // 编进来的文件名带 `.luau`（和交给宿主的同一份，[`PluginHost::embed_automations`]）
                b.automations.iter().map(|(file, text)| {
                    let stem = file.strip_suffix(".luau").unwrap_or(file);
                    (stem.to_string(), Ok(text.to_string()))
                }),
                &events,
            );
            attach_dependencies(&mut automations, &manifest.id, None, settings);
            let on = settings.plugin_enabled(&manifest.id, b.enabled_by_default);
            Some(PluginBundle {
                plugin: manifest.id.clone(),
                name: manifest.name.clone(),
                version: manifest.version.clone(),
                blocked: (!on).then(|| Blocked::PluginOff.code().to_string()),
                automations,
            })
        })
        .collect()
}

/// 本体的事件加上走插件桥的内置插件清单登记的事件（不经宿主，[`builtin_bridge_bundles`] 用；插件关着、要的数据开关关着的
/// 标着，和宿主那份一样照 [`crate::plugins::host::event_off`]）。
pub(crate) fn bridge_events(settings: &Settings) -> EventCatalog {
    let mut catalog = crate::foundation::bus::event_catalog(settings);
    for b in crate::plugins::host::builtin::BUILTINS {
        let Ok(manifest) = kotone_plugin::Manifest::from_toml(b.manifest) else {
            continue;
        };
        let on = settings.plugin_enabled(&manifest.id, b.enabled_by_default);
        for mut entry in kotone_plugin::host::catalog_entries(&manifest, true) {
            if catalog.knows(&entry.spec.kind) {
                continue;
            }
            entry.off = crate::plugins::host::event_off(&manifest, on, settings, &entry.spec.needs);
            // 挂在哪些游戏上和宿主那份一样（[`crate::plugins::host::catalog_entries_in`]）：照清单（`on_game` 加上 `games`）
            let _ = catalog.add(entry);
        }
    }
    catalog
}

/// 填充每条自带自动化的跨插件依赖状态（合并显式 `requires` 与程序里调用的其他插件工具），供「自动化」页和插件页展示联动提示。
fn attach_dependencies(
    automations: &mut [kotone_script::bundled::Bundled],
    own_plugin: &str,
    host: Option<&PluginHost>,
    settings: &Settings,
) {
    for bundled in automations {
        let mut dep_ids: Vec<String> = bundled.requires.clone();
        if let Ok(tools) = kotone_script::library::tools_called(&bundled.body) {
            for tool in tools {
                let Some((prefix, _)) = tool.split_once('.') else {
                    continue;
                };
                if prefix == own_plugin || dep_ids.iter().any(|d| d == prefix) {
                    continue;
                }
                if known_plugin(prefix, host).is_some() {
                    dep_ids.push(prefix.to_string());
                }
            }
        }
        bundled.dependencies = dep_ids
            .into_iter()
            .filter(|id| id != own_plugin)
            .map(|id| resolve_dependency(&id, host, settings))
            .collect();
    }
}

/// 查一个插件 ID 是否已注册（在插件宿主或内置插件表中），返回其展示名与默认开关。
fn known_plugin(id: &str, host: Option<&PluginHost>) -> Option<(String, bool)> {
    if let Some(h) = host {
        if let Some(m) = h.manifest(id) {
            let default_on = crate::plugins::host::builtin::enabled_by_default(id).unwrap_or(true);
            return Some((m.name, default_on));
        }
    }
    for b in crate::plugins::host::builtin::BUILTINS {
        if let Ok(m) = kotone_plugin::Manifest::from_toml(b.manifest) {
            if m.id == id {
                return Some((m.name, b.enabled_by_default));
            }
        }
    }
    None
}

fn resolve_dependency(
    id: &str,
    host: Option<&PluginHost>,
    settings: &Settings,
) -> kotone_script::bundled::PluginDependency {
    match known_plugin(id, host) {
        Some((name, default_on)) => kotone_script::bundled::PluginDependency {
            plugin: id.to_string(),
            name,
            installed: true,
            enabled: settings.plugin_enabled(id, default_on),
        },
        None => kotone_script::bundled::PluginDependency {
            plugin: id.to_string(),
            name: id.to_string(),
            installed: false,
            enabled: false,
        },
    }
}

/// 清单里声明的工具（ADR 067“内置的照清单里声明的”）：它自己 `[[tools]]` 里的，加上 `requires` / `uses` 里那些插件的
/// （`<插件 id>.*`）。
pub(crate) fn declared_tools(manifest: &kotone_plugin::Manifest) -> Vec<String> {
    manifest
        .tools
        .iter()
        .map(|t| t.name.clone())
        .chain(
            manifest
                .requires
                .iter()
                .chain(&manifest.uses)
                .map(|id| format!("{id}.*")),
        )
        .collect()
}

/// 同一时间只有一次重新交（[`refresh_in`]）：读设置、读文件、查触发、存实例全在这把锁里。
fn refreshing() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    &LOCK
}

/// 重新交一遍的本体（审查：几次刷新一起来时不能互相覆盖）。**拿着 [`refreshing`] 这把锁**读设置（`settings`）、读插件的文件、
/// 按事件目录（`events`）查触发、交给自动化库：后开始的一次一定在先开始的一次存完以后才读，旧的读数不会盖掉新的。
/// `between`：读完、存之前调一下（只给测试用来拉开读和存的间隔）。宿主不在（`host` 是 None）时宿主里的插件照上一次交的留着。
/// （以前还带一份旧插件表里的内置插件，宿主不在时只换它们的；表 ADR 068 收尾删了。）
#[cfg(test)]
pub(crate) fn refresh_in(
    host: Option<&PluginHost>,
    library: &kotone_script::library::AutomationLibrary,
    settings: &dyn Fn() -> Settings,
    events: &dyn Fn(&Settings) -> EventCatalog,
    between: &dyn Fn(),
) -> Result<bool, String> {
    refresh_keyed(host, library, settings, events, between).map(|(changed, _)| changed)
}

/// 新建的实例要绑的默认键：（实例 id, 键, 按一下 / 按住）。
pub(crate) type DefaultKey = (String, String, &'static str);

/// [`refresh_in`]，另外交回这一次新建的实例里要绑默认键的（[`DefaultKey`]）：只认 Kotone 自己带的插件（进程内的）写的 `hotkey.default_key`（ADR 070 第 2 期：语音输入的“语音输入”新装绑 CapsLock；第三方插件写了也不绑）。
/// 权限表是进程里那一份（`KOTONE_HOME`，[`refresh_keyed_at`]）。
#[cfg(test)]
pub(crate) fn refresh_keyed(
    host: Option<&PluginHost>,
    library: &kotone_script::library::AutomationLibrary,
    settings: &dyn Fn() -> Settings,
    events: &dyn Fn(&Settings) -> EventCatalog,
    between: &dyn Fn(),
) -> Result<(bool, Vec<DefaultKey>), String> {
    refresh_keyed_at(
        &kotone_core::settings::kotone_dir(),
        &kotone_core::known_games::games_or_library(),
        &|| kotone_core::permissions::store::table().into_table(),
        host,
        library,
        settings,
        events,
        between,
    )
}

/// [`refresh_keyed`]，权限表是 `home` 这个目录的（读 `table`、插件那一行记进 `home` 的表；`games` 是认得的游戏）：启动时、升级链测试
/// 调的是同一份（`startup::upgrade::instances`）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn refresh_keyed_at(
    home: &std::path::Path,
    games: &[kotone_core::known_games::KnownGame],
    table: &dyn Fn() -> kotone_core::permissions::Table,
    host: Option<&PluginHost>,
    library: &kotone_script::library::AutomationLibrary,
    settings: &dyn Fn() -> Settings,
    events: &dyn Fn(&Settings) -> EventCatalog,
    between: &dyn Fn(),
) -> Result<(bool, Vec<DefaultKey>), String> {
    let _only_one = refreshing().lock().unwrap_or_else(|p| p.into_inner());
    let settings = settings();
    let events = events(&settings);
    let note = |id: &str, name: &str, builtin: bool, tools: Vec<String>| {
        kotone_core::permissions::store::note_plugin_in(home, id, name, builtin, tools, games)
    };
    let bundles = match host {
        Some(host) => bundles_noted(host, &settings, &events, &table(), &note),
        // 宿主这会儿不在：宿主里那些插件照上一次交的留着（整份换掉会让它们的实例暂时从列表里消失）
        None => library.bundles(),
    };
    let kotones = |plugin: &str| host.is_some_and(|h| h.transport(plugin) == Some("in_process"));
    let wanted: Vec<DefaultKey> = bundles
        .iter()
        .filter(|b| kotones(&b.plugin))
        .flat_map(|b| {
            b.automations.iter().filter_map(|a| {
                let hotkey = a.hotkey.as_ref()?;
                let press = match hotkey.press {
                    kotone_script::bundled::Press::Tap => "tap",
                    kotone_script::bundled::Press::Hold => "hold",
                };
                Some((
                    kotone_script::bundled::instance_id(&b.plugin, &a.id),
                    hotkey.default_key.clone()?,
                    press,
                ))
            })
        })
        .collect();
    between();
    let (changed, created) = library.set_bundles_created(bundles)?;
    let keys = wanted
        .into_iter()
        .filter(|(id, _, _)| created.contains(id))
        .collect();
    Ok((changed, keys))
}

/// 要绑的默认键去掉 `skip` 里的实例（内置插件的钩子说不绑的，`plugins::host::builtin::after_instances_in`）。
pub(crate) fn except(keys: Vec<DefaultKey>, skip: &[String]) -> Vec<DefaultKey> {
    keys.into_iter()
        .filter(|(id, _, _)| !skip.contains(id))
        .collect()
}

/// 给新建的实例绑默认键（[`refresh_keyed`]）：热键表里加一条 `{key, automation, press}`（照说明的 `press`，
/// `startup::upgrade::default_key_binding`）。已经有绑这条自动化的不加；和别的热键冲突时设置那一头拒（ADR 063 的热键表统一查），
/// 记一行日志、不绑。
pub(crate) fn bind_default_keys(app: &AppHandle, keys: &[DefaultKey]) {
    for key in keys {
        let settings = app
            .state::<crate::SharedState>()
            .settings
            .read()
            .unwrap()
            .clone();
        let Some(bindings) = crate::startup::upgrade::default_key_binding(&settings, key) else {
            continue;
        };
        let (automation, key, _) = key;
        match crate::foundation::settings_cmd::update_settings_from_backend(
            app,
            serde_json::json!({"hotkeys": {"bindings": bindings}}),
        ) {
            Ok(_) => kotone_core::log::log(&format!("{automation} 新装：绑了默认键 {key}")),
            Err(why) => kotone_core::log::log(&format!(
                "{automation} 新装：默认键 {key} 没绑上（{why}），玩家可以在热键页自己绑"
            )),
        }
    }
}

/// 重新交一遍（同步：读文件、查触发、存实例，跑内置插件的钩子，绑默认键；`startup::upgrade::instances`，启动时 setup 里同步调一次，
/// 之后插件状态变了在另一个线程里调，[`refresh_soon`]）。界面收到 `kotone://automations-updated` 刷新。
pub fn refresh(app: &AppHandle) {
    let host = crate::plugins::host::host();
    let Ok(library) = super::library(app) else {
        return;
    };
    let Some(state) = app.try_state::<crate::SharedState>() else {
        return;
    };
    let home = kotone_core::settings::kotone_dir();
    let games = kotone_core::known_games::games_or_library();
    let game_keys = crate::foundation::hotkey_table_cmd::game_chat_keys();
    let table = || kotone_core::permissions::store::table().into_table();
    let in_process = |plugin: &str| host.and_then(|h| h.transport(plugin)) == Some("in_process");
    let context = crate::startup::upgrade::HookContext {
        home: &home,
        repo: &state.settings_repository,
        library: &library,
        table: &table,
        game_keys: &game_keys,
        games: &games,
        in_process: &in_process,
    };
    let settings = || state.settings.read().unwrap().clone();
    // 这一步崩了只记一笔（`startup::upgrade::guarded`），Kotone 照样起来
    let done =
        crate::startup::upgrade::guarded(&home, crate::startup::upgrade::STEP_INSTANCES, || {
            crate::startup::upgrade::instances(
                &context,
                host,
                &settings,
                &crate::foundation::bus::event_catalog,
            )
        });
    match done.unwrap_or_else(|| Err("这一步崩了（见 upgrade-notes.json）".into())) {
        Ok(done) => {
            for hook in &done.hooks {
                if let Some(saved) = &hook.saved {
                    let _ = app.emit("kotone://settings-changed", saved);
                    crate::plugins::voice_input::register_again(app, &state, hook.plugin);
                }
            }
            bind_default_keys(app, &done.default_keys)
        }
        Err(why) => kotone_core::log::log(&format!("插件带的自动化没存上：{why}")),
    }
    let _ = app.emit("kotone://automations-updated", ());
    super::hotkeys_follow(app);
    // 升级、装上 / 卸掉插件以后开关可能变了：告诉插件（收尾小修 11f）
    super::switches_follow(app);
}

/// 在另一个线程里合并防抖地重新交一遍（从插件宿主的回调、设置的事务里调，不在它们的锁里读文件）。
/// 高频插件状态变化（例如 OBS / 直播间插件重连）在 350ms 窗口内自动合并成一次，防止多线程并发刷盘和界面事件风暴。
pub fn refresh_soon(app: &AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static DIRTY: AtomicBool = AtomicBool::new(false);
    static WORKER_RUNNING: AtomicBool = AtomicBool::new(false);

    DIRTY.store(true, Ordering::SeqCst);
    if WORKER_RUNNING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("kotone-bundled-automations".into())
        .spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_millis(350));
            DIRTY.store(false, Ordering::SeqCst);
            refresh(&app);
            if !DIRTY.load(Ordering::SeqCst) {
                WORKER_RUNNING.store(false, Ordering::SeqCst);
                // 避免在 store(false) 与新一次 DIRTY=true 之间漏掉最后一次刷新
                if !DIRTY.load(Ordering::SeqCst)
                    || WORKER_RUNNING
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                {
                    break;
                }
            }
        });
    if spawned.is_err() {
        WORKER_RUNNING.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
pub(crate) mod tests;
