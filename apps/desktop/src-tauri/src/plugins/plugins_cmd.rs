//! 插件的命令（ADR 038；接口约定见 `src/lib/plugins.ts`）：插件清单和开关、插件页面调本插件的工具、
//! 打开插件的 MCP App（ADR 039 D5；内置老插件、走插件桥的内置插件、第三方插件三种）。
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
/// 放的东西能标“玩家开的”（ADR 062，[`super::gate`]）。只记内置插件（走插件桥的内置插件也记：第 4 步 4a 的音乐页点放歌标“玩家
/// 开的”）。6b 以前还能替玩家对她说一句（`Host::player_says`，同传页面的开始 / 停止），换成首页跑同传自带的自动化以后删了。
#[tauri::command]
pub fn plugin_page_clicked(plugin: String) {
    if super::plugins::builtins().any(|p| p.manifest().id == plugin) {
        super::gate::page_clicks().record(&plugin, std::time::Instant::now());
    }
}

/// MCP App 要下载的文件（MCP Apps 的 `ui/download-file`）最大多少字节。
const MAX_DOWNLOAD_BYTES: usize = 8 * 1024 * 1024;

/// 把 App 交来的文件存到玩家在保存对话框里选的地方（MCP Apps `ui/download-file`：界面先弹对话框，玩家选了才调这里；App 自己
/// 碰不到路径）。`text` 和 `base64` 给一个。
#[tauri::command]
pub fn plugin_save_download(
    path: String,
    text: Option<String>,
    base64: Option<String>,
) -> Result<usize, String> {
    let bytes = match (text, base64) {
        (Some(text), None) => text.into_bytes(),
        (None, Some(data)) => decode_base64(&data).ok_or("文件内容不是 base64")?,
        _ => return Err("要给 text 或 base64，给一个".into()),
    };
    if bytes.len() > MAX_DOWNLOAD_BYTES {
        return Err(format!(
            "文件太大（{} 字节，最多 {MAX_DOWNLOAD_BYTES}）",
            bytes.len()
        ));
    }
    std::fs::write(&path, &bytes).map_err(|e| format!("写入 {path} 失败：{e}"))?;
    Ok(bytes.len())
}

/// 标准 base64（空白忽略，`=` 补齐可有可无）。
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut buffer, mut bits, mut ended) = (0u32, 0u32, false);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace()) {
        if c == b'=' {
            ended = true;
            continue;
        }
        if ended {
            return None;
        }
        buffer = (buffer << 6) | ALPHABET.iter().position(|a| *a == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(out)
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
    // 走插件桥的内置插件（ADR 069 第 4 期起，游戏库）：只读它清单里的页面
    if super::host::builtin::find(&plugin).is_some() {
        return Ok(
            super::host::apps::read_builtin(&app, &plugin, Some(&uri), None)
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
    if let Some(id) = super::host::apps::builtin_owner(&uri) {
        if plugin.as_deref().is_some_and(|p| p != id) {
            return Err(format!("{uri} 是 {id} 的页面"));
        }
        return builtin_app(&app, &uri, &id).await;
    }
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

/// 走插件桥的内置插件的一个 MCP App（ADR 069 第 4 期起，「游戏库」页）：读一次（插件开着、是它清单里的页面、是网页）、起它的
/// 回环代理、给沙盒代理页的地址（路径里放页面地址的最后一段）。
async fn builtin_app(app: &AppHandle, uri: &str, id: &str) -> Result<Value, String> {
    let resource = super::host::apps::read_builtin(app, id, Some(uri), None).await?;
    let source = super::host::apps::BuiltinSource::new(app, id);
    let proxy = app
        .state::<super::host::apps_proxy::Proxies>()
        .get(source)
        .await?;
    Ok(json!({
        "plugin": id,
        "uri": uri,
        // 路径里放 `builtin_slug`（第 4 步 8d-2b：英雄联盟的卡片和整页同名，放最后一段会打开成整页）
        "sandboxUrl": proxy.sandbox_url(&super::host::apps::builtin_slug(uri)),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// App 下载的文件：文字或 base64 原样写到玩家选的地方；两个都给、都不给、不是 base64、太大的不写。
    #[test]
    fn app_downloads_are_written_where_the_player_chose() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("游戏.json");
        let path = file.to_string_lossy().into_owned();
        assert_eq!(
            plugin_save_download(path.clone(), Some("{\"a\": 1}".into()), None),
            Ok(8)
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"a\": 1}");
        assert_eq!(
            plugin_save_download(path.clone(), None, Some("Zm9vYmFy".into())),
            Ok(6)
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"foobar");
        assert_eq!(decode_base64("Zm8"), Some(b"fo".to_vec()));
        assert!(plugin_save_download(path.clone(), None, None).is_err());
        assert!(plugin_save_download(path.clone(), Some("x".into()), Some("eA==".into())).is_err());
        assert!(plugin_save_download(path.clone(), None, Some("不是".into())).is_err());
        let big = "x".repeat(MAX_DOWNLOAD_BYTES + 1);
        assert!(plugin_save_download(path, Some(big), None)
            .unwrap_err()
            .contains("太大"));
        assert_eq!(std::fs::read(&file).unwrap(), b"foobar", "没写的不动原文件");
    }
}
