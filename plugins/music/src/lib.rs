//! 网易云音乐插件（ADR 034、038、068）：放歌是一个工具，她一步就能放。走插件桥（ADR 065），编进 Kotone、在 Kotone 进程里跑
//! （进程内传输），默认开；插件开着就跟着 Kotone 起（`activation = "always"`：启动时查一次账号，登录过期了马上提醒）。
//! 第 4 步 4a 从老插件表（老插件契约）搬上来，只依赖插件桥：
//!
//! - [`app`]：播放器、网易云账号、登录（官网登录页的小窗或者插件自己出的二维码）、她的 `music.player`（以前叫 `music`）和音乐页
//!   的 `music.*`、状态表、“她出声时压低”（读桥的“伙伴在不在出声”）、“玩家开的”标记（ADR 062：“停下”不停玩家开的音乐）；
//! - [`login`]：什么时候算登录过期、这一次过期的编号（事件 `music.login_expired` / `music.logged_in`，自带的自动化“登录过期提醒”
//!   照它们放一张卡片，同一次过期只有一张，登好了原地变“已登录”）；
//! - [`upgrade`]：0.1 / rc 的设置升上来（外壳启动时调）；
//! - [`MusicProvider`]：一个音乐来源（现在只有网易云 [`NeteaseProvider`]）。歌曲 ID 带来源前缀（`ne:1901371647`），以后加 QQ
//!   音乐只是再写一个实现。登录状态（Cookie、设备号）放在 [`SessionStore`] 里：插件里存进凭据库（经桥，条目名和搬上桥以前一样），
//!   命令行的冒烟（`examples/smoke.rs`）存文件。
//! - 只放玩家自己账号能放的：不“解灰”（不从别的平台拉没版权的歌），不下载歌曲文件。
//!
//! 外壳拿 [`MANIFEST`] 和 [`server`] 登记成内置插件。接口和做法照 NeteaseCloudMusicApi 的维护分支 api-enhanced（MIT）、ncmapi（MIT）
//! 和 YesPlayMusic（MIT），见各文件开头和 `THIRD_PARTY_NOTICES.md`。

pub mod app;
mod cache;
pub mod log;
pub mod login;
pub mod lyrics;
pub mod netease;
mod player;
pub mod qr;
mod random;
/// 测试用的假网易云、假播放器（插件自己的测试和外壳的测试共用；正式的插件不用）。
#[doc(hidden)]
pub mod testing;
pub mod upgrade;

use std::fmt;
use std::path::PathBuf;
use std::sync::Mutex;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

pub use lyrics::{LyricLine, Lyrics};
pub use netease::NeteaseProvider;
pub use player::{PlayMode, PlayOutcome, Player, PlayerState, Status, DUCK_GAIN, MAX_TRIES};

/// 一首歌。`id` 带来源前缀（`ne:12345`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub name: String,
    pub artists: Vec<String>,
    pub album: String,
    pub cover_url: Option<String>,
    pub duration_ms: u64,
    pub playable: Playable,
    /// 放不了的原因（给玩家看的中文）；能完整放时为空。
    pub reason: Option<String>,
}

impl Track {
    /// “歌名 - 歌手”。
    pub fn title(&self) -> String {
        if self.artists.is_empty() {
            self.name.clone()
        } else {
            format!("{} - {}", self.name, self.artists.join("/"))
        }
    }
}

/// 这个账号能不能完整地放这首歌（照 YesPlayMusic 的 `isTrackPlayable`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Playable {
    Full,
    /// 要 VIP（非 VIP 只给试听片段）。
    Vip,
    /// 付费专辑。
    Paid,
    /// 没有版权或已下架。
    Unavailable,
}

/// 一个歌单。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: String,
    pub name: String,
    pub cover_url: Option<String>,
    pub track_count: u32,
    pub creator: String,
    /// “我喜欢的音乐”。
    pub liked: bool,
    /// 自己建的（不是收藏别人的）。
    pub mine: bool,
}

/// 登录的账号。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub nickname: String,
    pub avatar_url: Option<String>,
    pub vip: bool,
}

/// 音质（ADR 034 D8：默认“极高”，非 VIP 的上限）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Standard,
    #[default]
    Exhigh,
    Lossless,
}

impl Quality {
    /// 取播放链接时要的码率。
    pub fn bitrate(self) -> u32 {
        match self {
            Self::Standard => 128_000,
            Self::Exhigh => 320_000,
            Self::Lossless => 999_000,
        }
    }
}

/// 一首歌的播放链接。
#[derive(Debug, Clone, PartialEq)]
pub struct StreamInfo {
    pub url: String,
    pub bitrate: u32,
    /// 只是试听片段（VIP 歌给非 VIP 账号的 30–45 秒）。
    pub trial: bool,
}

/// 扫码登录轮询的结果。
#[derive(Debug, Clone, PartialEq)]
pub enum QrPoll {
    Waiting,
    /// 扫了，等手机上确认。
    Scanned,
    Expired,
    Ok(Account),
    Failed(String),
}

/// 开始扫码登录：`content` 是二维码里的网址，`svg` 是画好的二维码。
#[derive(Debug, Clone, PartialEq)]
pub struct QrStart {
    pub key: String,
    pub content: String,
    pub svg: String,
}

/// 登录状态存在哪里（一段不透明的文字）。插件里用 Windows 凭据库（经桥），冒烟用文件。
pub trait SessionStore: Send + Sync {
    fn load(&self) -> Option<String>;
    fn save(&self, blob: &str);
    fn clear(&self);
}

/// 只在内存里（测试、不想留登录状态时）。
#[derive(Default)]
pub struct MemorySessionStore(Mutex<Option<String>>);

impl SessionStore for MemorySessionStore {
    fn load(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
    fn save(&self, blob: &str) {
        *self.0.lock().unwrap() = Some(blob.to_string());
    }
    fn clear(&self) {
        *self.0.lock().unwrap() = None;
    }
}

/// 存在一个文件里（冒烟 `cargo run -p kotone-plugin-music --example smoke -- --session <文件>`）。
pub struct FileSessionStore(pub PathBuf);

impl SessionStore for FileSessionStore {
    fn load(&self) -> Option<String> {
        std::fs::read_to_string(&self.0)
            .ok()
            .filter(|s| !s.trim().is_empty())
    }
    fn save(&self, blob: &str) {
        if let Some(parent) = self.0.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&self.0, blob);
    }
    fn clear(&self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 出错了（`Display` 是给玩家看的中文）。
#[derive(Debug, Clone, PartialEq)]
pub enum MusicError {
    /// 要先扫码登录。
    NeedLogin,
    /// 网易云说请求太频繁 / 要验证（-460、-462、8821…）：别马上重试。
    RateLimited(String),
    Network(String),
    Api {
        code: i64,
        message: String,
    },
}

impl fmt::Display for MusicError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NeedLogin => write!(f, "要先用网易云音乐 App 扫码登录"),
            Self::RateLimited(message) => {
                write!(f, "网易云音乐说操作太频繁了，等一会儿再试（{message}）")
            }
            Self::Network(message) => write!(f, "连不上网易云音乐：{message}"),
            Self::Api { code, message } if message.is_empty() => {
                write!(f, "网易云音乐返回错误 {code}")
            }
            Self::Api { code, message } => write!(f, "网易云音乐返回错误 {code}：{message}"),
        }
    }
}

impl std::error::Error for MusicError {}

/// 一个音乐来源。
#[async_trait]
pub trait MusicProvider: Send + Sync {
    /// 来源前缀（`ne`）。
    fn id(&self) -> &'static str;
    /// 登录的账号；没登录是 `None`。
    async fn account(&self) -> Result<Option<Account>, MusicError>;
    async fn login_qr_start(&self) -> Result<QrStart, MusicError>;
    async fn login_qr_poll(&self, key: &str) -> Result<QrPoll, MusicError>;
    async fn logout(&self) -> Result<(), MusicError>;
    /// 搜歌，返回这一页和后面还有没有。
    async fn search(
        &self,
        query: &str,
        offset: u32,
        limit: u32,
    ) -> Result<(Vec<Track>, bool), MusicError>;
    /// 播放链接；拿不到（没版权等）是 `None`。
    async fn stream(
        &self,
        track_id: &str,
        quality: Quality,
    ) -> Result<Option<StreamInfo>, MusicError>;
    /// 每日推荐（要登录）。
    async fn daily(&self) -> Result<Vec<Track>, MusicError>;
    /// 我的歌单（自己建的和收藏的，“我喜欢的音乐”排第一；要登录）。
    async fn playlists(&self) -> Result<Vec<Playlist>, MusicError>;
    async fn playlist(&self, id: &str) -> Result<(Playlist, Vec<Track>), MusicError>;
    /// “我喜欢的音乐”里的歌（要登录）。
    async fn liked(&self) -> Result<Vec<Track>, MusicError>;
    /// 私人 FM 的下一批（要登录）。
    async fn fm(&self) -> Result<Vec<Track>, MusicError>;
    /// 红心 / 取消红心（要登录）。
    async fn like(&self, track_id: &str, like: bool) -> Result<(), MusicError>;
    /// 这首歌在不在“我喜欢的音乐”里（没登录是 false）。
    async fn is_liked(&self, track_id: &str) -> Result<bool, MusicError>;
    /// 获取一首歌的歌词（按 songId 缓存）。
    async fn lyrics(&self, track_id: &str) -> Result<Lyrics, MusicError>;
}

/// 拆开带前缀的 ID：`ne:123` → `("ne", "123")`。
pub fn split_id(id: &str) -> Option<(&str, &str)> {
    let (provider, raw) = id.split_once(':')?;
    (!provider.is_empty() && !raw.is_empty()).then_some((provider, raw))
}

// ---------- 插件（ADR 038、068） ----------

/// 插件 id。
pub const ID: &str = "music";

/// 她的工具清单里这个插件的工具归哪一组（kotone-agent 的组 id，`tools.find` 按组找）：“游戏”。外壳的内置插件表照引用
/// （`tool_group`，第 4 步 9e-1 以前 kotone-agent 按插件 id 认）；要不要进清单待玩家定。
pub const TOOL_GROUP: Option<&str> = Some("game");
/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 技能（`skills/<名字>/SKILL.md`，（名字，文字））：她的上下文里放名字和一句描述（放歌马上做、怎么路由写在描述里，插件开着她就
/// 看得到），要用时读全文（锚点原则 5）。
pub const SKILLS: &[(&str, &str)] = &[("music", include_str!("../skills/music/SKILL.md"))];
/// 给玩家看的字的翻译（清单、页面、卡片、自动化的：写的中文就是键，ADR 066“国际化”）。
pub const MESSAGES: &[(&str, &str)] = &[("en", include_str!("../messages/en.json"))];
/// 自带的自动化（`automations/*.luau`，编进来：（文件名，文字））：外壳启动时交给宿主（`PluginHost::embed_automations`，ADR 067）。
pub const AUTOMATIONS: &[(&str, &str)] = &[
    (
        "login-expired.luau",
        include_str!("../automations/login-expired.luau"),
    ),
    (
        "login-needed.luau",
        include_str!("../automations/login-needed.luau"),
    ),
];
/// 音乐页（清单 `[[pages]]`，第 4 步 4b）：搜歌、每日推荐、私人 FM、你的歌单、播放条、扫码登录。
pub const HOME_PAGE: &str = "ui://music/home";
/// [`HOME_PAGE`] 的页面。
pub const HOME_APP: &str = include_str!("../app/home.html");
/// 左侧栏底部的小播放条（清单 `[sidebar]`，第 4 步 4b）。
pub const MINI_PAGE: &str = "ui://music/mini";
/// [`MINI_PAGE`] 的页面。
pub const MINI_APP: &str = include_str!("../app/mini.html");
/// 页面上的封面、头像是网易云图床上的图（`p1.music.126.net` 这类）：资源的 `_meta.ui.csp.resourceDomains` 声明（宿主照它拼页面的
/// `img-src`）。网易云给的地址有 `http://` 的，页面换成 `https://` 再用。
pub const COVER_DOMAINS: &[&str] = &["https://*.music.126.net"];
/// “登录过期”的卡片（清单 `[[cards]]`）：自带的“登录过期提醒”放。
pub const LOGIN_CARD: &str = "ui://music/cards/login";
/// [`LOGIN_CARD`] 的页面。
pub const LOGIN_APP: &str = include_str!("../app/cards/login.html");
/// 页面里放文字的那个位置：`var MESSAGES = /*KOTONE_MESSAGES*/{};`。
pub const MESSAGES_SLOT: &str = "/*KOTONE_MESSAGES*/{}";

/// 她放歌的工具（以前叫 `music`）。
pub const TOOL_PLAYER: &str = "music.player";
/// 播放模式 / 进度跳转 / 歌词查询（给伙伴、自动化、外部 Agent、页面）。
pub const TOOL_MODE: &str = "music.mode";
pub const TOOL_SEEK: &str = "music.seek";
pub const TOOL_LYRICS: &str = "music.lyrics";
/// 只给页面的工具。
pub const TOOL_STATE: &str = "music.state";
pub const TOOL_LOGIN_START: &str = "music.login_start";
pub const TOOL_LOGIN_CANCEL: &str = "music.login_cancel";
pub const TOOL_LOGOUT: &str = "music.logout";
pub const TOOL_SEARCH: &str = "music.search";
pub const TOOL_HOME: &str = "music.home";
pub const TOOL_PLAYLIST: &str = "music.playlist";
pub const TOOL_PLAY: &str = "music.play";
pub const TOOL_CONTROL: &str = "music.control";
pub const TOOL_QUEUE: &str = "music.queue";
pub const TOOL_SET_QUALITY: &str = "music.set_quality";
/// 0.2 以前的工具名（老插件表的 `music`）和现在的名字：参数前后一样，是改名（`kotone_core::upgrade::RENAMED_TOOLS` 同一张表），
/// 热键、程序、权限规则里用到的升级时改成新名字。音乐页的 `music.*` 名字没变。
pub const OLD_TOOLS: &[(&str, &str)] = &[("music", TOOL_PLAYER)];
/// 事件：登录过期了 / 过期以后又登好了。
pub const EVENT_LOGIN_EXPIRED: &str = "music.login_expired";
pub const EVENT_LOGGED_IN: &str = "music.logged_in";
/// 她要放歌、网易云没登录（不是过期；防抖，见 [`login::Needed`]）：自带的“要登录提醒”放一张带登录按钮的卡片（第 4 步 4b）。
pub const EVENT_LOGIN_NEEDED: &str = "music.login_needed";
/// 网易云登录凭据在凭据库里的名字（插件桥上的短名 `netease`）。搬上桥以前老宿主存的条目叫 `music:netease`，外壳把这个短名接到
/// 那个条目上（ADR 072：条目名不变，升级后不用重新登录），见 [`LEGACY_SECRETS`]。
pub const SECRET: &str = "netease";
/// 凭据短名 → 搬上桥以前的条目名（外壳照它读写，不另起一份）。
pub const LEGACY_SECRETS: &[(&str, &str)] = &[(SECRET, "music:netease")];
/// 页面搬进插件以前的旧地址 → 现在的：她的 `ui.open`、热键（“打开页面”升级成的自动化）、以前对话里的卡片记着旧地址，宿主照这张表
/// 改到新地址（`plugins_list` 的 `bridge.oldPages`）。4a：以前推送的“登录过期”卡片（外壳里的 Svelte，`ui://kotone/music/login`）
/// 换成这个插件的卡片 [`LOGIN_CARD`]（数据一样：`{stage, nickname?}`）；4b：音乐页（外壳里的 Svelte，`ui://kotone/music/home`）
/// 换成 [`HOME_PAGE`]。
pub const OLD_PAGES: &[(&str, &str)] = &[
    ("ui://kotone/music/login", LOGIN_CARD),
    ("ui://kotone/music/home", HOME_PAGE),
];
/// “玩家开的”标记的名字（ADR 062 第 2 期）：音乐在放。
pub const PLAYING: &str = "playing";

/// 正在出声：在放，或者在加载下一首（切歌、自动放下一首时短暂是“加载中”，算还在放）。离开这两种（放完、出错、暂停、停了）
/// 就去掉“玩家开的”标记。
pub fn sounding(status: Status) -> bool {
    matches!(status, Status::Playing | Status::Loading)
}

/// 这一次调用之后“音乐在放”的标记怎么改（ADR 062 第 2 期）：`Some(true)` = 开始放（放、接着放、切歌、暂停 / 继续切换）——
/// 真在出声就标“玩家开的”（宿主核对是不是玩家刚在页面上点的、或者她在处理玩家亲口的话；不是就标不上），没出声就去掉；
/// `Some(false)` = 停了（暂停、停止），去掉；`None` = 和放不放无关。
pub fn playback_change(tool: &str, arguments: &serde_json::Value) -> Option<bool> {
    let action = arguments
        .get("action")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    match (tool, action) {
        (TOOL_PLAY, _) => Some(true),
        (
            TOOL_PLAYER | TOOL_CONTROL,
            "play" | "resume" | "next" | "previous" | "toggle" | "queue_play",
        ) => Some(true),
        (TOOL_PLAYER | TOOL_CONTROL, "pause" | "stop" | "queue_clear") => Some(false),
        _ => None,
    }
}

/// 网易云音乐插件（真的网易云、真的播放器）。
pub fn server() -> kotone_plugin::sdk::PluginServer {
    app::server_with(app::real())
}

/// 一页的 HTML，翻译嵌进 [`MESSAGES_SLOT`]（`</` 换成 `<\/`，不让文字结束 `<script>`）。
pub fn app_html(app: &str) -> String {
    let messages: serde_json::Map<String, serde_json::Value> = MESSAGES
        .iter()
        .map(|(lang, text)| {
            let parsed: serde_json::Value =
                serde_json::from_str(text).expect("messages/*.json 是 JSON（测试锁着）");
            (lang.to_string(), parsed)
        })
        .collect();
    let json = serde_json::Value::Object(messages)
        .to_string()
        .replace("</", "<\\/");
    app.replacen(MESSAGES_SLOT, &json, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 第 4 步 4b：页面搬进插件以后只有一份英文（`messages/en.json`，中文原文就是键）：没有外壳那套 `plugin_<id>_*` 的键、也没有
    /// 别的语言文件；插件名、说明照清单的中文查得到（每句都有英文、没有用不到的，由 tests/tools.rs 查）。
    #[test]
    fn one_english_table_keyed_by_the_chinese_text() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("messages");
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(
            files,
            ["en.json"],
            "只有英文一份（没有 zh-CN.json、bridge/）"
        );
        let en: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(MESSAGES[0].1).unwrap();
        assert_eq!(MESSAGES.len(), 1);
        for (key, value) in &en {
            assert!(!key.starts_with("plugin_"), "外壳的键：{key}");
            assert!(
                value.as_str().is_some_and(|v| !v.trim().is_empty()),
                "{key}"
            );
        }
        let manifest = kotone_plugin::Manifest::from_toml(MANIFEST).unwrap();
        assert_eq!(en[&manifest.name], "NetEase Cloud Music");
        assert!(en.contains_key(&manifest.description));
    }

    /// ADR 062 第 2 期：放完、出错、暂停、停了（离开“在放 / 加载中”）就去掉标记；切歌时的“加载中”不算停。
    #[test]
    fn the_mark_lasts_only_while_music_sounds() {
        assert!(sounding(Status::Playing) && sounding(Status::Loading));
        for status in [Status::Idle, Status::Paused, Status::Error] {
            assert!(!sounding(status), "{status:?}");
        }
    }

    /// ADR 062 第 2 期：哪些调用开始放（要标“玩家开的”）、哪些停了（去掉）、哪些无关。第 4 步 4a：她的工具改名 `music.player`
    /// （以前的 `music`），规矩不变。
    #[test]
    fn playback_changes_follow_the_action() {
        use serde_json::json;
        assert_eq!(
            playback_change(TOOL_PLAY, &json!({"tracks": []})),
            Some(true)
        );
        for action in ["play", "resume", "next", "previous"] {
            assert_eq!(
                playback_change(TOOL_PLAYER, &json!({"action": action})),
                Some(true),
                "{action}"
            );
        }
        assert_eq!(
            playback_change(TOOL_CONTROL, &json!({"action": "toggle"})),
            Some(true)
        );
        for action in ["pause", "stop"] {
            assert_eq!(
                playback_change(TOOL_PLAYER, &json!({"action": action})),
                Some(false)
            );
            assert_eq!(
                playback_change(TOOL_CONTROL, &json!({"action": action})),
                Some(false)
            );
        }
        for (tool, action) in [
            (TOOL_PLAYER, "now"),
            (TOOL_PLAYER, "volume"),
            (TOOL_PLAYER, "like"),
            (TOOL_CONTROL, "seek"),
            (TOOL_STATE, ""),
            (TOOL_SEARCH, ""),
        ] {
            assert_eq!(playback_change(tool, &json!({"action": action})), None);
        }
    }

    #[test]
    fn ids_and_serde_shapes_match_the_frontend_contract() {
        assert_eq!(split_id("ne:123"), Some(("ne", "123")));
        assert_eq!(split_id("123"), None);
        assert_eq!(split_id("ne:"), None);
        let track = Track {
            id: "ne:1".into(),
            name: "晴天".into(),
            artists: vec!["周杰伦".into()],
            album: "叶惠美".into(),
            cover_url: None,
            duration_ms: 269_000,
            playable: Playable::Vip,
            reason: Some("要网易云 VIP".into()),
        };
        let v = serde_json::to_value(&track).unwrap();
        assert_eq!(v["coverUrl"], serde_json::Value::Null);
        assert_eq!(v["durationMs"], 269_000);
        assert_eq!(v["playable"], "vip");
        assert_eq!(track.title(), "晴天 - 周杰伦");
        assert_eq!(serde_json::to_value(Quality::Exhigh).unwrap(), "exhigh");
        assert_eq!(Quality::default(), Quality::Exhigh);
        assert_eq!(Quality::Lossless.bitrate(), 999_000);
    }

    #[test]
    fn errors_read_as_chinese_for_the_player() {
        assert!(MusicError::NeedLogin.to_string().contains("扫码登录"));
        assert_eq!(
            MusicError::Api {
                code: 400,
                message: String::new()
            }
            .to_string(),
            "网易云音乐返回错误 400"
        );
    }

    #[test]
    fn session_stores_round_trip() {
        let memory = MemorySessionStore::default();
        assert_eq!(memory.load(), None);
        memory.save("x");
        assert_eq!(memory.load().as_deref(), Some("x"));
        memory.clear();
        assert_eq!(memory.load(), None);
        let dir = tempfile::tempdir().unwrap();
        let file = FileSessionStore(dir.path().join("a").join("session.json"));
        file.save("{}");
        assert_eq!(file.load().as_deref(), Some("{}"));
        file.clear();
        assert_eq!(file.load(), None);
    }
}
