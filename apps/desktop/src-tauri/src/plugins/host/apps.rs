//! 插件的 MCP App（ADR 039 D5、066）：读它的 HTML、取素材，给回环代理（`apps_proxy.rs`，Kotone 自己显示）：插件关着、页面要的
//! 数据开关关着、页面还不是 App 时都没有。走插件桥的内置插件（[`read_builtin`]）和第三方插件（[`read_remote`]）各一条路；老插件表
//! 里的插件那一条（工具服务的 `resources/list` / `resources/read` 也走它）ADR 068 收尾跟着老表删了。
//!
//! **资源和素材的样子**（[`Resource`]、[`ResourceUi`]、[`Csp`]、[`Asset`]，ADR 068 收尾第 9d 期从老插件契约的 `resource`
//! 模块搬来，只有外壳在用）：
//! - 页面是一个 MCP App 资源（`text/html;profile=mcp-app`，[`APP_MIME`]）：Kotone（回环代理里的沙盒 iframe）显示它；
//! - 页面要连的外部地址写在 `_meta.ui.csp`（照 MCP Apps 规范 2026-01-26）：宿主从 `default-src 'none'` 开始，只放行这里声明的；
//!   写法检查照 `kotone_plugin::host::third_party::csp`（第三方的再去掉本机和局域网的地址）；
//! - 素材：页面在 Kotone 里经回环代理的 `/assets/<插件 id>/<路径>` 取；路径由宿主先过 `kotone_plugin::assets::valid_path`。

use std::sync::Arc;

use crate::plugins::plugins::{enabled, BoxFuture};
use kotone_core::settings::Settings;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Manager};

// ---------- 资源和素材的样子 ----------

/// MCP App 的 HTML 资源类型（MCP Apps 规范：`text/html;profile=mcp-app`）。
pub const APP_MIME: &str = "text/html;profile=mcp-app";

/// 页面要连的外部地址（MCP Apps `McpUiResourceCsp`）。每一项是一个源（`https://raw.communitydragon.org`）
/// 或主机（`cdn.example.com`、`https://*.example.com`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Csp {
    /// fetch / XHR / WebSocket（CSP `connect-src`）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect_domains: Vec<String>,
    /// 图片、脚本、样式、字体、音视频（`img-src`、`script-src`、`style-src`、`font-src`、`media-src`）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resource_domains: Vec<String>,
    /// 嵌套的 iframe（`frame-src`；不写 = 不许）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frame_domains: Vec<String>,
    /// `<base>`（`base-uri`；不写 = 只能是自己）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub base_uri_domains: Vec<String>,
}

impl Csp {
    pub fn is_empty(&self) -> bool {
        self.connect_domains.is_empty()
            && self.resource_domains.is_empty()
            && self.frame_domains.is_empty()
            && self.base_uri_domains.is_empty()
    }
}

/// 资源的 `_meta.ui`（MCP Apps `McpUiResourceMeta`；`permissions`、`domain` 这次不支持，宿主不给）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceUi {
    #[serde(default, skip_serializing_if = "Csp::is_empty")]
    pub csp: Csp,
    /// 要不要宿主给边框和底色（不写由宿主定）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefers_border: Option<bool>,
}

/// 一个 MCP App 资源：一个页面的完整 HTML。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    /// 页面地址（`ui://…`）。
    pub uri: String,
    /// [`APP_MIME`]。
    pub mime_type: String,
    /// 完整的 HTML5 文档（脚本、样式都内联，例如 Vite + `vite-plugin-singlefile` 打出来的单个文件）。
    pub text: String,
    pub ui: ResourceUi,
}

impl Resource {
    fn meta(&self) -> Option<Value> {
        let ui = serde_json::to_value(&self.ui).ok()?;
        (ui.as_object().is_some_and(|o| !o.is_empty())).then(|| json!({ "ui": ui }))
    }

    /// `resources/list` 的一项（MCP `Resource`）：`name` 是页面标题。工具服务的 `resources/list` 第 9c 期起不列插件的 App（没人
    /// 调它），只留给测试锁住 `_meta` 在列表和读取两处一样。
    #[cfg(test)]
    fn listing(&self, name: &str) -> Value {
        let mut out = Map::new();
        out.insert("uri".into(), json!(self.uri));
        out.insert("name".into(), json!(name));
        out.insert("mimeType".into(), json!(self.mime_type));
        if let Some(meta) = self.meta() {
            out.insert("_meta".into(), meta);
        }
        Value::Object(out)
    }

    /// `resources/read` 结果里 `contents` 的一项（MCP `TextResourceContents` + `_meta.ui`）。
    pub fn content(&self) -> Value {
        let mut out = Map::new();
        out.insert("uri".into(), json!(self.uri));
        out.insert("mimeType".into(), json!(self.mime_type));
        out.insert("text".into(), json!(self.text));
        if let Some(meta) = self.meta() {
            out.insert("_meta".into(), meta);
        }
        Value::Object(out)
    }
}

/// 一个素材文件（图片这类，经插件桥向插件要的）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// `image/png`、`image/webp`、`image/svg+xml`……
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

fn settings(app: &AppHandle) -> Settings {
    app.state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone()
}

/// 第三方插件（MCP 方案第 2 期）的一个 MCP App 页面：插件开着、页面是它给的（归属按“哪个服务器给的”记）。
/// 页面从服务器的 `resources/read` 取，CSP 用它声明的。`uri` 和 `slug`（代理路径里的那一段）给一个。
/// 第三方的页面只在 Kotone 里显示，不进工具服务的 `resources/list`。
pub async fn read_remote(
    app: &AppHandle,
    id: &str,
    uri: Option<&str>,
    slug: Option<&str>,
) -> Result<Resource, String> {
    let plugin = super::third_party::find(id).ok_or_else(|| format!("没有插件 {id}"))?;
    if !settings(app).plugin_enabled(id, true) {
        return Err(format!("「{id}」插件关着（在左侧栏的「插件」里可以打开）"));
    }
    let server = plugin.server().clone();
    let uri = match (uri, slug) {
        (Some(uri), _) => uri.to_string(),
        (None, Some(slug)) => server
            .uri_for_slug(slug)
            .ok_or_else(|| format!("「{id}」插件没有这个页面"))?,
        (None, None) => return Err("要写页面地址".into()),
    };
    super::third_party::read_app(&plugin, &uri).await
}

/// 哪个开着的第三方插件给了这个 `ui://` 地址。`plugin` 写了就只看它；没写、又有两个插件给了同一个地址时不猜。
pub fn remote_owner(
    settings: &Settings,
    uri: &str,
    plugin: Option<&str>,
) -> Result<String, String> {
    let owners: Vec<String> = super::third_party::plugins()
        .iter()
        .filter(|p| plugin.map_or(true, |id| p.id == id))
        .filter(|p| settings.plugin_enabled(&p.id, true))
        .filter(|p| p.server().owns_uri(uri))
        .map(|p| p.id.clone())
        .collect();
    match owners.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!("没有开着的插件给了 {uri}")),
        _ => Err(format!(
            "{uri} 有好几个插件都给了（{}），要写明是哪个插件的",
            owners.join("、")
        )),
    }
}

/// 回环代理里一个第三方插件的 App 从哪来。每次按 id 找插件（配置改了会换成新的插件，代理还是同一个）；没有素材。
pub struct RemoteSource {
    app: AppHandle,
    id: String,
}

impl RemoteSource {
    pub fn new(app: &AppHandle, id: &str) -> Arc<Self> {
        Arc::new(Self {
            app: app.clone(),
            id: id.to_string(),
        })
    }
}

impl super::apps_proxy::Source for RemoteSource {
    fn plugin(&self) -> &str {
        &self.id
    }

    fn resource(&self, page: &str) -> BoxFuture<'static, Result<Resource, String>> {
        let (app, id, page) = (self.app.clone(), self.id.clone(), page.to_string());
        Box::pin(async move { read_remote(&app, &id, None, Some(&page)).await })
    }

    fn asset(&self, _path: String) -> BoxFuture<'static, Option<Asset>> {
        Box::pin(async { None })
    }
}

/// 经插件桥读内置插件的一个页面素材：插件开着（和读页面同一个判断）、清单写了 `[ui] assets = true`；路径、扩展名、类型、大小
/// 由插件桥的宿主照 `kotone_plugin::assets` 查（只认 png / jpg / jpeg / webp / gif / svg，最多 8 MiB）。读不到的写进日志，回
/// None（代理回 404）。
pub async fn read_builtin_asset(app: &AppHandle, id: &str, path: &str) -> Option<Asset> {
    let adapter = super::builtin::entries().iter().find(|p| p.id == id)?;
    if !enabled(&settings(app), adapter) {
        return None;
    }
    asset_from_host(super::host()?, id, path).await
}

/// [`read_builtin_asset`] 里经插件桥那一段（开关已经看过）：清单写了 `[ui] assets = true` 才向插件要。单独拿出来，测试能拿
/// 一个真宿主走一遍“回环代理 → 插件桥 → 插件”。
pub async fn asset_from_host(
    host: &kotone_plugin::host::PluginHost,
    id: &str,
    path: &str,
) -> Option<Asset> {
    // 没写 `[ui] assets` 的插件没有素材（和以前一样回 404，不记日志）
    if !host.manifest(id)?.ui.is_some_and(|ui| ui.assets) {
        return None;
    }
    match host.read_asset(id, path).await {
        Ok(asset) => Some(Asset {
            mime_type: asset.mime_type,
            bytes: asset.bytes,
        }),
        Err(e) => {
            kotone_core::log::log(&format!("插件 {id} 的素材 {path} 没读到：{e}"));
            None
        }
    }
}

/// 走插件桥的内置插件（ADR 069 第 4 期起，例如游戏库的「游戏库」页）的 MCP App：地址是它清单里的整页 `[[pages]]`、卡片
/// `[[cards]]`、左侧栏底部的小页面 `[sidebar]`（`ui://<插件>/…`，[`kotone_plugin::Manifest::ui_uris`]），归属照清单认。
/// （第 4 步 4b 以前只认整页：卡片、侧栏小页面在桌面端打不开，卡片退回摘要。）
pub fn builtin_owner(uri: &str) -> Option<String> {
    super::builtin::BUILTINS.iter().find_map(|b| {
        let manifest = kotone_plugin::Manifest::from_toml(b.manifest).ok()?;
        manifest.ui_uris().contains(&uri).then_some(manifest.id)
    })
}

/// 读走插件桥的内置插件的一个页面：插件开着、页面是它清单里的、页面要的数据开关开着；HTML 经插件桥从插件读
/// （`resources/read`），CSP 照它声明的（和第三方一样过一遍公网地址的检查）。`uri` 和 `slug`（代理路径里的最后一段）给一个。
pub async fn read_builtin(
    app: &AppHandle,
    id: &str,
    uri: Option<&str>,
    slug: Option<&str>,
) -> Result<Resource, String> {
    read_builtin_in(&settings(app), super::host(), id, uri, slug).await
}

/// [`read_builtin`]，照给的设置和宿主（测试：开关关着的在读插件以前就拒）。
async fn read_builtin_in(
    settings: &Settings,
    host: Option<&kotone_plugin::host::PluginHost>,
    id: &str,
    uri: Option<&str>,
    slug: Option<&str>,
) -> Result<Resource, String> {
    let builtin = super::builtin::find(id).ok_or_else(|| format!("没有内置插件 {id}"))?;
    let manifest =
        kotone_plugin::Manifest::from_toml(builtin.manifest).map_err(|e| e.to_string())?;
    // 整页、卡片、侧栏小页面（[`builtin_owner`]）；数据开关（`needs`）只有整页有
    let found = builtin_page(&manifest, uri, slug)
        .ok_or_else(|| format!("「{}」插件没有这个页面", manifest.name))?;
    let page = manifest.pages.iter().find(|p| p.uri == found);
    let title = page.map(|p| p.title.clone()).unwrap_or_else(|| {
        manifest
            .cards
            .iter()
            .find(|c| c.uri == found)
            .map_or_else(|| manifest.name.clone(), |c| c.title.clone())
    });
    let adapter = super::builtin::entries()
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("没有内置插件 {id}"))?;
    if !enabled(settings, adapter) {
        return Err(format!(
            "「{}」插件关着（在左侧栏的「插件」里可以打开）",
            manifest.name
        ));
    }
    let source_on = |source: &str| {
        let by_default = manifest
            .sources
            .iter()
            .find(|s| s.id == source)
            .map_or(true, |s| s.enabled_by_default);
        settings.plugin_source_enabled(id, source, by_default)
    };
    if let Some(off) = page.and_then(|p| p.needs.iter().find(|s| !source_on(s))) {
        // 写开关在界面上的名字（8d-2b 审查：以前写的是 id）
        let name = manifest
            .sources
            .iter()
            .find(|s| &s.id == off)
            .map_or(off.as_str(), |s| s.name.as_str());
        return Err(format!(
            "「{}」插件的“{name}”关着，{found} 用不了",
            manifest.name
        ));
    }
    let host = host.ok_or("插件桥还没起来")?;
    let text = host
        .read_resource(id, &found)
        .await
        .map_err(|e| e.to_string())?;
    if text.mime_type.as_deref() != Some(APP_MIME) {
        return Err(format!("「{}」的“{title}”不是 App", manifest.name));
    }
    Ok(Resource {
        uri: found,
        mime_type: APP_MIME.to_string(),
        text: text.text,
        ui: super::third_party::resource_ui(text.meta.as_ref()).unwrap_or_default(),
    })
}

/// 回环代理路径里放的那一段（[`read_builtin`] 认回来）：页面地址的 [`kotone_plugin::host::third_party::page_slug`]。第 4 步 8d-2b
/// 以前放地址的最后一段——英雄联盟的结果卡片和整页同名（`ui://lol/cards/match` 和 `ui://lol/match`），卡片在桌面端打开成了整页。
pub(crate) fn builtin_slug(uri: &str) -> String {
    kotone_plugin::host::third_party::page_slug(uri)
}

/// 清单里的哪个页面：给了地址的照地址；给了代理路径里那一段的照 [`builtin_slug`] 认，认不出再照地址的最后一段（以前的路径，
/// 同名时整页在前）。
fn builtin_page(
    manifest: &kotone_plugin::Manifest,
    uri: Option<&str>,
    slug: Option<&str>,
) -> Option<String> {
    let uris = manifest.ui_uris();
    let found = match (uri, slug) {
        (Some(uri), _) => uris.into_iter().find(|u| *u == uri),
        (None, Some(slug)) => uris
            .iter()
            .find(|u| builtin_slug(u) == slug)
            .or_else(|| uris.iter().find(|u| u.rsplit('/').next() == Some(slug)))
            .copied(),
        (None, None) => None,
    };
    found.map(str::to_string)
}

/// 回环代理里一个走插件桥的内置插件的 App 从哪来（每次经插件桥读；清单写了 `[ui] assets = true` 的，素材也经插件桥读）。
pub struct BuiltinSource {
    app: AppHandle,
    id: String,
}

impl BuiltinSource {
    pub fn new(app: &AppHandle, id: &str) -> Arc<Self> {
        Arc::new(Self {
            app: app.clone(),
            id: id.to_string(),
        })
    }
}

impl super::apps_proxy::Source for BuiltinSource {
    fn plugin(&self) -> &str {
        &self.id
    }

    fn resource(&self, page: &str) -> BoxFuture<'static, Result<Resource, String>> {
        let (app, id, page) = (self.app.clone(), self.id.clone(), page.to_string());
        Box::pin(async move { read_builtin(&app, &id, None, Some(&page)).await })
    }

    /// 页面素材（第 4 步 8c）：回环代理已经照 `valid_asset_path` 查过路径；这里经插件桥向插件要（`ui://<id>/assets/<路径>`，
    /// [`read_builtin_asset`]）。
    fn asset(&self, path: String) -> BoxFuture<'static, Option<Asset>> {
        let (app, id) = (self.app.clone(), self.id.clone());
        Box::pin(async move { read_builtin_asset(&app, &id, &path).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 资源照 MCP Apps 的样子给出去（第 9d 期从老插件契约的 `resources_serialize_like_mcp_apps` 搬来，断言一条没改，另加一条
    /// `content` 整个的样子）。只给测试用的构造（`Resource::app` / `csp` / `prefers_border`）没搬，这里直接写字段。
    #[test]
    fn resources_serialize_like_mcp_apps() {
        let r = Resource {
            uri: "ui://kotone/lol/tier".into(),
            mime_type: APP_MIME.into(),
            text: "<!doctype html><html></html>".into(),
            ui: ResourceUi {
                csp: Csp {
                    resource_domains: vec!["https://raw.communitydragon.org".into()],
                    ..Csp::default()
                },
                prefers_border: Some(false),
            },
        };
        assert_eq!(
            r.listing("强度榜"),
            json!({
                "uri": "ui://kotone/lol/tier",
                "name": "强度榜",
                "mimeType": "text/html;profile=mcp-app",
                "_meta": {"ui": {"csp": {"resourceDomains": ["https://raw.communitydragon.org"]}, "prefersBorder": false}},
            })
        );
        let content = r.content();
        assert_eq!(
            content,
            json!({
                "uri": "ui://kotone/lol/tier",
                "mimeType": "text/html;profile=mcp-app",
                "text": "<!doctype html><html></html>",
                "_meta": {"ui": {"csp": {"resourceDomains": ["https://raw.communitydragon.org"]}, "prefersBorder": false}},
            })
        );
        assert_eq!(content["text"], "<!doctype html><html></html>");
        assert_eq!(content["mimeType"], APP_MIME);
        assert_eq!(
            content["_meta"]["ui"]["csp"]["resourceDomains"][0],
            "https://raw.communitydragon.org"
        );
        // 什么都没声明：不带 _meta
        let plain = Resource {
            uri: "ui://kotone/x/y".into(),
            mime_type: APP_MIME.into(),
            text: "<html></html>".into(),
            ui: ResourceUi::default(),
        };
        assert!(plain.content().get("_meta").is_none());
        assert!(plain.listing("y").get("_meta").is_none());
        // 读回来一样（宿主转发 `_meta.ui` 时）
        let back: ResourceUi = serde_json::from_value(content["_meta"]["ui"].clone()).unwrap();
        assert_eq!(back, r.ui);
    }

    /// 向回环代理发一个 GET（不连外网）：回状态码、小写的响应头、正文。
    async fn get(origin: &str, path: &str) -> (u16, String, Vec<u8>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let host = origin.trim_start_matches("http://");
        let mut stream = tokio::net::TcpStream::connect(host).await.unwrap();
        let request = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).await.unwrap();
        let split = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&reply[..split]).to_string();
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (
            status,
            head.to_ascii_lowercase(),
            reply[split + 4..].to_vec(),
        )
    }

    const LOL_CLIENT_APPS: [&str; 3] = [
        "ui://kotone/lol/match",
        "ui://kotone/lol/player",
        "ui://kotone/lol/game",
    ];
    /// 走插件桥的内置插件的整页、卡片、左侧栏底部的小页面都认得出是谁的（第 4 步 4b 以前只认整页：游戏语音的“她对队友说了”、
    /// 网易云的“登录过期”卡片和小播放条在桌面端打不开）；别的地址不认。
    #[test]
    fn builtin_cards_and_sidebar_pages_have_an_owner() {
        for (uri, id) in [
            ("ui://music/home", "music"),
            ("ui://music/mini", "music"),
            ("ui://music/cards/login", "music"),
            ("ui://game-voice/home", "game-voice"),
            ("ui://game-voice/cards/said", "game-voice"),
        ] {
            assert_eq!(builtin_owner(uri).as_deref(), Some(id), "{uri}");
        }
        for uri in [
            "ui://kotone/music/home",
            "ui://music/nope",
            "ui://kotone/lol/home",
        ] {
            assert_eq!(builtin_owner(uri), None, "{uri}");
        }
    }

    /// 第 4 步 8d-2b：英雄联盟的结果卡片和整页同名（`ui://lol/cards/match` 和 `ui://lol/match`……）。回环代理路径里放的那一段
    /// （[`builtin_slug`]）认得回同一个地址，卡片不会打开成整页；旧的路径（地址的最后一段）照旧认得整页。
    #[test]
    fn same_named_cards_and_pages_open_what_was_asked() {
        let manifest = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
        let uris: Vec<String> = manifest.ui_uris().iter().map(|u| u.to_string()).collect();
        for uri in &uris {
            let slug = builtin_slug(uri);
            assert!(
                !slug.is_empty()
                    && slug.len() <= 64
                    && slug
                        .chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "代理路径里放得下：{slug}"
            );
            assert_eq!(
                builtin_page(&manifest, None, Some(&slug)).as_deref(),
                Some(uri.as_str())
            );
            assert_eq!(
                builtin_page(&manifest, Some(uri), None).as_deref(),
                Some(uri.as_str())
            );
        }
        for page in ["match", "player", "game", "champion", "tier"] {
            let card = format!("ui://lol/cards/{page}");
            assert!(uris.contains(&card), "{card}");
            assert_ne!(
                builtin_slug(&card),
                builtin_slug(&format!("ui://lol/{page}"))
            );
            assert_eq!(
                builtin_page(&manifest, None, Some(page)).as_deref(),
                Some(format!("ui://lol/{page}").as_str()),
                "旧的路径照旧是整页"
            );
        }
        assert_eq!(builtin_page(&manifest, Some("ui://lol/nope"), None), None);
        assert_eq!(builtin_page(&manifest, None, Some("nope")), None);
    }

    /// 主页只依赖插件总开关，各数据页还要检查相应的数据源。
    ///
    /// 第 4 步 8d-2b：英雄联盟搬上插件桥，旧插件表空了，旧的地址（`ui://kotone/lol/…`）这条路不再给（插件页、卡片照
    /// `OLD_PAGES` 换成新地址，前端 `movedPage`）。页面照 0.2 清单经插件桥读（[`read_builtin`]，插件开着、页面的 `needs` 开着；
    /// 要真的应用，这里查清单）：每一页旧的数据开关照旧——主页不要开关；这局、战绩、单局详情要“读客户端数据”；英雄、强度榜要“用网上
    /// 的统计”；页面标题照旧。**和以前不一样**：只在推送里出现的选英雄、文字识别模型两页成了卡片（`ui://lol/cards/…`，自带的自动化
    /// 放的），卡片没有 `needs`（放不放卡片由自动化和工具照开关管）；强度榜 CSP 由插件的测试查（`app.rs` 的 `the_pages_are_apps`）。
    #[test]
    fn app_pages_follow_the_switches() {
        const HOME: &str = "ui://kotone/lol/home";
        // （以前这里先查旧的那条路一页都不给了：那条路 ADR 068 收尾跟着老插件表删了）
        // 新的：照 0.2 清单
        let manifest = kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap();
        let moved = |old: &str| {
            kotone_plugin_lol::OLD_PAGES
                .iter()
                .find(|(o, _)| *o == old)
                .map(|(_, new)| *new)
                .unwrap_or_else(|| panic!("{old} 没有新地址"))
        };
        let needs = |uri: &str| -> Option<Vec<String>> {
            manifest
                .pages
                .iter()
                .find(|p| p.uri == uri)
                .map(|p| p.needs.clone())
        };
        assert_eq!(needs(moved(HOME)), Some(vec![]), "主页只看插件总开关");
        for uri in LOL_CLIENT_APPS {
            assert_eq!(needs(moved(uri)), Some(vec!["client".to_string()]), "{uri}");
        }
        for uri in ["ui://kotone/lol/champion", "ui://kotone/lol/tier"] {
            assert_eq!(needs(moved(uri)), Some(vec!["stats".to_string()]), "{uri}");
        }
        for uri in [
            "ui://kotone/lol/champ-select",
            "ui://kotone/lol/augment-ocr",
        ] {
            let card = moved(uri);
            assert!(card.starts_with("ui://lol/cards/"), "{uri} → {card}");
            assert!(manifest.cards.iter().any(|c| c.uri == card), "{card}");
            assert_eq!(needs(card), None, "卡片没有 needs：{card}");
        }
        let title = |uri: &str| {
            manifest
                .pages
                .iter()
                .find(|p| p.uri == uri)
                .map(|p| p.title.clone())
        };
        assert_eq!(title("ui://lol/tier").as_deref(), Some("强度榜"));
        assert_eq!(title("ui://lol/player").as_deref(), Some("战绩"));
        // 设置是宿主的页面，不是 App（旧的设置页地址不在 OLD_PAGES 里：宿主认得它，打开插件页的设置，8d-2b 审查）
        assert!(manifest.ui_uris().iter().all(|u| !u.ends_with("/settings")));
        assert!(kotone_plugin_lol::OLD_PAGES
            .iter()
            .all(|(old, _)| *old != "ui://kotone/lol/settings"));
        // 原来的海克斯评分只是覆盖层，覆盖层去掉了（ADR 043 D7）：它从来不是页面
        assert!(manifest
            .ui_uris()
            .iter()
            .all(|u| !u.ends_with("/augment-scores")));
    }

    /// 8d-2b 审查：上面那条查清单，这条照真的读法走一遍 [`read_builtin`]（[`read_builtin_in`]，不起插件：开关的检查在读插件以前，
    /// 都过了时回“插件桥还没起来”）——数据开关关了读那一页被拒（写开关在界面上的名字）、不要那个开关的照旧过；插件关着哪一页
    /// 都读不到；代理路径里那一段（slug）同样判。外部宿主的 `resources/list` 里一直没有插件桥的页面。
    #[test]
    fn reading_a_bridged_page_follows_the_switches() {
        let read = |s: &Settings, uri: &str| {
            tauri::async_runtime::block_on(read_builtin_in(s, None, "lol", Some(uri), None))
                .map(|r| r.uri)
                .unwrap_err()
        };
        const PASSED: &str = "插件桥还没起来";
        let mut on = Settings::default();
        on.plugins.entry("lol".into()).or_default().enabled = Some(true);
        for uri in [
            "ui://lol/home",
            "ui://lol/match",
            "ui://lol/tier",
            "ui://lol/cards/match",
        ] {
            assert_eq!(read(&on, uri), PASSED, "{uri}");
        }
        assert!(read(&on, "ui://lol/nope").contains("没有这个页面"));

        let source_off = |source: &str| {
            let mut s = Settings::default();
            let p = s.plugins.entry("lol".into()).or_default();
            p.enabled = Some(true);
            p.sources.insert(source.into(), false);
            s
        };
        let no_client = source_off("client");
        for uri in ["ui://lol/match", "ui://lol/player", "ui://lol/game"] {
            assert_eq!(
                read(&no_client, uri),
                format!("「英雄联盟」插件的“读客户端数据”关着，{uri} 用不了")
            );
        }
        let by_slug = tauri::async_runtime::block_on(read_builtin_in(
            &no_client,
            None,
            "lol",
            None,
            Some(&builtin_slug("ui://lol/match")),
        ))
        .map(|r| r.uri)
        .unwrap_err();
        assert!(by_slug.contains("“读客户端数据”关着"), "{by_slug}");
        // 不要“读客户端数据”的照旧过：主页、统计的页、卡片（卡片没有 needs）
        for uri in ["ui://lol/home", "ui://lol/tier", "ui://lol/cards/match"] {
            assert_eq!(read(&no_client, uri), PASSED, "{uri}");
        }
        let no_stats = source_off("stats");
        for uri in ["ui://lol/champion", "ui://lol/tier"] {
            assert_eq!(
                read(&no_stats, uri),
                format!("「英雄联盟」插件的“用网上的统计”关着，{uri} 用不了")
            );
        }
        assert_eq!(read(&no_stats, "ui://lol/match"), PASSED);

        let mut off = Settings::default();
        off.plugins.entry("lol".into()).or_default().enabled = Some(false);
        for uri in ["ui://lol/home", "ui://lol/match", "ui://lol/cards/match"] {
            assert_eq!(
                read(&off, uri),
                "「英雄联盟」插件关着（在左侧栏的「插件」里可以打开）",
                "{uri}"
            );
        }
        // （以前还查插件桥的页面不进外部宿主的列表：那份列表只列老插件表里插件的 App，ADR 068 收尾删了，工具服务的
        // `resources/list` 一直是空的，`exits::tool_service`）
    }

    /// 哪些页面是 App，以前三处要一样（原则 16：边界写成测试）：
    /// - Rust：老插件表里插件的 `resource` 给不给（英雄联盟以前是 `plugins/lol/src/app.rs` 的 `APP_PAGES`）；
    /// - 前端：以前 `plugins/<id>/ui/index.ts` 的 `views` 里标了 `app: true` 的（宿主据此用 McpAppFrame 打开它；第 4 步 9e-1 删了
    ///   `PLUGIN_UI` 和视图的 `app`，插件的页面一律照 `ui://<插件 id>/…` 交给 McpAppFrame）；
    /// - 浏览器预览的模拟：以前 `apps/desktop/src/lib/ipc/pluginsMock.ts` 的 `APP_PAGES`（连它记的数据开关和清单的 `needs`）。
    ///
    /// 现在三处都没有了（见下面 8d-2b 那一段），这条测试守着它们别再冒出来：哪个内置插件又有了 `ui/index.ts` 就查它一页 App
    /// 也不标。
    ///
    /// 2026-11-25 前端和模拟标了五页、Rust 只有两页：真 Kotone 里战绩、单局详情、英雄打开就是“页面没有”，
    /// 浏览器预览和 Playwright 却照过。
    ///
    /// 第 4 步 8d-2b：最后一个（英雄联盟）也搬上了插件桥，旧插件表空了：三处都该一页没有。走插件桥的内置插件的页面是它清单里的
    /// （宿主照 `describe` 的 `pages` 打开），前端的 `ui/index.ts` 不再标 `app: true`，模拟里也不再有 `APP_PAGES`（英雄联盟的页面
    /// 照插件桥那一套模拟，`plugins/lol/e2e/mock.ts`）。
    #[test]
    fn app_pages_agree_with_the_frontend() {
        use std::collections::{BTreeMap, BTreeSet};
        use std::path::Path;

        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let read_file = |path: &Path| {
            std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}：{e}", path.display()))
        };
        // 地址 → 清单的 needs，所有内置插件做成 App 的页面；常量名 → 地址。以前从老插件表里的插件读（8d-2b 起老表空了，两份都是
        // 空的），老表 ADR 068 收尾删了：照旧是空的
        let rust_apps: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let all_constants: BTreeMap<String, Option<String>> = BTreeMap::new();
        for b in crate::plugins::host::builtin::BUILTINS {
            let id = kotone_plugin::Manifest::from_toml(b.manifest).unwrap().id;
            let index = repo.join("plugins").join(&id).join("ui").join("index.ts");
            if index.exists() {
                let constants = ts_ui_constants(&repo.join("plugins").join(&id).join("ui"));
                let front = ts_app_views(&read_file(&index), |name| constants.get(name).cloned());
                assert!(
                    front.is_empty(),
                    "走插件桥的「{id}」：{} 里不该再标 app: true（{front:?}）",
                    index.display()
                );
            }
        }

        let mock_path = repo.join("apps/desktop/src/lib/ipc/pluginsMock.ts");
        let mock = ts_mock_app_pages(&read_file(&mock_path), |name| {
            match all_constants.get(name) {
                Some(Some(uri)) => Some(uri.clone()),
                Some(None) => panic!("{name} 在好几个插件里是不同的地址，模拟里别用它"),
                None => None,
            }
        });
        assert_eq!(
            mock.keys().collect::<BTreeSet<_>>(),
            rust_apps.keys().collect::<BTreeSet<_>>(),
            "pluginsMock.ts 的 APP_PAGES 和插件的 resource（Rust）对不上"
        );
        for (uri, source) in &mock {
            assert_eq!(
                source.as_slice(),
                rust_apps[uri].as_slice(),
                "{uri}：pluginsMock.ts 记的数据开关和清单的 needs 对不上"
            );
        }
    }

    /// 去掉整行注释（`//`、`/*`、` *` 开头的行；`ui://` 里的 `//` 不算）。
    fn ts_strip_comment_lines(src: &str) -> String {
        src.lines()
            .filter(|line| {
                let t = line.trim_start();
                !(t.starts_with("//") || t.starts_with("/*") || t.starts_with('*'))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 从 `at` 起的字符串字面量（`"…"` 或 `'…'`）的内容。
    fn ts_string_at(src: &str) -> Option<String> {
        let quote = src.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let rest = &src[1..];
        rest.find(quote).map(|end| rest[..end].to_string())
    }

    /// `dir` 下（含子目录，不进 node_modules）`.ts` 文件里的 `export const NAME = "ui://…"`。
    fn ts_ui_constants(dir: &std::path::Path) -> std::collections::BTreeMap<String, String> {
        let mut out = std::collections::BTreeMap::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if path.file_name().is_some_and(|n| n != "node_modules") {
                        stack.push(path);
                    }
                    continue;
                }
                if path.extension() != Some(std::ffi::OsStr::new("ts")) {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                for line in text.lines() {
                    let Some(rest) = line.trim_start().strip_prefix("export const ") else {
                        continue;
                    };
                    let Some((name, value)) = rest.split_once('=') else {
                        continue;
                    };
                    let name = name.split(':').next().unwrap().trim();
                    if let Some(uri) = ts_string_at(value.trim_start()) {
                        if uri.starts_with("ui://") {
                            out.insert(name.to_string(), uri);
                        }
                    }
                }
            }
        }
        out
    }

    /// 对象字面量里一项的键：`[NAME]`（查常量）或 `"ui://…"`。`before` 是 `{` 前面的文字（以 `:` 结尾）。
    fn ts_key_before(before: &str, constant: &impl Fn(&str) -> Option<String>) -> String {
        let key = before
            .trim_end()
            .strip_suffix(':')
            .unwrap_or_else(|| panic!("看不懂这一项的键：…{}", tail(before)))
            .trim_end();
        if let Some(inner) = key.strip_suffix(']') {
            let name = inner[inner.rfind('[').expect("[NAME]") + 1..].trim();
            return constant(name).unwrap_or_else(|| {
                panic!("找不到常量 {name}（要是 export const {name} = \"ui://…\"）")
            });
        }
        if let Some(inner) = key.strip_suffix('"').or_else(|| key.strip_suffix('\'')) {
            let start = inner.rfind(['"', '\'']).expect("字符串键");
            return inner[start + 1..].to_string();
        }
        panic!("看不懂这一项的键：…{}", tail(key))
    }

    fn tail(s: &str) -> &str {
        let start = s.char_indices().rev().nth(60).map_or(0, |(i, _)| i);
        &s[start..]
    }

    /// `ui/index.ts` 里标了 `app: true` 的页面（`[PAGE_X]: { app: true, … }`，可以跨行）。
    fn ts_app_views(
        src: &str,
        constant: impl Fn(&str) -> Option<String>,
    ) -> std::collections::BTreeSet<String> {
        let src = ts_strip_comment_lines(src);
        let mut out = std::collections::BTreeSet::new();
        for (at, _) in src.match_indices("app:") {
            let after = src[at + 4..].trim_start();
            let word_before = src[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '$');
            if word_before || !after.starts_with("true") {
                continue;
            }
            // 往回找包着它的 `{`
            let mut depth = 0usize;
            let brace = src[..at]
                .char_indices()
                .rev()
                .find(|&(_, c)| match c {
                    '}' => {
                        depth += 1;
                        false
                    }
                    '{' if depth == 0 => true,
                    '{' => {
                        depth -= 1;
                        false
                    }
                    _ => false,
                })
                .map(|(i, _)| i)
                .expect("app: true 外面没有 {");
            out.insert(ts_key_before(&src[..brace], &constant));
        }
        out
    }

    /// 模拟资源的地址和所需的数据开关。没有额外开关的页面记作 `null`。
    fn ts_mock_app_pages(
        src: &str,
        constant: impl Fn(&str) -> Option<String>,
    ) -> std::collections::BTreeMap<String, Option<String>> {
        let src = ts_strip_comment_lines(src);
        // 第 4 步 8d-2b 起旧插件表空了，模拟里可以没有这一张表（= 一页没有）
        let Some(at) = src.find("const APP_PAGES") else {
            return std::collections::BTreeMap::new();
        };
        let open = at + src[at..].find('{').expect("APP_PAGES = {");
        let close = open + src[open..].find('}').expect("APP_PAGES 的 }");
        let mut out = std::collections::BTreeMap::new();
        for item in src[open + 1..close].split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            let colon = if item.starts_with('[') {
                item.find("]:").map(|i| i + 1)
            } else {
                item.find("\":").or_else(|| item.find("':")).map(|i| i + 1)
            }
            .unwrap_or_else(|| panic!("看不懂 APP_PAGES 的这一项：{item}"));
            let uri = ts_key_before(&item[..=colon], &constant);
            let value = item[colon + 1..].trim();
            let source = match value {
                "null" => None,
                _ => Some(
                    ts_string_at(value).unwrap_or_else(|| panic!("看不懂 APP_PAGES 的值：{item}")),
                ),
            };
            out.insert(uri, source);
        }
        out
    }

    /// 回环代理的 `/assets/<插件>/<路径>` 先查路径，插件桥的宿主再查一遍：第 4 步 8c 起两边各一份规矩（回环代理照老插件契约的
    /// `valid_asset_path`，插件桥照 `kotone_plugin::assets::valid_path`），这条测试对拍两份一样。ADR 068 收尾第 9d 期删了老契约，
    /// 回环代理也用 `kotone_plugin::assets::valid_path`（只剩一份）：对拍改成逐条写明这一份的结果（同一批路径一个不少，结果就是
    /// 以前两份共同的结果），并查回环代理用的确实是它（`apps_proxy` 里的 `valid_asset_path`）。
    #[test]
    fn the_proxy_and_the_bridge_agree_on_asset_paths() {
        let mut good: Vec<String> = ["a.png", "champ/Ahri.webp", "x_y-z.1.svg"]
            .iter()
            .map(|p| p.to_string())
            .collect();
        good.push(format!("{}.png", "a".repeat(252)));
        let mut bad: Vec<String> = [
            "",
            "..",
            ".",
            "../a.png",
            "a/../b.png",
            "./a.png",
            "/a.png",
            "a//b.png",
            "a/",
            "C:/a.png",
            "a\\b.png",
            "a b.png",
            "a.png?x",
            "%2e%2e/a.png",
            "图.png",
            "a\u{0}.png",
        ]
        .iter()
        .map(|p| p.to_string())
        .collect();
        bad.push(format!("{}.png", "a".repeat(253)));
        for path in &good {
            assert!(kotone_plugin::assets::valid_path(path), "{path:?}");
            assert!(super::super::apps_proxy::valid_asset_path(path), "{path:?}");
        }
        for path in &bad {
            assert!(!kotone_plugin::assets::valid_path(path), "{path:?}");
            assert!(
                !super::super::apps_proxy::valid_asset_path(path),
                "{path:?}"
            );
        }
    }

    /// 客户端没开时问 CommunityDragon（这里是本机的假服务器，`KOTONE_LOL_CDRAGON`，不连真网），
    /// 第二次走磁盘缓存；三个前缀以外的路径插件不放行，假服务器也没被问到。第 4 步 8d-2b 英雄联盟搬上插件桥：以前这条走老插件表
    /// （`Plugin::asset`，宿主是替身），现在走和 [`BuiltinSource`] 同一段经桥读法（[`asset_from_host`]：回环代理 → 插件桥 →
    /// 英雄联盟插件），插件找客户端的进程用替身（一个都没有，不碰真客户端），缓存在插件桥给的数据目录里。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_proxy_takes_lol_assets_from_the_plugin() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use kotone_plugin::host::{HostConfig, Launch, NoServices, PluginHost};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        /// 找不到客户端（不碰这台电脑上真的英雄联盟）。
        struct NoClient;
        impl kotone_plugin_lol::Processes for NoClient {
            fn ids(&self, _: &str) -> Vec<u32> {
                Vec::new()
            }
            fn command_line(&self, _: u32) -> Option<String> {
                None
            }
        }
        fn server() -> kotone_plugin::sdk::PluginServer {
            kotone_plugin_lol::server_with(
                Arc::new(NoClient),
                kotone_plugin_lol::plugin::default_switch(),
            )
        }

        /// 和 `BuiltinSource` 一样经插件桥要素材（少了读设置里的插件开关：这里插件一直开着）。
        struct LolSource(PluginHost);
        impl crate::plugins::host::apps_proxy::Source for LolSource {
            fn plugin(&self) -> &str {
                "lol"
            }
            fn resource(&self, _: &str) -> BoxFuture<'static, Result<Resource, String>> {
                Box::pin(async { Err("这个测试只取素材".into()) })
            }
            fn asset(&self, path: String) -> BoxFuture<'static, Option<Asset>> {
                let host = self.0.clone();
                Box::pin(async move { asset_from_host(&host, "lol", &path).await })
            }
        }

        // 本机的假 CommunityDragon：只有阿狸的头像（一段 PNG 文件头，不是拳头的图）
        let png = b"\x89PNG\r\n\x1a\nfake".to_vec();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(AtomicUsize::new(0));
        let (served, count) = (png.clone(), asked.clone());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                let mut buf = vec![0u8; 4096];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                let reply = if path
                    == "/latest/plugins/rcp-be-lol-game-data/global/default/v1/champion-icons/103.png"
                {
                    let mut r = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        served.len()
                    )
                    .into_bytes();
                    r.extend_from_slice(&served);
                    r
                } else {
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
                };
                let _ = socket.write_all(&reply).await;
                let _ = socket.shutdown().await;
            }
        });
        // 这个测试进程里只有这里用英雄联盟的素材层（它第一次用时读这个变量）
        std::env::set_var(
            "KOTONE_LOL_CDRAGON",
            format!("http://127.0.0.1:{port}/latest"),
        );
        let home = tempfile::tempdir().unwrap();
        let host = PluginHost::with_runtime(
            HostConfig::new(home.path(), "0.2.0-test"),
            Arc::new(NoServices),
            Arc::new(kotone_core::bus::Bus::default()),
            tokio::runtime::Handle::current(),
        );
        host.add(
            kotone_plugin::Manifest::from_toml(kotone_plugin_lol::MANIFEST).unwrap(),
            Launch::in_process(server),
        )
        .unwrap();
        let dir = home.path().join("plugins").join("lol").join("data");
        let proxy =
            crate::plugins::host::apps_proxy::Proxy::start(Arc::new(LolSource(host.clone())))
                .await
                .unwrap();
        // 素材地址：沙盒页地址里的 `/sandbox/lol/<页面>` 换成 `/assets/lol/`
        let sandbox = proxy.sandbox_url("tier");
        let base = sandbox
            .strip_prefix(&proxy.origin())
            .unwrap()
            .replace("/sandbox/lol/tier", "/assets/lol/");
        let icon = format!("{base}lol-game-data/assets/v1/champion-icons/103.png");

        let (status, head, body) = get(&proxy.origin(), &icon).await;
        assert_eq!(status, 200, "{head}");
        assert!(head.contains("content-type: image/png"), "{head}");
        assert_eq!(body, png);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        // 第二次：磁盘缓存，不再问
        let (status, _, body) = get(&proxy.origin(), &icon).await;
        assert_eq!((status, body), (200, png.clone()));
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        assert_eq!(dir.join("asset-cache").read_dir().unwrap().count(), 1);
        // 代理的写法检查过得了、插件不放行的（客户端的别的接口、不是图片）：404，假服务器没被问
        for refused in [
            "lol-champ-select/v1/session.png",
            "lol-game-data/assets/v1/champion-summary.json",
        ] {
            let (status, _, _) = get(&proxy.origin(), &format!("{base}{refused}")).await;
            assert_eq!(status, 404, "{refused}");
        }
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        // 哪儿都没有的图：404
        let (status, _, _) = get(
            &proxy.origin(),
            &format!("{base}lol-game-data/assets/v1/champion-icons/999999.png"),
        )
        .await;
        assert_eq!(status, 404);
        host.shutdown().await;
    }

    /// 第 4 步 8c 评审：内置插件页面的素材经“回环代理 → 插件桥 → 插件”读得到（png、svg），带素材的 CSP 和 nosniff；越界的
    /// 路径、不认的扩展名、内容和扩展名对不上的（png 里是网页、svg 引用外面的东西）都是 404。外壳的测试造不出 AppHandle，
    /// 来源用和 [`BuiltinSource`] 同一段经桥读法（[`asset_from_host`]）；插件开关那一段在 [`read_builtin_asset`] 里。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn built_in_page_assets_come_through_the_proxy_and_the_bridge() {
        use kotone_plugin::host::{HostConfig, Launch, NoServices, PluginHost};
        use kotone_plugin::sdk::PluginServer;

        const PICS: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "pics"
name = "图片测试"
version = "0.1.0"
activation = "on_demand"

[[pages]]
uri = "ui://pics/main"
title = "图片"

[ui]
assets = true
"#;
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake";
        const SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect fill="#C89B3C"/></svg>"##;
        fn server() -> PluginServer {
            PluginServer::from_toml(PICS)
                .unwrap()
                .app("ui://pics/main", "<p>图片</p>")
                .assets(|_bridge, path: String| async move {
                    let bytes: &[u8] = match path.as_str() {
                        "logo.png" | "fake.svg" => PNG,
                        "icons/crest.svg" => SVG,
                        "fake.png" => b"<html><script>alert(1)</script></html>",
                        "far.svg" => b"<svg><image href=\"https://example.com/x.png\"/></svg>",
                        _ => return None,
                    };
                    kotone_plugin::assets::Asset::for_path(&path, bytes.to_vec())
                })
        }

        /// 和 `BuiltinSource` 一样经插件桥要素材（少了读设置里的插件开关：这里插件一直开着）。
        struct PicsSource(PluginHost);
        impl crate::plugins::host::apps_proxy::Source for PicsSource {
            fn plugin(&self) -> &str {
                "pics"
            }
            fn resource(&self, _: &str) -> BoxFuture<'static, Result<Resource, String>> {
                Box::pin(async { Err("这个测试只取素材".into()) })
            }
            fn asset(&self, path: String) -> BoxFuture<'static, Option<Asset>> {
                let host = self.0.clone();
                Box::pin(async move { asset_from_host(&host, "pics", &path).await })
            }
        }

        let home = tempfile::tempdir().unwrap();
        let host = PluginHost::with_runtime(
            HostConfig::new(home.path(), "0.2.0-test"),
            Arc::new(NoServices),
            Arc::new(kotone_core::bus::Bus::default()),
            tokio::runtime::Handle::current(),
        );
        host.add(
            kotone_plugin::Manifest::from_toml(PICS).unwrap(),
            Launch::in_process(server),
        )
        .unwrap();
        let proxy =
            crate::plugins::host::apps_proxy::Proxy::start(Arc::new(PicsSource(host.clone())))
                .await
                .unwrap();
        let base = proxy
            .sandbox_url("main")
            .strip_prefix(&proxy.origin())
            .unwrap()
            .replace("/sandbox/pics/main", "/assets/pics/");
        let csp = crate::plugins::host::apps_proxy::ASSET_CSP.to_ascii_lowercase();

        for (path, mime, body) in [
            ("logo.png", "image/png", PNG),
            ("icons/crest.svg", "image/svg+xml", SVG),
        ] {
            let (status, head, got) = get(&proxy.origin(), &format!("{base}{path}")).await;
            assert_eq!(status, 200, "{path}: {head}");
            assert!(head.contains(&format!("content-type: {mime}")), "{head}");
            assert!(
                head.contains(&format!("content-security-policy: {csp}")),
                "{head}"
            );
            assert!(head.contains("x-content-type-options: nosniff"), "{head}");
            assert_eq!(got, body, "{path}");
        }
        for refused in [
            "fake.png",
            "fake.svg",
            "far.svg",
            "none.png",
            "logo.html",
            "../logo.png",
            "icons/../logo.png",
            "%2e%2e/logo.png",
        ] {
            let (status, head, _) = get(&proxy.origin(), &format!("{base}{refused}")).await;
            assert_eq!(status, 404, "{refused}: {head}");
        }
        host.shutdown().await;
    }
}
