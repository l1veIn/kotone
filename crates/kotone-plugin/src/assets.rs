//! 页面素材（第 4 步 8c）：清单 `[ui] assets = true` 的插件，页面里的图片等经桥向插件要——宿主经 MCP `resources/read` 读
//! `ui://<插件 id>/assets/<路径>`，插件回 blob（base64）。SDK 用 [`crate::sdk::PluginServer::assets`] 注册处理函数。
//!
//! 规矩（SDK 和宿主两边都照这一份查）：
//!
//! - 路径：1–256 个字符，用 `/` 分段，每段非空、不是 `.` / `..`，只有字母、数字和 `._-`（外壳的回环代理
//!   也照这一份查，ADR 068 收尾第 9d 期起只有这一份）。
//!   所以 `..`、绝对路径（`/x`、`C:/x`、`\x`）、带 `?#%` 的都过不了。
//! - 扩展名只认图片：`png`、`jpg` / `jpeg`、`webp`、`gif`、`svg`（不分大小写），类型照扩展名定（[`mime_of`]），插件回的
//!   `mimeType` 和它对不上算错。
//! - 内容要和扩展名对得上（[`check_content`]，第 4 步 8c 评审加的）：位图看文件头，svg 不能有脚本、事件属性、外部引用。
//! - 一个素材最多 [`MAX_ASSET_BYTES`]（8 MiB，和英雄联盟插件原来的素材层同一个上限）。
//! - 只认 Kotone 自己带的插件（宿主不给第三方读；第三方的页面要图片放进 HTML 里或者用 `csp.resourceDomains` 声明的网址）。

use serde::{Deserialize, Serialize};

/// 一个素材最多多大（字节）。
pub const MAX_ASSET_BYTES: usize = 8 * 1024 * 1024;

/// 素材在插件 `ui://<id>/` 下面的前缀。
pub const ASSETS_DIR: &str = "assets/";

/// 认的扩展名和类型。
pub const ASSET_TYPES: [(&str, &str); 6] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
    ("svg", "image/svg+xml"),
];

/// 一个素材：类型和内容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    /// `image/png` 这样的类型（照扩展名，[`mime_of`]）。
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

impl Asset {
    /// 照路径的扩展名定类型；扩展名不认的回 `None`。
    pub fn for_path(path: &str, bytes: Vec<u8>) -> Option<Self> {
        mime_of(path).map(|mime| Self {
            mime_type: mime.to_string(),
            bytes,
        })
    }
}

/// 素材路径的写法对不对（见模块说明）。
pub fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 256
        && path.split('/').all(|segment| {
            !segment.is_empty()
                && segment != "."
                && segment != ".."
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
}

/// 路径的扩展名对应的类型；不认的扩展名回 `None`。
pub fn mime_of(path: &str) -> Option<&'static str> {
    let (_, ext) = path.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    ASSET_TYPES
        .iter()
        .find(|(e, _)| *e == ext)
        .map(|(_, mime)| *mime)
}

/// 路径能不能当素材要：写法对、扩展名认。不能的回原因（给日志和错误）。
pub fn check_path(path: &str) -> Result<&'static str, String> {
    if !valid_path(path) {
        return Err(format!("素材路径“{}”写法不对", short(path)));
    }
    mime_of(path).ok_or_else(|| {
        format!(
            "素材“{}”的扩展名不认（只认 png、jpg、jpeg、webp、gif、svg）",
            short(path)
        )
    })
}

/// 内容像不像它说的类型（第 4 步 8c 评审：只看扩展名不够）。位图看文件头（png、jpeg、webp、gif）；svg 要是 svg，而且里面没有能
/// 跑的东西、不引用外面的东西（[`safe_svg`]）。对不上的回原因。SDK 交出去以前、宿主收到以后都照这个查。
pub fn check_content(mime: &str, bytes: &[u8]) -> Result<(), String> {
    let ok = match mime {
        "image/svg+xml" => safe_svg(bytes),
        _ => sniff_bitmap(bytes) == Some(mime),
    };
    if ok {
        Ok(())
    } else if mime == "image/svg+xml" {
        Err("素材不是 svg，或者 svg 里有脚本、事件属性、外部引用".into())
    } else {
        Err(format!("素材的内容不是 {mime}（文件头对不上）"))
    }
}

/// 按文件头认位图类型（png、jpeg、webp、gif）；认不出时 None。
pub fn sniff_bitmap(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

/// 是 svg，而且里面没有能跑的东西（脚本、事件属性、`javascript:`、嵌别的文档），也不引用外面的东西（`href` / `xlink:href`
/// 只能指向本文件里的 `#…`，`url(…)` 也一样；没有 `@import`、`<!ENTITY`）。前一半抄英雄联盟插件素材层的 `safe_svg`。
/// `xmlns="http://www.w3.org/2000/svg"` 这样的名字空间不算引用。
pub fn safe_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if !(text.starts_with('<') && text.contains("<svg")) {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    let active = [
        "<script",
        "javascript:",
        "<foreignobject",
        "<iframe",
        "<embed",
        "<object",
        "@import",
        "<!entity",
    ];
    !active.iter().any(|a| lower.contains(a))
        && !has_event_attribute(&lower)
        && only_local_references(&lower, "href")
        && only_local_references(&lower, "url(")
}

/// `<svg onload=…>` 这类事件属性（空白或 `/` 后面跟 `on<字母>…=`）。
fn has_event_attribute(lower: &str) -> bool {
    let b = lower.as_bytes();
    (0..b.len().saturating_sub(3)).any(|i| {
        if !(b[i].is_ascii_whitespace() || b[i] == b'/') || &b[i + 1..i + 3] != b"on" {
            return false;
        }
        let mut j = i + 3;
        while j < b.len() && b[j].is_ascii_alphabetic() {
            j += 1;
        }
        if j == i + 3 {
            return false;
        }
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        j < b.len() && b[j] == b'='
    })
}

/// 每个 `href=…`（`key` = `href`）或 `url(…)`（`key` = `url(`）指的都是本文件里的 `#…`。
fn only_local_references(lower: &str, key: &str) -> bool {
    let b = lower.as_bytes();
    lower.match_indices(key).all(|(at, _)| {
        let mut j = at + key.len();
        let skip_blank = |j: &mut usize| {
            while *j < b.len() && b[*j].is_ascii_whitespace() {
                *j += 1;
            }
        };
        skip_blank(&mut j);
        if key == "href" {
            // 不是属性（正文里的一个词）：不管
            if j >= b.len() || b[j] != b'=' {
                return true;
            }
            j += 1;
            skip_blank(&mut j);
        }
        if j < b.len() && (b[j] == b'"' || b[j] == b'\'') {
            j += 1;
            skip_blank(&mut j);
        }
        j < b.len() && b[j] == b'#'
    })
}

/// 插件 `plugin` 的素材 `path` 的资源地址 `ui://<plugin>/assets/<path>`。
pub fn asset_uri(plugin: &str, path: &str) -> String {
    format!("ui://{plugin}/{ASSETS_DIR}{path}")
}

/// 地址是不是插件 `plugin` 的素材：是的话给路径（没查写法）。
pub fn path_of<'a>(plugin: &str, uri: &'a str) -> Option<&'a str> {
    uri.strip_prefix("ui://")?
        .strip_prefix(plugin)?
        .strip_prefix('/')?
        .strip_prefix(ASSETS_DIR)
}

fn short(path: &str) -> String {
    path.chars().take(64).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ADR 068 收尾第 9d 期从老插件契约的 `asset_paths` 搬来（回环代理以前用那一份，现在用这一份）：
    /// 断言一条没改。
    #[test]
    fn asset_paths() {
        for ok in [
            "lol-game-data/assets/v1/champion-icons/1.png",
            "a",
            "ASSETS/Items/Icons2D/1001_Class_T1_BootsofSpeed.png",
        ] {
            assert!(valid_path(ok), "{ok}");
        }
        for bad in [
            "",
            "/abs",
            "a//b",
            "../secret",
            "a/../b",
            "a/./b",
            "a\\b",
            "a b",
            "a?x=1",
            "%2e%2e/x",
            "c:/windows",
            &"a".repeat(257),
        ] {
            assert!(!valid_path(bad), "{bad}");
        }
    }

    #[test]
    fn paths_follow_the_proxy_rules() {
        for good in ["a.png", "champ/Ahri.webp", "x_y-z.1.svg", "A/B/C.JPG"] {
            assert!(valid_path(good), "{good}");
        }
        for bad in [
            "",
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
        ] {
            assert!(!valid_path(bad), "{bad}");
        }
        assert!(!valid_path(&format!("{}.png", "a".repeat(253))));
        assert!(valid_path(&format!("{}.png", "a".repeat(252))));
    }

    #[test]
    fn only_images_are_assets() {
        assert_eq!(mime_of("a.png"), Some("image/png"));
        assert_eq!(mime_of("a.JPEG"), Some("image/jpeg"));
        assert_eq!(mime_of("a.svg"), Some("image/svg+xml"));
        for bad in ["a.html", "a.js", "a", "a.png.exe", "a.json", "a.css"] {
            assert!(check_path(bad).is_err(), "{bad}");
        }
        assert!(check_path("../a.png").is_err());
        assert_eq!(check_path("x/a.webp"), Ok("image/webp"));
    }

    #[test]
    fn content_has_to_match_the_extension() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 0];
        let webp = b"RIFF\x10\0\0\0WEBPVP8 ";
        let gif = b"GIF89a\x01\0\x01\0";
        assert_eq!(check_content("image/png", png), Ok(()));
        assert_eq!(check_content("image/jpeg", &jpeg), Ok(()));
        assert_eq!(check_content("image/webp", webp), Ok(()));
        assert_eq!(check_content("image/gif", gif), Ok(()));
        assert_eq!(check_content("image/gif", b"GIF87a"), Ok(()));
        // 扩展名说是 png，内容是别的
        for wrong in [&jpeg[..], webp, gif, b"<html></html>", b"", b"\x89PNG"] {
            let err = check_content("image/png", wrong).unwrap_err();
            assert!(err.contains("image/png"), "{err}");
        }
        assert!(check_content("image/jpeg", png).is_err());
        assert!(check_content("image/webp", b"RIFF\x10\0\0\0WAVEfmt ").is_err());
        assert!(check_content("image/gif", b"GIF90a").is_err());
        // 位图冒充 svg、svg 冒充位图
        assert!(check_content("image/svg+xml", png).is_err());
        assert!(check_content("image/png", b"<svg xmlns=\"x\"/>").is_err());
    }

    #[test]
    fn only_safe_svg_passes() {
        let crest = br##"<svg width="17" height="13" viewBox="0 0 17 13" fill="none" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"><defs><linearGradient id="g"/></defs><path d="M10.7 4.7Z" fill="url(#g)"/><use xlink:href="#g"/><use href = '#g'/><text>see href docs</text></svg>"##;
        assert_eq!(check_content("image/svg+xml", crest), Ok(()));
        assert!(safe_svg(
            b"\xEF\xBB\xBF<?xml version=\"1.0\"?>\n<svg xmlns=\"x\"></svg>"
        ));
        for bad in [
            &b"{\"message\":\"not found\"}"[..],
            b"<html><body>404</body></html>",
            b"<svg><script>alert(1)</script></svg>",
            b"<svg onload=\"alert(1)\"></svg>",
            b"<svg/onload=alert(1)></svg>",
            b"<svg><a href=\"javascript:alert(1)\">x</a></svg>",
            b"<svg><foreignObject><iframe/></foreignObject></svg>",
            b"<svg><image href=\"https://example.com/a.png\"/></svg>",
            b"<svg><use xlink:href=\"other.svg#a\"/></svg>",
            b"<svg><image href=\"data:image/svg+xml;base64,AAAA\"/></svg>",
            b"<svg><rect style=\"fill:url(https://example.com/x)\"/></svg>",
            b"<svg><rect fill=\"url( 'x.svg#a' )\"/></svg>",
            b"<svg><style>@import 'https://example.com/x.css';</style></svg>",
            b"<!DOCTYPE svg [<!ENTITY x SYSTEM \"file:///c:/x\">]><svg>&x;</svg>",
            b"<svg><image HREF=\"https://example.com/a.png\"/></svg>",
            b"",
            b"\xFF\xFE<svg/>",
        ] {
            assert!(
                check_content("image/svg+xml", bad).is_err(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
    }

    #[test]
    fn uris() {
        assert_eq!(asset_uri("lol", "a/b.png"), "ui://lol/assets/a/b.png");
        assert_eq!(path_of("lol", "ui://lol/assets/a/b.png"), Some("a/b.png"));
        assert_eq!(path_of("lol", "ui://lolx/assets/a.png"), None);
        assert_eq!(path_of("lol", "ui://lol/main"), None);
    }
}
