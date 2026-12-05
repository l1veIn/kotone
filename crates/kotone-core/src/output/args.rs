//! 输出的参数（ADR 061“七个输出，一个名字”）：上下限、缺省值和检查，各出口共用一份——外部 Agent 经工具服务、桌面执行
//! 时，自动化程序里的 Lua 函数（脚本引擎照这里的上限查）。目录里的 Schema（`crate::catalog::output`）也照这里写。

use std::time::Duration;

use serde_json::Value;

use super::card::Tone;
use super::queue::{DEFAULT_EXPIRES, DEFAULT_URGENCY, MAX_URGENCY};

/// 说一句、弹幕一次最多几个字（和提醒一样）。
pub const MAX_SAY_CHARS: usize = 300;
/// `say` 的 `written`（只有伙伴的回答能用）最多几个字。
pub const MAX_WRITTEN_CHARS: usize = 4000;
/// `expires` 缺省几秒。
pub const DEFAULT_EXPIRES_SECS: u64 = DEFAULT_EXPIRES.as_secs();
/// `expires` 最多几秒（10 分钟：再久就不是“说一句”了）。
pub const MAX_EXPIRES_SECS: u64 = 600;
/// 卡片的 `summary` 最多几个字：一行（和以前推送的一行一样，悬浮窗的气泡里放得下两行左右）。
pub const MAX_SUMMARY_CHARS: usize = 40;
/// 卡片的 `key` 最多几个字符。
pub const MAX_CARD_KEY_CHARS: usize = 64;
/// 卡片里追加的一行（`append.text`）最多多少字。
pub const MAX_CARD_LINE_CHARS: usize = 200;
/// 追加的那一行下面的小字（`append.detail`，例如听到的原话）最多多少字。
pub const MAX_CARD_DETAIL_CHARS: usize = 300;
/// 一张卡片里留最近几行（更早的只算在“一共几行”里）。
pub const CARD_LINES_KEPT: usize = 30;
/// 叫伙伴那句话最多几个字（和以前的“让她做”一样）。
pub const MAX_ASK_CHARS: usize = 500;
/// 问玩家那句话最多几个字（和她的 `reply.ask` 一样）。
pub const MAX_ASK_PLAYER_CHARS: usize = 120;
/// 问玩家最多几个选项。
pub const MAX_CHOICES: usize = 4;
/// 一个选项最多几个字（按钮上放得下）。
pub const MAX_CHOICE_CHARS: usize = 12;
/// 问玩家缺省的两个选项（ADR 061：“可以 / 不要”）。
pub const DEFAULT_CHOICES: [&str; 2] = ["可以", "不要"];
/// 问玩家缺省等几秒。
pub const DEFAULT_ASK_TIMEOUT_SECS: u64 = 30;
/// 问玩家最少、最多等几秒。
pub const MIN_ASK_TIMEOUT_SECS: u64 = 5;
pub const MAX_ASK_TIMEOUT_SECS: u64 = 120;

/// 一句 `say`（别人的：自动化、外部 Agent、插件）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Say {
    pub text: String,
    /// 0–3。
    pub urgency: u8,
    /// 多久以后就不用说了。
    pub expires: Duration,
    /// 念不出来、过时了改弹幕。
    pub fallback: bool,
}

impl Say {
    /// 只给了话：缺省 urgency 1、10 秒、改弹幕。
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            urgency: DEFAULT_URGENCY,
            expires: DEFAULT_EXPIRES,
            fallback: true,
        }
    }
}

/// 一张卡片（别人的：自动化、外部 Agent）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub summary: String,
    /// 同一个 key 原地更新；None 每次都是新的一张。
    pub key: Option<String>,
    /// 摘要也进伙伴的上下文。
    pub tell_her: bool,
    /// 卡片的界面（ADR 066：插件的 MCP App 页面 `ui://<插件>/…`，聊天里 inline 显示、悬浮窗只显示摘要）。只有插件带的自动化
    /// 能带、只能指向它自己插件的页面（宿主核对，ADR 067 第 3 期）；外部 Agent 的 `card` 不收它。
    pub ui: Option<CardUi>,
    /// 往这张卡片（同一个 `key`）里追加一行（第 4 步 6b 审查：她当同传时一句一行，和以前“这局的同传”一样），卡片里留最近
    /// [`CARD_LINES_KEPT`] 行；`summary` 照旧是卡片的一行摘要（悬浮窗显示的那句）。要带 `key`。
    pub append: Option<CardLine>,
    /// 不在悬浮窗显示（只记进聊天；例如玩家选了弹幕，这一句已经用弹幕显示过了）。缺省 false。
    pub hide_floating: bool,
    /// 好坏（第 11b 期，玩家 2026-12-05 定）：一行字 / 卡片的摘要按它上色（好 / 可以 / 不好，和以前推送一格的 `tone` 同一套，
    /// [`Tone`]）。没有 = 普通，和加它以前一模一样。
    pub tone: Option<Tone>,
}

/// 卡片里追加的一行：正文、下面一行小字（可选）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardLine {
    pub text: String,
    pub detail: Option<String>,
}

/// 卡片带的界面：页面地址、给页面的参数和数据（MCP Apps 的 `structuredContent`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardUi {
    pub uri: String,
    pub params: Value,
    pub data: Value,
}

/// `ui://` 地址最长多少字。
pub const MAX_CARD_UI_URI_CHARS: usize = 200;
/// 卡片带的参数和数据（JSON）合起来最多多少字节。
pub const MAX_CARD_UI_BYTES: usize = 16 * 1024;

/// 查卡片带的界面：地址是 `ui://<插件>/<路径>`、不能是 Kotone 自己的（`ui://kotone/`）；参数和数据不太大。插件那一段由宿主
/// 再核对（只能是这条自动化所属的插件）。
pub fn card_ui(uri: &str, params: Value, data: Value) -> Result<CardUi, String> {
    let uri = uri.trim();
    let rest = uri
        .strip_prefix("ui://")
        .filter(|rest| !rest.is_empty() && !rest.starts_with("kotone/"))
        .ok_or_else(|| "卡片的 ui.uri 要写成 ui://<插件 id>/<页面>".to_string())?;
    if uri.chars().count() > MAX_CARD_UI_URI_CHARS
        || !rest.contains('/')
        || uri.contains(char::is_whitespace)
    {
        return Err(format!(
            "卡片的 ui.uri 要写成 ui://<插件 id>/<页面>（最多 {MAX_CARD_UI_URI_CHARS} 字、不能有空格）"
        ));
    }
    let size = params.to_string().len() + data.to_string().len();
    if size > MAX_CARD_UI_BYTES {
        return Err(format!(
            "卡片的 ui.params 和 ui.data 合起来超过 {} KB",
            MAX_CARD_UI_BYTES / 1024
        ));
    }
    Ok(CardUi {
        uri: uri.to_string(),
        params,
        data,
    })
}

impl CardUi {
    /// 页面地址里的插件 id（`ui://<插件>/…` 的那一段）。
    pub fn plugin(&self) -> &str {
        self.uri
            .strip_prefix("ui://")
            .and_then(|rest| rest.split('/').next())
            .unwrap_or_default()
    }
}

/// 问玩家一句。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskPlayer {
    pub text: String,
    /// 按钮上的选项（至少一个；缺省“可以 / 不要”）。
    pub choices: Vec<String>,
    pub timeout: Duration,
}

impl AskPlayer {
    /// 是缺省的“可以 / 不要”（通话里照“好 / 不要”这类说法认）。
    pub fn yes_no(&self) -> bool {
        self.choices == DEFAULT_CHOICES
    }
}

/// 去掉首尾空白，检查字数（1..=max）。
pub fn words(text: &str, max: usize, what: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > max {
        return Err(format!("{what}要 1–{max} 个字"));
    }
    Ok(text.to_string())
}

/// `urgency`：0–3。
pub fn urgency(value: i64) -> Result<u8, String> {
    u8::try_from(value)
        .ok()
        .filter(|u| *u <= MAX_URGENCY)
        .ok_or_else(|| format!("urgency 只能是 0–{MAX_URGENCY}"))
}

/// `expires`：1–600 秒。
pub fn expires(seconds: i64) -> Result<Duration, String> {
    u64::try_from(seconds)
        .ok()
        .filter(|s| (1..=MAX_EXPIRES_SECS).contains(s))
        .map(Duration::from_secs)
        .ok_or_else(|| format!("expires 只能是 1–{MAX_EXPIRES_SECS} 秒"))
}

/// 卡片的 `key`：1–64 个字符、一行。
pub fn card_key(key: &str) -> Result<String, String> {
    let key = key.trim();
    if key.is_empty() || key.chars().count() > MAX_CARD_KEY_CHARS || key.contains(['\r', '\n']) {
        return Err(format!("key 要 1–{MAX_CARD_KEY_CHARS} 个字符、一行"));
    }
    Ok(key.to_string())
}

/// `tone` 的几个值（和存盘的一样：[`Tone`] 小写）。
pub const TONES: [&str; 3] = ["good", "ok", "bad"];

/// `tone`：`good`（好）/ `ok`（可以）/ `bad`（不好）。
pub fn tone(value: &str) -> Result<Tone, String> {
    match value.trim() {
        "good" => Ok(Tone::Good),
        "ok" => Ok(Tone::Ok),
        "bad" => Ok(Tone::Bad),
        _ => Err("tone 只能是 good（好）、ok（可以）、bad（不好）".into()),
    }
}

/// 卡片的 `summary`：1–40 个字、一行。
pub fn summary(text: &str) -> Result<String, String> {
    let text = words(text, MAX_SUMMARY_CHARS, "summary ")?;
    if text.contains(['\r', '\n']) {
        return Err("summary 只有一行，不能换行".into());
    }
    Ok(text)
}

/// 问玩家的选项：1–4 个，每个 1–12 个字、不重复。
pub fn choices(list: &[String]) -> Result<Vec<String>, String> {
    if list.is_empty() || list.len() > MAX_CHOICES {
        return Err(format!("choices 要 1–{MAX_CHOICES} 个"));
    }
    let mut out: Vec<String> = Vec::new();
    for choice in list {
        let choice = words(choice, MAX_CHOICE_CHARS, "每个选项")?;
        if out.contains(&choice) {
            return Err(format!("choices 里“{choice}”写了两次"));
        }
        out.push(choice);
    }
    Ok(out)
}

/// 问玩家等几秒：5–120。
pub fn ask_timeout(seconds: i64) -> Result<Duration, String> {
    u64::try_from(seconds)
        .ok()
        .filter(|s| (MIN_ASK_TIMEOUT_SECS..=MAX_ASK_TIMEOUT_SECS).contains(s))
        .map(Duration::from_secs)
        .ok_or_else(|| format!("timeout 只能是 {MIN_ASK_TIMEOUT_SECS}–{MAX_ASK_TIMEOUT_SECS} 秒"))
}

fn object(args: &Value) -> Result<&serde_json::Map<String, Value>, String> {
    args.as_object()
        .ok_or_else(|| "参数必须是 JSON 对象".to_string())
}

fn only(args: &serde_json::Map<String, Value>, known: &[&str]) -> Result<(), String> {
    match args.keys().find(|k| !known.contains(&k.as_str())) {
        Some(key) => Err(format!("不认识的参数 {key}")),
        None => Ok(()),
    }
}

fn string<'a>(
    args: &'a serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{key} 要是字符串")),
    }
}

fn integer(args: &serde_json::Map<String, Value>, key: &str) -> Result<Option<i64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .map(Some)
            .ok_or_else(|| format!("{key} 要是整数")),
    }
}

fn boolean(args: &serde_json::Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(format!("{key} 要是 true / false")),
    }
}

/// 别人的 `say` 的 JSON 参数（外部 Agent）：`text`、`urgency`、`expires`、`fallback`。`written` 只有伙伴的回答能用，别人给了
/// 报错（详细内容用 `card`）。
pub fn parse_say(args: &Value) -> Result<Say, String> {
    let args = object(args)?;
    only(args, &["text", "written", "urgency", "expires", "fallback"])?;
    if args.get("written").is_some_and(|w| !w.is_null()) {
        return Err("written 只有伙伴的回答能用；要给玩家看详细内容，用 card".into());
    }
    let text = words(string(args, "text")?.unwrap_or(""), MAX_SAY_CHARS, "text ")?;
    let mut say = Say::new(text);
    if let Some(u) = integer(args, "urgency")? {
        say.urgency = urgency(u)?;
    }
    if let Some(e) = integer(args, "expires")? {
        say.expires = expires(e)?;
    }
    if let Some(f) = boolean(args, "fallback")? {
        say.fallback = f;
    }
    Ok(say)
}

/// 弹幕的 JSON 参数：`text`。
pub fn parse_danmaku(args: &Value) -> Result<String, String> {
    let args = object(args)?;
    only(args, &["text"])?;
    words(string(args, "text")?.unwrap_or(""), MAX_SAY_CHARS, "text ")
}

/// 卡片的 JSON 参数：`summary`、`key`、`tell_her`、`append`（`{text, detail}`，要带 `key`）、`floating`（false = 不在悬浮窗显示）、
/// `tone`（`good` / `ok` / `bad`，第 11b 期）。
pub fn parse_card(args: &Value) -> Result<Card, String> {
    let args = object(args)?;
    only(
        args,
        &["summary", "key", "tell_her", "append", "floating", "tone"],
    )?;
    let key = string(args, "key")?.map(card_key).transpose()?;
    let append = match args.get("append") {
        None | Some(Value::Null) => None,
        Some(Value::Object(line)) => {
            if key.is_none() {
                return Err("append 要和 key 一起用：同一个 key 的那张卡片里一行一行加".into());
            }
            only(line, &["text", "detail"])?;
            Some(card_line(
                string(line, "text")?.unwrap_or(""),
                string(line, "detail")?,
            )?)
        }
        Some(_) => return Err("append 要写成 {text, detail}".into()),
    };
    Ok(Card {
        summary: summary(string(args, "summary")?.unwrap_or(""))?,
        key,
        tell_her: boolean(args, "tell_her")?.unwrap_or(false),
        ui: None,
        append,
        hide_floating: !boolean(args, "floating")?.unwrap_or(true),
        tone: string(args, "tone")?.map(tone).transpose()?,
    })
}

/// 卡片里追加的一行（[`Card::append`]）：正文 1–200 个字，小字最多 300 个字（空的当没有）。
pub fn card_line(text: &str, detail: Option<&str>) -> Result<CardLine, String> {
    let text = words(text, MAX_CARD_LINE_CHARS, "append.text ")?;
    let detail = match detail.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => Some(words(d, MAX_CARD_DETAIL_CHARS, "append.detail ")?),
        None => None,
    };
    Ok(CardLine { text, detail })
}

/// 问玩家的 JSON 参数：`text`、`choices`、`timeout`。
pub fn parse_ask_player(args: &Value) -> Result<AskPlayer, String> {
    let args = object(args)?;
    only(args, &["text", "choices", "timeout"])?;
    let text = words(
        string(args, "text")?.unwrap_or(""),
        MAX_ASK_PLAYER_CHARS,
        "text ",
    )?;
    let choices = match args.get("choices") {
        None | Some(Value::Null) => DEFAULT_CHOICES.iter().map(|c| c.to_string()).collect(),
        Some(Value::Array(items)) => {
            let list: Option<Vec<String>> = items
                .iter()
                .map(|v| v.as_str().map(str::to_string))
                .collect();
            choices(&list.ok_or("choices 要是字符串数组")?)?
        }
        Some(_) => return Err("choices 要是字符串数组".into()),
    };
    let timeout = match integer(args, "timeout")? {
        Some(t) => ask_timeout(t)?,
        None => Duration::from_secs(DEFAULT_ASK_TIMEOUT_SECS),
    };
    Ok(AskPlayer {
        text,
        choices,
        timeout,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn say_takes_text_urgency_expires_fallback() {
        assert_eq!(
            parse_say(&json!({"text": " 小龙 "})).unwrap(),
            Say::new("小龙")
        );
        let say =
            parse_say(&json!({"text": "大龙", "urgency": 3, "expires": 3, "fallback": false}))
                .unwrap();
        assert_eq!(
            (say.urgency, say.expires, say.fallback),
            (3, Duration::from_secs(3), false)
        );
        for bad in [
            json!({"text": ""}),
            json!({"text": "x".repeat(301)}),
            json!({"text": "x", "urgency": 4}),
            json!({"text": "x", "urgency": -1}),
            json!({"text": "x", "expires": 0}),
            json!({"text": "x", "expires": 601}),
            json!({"text": "x", "fallback": "yes"}),
            // 以前外部 Agent 的参数不收了（ADR 061：requestId / outputs / wait 去掉）
            json!({"text": "x", "requestId": "areq_1"}),
            json!({"text": "x", "outputs": ["speech"]}),
            json!({"text": "x", "wait": true}),
            // written 只有伙伴的回答能用
            json!({"text": "x", "written": "细节"}),
        ] {
            assert!(parse_say(&bad).is_err(), "{bad}");
        }
    }

    /// ADR 067 第 3 期：卡片带的界面只能是插件的 `ui://<插件>/<页面>`（不是 Kotone 自己的），参数和数据不太大。
    #[test]
    fn a_card_ui_is_a_plugin_page() {
        let ui = card_ui(" ui://hello/cards/greeting ", json!({"a": 1}), json!(null)).unwrap();
        assert_eq!(ui.uri, "ui://hello/cards/greeting");
        assert_eq!(ui.plugin(), "hello");
        for bad in [
            "",
            "hello/x",
            "ui://",
            "ui://hello",
            "ui://kotone/lol/match",
            "ui://a b/c",
        ] {
            assert!(card_ui(bad, json!(null), json!(null)).is_err(), "{bad}");
        }
        let big = json!("长".repeat(MAX_CARD_UI_BYTES));
        assert!(card_ui("ui://hello/x", json!(null), big).is_err());
    }

    #[test]
    fn a_card_needs_a_one_line_summary() {
        assert_eq!(
            parse_card(&json!({"summary": "对面打野 6 级了", "tell_her": true})).unwrap(),
            Card {
                summary: "对面打野 6 级了".into(),
                key: None,
                tell_her: true,
                ui: None,
                append: None,
                hide_floating: false,
                tone: None,
            }
        );
        // 第 11b 期：tone 可选，三个值；不认识的报错
        for (value, want) in [("good", Tone::Good), ("ok", Tone::Ok), ("bad", Tone::Bad)] {
            assert_eq!(
                parse_card(&json!({"summary": "我们赛点了", "tone": value}))
                    .unwrap()
                    .tone,
                Some(want)
            );
        }
        assert_eq!(
            parse_card(&json!({"summary": "x", "tone": null}))
                .unwrap()
                .tone,
            None
        );
        // 第 4 步 6b 审查：追加一行（要带 key）、不在悬浮窗显示
        let card = parse_card(&json!({
            "summary": "他们从左边来", "key": "interpreter.match", "floating": false,
            "append": {"text": "他们从左边来", "detail": " They're coming from the left "}
        }))
        .unwrap();
        assert_eq!(
            card.append,
            Some(CardLine {
                text: "他们从左边来".into(),
                detail: Some("They're coming from the left".into())
            })
        );
        assert!(card.hide_floating);
        assert!(!parse_card(
            &json!({"summary": "x", "key": "k", "append": {"text": "y", "detail": ""}})
        )
        .unwrap()
        .append
        .unwrap()
        .detail
        .is_some());
        assert_eq!(
            parse_card(&json!({"summary": "x", "key": " k1 "}))
                .unwrap()
                .key,
            Some("k1".into())
        );
        for bad in [
            json!({}),
            json!({"summary": ""}),
            json!({"summary": "a\nb"}),
            json!({"summary": "长".repeat(41)}),
            json!({"summary": "x", "key": ""}),
            json!({"summary": "x", "note": "旧名字"}),
            json!({"summary": "x", "append": {"text": "没有 key"}}),
            json!({"summary": "x", "key": "k", "append": "一段字"}),
            json!({"summary": "x", "key": "k", "append": {"text": ""}}),
            json!({"summary": "x", "key": "k", "append": {"text": "y", "who": "多的"}}),
            json!({"summary": "x", "key": "k", "append": {"text": "长".repeat(201)}}),
            json!({"summary": "x", "floating": "no"}),
            json!({"summary": "x", "tone": "red"}),
            json!({"summary": "x", "tone": 1}),
        ] {
            assert!(parse_card(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ask_player_defaults_to_yes_or_no() {
        let ask = parse_ask_player(&json!({"text": "要不要放首歌？"})).unwrap();
        assert!(ask.yes_no());
        assert_eq!(ask.timeout, Duration::from_secs(30));
        let ask = parse_ask_player(
            &json!({"text": "打哪条路？", "choices": ["上", "中", "下"], "timeout": 10}),
        )
        .unwrap();
        assert!(!ask.yes_no());
        assert_eq!(ask.choices, ["上", "中", "下"]);
        for bad in [
            json!({"text": "x", "choices": []}),
            json!({"text": "x", "choices": ["a", "a"]}),
            json!({"text": "x", "choices": ["a", "b", "c", "d", "e"]}),
            json!({"text": "x", "choices": ["一二三四五六七八九十一二三"]}),
            json!({"text": "x", "timeout": 4}),
            json!({"text": "x", "timeout": 121}),
        ] {
            assert!(parse_ask_player(&bad).is_err(), "{bad}");
        }
    }

    /// 第一批审查：`TONES`（她的工具、外部 Agent、程序的 `tone` 能写的值）就是 [`Tone`] 存盘的名字，一个不多一个不少；每个都解析回
    /// 同一个 [`Tone`]。
    #[test]
    fn the_tones_are_the_stored_tone_names() {
        let stored: Vec<String> = [Tone::Good, Tone::Ok, Tone::Bad]
            .iter()
            .map(|t| {
                serde_json::to_value(t)
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(TONES.to_vec(), stored);
        for name in TONES {
            let parsed = tone(name).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), json!(name));
        }
    }
}
