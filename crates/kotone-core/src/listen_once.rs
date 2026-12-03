//! 地基·听的“听一句”（ADR 056 第 4 期）：给自动化用的能力，也是 ADR 070 语音输入的第一步。这里只有名字、参数、结果和能力
//! 目录里的那一条；怎么听（麦克风、识别会话、和呼叫抢麦克风）在 `kotone_stt::hearing`（`Hearing::listen_once`），程序里的全局
//! 函数在 kotone-script，桌面端的宿主把两头接起来。
//!
//! 程序里：`listen("release")`、`listen("silence", {timeout = 秒, hotwords = {…}})`，或者照 ADR 写成表
//! `listen{["until"] = "release", timeout = 秒, hotwords = {…}}` → `{ text, cancelled, durationMs, reason }`。
//! （ADR 原文是 `listen{until = "release"}`，但 `until` 是 Lua 的关键字，`{until = …}` 是语法错误，所以表里要写
//! `["until"]`；第一个参数直接写字符串最省事。）
//!
//! - `"release"`：热键按住期间一直听，松开结束（ADR 063 的“这个键”，按住的热键才知道松开）；
//! - `"silence"`：说完自动停（静音判停）；
//! - `"again"`：再按一次同一个键结束（录音笔）；
//! - `"auto"`：照呼叫键“自动”方式的判断——点一下照“说一句就走”，按住超过 `hotkeys.holdMs` 松开就结束
//!   （[`auto_release_ends`]，按着的时候静音判停不算数）。呼叫键的“自动”和这里是同一个判断（ADR 070 第 2b 期整套搬进来：
//!   呼叫键 `kotone_stt` 的 `remember_press` 也调它，门槛同是 `hotkeys.holdMs`）。
//!
//! 不是热键触发的那一次（▶、定时、游戏事件、她和外部 Agent 运行的）没有“这个键”：`release` / `again` / `auto` 要它，报错说明
//! 要热键触发（保守：不猜成别的方式）；`release` 还要按住的热键（`press = "hold"`），按一下的热键不报松开。有键时，不管哪种方式，
//! 再按一次同一个键都算“说完了”（和呼叫键“正在听时再按 = 说完了”一样）。
//!
//! 听到的是玩家自己说的话：程序拿得到原文（`text`）。这和读游戏聊天、看屏幕（别人写的字，只给不透明的句柄）不一样——
//! 锚点“语音输入是一条自动化”就是“听一句 → 文字处理 → 发到游戏聊天”，程序本来就要拿着这句话往下做。

use std::time::Duration;

use serde_json::json;

use crate::catalog::{Capability, Effect, Exits, Route};

/// 能力目录里的名字。
pub const NAME: &str = "hearing.listen";
/// 程序里的简写（全局函数）。
pub const LUA: &str = "listen";

/// 不写 `timeout` 时最多听多少秒。
pub const DEFAULT_TIMEOUT_SECS: u64 = 60;
/// `timeout` 最多多少秒（和识别会话的单次上限一样，10 分钟）。
pub const MAX_TIMEOUT_SECS: u64 = 600;
/// 额外的热词最多几个、每个最多几个字。
pub const MAX_HOTWORDS: usize = 50;
pub const MAX_HOTWORD_CHARS: usize = 32;

/// 没就绪、被停下、玩家按着呼叫键……时 `reason` 里的几句。
pub const REASON_STOPPED: &str = "已停下";
pub const REASON_CALL_KEY_HELD: &str = "玩家按着呼叫键";
/// 呼叫优先（ADR 056 第 4 期审查后）：“听一句”在听时玩家按了呼叫键（或点了呼叫按钮），这一句取消、照常开她的会话。
pub const REASON_CALL_KEY_PRESSED: &str = "玩家按了呼叫键";
pub const REASON_CANCELLED: &str = "这次录音被取消了";
pub const REASON_MIC_BUSY: &str = "麦克风一直被占着，没等到";

/// 什么时候结束。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Until {
    /// 松开热键结束。
    Release,
    /// 说完自动停（缺省）。
    #[default]
    Silence,
    /// 再按一次同一个键结束。
    Again,
    /// 点一下照“说一句就走”，按住超过一会儿照“按住说话”。
    Auto,
}

impl Until {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "release" => Some(Self::Release),
            "silence" => Some(Self::Silence),
            "again" => Some(Self::Again),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Silence => "silence",
            Self::Again => "again",
            Self::Auto => "auto",
        }
    }

    /// 要热键触发的那一次带的“这个键”才知道什么时候结束。
    pub fn needs_key(self) -> bool {
        !matches!(self, Self::Silence)
    }

    /// 靠静音判停结束（说一句就走、自动）。
    pub fn uses_silence(self) -> bool {
        matches!(self, Self::Silence | Self::Auto)
    }
}

/// 自动：松开时这一下算不算按住说话（按了 `hold_ms` 毫秒以上）。短于它 = 点了一下，接着照说一句就走等说完。
/// 呼叫键的“自动”方式和程序里的 `listen("auto")` 共用这一个判断（ADR 070：原来在 `hotkey_options`，2b 期搬进地基的 listen）。
pub fn auto_release_ends(held: Duration, hold_ms: u32) -> bool {
    held >= Duration::from_millis(u64::from(hold_ms))
}

/// 没有“这个键”（不是热键触发的那一次）时用了要键的方式：报错说明。
pub fn needs_key_error(until: Until) -> String {
    format!(
        "listen 的 until = \"{}\" 要热键触发的那一次（它要等这个键{}）；不是热键触发的（▶、定时、游戏事件、她或外部 Agent 运行的）用 \"silence\"",
        until.as_str(),
        match until {
            Until::Release => "松开",
            Until::Again => "再按一次",
            _ => "松开或再按一次",
        }
    )
}

/// `release` 碰上按一下的热键（不报松开）：报错说明。
pub const RELEASE_NEEDS_HOLD: &str = "listen 的 until = \"release\" 要按住的热键（热键表那一条写 press = \"hold\"）：按一下的热键不报松开；按一下的用 \"again\" 或 \"silence\"";

/// 程序给的参数（已经检查过）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ListenArgs {
    pub until: Until,
    /// 最多听多少秒（到点就结束这一句，照听到的返回）；也是最多等麦克风多久。
    pub timeout_secs: u64,
    /// 这一句额外的热词（接在当前游戏的热词后面；识别引擎支持热词时才有用）。
    pub hotwords: Vec<String>,
    /// 这一句录进评测录档（`~/.kotone/eval/`，0.1 的格式，`kotone-cli eval` 读；设置 `evalRecording` 开着时才录）。程序里
    /// `listen(until, {eval = true})`：语音输入的“语音输入”自动化写它（ADR 070 第 2 期）。地基不认是谁在听，只认这个参数；外壳
    /// 只让 Kotone 自带插件带的自动化写的算数（别的当 false）。
    pub eval: bool,
    /// `silence` / `auto` 一直没开口也不提前收起（到 `timeout` 或再按一下这个键为止）。程序里 `listen(until, {keep_waiting = true})`：
    /// 语音输入的“说一句就走”“一直听”照 0.1 写它（0.1 这两种一直不开口不会自己停，第 4 步 2c）。不写是 false（照
    /// `assistant.wake.noSpeechTimeoutMs` 提前收起，和呼叫键一样）。
    pub keep_waiting: bool,
}

impl ListenArgs {
    /// 检查程序给的参数：`until` 不写是 `"silence"`；`timeout` 是 1–600 的秒数，不写 60；`hotwords` 最多 50 个、每个最多 32 字，
    /// 空的去掉、重复的去掉。
    pub fn check(
        until: Option<&str>,
        timeout: Option<f64>,
        hotwords: Vec<String>,
    ) -> Result<Self, String> {
        let until = match until {
            None => Until::default(),
            Some(value) => Until::parse(value).ok_or_else(|| {
                format!("listen 的 until 只能是 \"release\"、\"silence\"、\"again\"、\"auto\"（收到 \"{value}\"）")
            })?,
        };
        let timeout_secs = match timeout {
            None => DEFAULT_TIMEOUT_SECS,
            Some(t) if t.is_finite() && t >= 1.0 && t <= MAX_TIMEOUT_SECS as f64 => t.ceil() as u64,
            Some(_) => return Err(format!("listen 的 timeout 是秒数，1 到 {MAX_TIMEOUT_SECS}")),
        };
        let mut words: Vec<String> = Vec::new();
        for word in hotwords {
            let word = word.trim().to_string();
            if word.is_empty() || words.contains(&word) {
                continue;
            }
            if word.chars().count() > MAX_HOTWORD_CHARS || word.contains(['\r', '\n']) {
                return Err(format!(
                    "listen 的热词每个最多 {MAX_HOTWORD_CHARS} 字、不能换行"
                ));
            }
            words.push(word);
        }
        if words.len() > MAX_HOTWORDS {
            return Err(format!("listen 的热词最多 {MAX_HOTWORDS} 个"));
        }
        Ok(Self {
            until,
            timeout_secs,
            hotwords: words,
            eval: false,
            keep_waiting: false,
        })
    }
}

/// 听到的结果（程序里是 `{ text, cancelled, durationMs, reason }`）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Heard {
    /// 听到的话（玩家自己说的，原文；没说话是空的）。
    pub text: String,
    /// 没听成：被停下、Esc、玩家按着呼叫键、“听”没就绪、麦克风一直被占着、识别出错。
    pub cancelled: bool,
    /// 没听成的原因（`cancelled` 时才有）。
    pub reason: Option<String>,
    /// 听了多久（毫秒，从开始收音到收尾）。
    pub duration_ms: u64,
}

impl Heard {
    pub fn said(text: impl Into<String>, duration_ms: u64) -> Self {
        Self {
            text: text.into(),
            cancelled: false,
            reason: None,
            duration_ms,
        }
    }

    pub fn cancelled(reason: impl Into<String>) -> Self {
        Self {
            text: String::new(),
            cancelled: true,
            reason: Some(reason.into()),
            duration_ms: 0,
        }
    }
}

/// 能力目录里的“听一句”（ADR 058）：影响是只读（读麦克风，锚点四档的“只读”），不另加限制；出口这一期都关着，只有自动化
/// Lua 的全局函数 `listen` 是它的简写（ADR 056：“名字和参数登记进能力目录，Lua 里是全局函数”）。谁在听一定显示在悬浮窗上
/// （地基直接画，不经过脚本）。
pub fn capability() -> Capability {
    Capability::new(
        NAME,
        format!(
            "听玩家说一句，返回听到的话：{{text, cancelled, durationMs, reason}}。until：release 热键按住期间一直听、松开结束（要按住的热键触发）；silence 说完自动停（缺省）；again 再按一次同一个键结束；auto 点一下照说一句就走、按住超过一会儿照按住说话。release / again / auto 要热键触发的那一次；有键时再按一次同一个键都算说完了。timeout 最多听多少秒（1–{MAX_TIMEOUT_SECS}，缺省 {DEFAULT_TIMEOUT_SECS}），到点照听到的返回；hotwords 这一句额外的热词（最多 {MAX_HOTWORDS} 个）。她的会话在用麦克风时等它结束；没有键的还要等说话队列空了再开麦（等的时间算进 timeout）；听的时候玩家按了呼叫键，这一句取消、照常呼叫（呼叫优先）。玩家按着或按了呼叫键、停下、Esc、“听”没就绪（本地识别没加载）时 cancelled = true、reason 写原因；silence / auto 一直没开口提前收起，text 是空的。在听的时候悬浮窗写明是谁在听。"
        ),
        json!({"type": "object", "additionalProperties": false, "properties": {
            "until": {"type": "string", "enum": ["release", "silence", "again", "auto"], "default": "silence"},
            "timeout": {"type": "number", "minimum": 1, "maximum": MAX_TIMEOUT_SECS, "default": DEFAULT_TIMEOUT_SECS, "description": "最多听多少秒"},
            "hotwords": {"type": "array", "maxItems": MAX_HOTWORDS, "items": {"type": "string", "minLength": 1, "maxLength": MAX_HOTWORD_CHARS}}
        }}),
        &[],
        Route::Hearing,
    )
    .output(json!({"type": "object", "required": ["text", "cancelled", "durationMs"], "properties": {
        "text": {"type": "string"},
        "cancelled": {"type": "boolean"},
        "durationMs": {"type": "integer", "minimum": 0},
        "reason": {"type": "string"}
    }}))
    .effect(Effect::Read)
    .exits(Exits::NONE)
    .lua(&[LUA])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn until_values() {
        for until in [Until::Release, Until::Silence, Until::Again, Until::Auto] {
            assert_eq!(Until::parse(until.as_str()), Some(until));
        }
        assert_eq!(Until::parse("Release"), None);
        assert_eq!(Until::default(), Until::Silence);
        assert!(!Until::Silence.needs_key());
        assert!(Until::Release.needs_key() && Until::Again.needs_key() && Until::Auto.needs_key());
        assert!(Until::Silence.uses_silence() && Until::Auto.uses_silence());
        assert!(!Until::Release.uses_silence() && !Until::Again.uses_silence());
        assert!(needs_key_error(Until::Release).contains("热键触发"));
    }

    /// 呼叫键的“自动”和 `listen("auto")` 同一个判断（ADR 070 第 2b 期从 `hotkey_options_tests` 搬来，断言一字不改）。
    #[test]
    fn auto_tap_is_one_shot_and_a_long_hold_is_hold_to_talk() {
        let threshold = crate::hotkey_options::DEFAULT_HOLD_MS;
        assert!(
            !auto_release_ends(Duration::from_millis(80), threshold),
            "点一下"
        );
        assert!(!auto_release_ends(Duration::from_millis(299), threshold));
        assert!(
            auto_release_ends(Duration::from_millis(300), threshold),
            "按住"
        );
        assert!(auto_release_ends(Duration::from_secs(4), threshold));
    }

    #[test]
    fn args_are_checked() {
        let args = ListenArgs::check(None, None, Vec::new()).unwrap();
        assert_eq!(args.until, Until::Silence);
        assert_eq!(args.timeout_secs, DEFAULT_TIMEOUT_SECS);
        let args = ListenArgs::check(
            Some("release"),
            Some(2.5),
            vec![" 闪现 ".into(), "".into(), "闪现".into(), "大龙".into()],
        )
        .unwrap();
        assert_eq!(args.until, Until::Release);
        assert_eq!(args.timeout_secs, 3);
        assert_eq!(args.hotwords, ["闪现", "大龙"]);
        assert!(ListenArgs::check(Some("hold"), None, Vec::new()).is_err());
        assert!(ListenArgs::check(None, Some(0.5), Vec::new()).is_err());
        assert!(ListenArgs::check(None, Some(601.0), Vec::new()).is_err());
        assert!(ListenArgs::check(None, Some(f64::NAN), Vec::new()).is_err());
        assert!(ListenArgs::check(None, None, vec!["字".repeat(33)]).is_err());
        let many: Vec<String> = (0..51).map(|i| format!("词{i}")).collect();
        assert!(ListenArgs::check(None, None, many).is_err());
    }

    /// 目录里的那一条：只读、出口都关着、程序里的简写是 `listen`。
    #[test]
    fn the_catalog_entry() {
        let cap = capability();
        assert_eq!(cap.name, NAME);
        assert_eq!(cap.effect, Effect::Read);
        assert_eq!(cap.exits, Exits::NONE);
        assert_eq!(cap.lua, [LUA]);
        assert_eq!(cap.route, Route::Hearing);
    }
}
