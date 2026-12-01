//! 插件的命令（ADR 038；接口约定见 `src/lib/plugins.ts`）：插件清单和开关、插件页面调本插件的工具、
//! 打开插件的 MCP App（ADR 039 D5）。
//! 开关本身走设置（`plugins.<id>.enabled` / `sources.<开关>`），这里不另开命令。

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

/// 全部插件：清单、开着没有、数据开关、工具（名字、给谁、页面、现在能不能用）。
#[tauri::command]
pub fn plugins_list(app: AppHandle) -> Value {
    super::plugins::list(&app)
}

/// 插件页面调本插件的工具（`visible_to` 里有“页面”的才行，只给页面用的也能调）：`plugin` 是界面按页面记的插件（MCP App
/// 是宿主绑定 iframe 的那个），走插件桥的插件记为玩家在页面上点的（ADR 066，[`super::plugins::call_from_page`]）。
/// 结果：`{content, structuredContent?, ui?}`。
#[tauri::command]
pub async fn plugin_call(
    app: AppHandle,
    plugin: String,
    tool: String,
    arguments: Option<Value>,
) -> Result<Value, String> {
    let arguments = arguments.unwrap_or_else(|| Value::Object(Default::default()));
    let result = super::plugins::call_from_page(&app, &plugin, &tool, &arguments).await?;
    serde_json::to_value(result).map_err(|e| e.to_string())
}

/// 玩家刚在这个插件的页面上点了一下（界面在插件页面上点击时发，ADR 061 第 3 期）：宿主记下，3 秒内这个插件的页面调用里
/// 能替玩家对她说一句（`Host::player_says`，用一次就没了，[`super::gate`]）。只记内置插件（第三方插件拿不到 `player_says`）。
#[tauri::command]
pub fn plugin_page_clicked(plugin: String) {
    if super::plugins::registry()
        .iter()
        .any(|p| p.manifest().id == plugin)
    {
        super::gate::page_clicks().record(&plugin, std::time::Instant::now());
    }
}

/// App 读自己插件的资源（MCP Apps 的 `resources/read`，桥转过来）：`contents` 的一项。`plugin` 是宿主按 iframe
/// 绑定的插件（不是页面说的），别的插件的资源不给。
#[tauri::command]
pub async fn plugin_resource(app: AppHandle, plugin: String, uri: String) -> Result<Value, String> {
    // 第三方插件（MCP 方案第 2 期）：只读它自己给的页面
    if super::host::third_party::is_remote(&plugin) {
        return Ok(
            super::host::apps::read_remote(&app, &plugin, Some(&uri), None)
                .await?
                .content(),
        );
    }
    if super::host::apps::owner(&uri).map(|p| p.manifest().id.as_str()) != Some(plugin.as_str()) {
        return Err(format!("{plugin} 的页面不能读 {uri}"));
    }
    let settings = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    Ok(super::host::apps::read(&settings, &uri)?.content())
}

/// 打开插件的一个 MCP App（`ui://kotone/<插件>/<页面>`，ADR 039 D5）：回环代理上沙盒代理页的地址（每个插件一个源，
/// 第一次时才起代理）和资源的 `_meta.ui`（`csp`、`prefersBorder`）。前端的 App 容器把 iframe 指到 `sandboxUrl`，
/// 照 MCP Apps 规范握手；App 调工具时宿主按这里的 `plugin` 绑定调用方，不信页面传来的。
/// 插件或页面要的数据开关关着、页面还不是 App 时报错。
///
/// 第三方插件的 App（MCP 方案第 2 期）：`ui://` 不限于 `ui://kotone/`，按“哪个服务器给的”认归属（`plugin` 写了就
/// 只看它）；页面从服务器取，CSP 用它声明的；代理路径里放地址的 `page_slug`。
#[tauri::command]
pub async fn plugin_app(
    app: AppHandle,
    uri: String,
    plugin: Option<String>,
) -> Result<Value, String> {
    if !uri.starts_with("ui://kotone/") {
        return remote_app(&app, &uri, plugin.as_deref()).await;
    }
    let settings = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    let resource = super::host::apps::read(&settings, &uri)?;
    let plugin = super::host::apps::owner(&uri).ok_or_else(|| format!("没有资源 {uri}"))?;
    let page = uri.rsplit('/').next().unwrap_or_default();
    let source = super::host::apps::PluginSource::new(&app, plugin);
    let proxy = app
        .state::<super::host::apps_proxy::Proxies>()
        .get(source)
        .await?;
    Ok(json!({
        "plugin": plugin.manifest().id,
        "uri": uri,
        "sandboxUrl": proxy.sandbox_url(page),
        "ui": resource.ui,
    }))
}

/// 第三方插件的一个 MCP App：读一次（看得到、是网页）、起它的回环代理、给沙盒代理页的地址。
async fn remote_app(app: &AppHandle, uri: &str, plugin: Option<&str>) -> Result<Value, String> {
    let settings = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    let id = super::host::apps::remote_owner(&settings, uri, plugin)?;
    let resource = super::host::apps::read_remote(app, &id, Some(uri), None).await?;
    let source = super::host::apps::RemoteSource::new(app, &id);
    let proxy = app
        .state::<super::host::apps_proxy::Proxies>()
        .get(source)
        .await?;
    Ok(json!({
        "plugin": id,
        "uri": uri,
        "sandboxUrl": proxy.sandbox_url(&kotone_plugin::host::third_party::page_slug(uri)),
        "ui": resource.ui,
    }))
}
