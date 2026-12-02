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

use kotone_core::catalog::EventCatalog;
use kotone_core::settings::Settings;
use kotone_plugin::host::PluginHost;
use kotone_script::bundled::{parse, PluginBundle};
use kotone_script::triggers::validate_trigger;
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
    if !settings.plugin_enabled(plugin, true) {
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
pub(crate) fn bundles_with(
    host: &PluginHost,
    settings: &Settings,
    events: &EventCatalog,
    table: &kotone_core::permissions::Table,
) -> Vec<PluginBundle> {
    let mut out = Vec::new();
    for id in host.ids() {
        let Some(manifest) = host.manifest(&id) else {
            continue;
        };
        // 权限表“插件带的自动化”那一行记下名字、是不是 Kotone 自己带的、清单里声明的工具（ADR 067 第 3 期；玩家改的不动）。
        // 不带自动化的第三方插件也有一行（只有第一档：点了“好”它才能问玩家）
        kotone_core::permissions::store::note_plugin(
            &id,
            &manifest.name,
            host.transport(&id) == Some("in_process"),
            declared_tools(&manifest),
        );
        let files = host.automation_files(&id);
        if files.is_empty() {
            continue;
        }
        // 用热键触发的要在清单里声明热键资源（和 `plugin validate` 一样）
        let hotkey_declared = manifest
            .resources
            .iter()
            .any(|r| r.kind == kotone_plugin::manifest::ResourceKind::Hotkey);
        let mut automations = Vec::new();
        for file in files
            .into_iter()
            .take(kotone_script::bundled::MAX_PER_PLUGIN)
        {
            let parsed = file
                .text
                .and_then(|text| parse(&id, &file.stem, &text, hotkey_declared))
                .and_then(|mut bundled| {
                    if let Some(on) = &bundled.on {
                        bundled.on = Some(validate_trigger(on, events)?);
                    }
                    Ok(bundled)
                });
            match parsed {
                Ok(bundled) => automations.push(bundled),
                Err(why) => kotone_core::log::log(&format!(
                    "插件 {id} 带的自动化 automations/{}.luau 没读进来：{why}",
                    file.stem
                )),
            }
        }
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
/// `between`：读完、存之前调一下（只给测试用来拉开读和存的间隔）。
pub(crate) fn refresh_in(
    host: &PluginHost,
    library: &kotone_script::library::AutomationLibrary,
    settings: &dyn Fn() -> Settings,
    events: &dyn Fn(&Settings) -> EventCatalog,
    between: &dyn Fn(),
) -> Result<bool, String> {
    let _only_one = refreshing().lock().unwrap_or_else(|p| p.into_inner());
    let settings = settings();
    let bundles = bundles_in(host, &settings, &events(&settings));
    between();
    library.set_bundles(bundles)
}

/// 重新交一遍（同步：读文件、查触发、存实例）。界面收到 `kotone://automations-updated` 刷新。
pub fn refresh(app: &AppHandle) {
    let Some(host) = crate::plugins::host::host() else {
        return;
    };
    let Ok(library) = super::library(app) else {
        return;
    };
    let settings = || {
        app.try_state::<crate::SharedState>()
            .map(|state| state.settings.read().unwrap().clone())
            .unwrap_or_default()
    };
    if let Err(why) = refresh_in(
        host,
        &library,
        &settings,
        &crate::plugins::game_library::games::event_catalog,
        &|| {},
    ) {
        kotone_core::log::log(&format!("插件带的自动化没存上：{why}"));
    }
    let _ = app.emit("kotone://automations-updated", ());
    super::hotkeys_follow(app);
}

/// 在另一个线程里重新交一遍（从插件宿主的回调、设置的事务里调，不在它们的锁里读文件）。
pub fn refresh_soon(app: &AppHandle) {
    let app = app.clone();
    let _ = std::thread::Builder::new()
        .name("kotone-bundled-automations".into())
        .spawn(move || refresh(&app));
}

#[cfg(test)]
pub(crate) mod tests;
