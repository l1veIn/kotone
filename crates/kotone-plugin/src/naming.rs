//! 命名（插件标准 0.2“命名”一节，ADR 065）：
//!
//! - 插件 id：小写字母、数字、连字符，1 到 [`MAX_ID_LEN`] 个字，不以连字符开头或结尾；发布后不能改。
//! - 插件的工具、事件、方法一律写全名 `<id>.<名字>`；页面和卡片的地址一律 `ui://<id>/<路径>`。
//! - 设置字段、自动化参数在清单里写短名（`region`），全名由宿主拼成 `<id>.<短名>`（ADR 066 的写法、ADR 073 的
//!   `plugin.<id>.*`），所以天然在自己的命名空间里；短名里不许有点。
//! - `kotone`、`ui://kotone/` 和 Kotone 自己用的名字（[`RESERVED_IDS`]）谁都不能用；内置插件的 id（[`BUILTIN_PLUGIN_IDS`]）
//!   第三方不能用。

/// 插件 id 最长几个字。
pub const MAX_ID_LEN: usize = 32;
/// 工具、事件、方法的全名最长几个字。
pub const MAX_NAME_LEN: usize = 64;
/// 设置字段、自动化参数、数据开关等短名最长几个字。
pub const MAX_KEY_LEN: usize = 32;

/// Kotone 自己的命名空间（`kotone.*`、`ui://kotone/`）。
pub const KOTONE: &str = "kotone";

/// 仍然随宿主编译的内置插件。市场接管的保留名在安装和加载时单独校验。第三方不能用。
pub const BUILTIN_PLUGIN_IDS: &[&str] = &[
    "game-library",
    "voice-input",
    "game-voice",
    "music",
    "interpreter",
    "lol",
];

/// 原内置插件保留名。旧配置仍按这些 ID 迁移，只有通过宿主校验的独立包可以注册。
pub const MIGRATED_CS2: &str = "cs2";
pub const MIGRATED_GENSHIN: &str = "genshin";

/// 插件设置字段不能用的短名（ADR 066 第 2 期）：Kotone 自己记在 `plugins.<id>.settings` 里的东西（第三方插件信任时那份配置的
/// 指纹，`host::third_party::TRUST_KEY`）。
pub const RESERVED_SETTING_IDS: &[&str] = &["trusted"];

/// Kotone 自己用的名字，谁都不能拿来当插件 id：`kotone` 本身、配置目录的命名空间（`plugin.*`、`automation.*`，ADR 073）、
/// 地基的能力前缀（能力目录里的 `game.*`、`state.*`、`config.*`、`output.*`……，ADR 058 / 061 / 074 / 075）、
/// 插件桥给插件的服务（`secret.*`、`source.*`、`input.*`……），以及 0.1 时就保留的那些。
/// 宿主装插件时还会拿它真正的能力目录再查一遍（这份表只是标准这一侧能静态查的）。
pub const RESERVED_IDS: &[&str] = &[
    KOTONE,
    // 0.1 就保留的
    "connection",
    "settings",
    "plugins",
    "plugin",
    "tools",
    "system",
    "ui",
    "agent",
    "app",
    "mcp",
    "saved",
    // 凭据库里本体自己的条目前缀：模型的 Key（`kotone_core::model_secrets` 的类别）、插件桥新宿主的凭据（`plugin:`）
    "asr",
    "tts",
    // 地基、伙伴、自动化、出口的能力前缀（能力目录，ADR 058）
    "artifact",
    "ask",
    "assistant",
    "audio",
    "automation",
    "autostart",
    "browser",
    "bus",
    "card",
    "catalog",
    "chat",
    "companion",
    "config",
    "connections",
    "danmaku",
    "diagnostics",
    "elevation",
    "event",
    "events",
    "file",
    "game",
    "hearing",
    "history",
    "hotkeys",
    "image",
    "input",
    "line",
    "llm",
    "memory",
    "model",
    "models",
    "ocr",
    "output",
    "overlay",
    "permissions",
    "postprocess",
    "profiles",
    "radial",
    "reminder",
    "reply",
    "roles",
    "say",
    "screen",
    "secret",
    "shell",
    "skill",
    "soul",
    "source",
    "speak",
    "speech",
    "state",
    "stt",
    "usage",
    "user",
    "voice",
    "wake",
    "web",
    "window",
];

/// 插件 id 的写法对不对（只看写法，不看保留名）。
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-')
        && !id.ends_with('-')
}

/// 这个 id 能不能用。`builtin` = 检查的是 Kotone 自己带的内置插件（可以用 [`BUILTIN_PLUGIN_IDS`] 里的名字）。
pub fn check_id(id: &str, builtin: bool) -> Result<(), String> {
    if !valid_id(id) {
        return Err(format!(
            "插件 id “{id}” 不合规矩：只能用小写字母、数字和连字符（-），1 到 {MAX_ID_LEN} 个字，不以连字符开头或结尾"
        ));
    }
    if RESERVED_IDS.contains(&id) {
        return Err(format!("插件 id “{id}” 是 Kotone 自己用的名字，换一个"));
    }
    if !builtin && BUILTIN_PLUGIN_IDS.contains(&id) {
        return Err(format!(
            "插件 id “{id}” 是 Kotone 内置插件的 id，第三方插件不能用"
        ));
    }
    Ok(())
}

/// 名字的一段：小写字母开头，小写字母、数字、下划线。
fn snake_segment(part: &str) -> bool {
    part.starts_with(|c: char| c.is_ascii_lowercase())
        && part
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// 工具、事件、方法的全名：`<id>.<名字>`，名字是一段或几段（点分隔）snake_case，总长不超过 [`MAX_NAME_LEN`]。
/// `what` 是“工具”“事件”“方法”，写进错误里。
pub fn check_full_name(plugin: &str, name: &str, what: &str) -> Result<(), String> {
    let rest = name
        .strip_prefix(plugin)
        .and_then(|rest| rest.strip_prefix('.'));
    let Some(rest) = rest else {
        return Err(format!(
            "{what} “{name}” 要以插件 id 开头：写成 {plugin}.<名字>"
        ));
    };
    if name.len() > MAX_NAME_LEN {
        return Err(format!(
            "{what} “{name}” 太长了（最多 {MAX_NAME_LEN} 个字）"
        ));
    }
    if rest.is_empty() || !rest.split('.').all(snake_segment) {
        return Err(format!(
            "{what} “{name}” 的名字部分只能用小写字母开头的 snake_case（小写字母、数字、下划线，几段之间用点）"
        ));
    }
    Ok(())
}

/// 事件的全名：`<id>.<名字>`，名字只有一段 snake_case（和总线的事件目录同一个规矩，ADR 057）。
pub fn check_event_name(plugin: &str, name: &str) -> Result<(), String> {
    check_full_name(plugin, name, "事件")?;
    let rest = &name[plugin.len() + 1..];
    if rest.contains('.') {
        return Err(format!(
            "事件 “{name}” 的名字部分只能有一段：写成 {plugin}.<名字>（小写字母、数字、下划线）"
        ));
    }
    Ok(())
}

/// 页面、卡片的地址：`ui://<id>/<路径>`，路径是小写字母、数字、`-`、`_`、`/`，不空、不以 `/` 结尾。
pub fn check_ui_uri(plugin: &str, uri: &str) -> Result<(), String> {
    let prefix = format!("ui://{plugin}/");
    let Some(path) = uri.strip_prefix(&prefix) else {
        return Err(format!("地址 “{uri}” 要在自己的 {prefix} 下"));
    };
    let ok = !path.is_empty()
        && !path.ends_with('/')
        && !path.contains("//")
        && path.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' || c == '/'
        });
    if !ok {
        return Err(format!(
            "地址 “{uri}” 的路径只能用小写字母、数字、-、_ 和 /，不能空、不能以 / 结尾"
        ));
    }
    Ok(())
}

/// 短名（设置字段、自动化参数、数据开关、许可说明、资源、频道、分组的 id）：小写字母开头，小写字母、数字、`-`、`_`，
/// 不超过 [`MAX_KEY_LEN`]；不许有点（全名由宿主拼）。
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_KEY_LEN
        && key.starts_with(|c: char| c.is_ascii_lowercase())
        && key
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// 游戏 id（游戏库和各游戏插件用的那一套，`lol`、`cs2`）：和插件 id 同样的写法。
pub fn valid_game_id(game: &str) -> bool {
    valid_id(game)
}

/// 语言标签（BCP 47 的常见写法：`zh-CN`、`en`、`zh-Hant-TW`）：字母开头，几段字母数字，用 `-` 连。只查写法。
pub fn valid_language_tag(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let Some(first) = parts.next() else {
        return false;
    };
    (2..=8).contains(&first.len())
        && first.chars().all(|c| c.is_ascii_alphabetic())
        && parts.all(|p| (1..=8).contains(&p.len()) && p.chars().all(|c| c.is_ascii_alphanumeric()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 插件 id 的写法（ADR 068 收尾第 9d 期从老插件契约的 `ids` 搬来：外壳给第三方插件分“名字撞了 / 写法
    /// 不对”以前用那一份 `valid_id`，现在用这一份），断言一条没改。
    #[test]
    fn valid_ids() {
        assert!(valid_id("game-voice"));
        assert!(!valid_id("Voice"));
        assert!(!valid_id("-a"));
        assert!(!valid_id(""));
    }

    #[test]
    fn ids() {
        for ok in ["hello", "steam", "my-plugin", "a1", "x"] {
            assert!(check_id(ok, false).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "Hello",
            "my_plugin",
            "-a",
            "a-",
            "a.b",
            "中文",
            &"a".repeat(33),
        ] {
            assert!(check_id(bad, false).is_err(), "{bad}");
        }
        assert!(check_id("kotone", false).is_err());
        assert!(check_id("kotone", true).is_err(), "内置插件也不能叫 kotone");
        assert!(check_id("game", false).is_err(), "地基的能力前缀");
        assert!(check_id("lol", false).is_err(), "第三方不能用内置插件的 id");
        assert!(check_id("lol", true).is_ok(), "内置插件自己可以");
        assert!(check_id("game-library", true).is_ok());
    }

    #[test]
    fn full_names() {
        assert!(check_full_name("hello", "hello.greet", "工具").is_ok());
        assert!(check_full_name("hello", "hello.match.summary", "工具").is_ok());
        assert!(check_full_name("hello", "greet", "工具").is_err());
        assert!(check_full_name("hello", "hello.", "工具").is_err());
        assert!(check_full_name("hello", "hello.Greet", "工具").is_err());
        assert!(check_full_name("hello", "hello.greet-x", "工具").is_err());
        assert!(check_full_name("hello", "hellox.greet", "工具").is_err());
        assert!(check_full_name("hello", "kotone.greet", "工具").is_err());
        assert!(check_full_name("hello", "other.greet", "工具").is_err());
        assert!(check_full_name("hello", "hello.a..b", "工具").is_err());
        assert!(check_event_name("hello", "hello.greeted").is_ok());
        assert!(check_event_name("hello", "hello.a.b").is_err());
    }

    #[test]
    fn ui_uris() {
        assert!(check_ui_uri("hello", "ui://hello/main").is_ok());
        assert!(check_ui_uri("hello", "ui://hello/cards/today").is_ok());
        assert!(check_ui_uri("hello", "ui://kotone/hello/main").is_err());
        assert!(check_ui_uri("hello", "ui://other/main").is_err());
        assert!(check_ui_uri("hello", "ui://hello/").is_err());
        assert!(check_ui_uri("hello", "ui://hello/Main").is_err());
        assert!(check_ui_uri("hello", "https://hello/main").is_err());
    }

    #[test]
    fn keys_and_tags() {
        assert!(valid_key("region"));
        assert!(valid_key("api_key-2"));
        assert!(!valid_key("hello.region"));
        assert!(!valid_key("2fa"));
        assert!(!valid_key(""));
        assert!(valid_language_tag("zh-CN"));
        assert!(valid_language_tag("en"));
        assert!(valid_language_tag("zh-Hant-TW"));
        assert!(!valid_language_tag("z"));
        assert!(!valid_language_tag("zh_CN"));
        assert!(!valid_language_tag(""));
    }
}
