//! 插件的文字怎么换语言（ADR 066“国际化”，标准 3.12）：
//!
//! - 清单里写的字是**键或默认语言的字**；给玩家看的字放插件文件夹里的 `messages/<BCP47>.json`（“键 → 字”的 JSON 对象）。
//! - 找一句话的顺序：界面语言（`zh-CN`）→ 它的主语言（`zh`）→ 清单默认（`[i18n] default` 那个语言的文件）→ 清单里原样写的字。
//!   清单里写的就是默认语言的字时，`messages/en.json` 里拿那句原话当键就行（`{"大区": "Region"}`）；写的是键时
//!   （`label = "settings.region"`），每种语言（包括默认语言）都要有这个键。
//! - 宿主（Kotone）读插件文件夹（装进来的包）里的这些文件交给界面，界面按玩家现在的语言挑（[`resolve`]，界面那边照抄一份）。
//!
//! 不认的文件（名字不是语言标签、不是 JSON 对象、值不是字符串、太大）整份不用；最多读 [`MAX_FILES`] 个、每个最多
//! [`MAX_FILE_BYTES`] 字节。语言标签按不分大小写比（存成小写）。

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

/// 一个插件的全部文字：语言标签（小写）→ 键 → 字。
pub type Messages = BTreeMap<String, BTreeMap<String, String>>;

/// 插件文件夹里放文字的子文件夹。
pub const MESSAGES_DIR: &str = "messages";
/// 最多读几种语言。
pub const MAX_FILES: usize = 32;
/// 一个语言文件最大多少字节。
pub const MAX_FILE_BYTES: u64 = 256 * 1024;

/// 读插件文件夹 `dir` 里的 `messages/*.json`。没有这个文件夹 = 空的。
pub fn load(dir: &Path) -> Messages {
    let mut out = Messages::new();
    let Ok(entries) = std::fs::read_dir(dir.join(MESSAGES_DIR)) else {
        return out;
    };
    let mut paths: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if out.len() >= MAX_FILES {
            break;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("json") || !path.is_file() {
            continue;
        }
        let Some(tag) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !crate::naming::valid_language_tag(tag) {
            continue;
        }
        if std::fs::metadata(&path).map_or(true, |m| m.len() > MAX_FILE_BYTES) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(map) = parse(&text) {
            out.insert(tag.to_ascii_lowercase(), map);
        }
    }
    out
}

/// 一个语言文件的内容：“键 → 字”的 JSON 对象（`$schema` 不算），有一个值不是字符串就整份不用。
pub fn parse(text: &str) -> Option<BTreeMap<String, String>> {
    let Value::Object(map) =
        serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}')).ok()?
    else {
        return None;
    };
    let mut out = BTreeMap::new();
    for (key, value) in map {
        if key == "$schema" {
            continue;
        }
        out.insert(key, value.as_str()?.to_string());
    }
    Some(out)
}

/// 按顺序要找的语言（小写、不重复）：界面语言、它的主语言、清单默认。
pub fn chain(locale: &str, default: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |tag: &str| {
        let tag = tag.trim().to_ascii_lowercase();
        if !tag.is_empty() && !out.contains(&tag) {
            out.push(tag);
        }
    };
    push(locale);
    if let Some((base, _)) = locale.split_once('-') {
        push(base);
    }
    if let Some(default) = default {
        push(default);
    }
    out
}

/// 清单里写的一句字（键或默认语言的字）换成界面语言的：照 [`chain`] 找，都没有就原样。
///
/// **这是参考实现。** 界面语言只有前端知道，真正挑字的是前端（`apps/desktop/src/lib/pluginI18n.ts` 的 `messageChain` /
/// `thirdPartyText`），照这里的顺序照抄。两边由测试对拍：这里的 `falls_back_zh_cn_then_zh_then_the_manifest_default` 和
/// `apps/desktop/e2e/plugin-sidebar.spec.ts` 里挑语言的那条用同一组例子，改了一边要改另一边。
pub fn resolve<'a>(
    messages: &'a Messages,
    default: Option<&str>,
    locale: &str,
    text: &'a str,
) -> &'a str {
    chain(locale, default)
        .iter()
        .find_map(|tag| messages.get(tag).and_then(|m| m.get(text)))
        .map_or(text, String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages() -> Messages {
        let mut out = Messages::new();
        out.insert(
            "zh-cn".into(),
            BTreeMap::from([("settings.region".into(), "大区".into())]),
        );
        out.insert(
            "zh".into(),
            BTreeMap::from([
                ("settings.region".into(), "大区（zh）".into()),
                ("only.zh".into(), "只有 zh".into()),
            ]),
        );
        out.insert(
            "en".into(),
            BTreeMap::from([
                ("settings.region".into(), "Region".into()),
                ("你好".into(), "Hello".into()),
            ]),
        );
        out
    }

    /// ADR 066：回退顺序 zh-CN → zh → 清单默认 → 原样。
    #[test]
    fn falls_back_zh_cn_then_zh_then_the_manifest_default() {
        let m = messages();
        assert_eq!(chain("zh-CN", Some("en")), vec!["zh-cn", "zh", "en"]);
        assert_eq!(chain("en", Some("en")), vec!["en"]);
        assert_eq!(resolve(&m, Some("en"), "zh-CN", "settings.region"), "大区");
        assert_eq!(resolve(&m, Some("en"), "zh-CN", "only.zh"), "只有 zh");
        // 中文里没有：用清单默认（英语）
        assert_eq!(resolve(&m, Some("en"), "zh-CN", "你好"), "Hello");
        // 没写默认语言、中文里也没有：原样（清单里写的就是字）
        assert_eq!(resolve(&m, None, "zh-CN", "你好"), "你好");
        // 英文界面：清单里写的中文拿来当键
        assert_eq!(resolve(&m, None, "en", "你好"), "Hello");
        assert_eq!(resolve(&m, None, "EN", "settings.region"), "Region");
        assert_eq!(
            resolve(&m, None, "ja", "settings.region"),
            "settings.region"
        );
    }

    #[test]
    fn reads_only_language_files_that_are_string_maps() {
        let dir = tempfile::tempdir().unwrap();
        let messages = dir.path().join(MESSAGES_DIR);
        std::fs::create_dir_all(&messages).unwrap();
        std::fs::write(
            messages.join("en.json"),
            "\u{FEFF}{\"$schema\": \"x\", \"你好\": \"Hello\"}",
        )
        .unwrap();
        std::fs::write(messages.join("zh-CN.json"), r#"{"a": "甲"}"#).unwrap();
        std::fs::write(messages.join("fr.json"), r#"{"a": 1}"#).unwrap();
        std::fs::write(messages.join("not_a_tag.json"), r#"{"a": "x"}"#).unwrap();
        std::fs::write(messages.join("de.txt"), r#"{"a": "x"}"#).unwrap();
        std::fs::write(messages.join("ja.json"), "[]").unwrap();
        let big = format!(r#"{{"a": "{}"}}"#, "x".repeat(MAX_FILE_BYTES as usize));
        std::fs::write(messages.join("ko.json"), big).unwrap();
        let loaded = load(dir.path());
        assert_eq!(loaded.keys().collect::<Vec<_>>(), vec!["en", "zh-cn"]);
        assert_eq!(loaded["en"].get("你好").map(String::as_str), Some("Hello"));
        assert!(!loaded["en"].contains_key("$schema"));
        assert!(load(&dir.path().join("nothing")).is_empty());
    }
}
