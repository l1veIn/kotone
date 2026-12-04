//! 英雄联盟的 MCP App（ADR 039 D5、D6；MCP 方案第 5 期）：页面是 `app/` 里独立的 HTML（Vite + Svelte，
//! `vite-plugin-singlefile` 打成一个文件，`build.rs` 编进来），不再编进宿主的 Svelte。Kotone（回环代理里的沙盒
//! iframe）和 Claude 这类外部宿主（`kotone.exe mcp` 的 `resources/read`）显示的是同一份。
//!
//! - 几个页面共用一个打包：[`bridge_page`] 在 `<head>` 里插一行 `<meta name="kotone:page" content="<页面>">`，
//!   App 启动时按它选页面。
//! - 做成 App 的页面（0.2 清单的 `[[pages]]` / `[[cards]]`，`ui://lol/…`；旧插件表时的地址列在 [`APP_PAGES`]，外壳照
//!   [`crate::OLD_PAGES`] 改过来）：这局、战绩、单局详情、英雄、强度榜，每一页都能单独打开（聊天卡片、
//!   推送的卡片、`ui.open`、外部宿主的 `resources/read`），打开以后在 App 里自己导航；还有几张只在推送里出现的卡片
//!   （ADR 043 D7）：选英雄（原来的选英雄覆盖层）、问要不要下载本地文字识别模型、进房间时的今天的状态（B 轮）、海斗三选一、你阵亡时对面的装备（B 轮）。插件的设置是宿主照清单画的（不是 App）；以前设置里外壳手画的“操作客户端”一节 8d-3 起是 App 的一页（`ui://lol/control`）。宿主的 `ui/index.ts`（`app: true`）和浏览器预览的模拟（`pluginsMock.ts`）要和这里一致，
//!   桌面端的测试 `plugins::host::apps::tests::app_pages_agree_with_the_frontend` 管着。
//! - 每一页要的数据开关照清单 `pages` 的 `needs`（这局、战绩、单局详情要“读客户端数据”，英雄、强度榜要
//!   “用网上的统计”），宿主读资源前查（`plugins/host/apps.rs` 的 `read`）。
//! - 图片不进安装包（ADR 039 D6）：页面在 Kotone 里先从回环代理的 `/assets/lol/<路径>` 取（路径照客户端的
//!   资源接口写，例如 `lol-game-data/assets/v1/champion-icons/<英雄 id>.png`，由 [`crate::LolPlugin`] 的 `asset`
//!   给），取不到、或者在别的宿主里，用 CommunityDragon（[`CDRAGON`]，写进资源的 CSP 声明）。五页的图都是这两处来的，
//!   CSP 一样。

use serde_json::{json, Value};

use crate::pages::{PAGE_GAME, PAGE_HOME, PAGE_MATCH, PAGE_PLAYER, PAGE_TODAY};
use crate::pushes::{PAGE_AUGMENT_OCR, PAGE_AUGMENT_PICK, PAGE_CHAMP_SELECT, PAGE_ENEMY_BUILD};
use crate::stats_tools::{PAGE_CHAMPION, PAGE_TIER};

include!(concat!(env!("OUT_DIR"), "/app_bundle.rs"));

/// App 还没打包时的占位页（`cargo test`、CI 的 Rust 检查不依赖前端构建）。打好了时用不到。
#[allow(dead_code)]
const PLACEHOLDER: &str = "<!doctype html>
<html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\"><title>英雄联盟</title></head>
<body style=\"font: 14px system-ui, sans-serif; padding: 16px\"><p>英雄联盟 App 还没构建：在仓库里跑 <code>pnpm -C apps/desktop build:apps</code>，再重新编译 Kotone。</p><p>The League of Legends app has not been built yet: run <code>pnpm -C apps/desktop build:apps</code> and rebuild Kotone.</p></body></html>
";

/// 旧插件表时做成 MCP App 的页面的地址（旧清单 `pages` 里的，照清单的顺序）：第 4 步 8d-2b 起插件不再给这些地址，外壳照
/// [`crate::OLD_PAGES`] 改到 0.2 清单里的（她的 `ui.open`、以前对话里的卡片）。
pub const APP_PAGES: &[&str] = &[
    PAGE_HOME,
    PAGE_MATCH,
    PAGE_PLAYER,
    PAGE_GAME,
    PAGE_CHAMPION,
    PAGE_TIER,
    PAGE_CHAMP_SELECT,
    PAGE_AUGMENT_OCR,
    PAGE_TODAY,
    PAGE_AUGMENT_PICK,
    PAGE_ENEMY_BUILD,
];

/// CommunityDragon：客户端资源的公开镜像（英雄头像、图标），客户端没开或在别的宿主里时用。
pub const CDRAGON: &str = "https://raw.communitydragon.org";

/// 打包里的一页：选哪一页（`<meta name="kotone:page">` 的值）和整页的 HTML。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPage {
    pub uri: String,
    /// 打包里的页面名（`match`、`champ-select`……）。
    pub page: String,
    pub html: String,
}

/// 0.2 清单里的一个页面 / 卡片（`ui://lol/<页面>`、`ui://lol/cards/<卡片>`）用打包里的哪一页：整页同名；卡片里自带的自动化放的
/// 两种照以前（开局战绩 → 这局，这局总结 → 单局详情），别的同名（结果卡片 `cards/match` → 这局……）。不认得的给 None。
pub fn bundle_page(uri: &str) -> Option<&'static str> {
    const PAGES: &[&str] = &[
        "home",
        "match",
        "player",
        "game",
        "champion",
        "tier",
        "champ-select",
        "augment-ocr",
        "today",
        "augment-pick",
        "enemy-build",
        // 操作客户端（第 4 步 8d-3：以前外壳在设置里手画的一节）
        "control",
    ];
    let rest = uri.strip_prefix("ui://lol/")?;
    let name = match rest.strip_prefix("cards/") {
        Some("opening") => "match",
        Some("summary") => "game",
        Some(card) => card,
        None => rest,
    };
    PAGES.iter().copied().find(|p| *p == name)
}

/// 0.2 清单里的页面、卡片的 App（插件桥注册它们，[`crate::plugin`]）：同一个打包，按地址插标记。
pub fn bridge_page(uri: &str) -> Option<AppPage> {
    let page = bundle_page(uri)?;
    Some(AppPage {
        uri: uri.to_string(),
        page: page.to_string(),
        html: with_page(BUNDLE, page),
    })
}

/// 页面的 `_meta.ui`（MCP Apps）：图从 CommunityDragon 取（写进 CSP 声明；Kotone 里走回环代理 / 素材通道，宿主自己加），页面
/// 自己画底色和边（在 Kotone 的插件页里是整块内容区）。
pub fn ui_meta() -> Value {
    json!({"csp": {"resourceDomains": [CDRAGON]}, "prefersBorder": false})
}

/// 在 `<head>` 后面插一行 `<meta name="kotone:page" content="<page>">`（没有 `<head>` 就插在最前面）。
fn with_page(html: &str, page: &str) -> String {
    let meta = format!("<meta name=\"kotone:page\" content=\"{page}\">");
    // `<head>` 或 `<head …>`（不能是 `<header>`）
    let at = ["<head>", "<head "]
        .iter()
        .filter_map(|tag| html.find(tag))
        .min()
        .and_then(|start| html[start..].find('>').map(|end| start + end + 1));
    match at {
        Some(at) => format!("{}{meta}{}", &html[..at], &html[at..]),
        None => format!("{meta}{html}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 旧插件表时的每个 App 地址都换到了 0.2 清单里的一个页面或卡片（一对一，第 4 步 8d-2b 起插件只给新地址）；首页什么开关都不要，
    /// 别的整页按自己的数据开关给（以前查旧清单的 `pages`，旧清单随旧插件表那一层删了，同一件事改查 0.2 清单）。
    #[test]
    fn every_old_app_page_moves_to_the_manifest() {
        let m = crate::plugin::manifest();
        // 旧设置页不是 App，不在这张表里（宿主认得它、打开插件页的设置，8d-2b 审查）
        assert!(crate::OLD_PAGES
            .iter()
            .all(|(old, _)| *old != crate::pages::PAGE_SETTINGS));
        let mut olds: Vec<&str> = crate::OLD_PAGES.iter().map(|(old, _)| *old).collect();
        let mut apps = APP_PAGES.to_vec();
        olds.sort_unstable();
        apps.sort_unstable();
        assert_eq!(olds, apps, "OLD_PAGES 和 APP_PAGES 对不上");
        let uris = m.ui_uris();
        for (old, new) in crate::OLD_PAGES {
            assert!(uris.contains(new), "{old} → {new} 不在清单里");
            let (a, b) = (old.rsplit('/').next(), new.rsplit('/').next());
            assert_eq!(a, b, "{old} → {new}");
        }
        // 不要数据开关的：首页、操作客户端（8d-3：“操作客户端”关着时也打得开，写着关着、给“去设置”，照 CS2 首页）
        for page in &m.pages {
            assert_eq!(
                page.needs.is_empty(),
                ["ui://lol/home", "ui://lol/control"].contains(&page.uri.as_str()),
                "{}",
                page.uri
            );
        }
    }

    /// 清单里的每个页面、卡片都是打包里的一页（插了标记）；图走回环代理或 CommunityDragon（CSP），不要边框。设置不是页面（宿主照
    /// 清单画）；海克斯评分原来只是覆盖层（ADR 043 D7），从来不是页面；旧地址插件不再给。
    #[test]
    fn the_pages_are_apps() {
        for uri in crate::plugin::manifest().ui_uris() {
            let page = bridge_page(uri).expect("是 App");
            let marker = format!("<meta name=\"kotone:page\" content=\"{}\">", page.page);
            assert!(
                page.html.contains(&marker),
                "{}",
                &page.html[..page.html.len().min(300)]
            );
            if !BUILT {
                assert!(page.html.contains("build:apps"), "占位页说清楚怎么打包");
            }
        }
        let meta = ui_meta();
        assert_eq!(meta["csp"]["resourceDomains"], json!([CDRAGON]));
        assert_eq!(meta["prefersBorder"], json!(false));
        for uri in [
            "ui://lol/settings",
            "ui://lol/augment-scores",
            "ui://lol/nope",
            crate::pages::PAGE_SETTINGS,
        ]
        .iter()
        .chain(APP_PAGES)
        {
            assert!(bridge_page(uri).is_none(), "{uri}");
        }
    }

    #[test]
    fn the_page_marker_goes_into_the_head() {
        assert_eq!(
            with_page("<!doctype html><html><head><title>x</title></head></html>", "tier"),
            "<!doctype html><html><head><meta name=\"kotone:page\" content=\"tier\"><title>x</title></head></html>"
        );
        assert_eq!(
            with_page("<html><head lang=\"zh\">", "a"),
            "<html><head lang=\"zh\"><meta name=\"kotone:page\" content=\"a\">"
        );
        assert_eq!(
            with_page("<p>x</p>", "a"),
            "<meta name=\"kotone:page\" content=\"a\"><p>x</p>"
        );
    }
}
