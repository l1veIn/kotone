//! 用量与费用账本（照 DeepSeek Harness 的用量统计；出处见 THIRD_PARTY_NOTICES.md）。
//!
//! 每次花钱的调用（琴音的模型请求、上下文压缩、对局复盘、在线语音合成 / 识别、在线文字识别）
//! 追加一行到 `<KOTONE_HOME>/usage.jsonl`。只追加、不改写；读的时候按天 / 月 / 对话汇总。
//! 记的只有数字（token、字数、秒数、费用）与模型名、对话 id，不记任何内容。
//!
//! 费用：服务商报了就用服务商的；否则按 [`price_for`] 的价格表估算（DeepSeek 用人民币）。
//! 价格表里没有的模型只记 token，不估费用（界面显示“—”，不编数字）。
//!
//! 每一条都记**谁花的**（`source`，ADR 067“用量按来源记”，用 ADR 057 / 058 的 [`Caller`]）：伙伴（主会话 / 后台的事）、
//! 插件、自动化（带作者）、外部 Agent。语音合成按说话的那一方记（[`claim_speech`] / [`claim_speech_by`]），识别按谁在听
//! （[`hold_asr`] / [`listening_for`]），文字识别按谁在看（[`with_source`]）。ADR 067 以前的旧记录没有这一项：照原样读进来，
//! 汇总时单独算一组“以前的（没记来源）”（[`SourceGroup::Legacy`]），不猜、不改写旧文件。

use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{Datelike, Local, TimeZone};
use serde::{Deserialize, Serialize};

use crate::catalog::caller::{Author, Caller};

/// 账本文件名（在 KOTONE_HOME 下）。
pub const FILE_NAME: &str = "usage.jsonl";
/// 超过这个大小就把旧的一半挪到 `usage.1.jsonl`（只留一份旧档），避免无限增长。
const ROTATE_BYTES: u64 = 8 * 1024 * 1024;

/// 一次调用是做什么的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UsageKind {
    /// 琴音（含子会话）的一次模型请求。
    Chat,
    /// 上下文压缩（把较早的对话摘要成一段）。
    Compaction,
    /// 对局复盘。
    Recap,
    /// 在线语音合成（按字数）。
    Tts,
    /// 在线语音识别（按时长）。
    Asr,
    /// 在线文字识别（按次 / token）。
    Ocr,
    /// 联网搜索、读网页（按次，ADR 026）。
    Search,
    /// 其余单次调用（文字处理的 AI 润色等）。
    Other,
}

impl UsageKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "对话",
            Self::Compaction => "压缩",
            Self::Recap => "复盘",
            Self::Tts => "语音合成",
            Self::Asr => "语音识别",
            Self::Ocr => "文字识别",
            Self::Search => "联网搜索",
            Self::Other => "其他",
        }
    }
}

/// 账本里的一行。字段只增不改；没有的就不写。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRecord {
    pub at_ms: u64,
    pub kind: Option<UsageKind>,
    /// 连接的服务商 id（`deepseek`、`openai`……）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// 琴音的对话 id（子会话是它自己的 id）。语音合成 / 识别、文字识别、联网搜索也记（见 [`Owner`]）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// 这笔费用属于对话里的哪一轮：那一轮玩家那句话的时间（`Message::User.at_ms`）。新字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    /// 交给后台的事（ADR 029 第二期）的模型调用：记到派它的那一轮，按“后台”单独显示
    /// （那一轮自己的模型费用在消息里，见 [`CostCategory::Background`]）。新字段。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// 谁花的（ADR 067）。新记录一定有（写账本时没给的记成 Kotone 自己并写日志，[`record`]）；ADR 067 以前的旧记录没有，
    /// 读进来是 None，汇总时算“以前的（没记来源）”（[`SourceGroup::Legacy`]）。外部 Agent 只记名字，不记连接编号。
    /// 读的时候宽松：读不懂的来源（以后的新写法、写坏了的）当没记来源，不让整行被当坏行跳过。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_source"
    )]
    pub source: Option<Caller>,
    /// 合并念的一句拆给几方记的后几行（[`tts_records`]）：字数和费用照记，不再算一次调用（那一次算在第一行上）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
    /// 输入 token（含命中缓存的部分）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    /// 输入里命中服务商前缀缓存的部分（DeepSeek `prompt_cache_hit_tokens`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_hit_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_tokens: Option<u64>,
    /// 语音合成的字数（按服务商的计法：DeepSeek 汉字算 2 个字符）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub characters: Option<u64>,
    /// 语音识别的音频时长（毫秒）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_ms: Option<u64>,
    /// 文字识别的图片张数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<u64>,
    /// 费用；None = 不知道（价格表里没有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    /// `CNY` / `USD`。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub currency: String,
}

/// [`UsageRecord::source`] 的宽松读法：读得懂的照读，读不懂的是 None（汇总时算“以前的（没记来源）”）。
fn lenient_source<'de, D>(deserializer: D) -> Result<Option<Caller>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|v| serde_json::from_value(v).ok()))
}

impl UsageRecord {
    pub fn cache_miss_tokens(&self) -> Option<u64> {
        self.input_tokens
            .map(|input| input.saturating_sub(self.cache_hit_tokens.unwrap_or(0)))
    }
}

/// 每百万 token 的价格。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub currency: &'static str,
    /// 输入命中缓存，每百万 token。
    pub cache_hit_per_m: f64,
    /// 输入未命中缓存，每百万 token。
    pub cache_miss_per_m: f64,
    /// 输出（含推理），每百万 token。
    pub output_per_m: f64,
}

impl Price {
    fn half(self) -> Self {
        Self {
            cache_hit_per_m: self.cache_hit_per_m / 2.0,
            cache_miss_per_m: self.cache_miss_per_m / 2.0,
            output_per_m: self.output_per_m / 2.0,
            ..self
        }
    }
}

/// 价格表的来源与核对日期（界面和文档里显示）。价格会变：改价格时一并改日期。
pub const PRICE_SOURCE: &str =
    "DeepSeek 官方价格页 api-docs.deepseek.com/zh-cn/quick_start/pricing（2026-11-18 核对）";

/// DeepSeek deepseek-flash（V4.1-Flash）高峰价，人民币 / 百万 token。空闲时段半价。
pub const DEEPSEEK_FLASH_PEAK: Price = Price {
    currency: "CNY",
    cache_hit_per_m: 0.04,
    cache_miss_per_m: 2.0,
    output_per_m: 8.0,
};

/// DeepSeek deepseek-v4-pro 高峰价，人民币 / 百万 token。空闲时段半价。
pub const DEEPSEEK_PRO_PEAK: Price = Price {
    currency: "CNY",
    cache_hit_per_m: 0.30,
    cache_miss_per_m: 9.0,
    output_per_m: 27.0,
};

/// DeepSeek 语音合成：人民币 / 万字符（汉字算 2 个字符）。官方标价 3 元，现为限时 5 折 1.5 元。
pub const DEEPSEEK_TTS_PER_10K_CHARS: f64 = 1.5;
/// DeepSeek 语音识别：人民币 / 小时（按秒计，不足 1 秒按 1 秒）。标价 0.78 元，现为限时 5 折。
pub const DEEPSEEK_ASR_PER_HOUR: f64 = 0.39;
/// DeepSeek 文字识别：人民币 / 千页（只算识别成功的页）。
pub const DEEPSEEK_OCR_PER_1K_PAGES: f64 = 1.5;
/// 搜索与抓取接口：每次成功请求 0.005 元（5 元 / 1000 次），https://api-docs.deepseek.com/zh-cn/guides/search
pub const DEEPSEEK_SEARCH_PER_CALL: f64 = 0.005;

/// DeepSeek 的高峰时段（北京时间工作日 9–12 点、14–18 点；周末全天空闲）。
/// 法定节假日也是空闲，但离线判断不了，按工作日算（费用偏高一点，界面说明是估算）。
pub fn deepseek_peak(at_ms: u64) -> bool {
    use chrono::{Timelike, Weekday};
    let Some(utc) = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(at_ms as i64) else {
        return true;
    };
    let beijing = utc + chrono::Duration::hours(8);
    if matches!(beijing.weekday(), Weekday::Sat | Weekday::Sun) {
        return false;
    }
    let hour = beijing.hour();
    (9..12).contains(&hour) || (14..18).contains(&hour)
}

/// 模型价格（只收核对过官方价格页的）。`provider` 是连接的服务商 id，`at_ms` 决定高峰 / 空闲。
pub fn price_for(provider: &str, model: &str, at_ms: u64) -> Option<Price> {
    let model = model.trim().to_ascii_lowercase();
    if provider != "deepseek" && !model.starts_with("deepseek-") {
        return None;
    }
    let peak = match model.as_str() {
        // 旧名字：deepseek-v4-flash（及 vision-exp）按 Flash 计费；deepseek-chat / deepseek-reasoner
        // 官方说指向 v4-flash 的非思考 / 思考模式（2026-07-24 起停用），还能用的话按 Flash 估。
        "deepseek-flash"
        | "deepseek-v4-flash"
        | "deepseek-v4-flash-vision-exp"
        | "deepseek-chat"
        | "deepseek-reasoner" => DEEPSEEK_FLASH_PEAK,
        "deepseek-v4-pro" | "deepseek-pro" => DEEPSEEK_PRO_PEAK,
        _ => return None,
    };
    Some(if deepseek_peak(at_ms) {
        peak
    } else {
        peak.half()
    })
}

/// 按价格表估算一次模型调用的费用。缺输入或输出 token 时不估。
pub fn estimate(
    price: &Price,
    input: Option<u64>,
    hit: Option<u64>,
    output: Option<u64>,
) -> Option<f64> {
    let input = input?;
    let output = output?;
    let hit = hit.unwrap_or(0).min(input);
    let miss = input - hit;
    Some(
        (hit as f64 * price.cache_hit_per_m
            + miss as f64 * price.cache_miss_per_m
            + output as f64 * price.output_per_m)
            / 1_000_000.0,
    )
}

/// DeepSeek 语音合成的计费字数：汉字（及其他非 ASCII 字符）算 2 个，其余算 1 个。
pub fn deepseek_tts_characters(text: &str) -> u64 {
    text.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

/// MiniMax 语音合成（按量）：人民币 / 万字符，汉字算 2 个字符（2026-11-27 官方价目：speech-2.8-turbo 2 元，
/// speech-2.8-hd 3.5 元；2.6 / 02 同价）。
pub const MINIMAX_TTS_TURBO_PER_10K_CHARS: f64 = 2.0;
pub const MINIMAX_TTS_HD_PER_10K_CHARS: f64 = 3.5;
/// 阿里云百炼 Qwen3-TTS-Flash（北京）：人民币 / 万字符，汉字算 2 个字符。
pub const DASHSCOPE_TTS_PER_10K_CHARS: f64 = 0.8;

/// 在线语音合成一次的计费字数和估算费用（人民币）；不知道价钱的服务商是 (字数, None)。
pub fn tts_cost(provider: &str, model: &str, text: &str) -> (u64, Option<f64>) {
    let per_10k = match provider {
        "deepseek" => Some(DEEPSEEK_TTS_PER_10K_CHARS),
        "minimax" if model.contains("hd") => Some(MINIMAX_TTS_HD_PER_10K_CHARS),
        "minimax" => Some(MINIMAX_TTS_TURBO_PER_10K_CHARS),
        "dashscope" => Some(DASHSCOPE_TTS_PER_10K_CHARS),
        _ => None,
    };
    match per_10k {
        Some(price) => {
            let characters = deepseek_tts_characters(text);
            (characters, Some(characters as f64 / 10_000.0 * price))
        }
        None => (text.chars().count() as u64, None),
    }
}

/// DeepSeek 语音识别的计费秒数：按秒向上取整，至少 1 秒。
pub fn deepseek_asr_cost(audio_ms: u64) -> f64 {
    let seconds = audio_ms.div_ceil(1000).max(1);
    seconds as f64 / 3600.0 * DEEPSEEK_ASR_PER_HOUR
}

/// 账本。进程里一个；写入串行。
pub struct UsageLedger {
    path: PathBuf,
    lock: Mutex<()>,
}

impl UsageLedger {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Mutex::new(()),
        }
    }

    /// `<KOTONE_HOME>/usage.jsonl`。
    pub fn default_path() -> PathBuf {
        crate::settings::kotone_dir().join(FILE_NAME)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 追加一行。失败只返回错误（调用方记日志），不影响正在做的事。
    pub fn append(&self, record: &UsageRecord) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap();
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建目录失败：{e}"))?;
        }
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() > ROTATE_BYTES) {
            let old = self.path.with_extension("1.jsonl");
            let _ = std::fs::remove_file(&old);
            let _ = std::fs::rename(&self.path, &old);
        }
        let mut line = serde_json::to_string(record).map_err(|e| e.to_string())?;
        line.push('\n');
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut f| f.write_all(line.as_bytes()))
            .map_err(|e| format!("写入用量账本失败：{e}"))
    }

    /// 读出 `since_ms` 之后的记录（含旧档）。坏行跳过。
    pub fn read_since(&self, since_ms: u64) -> Vec<UsageRecord> {
        self.read_window(since_ms, None).0
    }

    /// [since_ms, end_ms) 内仍保留的记录，以及是否遇到读档错误或坏行。
    /// 缺少归档是正常情况。读成功也不能证明更早的记录从未被轮转清理。
    pub fn read_window(&self, since_ms: u64, end_ms: Option<u64>) -> (Vec<UsageRecord>, bool) {
        let _guard = self.lock.lock().unwrap();
        let mut out = Vec::new();
        let mut read_errors = false;
        for path in [self.path.with_extension("1.jsonl"), self.path.clone()] {
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) => {
                    read_errors |= err.kind() != std::io::ErrorKind::NotFound;
                    continue;
                }
            };
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                match serde_json::from_str::<UsageRecord>(line) {
                    Ok(r) if r.at_ms >= since_ms && end_ms.map_or(true, |end| r.at_ms < end) => {
                        out.push(r)
                    }
                    Ok(_) => {}
                    Err(_) => read_errors = true,
                }
            }
        }
        (out, read_errors)
    }
}

/// 进程里的账本：宿主（桌面端）启动时 [`enable`] 之后才记；没开（测试、命令行）时什么都不写，
/// 免得测试写进用户的 `~/.kotone`。
static GLOBAL: std::sync::OnceLock<UsageLedger> = std::sync::OnceLock::new();

/// 打开进程里的账本（桌面端启动时调用一次）。
pub fn enable(path: impl Into<PathBuf>) {
    let _ = GLOBAL.set(UsageLedger::new(path));
}

/// 进程里的账本（没开时为 None）。
pub fn global() -> Option<&'static UsageLedger> {
    GLOBAL.get()
}

/// 记一行；没开账本时什么都不做，写失败只记日志。每一条都要有 `source`（ADR 067）：调用方没给的记成 Kotone 自己并写一行
/// 日志（是漏接了哪条路，不是猜谁花的）。
pub fn record(mut record: UsageRecord) {
    if record.source.is_none() {
        crate::log::log(&format!(
            "usage: {:?} 没给来源，记成 Kotone 自己",
            record.kind
        ));
        record.source = Some(Caller::Kotone);
    }
    write(record);
}

fn now() -> u64 {
    crate::clock::now_ms()
}

// ---------- 费用归属（谁花的、哪段对话、哪一轮） ----------
//
// 玩家要求（2026-11-20）：语音合成 / 识别、文字识别、联网搜索的花费也记到触发它的对话和那一轮上，
// 聊天里每一轮的页脚分开显示（“对话 ¥0.002 · 语音 ¥0.005 · 读屏 ¥0.0015”）。
// ADR 067：每一笔还要记谁花的（`source`），「用量」页按来源分组。
// 这些调用发生在各自的 crate 里（kotone-tts / kotone-stt / kotone-ocr），不知道是谁、哪段对话，
// 所以由桌面端登记“现在归谁”，记账时在这里认领：
// - 文字识别：调用方用 [`with_source`] 包住识别（同一个线程里同步做完）；伙伴的记到正在跑的那一轮（[`set_turn`]）；
// - 联网搜索：只有伙伴用，记到发起的那一轮（[`record_search_for`]）；
// - 语音合成：按要念的文字认领（[`claim_speech`] 带对话、[`claim_speech_by`] 只带谁说）。说话队列（地基的输出）每念一句
//   都按说话的那一方认领，她边生成边念的、填充话、唤醒应答、送进游戏语音的也各自认领，所以每一笔都有来源；真没人认领的
//   记成 Kotone 自己并写日志；
// - 语音识别：她在听时，识别结果比消息先到：开始收音时先扣住（[`hold_asr`]），这句话交给对话时再记（[`release_asr`]）；
//   没人认领（例如识别出空话）就在下次收音或 2 分钟后照常记、记成她的。自动化的“听一句”在听时（[`listening_for`]）直接记给
//   那条自动化。

/// 一笔费用属于哪段对话、哪一轮（`turn` = 那一轮玩家那句话的时间），算谁花的（`source`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub conversation: String,
    pub turn: Option<u64>,
    /// 这一轮是谁让她跑的：玩家说的是伙伴自己；自动化 `ask()` 叫她的是那条自动化；外部 Agent 交给她的是那个外部 Agent。
    /// 后台的事是伙伴（后台）。
    pub source: Caller,
}

impl Owner {
    pub fn new(conversation: impl Into<String>, turn: Option<u64>, source: Caller) -> Self {
        Self {
            conversation: conversation.into(),
            turn,
            source,
        }
    }

    /// 伙伴主会话（前台）的一轮。
    pub fn companion(conversation: impl Into<String>, turn: Option<u64>) -> Self {
        Self::new(conversation, turn, Caller::companion())
    }

    /// 后台的事（记到派它出去的那一轮，来源是伙伴的后台）。
    pub fn background(conversation: impl Into<String>, turn: Option<u64>) -> Self {
        Self::new(conversation, turn, Caller::Companion { background: true })
    }
}

/// 一句要念的话登记在谁名下（[`claim_speech`]）。
#[derive(Debug, Clone, PartialEq)]
struct SpeechClaim {
    text: String,
    owner: Option<Owner>,
    source: Caller,
    at: u64,
}

struct Attribution {
    turn: Option<Owner>,
    speech: Vec<SpeechClaim>,
    /// (扣住的时间, 扣住的识别记录)。
    held_asr: Option<(u64, Vec<UsageRecord>)>,
    /// 自动化的“听一句”正在听（[`listening_for`]）：识别记给它，不扣给她。
    listener: Option<Caller>,
}

static ATTRIBUTION: Mutex<Attribution> = Mutex::new(Attribution {
    turn: None,
    speech: Vec::new(),
    held_asr: None,
    listener: None,
});

thread_local! {
    /// 这个线程上正在替谁做（[`with_source`]）：文字识别在调用方的线程里同步做完，记账时看这里。
    static SCOPE: RefCell<Option<Caller>> = const { RefCell::new(None) };
}

/// 按文字认领的登记保留多久（回答可能等一会儿才念）。
const SPEECH_CLAIM_MS: u64 = 10 * 60_000;
const MAX_SPEECH_CLAIMS: usize = 32;
/// 识别记录最多扣住多久。
const ASR_HOLD_MS: u64 = 2 * 60_000;

/// 正在跑的那一轮（None = 没有）。文字识别、联网搜索记到这里。
pub fn set_turn(owner: Option<Owner>) {
    ATTRIBUTION.lock().unwrap().turn = owner;
}

pub fn current_turn() -> Option<Owner> {
    ATTRIBUTION.lock().unwrap().turn.clone()
}

/// 在这个线程上替 `source` 做 `f`（文字识别：识别在调用方的线程里同步做完）。可以嵌套，出来时还原。
pub fn with_source<T>(source: &Caller, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Caller>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let old = self.0.take();
            SCOPE.with(|s| *s.borrow_mut() = old);
        }
    }
    let old = SCOPE.with(|s| s.borrow_mut().replace(normalize(source.clone())));
    let _restore = Restore(old);
    f()
}

fn scoped_source() -> Option<Caller> {
    SCOPE.with(|s| s.borrow().clone())
}

/// 这句话要念出来，合成的费用归 `owner`（那段对话、那一轮，算 `owner.source` 花的）。
pub fn claim_speech(text: &str, owner: Owner) {
    let source = owner.source.clone();
    claim(text, Some(owner), source);
}

/// 这句话要念出来，合成的费用算 `source` 花的（不归哪段对话：插件、自动化、外部 Agent 的话，试听，填充话……）。
/// 同一句已经由同一方带着对话登记过的，保留那条登记。
pub fn claim_speech_by(text: &str, source: Caller) {
    claim(text, None, source);
}

fn claim(text: &str, owner: Option<Owner>, source: Caller) {
    add_claim(
        &mut ATTRIBUTION.lock().unwrap().speech,
        text,
        owner,
        source,
        now(),
    );
}

fn add_claim(
    claims: &mut Vec<SpeechClaim>,
    text: &str,
    owner: Option<Owner>,
    source: Caller,
    now: u64,
) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let source = normalize(source);
    claims.retain(|c| now.saturating_sub(c.at) < SPEECH_CLAIM_MS);
    let tight = crate::speech::tighten(text);
    // 同一方登记过同一句：合成一条（带对话的那条优先），挪到最新
    let owner = match claims
        .iter()
        .position(|c| c.source == source && crate::speech::tighten(&c.text) == tight)
    {
        Some(i) => owner.or(claims.remove(i).owner),
        None => owner,
    };
    if claims.len() >= MAX_SPEECH_CLAIMS {
        claims.remove(0);
    }
    claims.push(SpeechClaim {
        text: text.to_string(),
        owner,
        source,
        at: now,
    });
}

/// 合成的一段话认领到了谁：`text` 是这一份占的那段（合并念的几句各占自己那句）。
#[derive(Debug, Clone, PartialEq)]
struct Claimed {
    text: String,
    owner: Option<Owner>,
    source: Caller,
}

/// 合成了 `text`：找登记过的归属。
/// 1. 整句对上（最近登记的那条）：用掉这条登记；
/// 2. 登记的是整段、合成的是其中一句（分句合成）：保留登记，后面的句子还要认领；
/// 3. 合成的是几句合并成的一句（说话队列把几条别人的话合起来念）：每句各归各的登记，用掉它们——只在找到的几句盖满整句
///    （去掉标点和空白后字数一样）时；盖不满说明这一句里有没人登记的话（例如找到的是早先念过、没花钱的旧登记），当没人认领；
/// 4. 都没有：空的（调用方记成 Kotone 自己）。
fn speech_claims(claims: &mut Vec<SpeechClaim>, text: &str, now: u64) -> Vec<Claimed> {
    claims.retain(|c| now.saturating_sub(c.at) < SPEECH_CLAIM_MS);
    // 合成那边念之前去掉了挨着中文的空格（`speech::tighten`），认领时记的是原文：两边都收紧了再比
    let text = crate::speech::tighten(text.trim());
    if text.is_empty() {
        return Vec::new();
    }
    let claimed = |c: &SpeechClaim| crate::speech::tighten(&c.text);
    let whole = |c: SpeechClaim, text: &str| Claimed {
        text: text.to_string(),
        owner: c.owner,
        source: c.source,
    };
    if let Some(i) = claims.iter().rposition(|c| claimed(c) == text) {
        return vec![whole(claims.remove(i), &text)];
    }
    if let Some(c) = claims.iter().rev().find(|c| claimed(c).contains(&text)) {
        return vec![whole(c.clone(), &text)];
    }
    // 合并念的：登记过的几句都在这一句里（按出现的先后，不重叠；同一句登记了几次用最近的）
    let mut parts: Vec<(usize, usize)> = Vec::new(); // (在 text 里的位置, 登记的下标)
    for (i, c) in claims.iter().enumerate().rev() {
        let piece = claimed(c);
        if piece.is_empty() {
            continue;
        }
        let Some(at) = text.find(&piece) else {
            continue;
        };
        let end = at + piece.len();
        let overlaps = parts.iter().any(|&(other_at, j)| {
            let other_end = other_at + claimed(&claims[j]).len();
            at < other_end && other_at < end
        });
        if !overlaps {
            parts.push((at, i));
        }
    }
    parts.sort_by_key(|&(at, _)| at);
    let covered: usize = parts
        .iter()
        .map(|&(_, i)| letters(&claimed(&claims[i])))
        .sum();
    if parts.is_empty() || covered != letters(&text) {
        return Vec::new();
    }
    let found: Vec<Claimed> = parts
        .iter()
        .map(|&(_, i)| Claimed {
            text: claimed(&claims[i]),
            owner: claims[i].owner.clone(),
            source: claims[i].source.clone(),
        })
        .collect();
    let mut used: Vec<usize> = parts.into_iter().map(|(_, i)| i).collect();
    used.sort_unstable_by(|a, b| b.cmp(a));
    for i in used {
        claims.remove(i);
    }
    found
}

/// 去掉标点和空白后的字数（[`speech_claims`] 看找到的几句盖没盖满）。
fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

/// 助手开始收音：之后的语音识别记录先扣住，等这句话交给对话时再记。上一次没人认领的照常记下（记成她的）。
/// 她在听，说明自动化的“听一句”没在听了（[`listening_for`] 清掉）。
pub fn hold_asr() {
    let stale = {
        let mut a = ATTRIBUTION.lock().unwrap();
        a.listener = None;
        a.held_asr.replace((now(), Vec::new()))
    };
    for record in stale.map(|(_, records)| records).unwrap_or_default() {
        write(with_owner(record, None));
    }
}

/// 这句话交给了 `owner`（None = 没交给对话，记成她的）：把扣住的识别记录记下。
pub fn release_asr(owner: Option<Owner>) {
    let held = ATTRIBUTION.lock().unwrap().held_asr.take();
    for record in held.map(|(_, records)| records).unwrap_or_default() {
        write(with_owner(record, owner.as_ref()));
    }
}

/// 自动化的“听一句”开始收音（`Some(那条自动化)`）/ 不是它在听了（None）：在听期间的语音识别直接记给它，不扣给她。
pub fn listening_for(source: Option<Caller>) {
    ATTRIBUTION.lock().unwrap().listener = source.map(normalize);
}

/// 扣住的识别记录交出去：归 `owner`（那段对话、那一轮、那一方）；没有 owner 的是她在听、没交给对话。
fn with_owner(mut record: UsageRecord, owner: Option<&Owner>) -> UsageRecord {
    match owner {
        Some(owner) => {
            record.conversation = Some(owner.conversation.clone());
            record.turn = owner.turn;
            record.source = Some(normalize(owner.source.clone()));
        }
        None => {
            record.source.get_or_insert_with(Caller::companion);
        }
    }
    record
}

/// 账本里的来源只记“谁”：外部 Agent 去掉连接编号（只按名字分组）。
fn normalize(source: Caller) -> Caller {
    match source {
        Caller::ExternalAgent { name, .. } => Caller::external_agent(name),
        other => other,
    }
}

/// 记一行（不经过归属）。
fn write(mut record: UsageRecord) {
    record.source = record.source.map(normalize);
    if let Some(ledger) = global() {
        if let Err(e) = ledger.append(&record) {
            crate::log::log(&format!("usage: {e}"));
        }
    }
}

/// 识别记录：自动化的“听一句”在听就直接记给它；她在听（扣着）就先放着（过期的扣留先照常记掉）；都不是的是她的会话
/// （“听”的编排器里没有“听一句”在听时就是她的会话），直接记成她的。
fn record_asr_record(record: UsageRecord) {
    let scoped = scoped_source();
    let now_write = route_asr(&mut ATTRIBUTION.lock().unwrap(), record, scoped);
    for r in now_write {
        write(r);
    }
}

/// [`record_asr_record`] 的判断：返回现在要记的几行（过期的扣留、这一条），扣住的放进 `a`。先看这个线程上替谁识别
/// （`scoped`，[`with_source`]：同传那样自己录音、自己识别的），再看“听一句”，再看她在不在扣。
fn route_asr(
    a: &mut Attribution,
    mut record: UsageRecord,
    scoped: Option<Caller>,
) -> Vec<UsageRecord> {
    let now = record.at_ms;
    let expired = a
        .held_asr
        .as_ref()
        .is_some_and(|(since, _)| now.saturating_sub(*since) >= ASR_HOLD_MS);
    let mut out: Vec<UsageRecord> = if expired {
        a.held_asr
            .take()
            .map(|(_, records)| records)
            .unwrap_or_default()
            .into_iter()
            .map(|r| with_owner(r, None))
            .collect()
    } else {
        Vec::new()
    };
    if let Some(source) = scoped.or_else(|| a.listener.clone()) {
        record.source = Some(source);
        out.push(record);
    } else {
        match a.held_asr.as_mut() {
            Some((_, held)) => held.push(record),
            None => out.push(with_owner(record, None)),
        }
    }
    out
}

/// 在线语音合成一次（真的发了请求才记；缓存命中不记）。DeepSeek、MiniMax、百炼有价格（[`tts_cost`]）。
/// 归属按文字认领（[`claim_speech`] / [`claim_speech_by`]）：合并念的一句按各句的字数分开记给各自的一方；没人认领的记成
/// Kotone 自己并写日志。
pub fn record_tts(provider: &str, model: &str, text: &str) {
    let at_ms = now();
    let claimed = speech_claims(&mut ATTRIBUTION.lock().unwrap().speech, text, at_ms);
    for record in tts_records(provider, model, text, at_ms, claimed) {
        write(record);
    }
}

/// [`record_tts`] 记哪几行：认领到一方的一行；合并念的每句一行（中间的标点算给第一句，几行加起来就是整句的字数和费用）。
fn tts_records(
    provider: &str,
    model: &str,
    text: &str,
    at_ms: u64,
    claimed: Vec<Claimed>,
) -> Vec<UsageRecord> {
    let (characters, cost) = tts_cost(provider, model, text);
    let row = |characters: u64, cost: Option<f64>, owner: Option<&Owner>, source: Caller| {
        let mut record = UsageRecord {
            at_ms,
            kind: Some(UsageKind::Tts),
            provider: provider.to_string(),
            model: model.to_string(),
            characters: Some(characters),
            cost,
            currency: if cost.is_some() {
                "CNY".into()
            } else {
                String::new()
            },
            source: Some(source),
            ..Default::default()
        };
        if let Some(owner) = owner {
            record.conversation = Some(owner.conversation.clone());
            record.turn = owner.turn;
        }
        record
    };
    match claimed.len() {
        0 => {
            crate::log::log("usage: 这句语音合成没有人认领，记成 Kotone 自己");
            vec![row(characters, cost, None, Caller::Kotone)]
        }
        1 => {
            let c = &claimed[0];
            vec![row(characters, cost, c.owner.as_ref(), c.source.clone())]
        }
        _ => {
            let pieces: Vec<(u64, Option<f64>)> = claimed
                .iter()
                .map(|c| tts_cost(provider, model, &c.text))
                .collect();
            let rest_chars: u64 = pieces[1..].iter().map(|p| p.0).sum();
            let rest_cost: f64 = pieces[1..].iter().filter_map(|p| p.1).sum();
            claimed
                .iter()
                .zip(&pieces)
                .enumerate()
                .map(|(i, (c, piece))| {
                    let (chars, piece_cost) = if i == 0 {
                        (
                            characters.saturating_sub(rest_chars),
                            cost.map(|total| (total - rest_cost).max(0.0)),
                        )
                    } else {
                        *piece
                    };
                    let mut record = row(chars, piece_cost, c.owner.as_ref(), c.source.clone());
                    // 合成只请求了一次：次数算在第一行
                    record.shared = i > 0;
                    record
                })
                .collect()
        }
    }
}

/// 在线语音识别一次。自动化的“听一句”在听时记给它；她在听时先扣住，交给对话时归到那一轮（[`hold_asr`]）。
pub fn record_asr(provider: &str, model: &str, audio_ms: u64) {
    let deepseek = provider == "deepseek";
    record_asr_record(UsageRecord {
        at_ms: now(),
        kind: Some(UsageKind::Asr),
        provider: provider.to_string(),
        model: model.to_string(),
        audio_ms: Some(audio_ms),
        cost: deepseek.then(|| deepseek_asr_cost(audio_ms)),
        currency: if deepseek {
            "CNY".into()
        } else {
            String::new()
        },
        ..Default::default()
    });
}

/// 在线文字识别一次（`pages`：识别成功的页数，一张截图就是 1）。算谁的看 [`with_source`]：伙伴的（或没说是谁的）记到
/// 正在跑的那一轮、算那一轮的来源；别人的（插件、自动化、外部 Agent）只记给它，不归她的对话。谁都没说、也没有正在跑的
/// 一轮的记成 Kotone 自己并写日志。
pub fn record_ocr(provider: &str, model: &str, pages: u64) {
    let deepseek = provider == "deepseek";
    let (owner, source) = ocr_owner(scoped_source(), current_turn());
    write(apply_owner(
        UsageRecord {
            at_ms: now(),
            kind: Some(UsageKind::Ocr),
            provider: provider.to_string(),
            model: model.to_string(),
            images: Some(pages),
            cost: deepseek.then(|| pages as f64 / 1_000.0 * DEEPSEEK_OCR_PER_1K_PAGES),
            currency: if deepseek {
                "CNY".into()
            } else {
                String::new()
            },
            source: Some(source),
            ..Default::default()
        },
        owner.as_ref(),
    ));
}

/// 文字识别归谁：`scoped` 是调用方说的谁（[`with_source`]），`turn` 是正在跑的那一轮。
fn ocr_owner(scoped: Option<Caller>, turn: Option<Owner>) -> (Option<Owner>, Caller) {
    match scoped {
        Some(Caller::Companion { .. }) | None => match turn {
            Some(turn) => {
                let source = turn.source.clone();
                (Some(turn), source)
            }
            None => (
                None,
                scoped.unwrap_or_else(|| {
                    crate::log::log("usage: 这次文字识别没说是谁的，记成 Kotone 自己");
                    Caller::Kotone
                }),
            ),
        },
        Some(other) => (None, other),
    }
}

/// 记到哪段对话、哪一轮（来源另外给好了）。
fn apply_owner(mut record: UsageRecord, owner: Option<&Owner>) -> UsageRecord {
    if let Some(owner) = owner {
        record.conversation = Some(owner.conversation.clone());
        record.turn = owner.turn;
    }
    record
}

/// 联网搜索或读网页成功一次（DeepSeek 搜索与抓取接口：每 1000 次成功请求 5 元）。只有伙伴用：记到正在跑的那一轮。
pub fn record_search(provider: &str, what: &str) {
    record_search_for(provider, what, None);
}

/// 同 [`record_search`]，明确记到 `owner`（后台的事发起的搜索记到派它出去的那一轮、算后台的）。没有 owner、也没有正在
/// 跑的一轮的记成伙伴的（联网搜索只有她能用）。
pub fn record_search_for(provider: &str, what: &str, owner: Option<Owner>) {
    let deepseek = provider == "deepseek";
    let owner = owner.or_else(current_turn);
    let source = owner
        .as_ref()
        .map_or_else(Caller::companion, |o| o.source.clone());
    write(apply_owner(
        UsageRecord {
            at_ms: now(),
            kind: Some(UsageKind::Search),
            provider: provider.to_string(),
            model: what.to_string(),
            cost: deepseek.then_some(DEEPSEEK_SEARCH_PER_CALL),
            currency: if deepseek {
                "CNY".into()
            } else {
                String::new()
            },
            source: Some(source),
            ..Default::default()
        },
        owner.as_ref(),
    ));
}

/// 一段对话的费用按什么分开显示（聊天每轮的页脚、用量面板的“本段对话”、`usage.summary`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CostCategory {
    /// 模型（回答、压缩、复盘）。
    Chat,
    /// 语音合成与识别。
    Voice,
    /// 文字识别（读屏）。
    Screen,
    /// 联网搜索、读网页。
    Search,
    /// 交给后台的事的模型调用（它们的消息不在这段对话里，单独显示）。
    Background,
    Other,
}

impl CostCategory {
    pub fn of(kind: Option<UsageKind>) -> Self {
        match kind {
            Some(UsageKind::Chat | UsageKind::Compaction | UsageKind::Recap) => Self::Chat,
            Some(UsageKind::Tts | UsageKind::Asr) => Self::Voice,
            Some(UsageKind::Ocr) => Self::Screen,
            Some(UsageKind::Search) => Self::Search,
            Some(UsageKind::Other) | None => Self::Other,
        }
    }

    /// 一条记录算哪一类：后台的模型调用单独算“后台”，其余按 [`Self::of`]。
    pub fn of_record(record: &UsageRecord) -> Self {
        match Self::of(record.kind) {
            Self::Chat if record.background => Self::Background,
            other => other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "对话",
            Self::Voice => "语音",
            Self::Screen => "读屏",
            Self::Search => "搜索",
            Self::Background => "后台",
            Self::Other => "其他",
        }
    }
}

/// 一段对话的费用：整段按类别、每一轮（玩家那句话的时间）按类别。只算记了这段对话的记录。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ConversationCosts {
    pub total: Vec<(CostCategory, UsageTotals)>,
    /// 按轮（时间从早到晚）；没记轮次的（模型调用）只进整段。
    pub turns: Vec<(u64, Vec<(CostCategory, UsageTotals)>)>,
}

pub fn conversation_costs(records: &[UsageRecord], conversation: &str) -> ConversationCosts {
    use std::collections::BTreeMap;
    let mut total: BTreeMap<CostCategory, UsageTotals> = BTreeMap::new();
    let mut turns: BTreeMap<u64, BTreeMap<CostCategory, UsageTotals>> = BTreeMap::new();
    for r in records
        .iter()
        .filter(|r| r.conversation.as_deref() == Some(conversation))
    {
        let category = CostCategory::of_record(r);
        total.entry(category).or_default().add(r);
        if let Some(turn) = r.turn {
            turns
                .entry(turn)
                .or_default()
                .entry(category)
                .or_default()
                .add(r);
        }
    }
    ConversationCosts {
        total: total.into_iter().collect(),
        turns: turns
            .into_iter()
            .map(|(turn, by)| (turn, by.into_iter().collect()))
            .collect(),
    }
}

/// 一组记录的合计。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageTotals {
    pub requests: u64,
    pub input_tokens: u64,
    pub cache_hit_tokens: u64,
    pub output_tokens: u64,
    pub characters: u64,
    pub audio_ms: u64,
    pub images: u64,
    /// 按币种的费用合计（只加知道费用的记录）。
    pub cost: std::collections::BTreeMap<String, f64>,
    /// 有多少条记录不知道费用（界面提示“部分调用没有价格”）。
    pub unpriced: u64,
}

impl UsageTotals {
    pub fn add(&mut self, r: &UsageRecord) {
        self.add_amounts(r);
        // 合并念的一句拆出来的后几行：那一次调用（和它有没有价格）算在第一行上，这里只加字数和费用
        if r.shared {
            return;
        }
        self.requests += 1;
        if r.cost.is_none() {
            self.unpriced += 1;
        }
    }

    /// 只加数量和费用（不算一次调用、不算没价格的一次）。
    fn add_amounts(&mut self, r: &UsageRecord) {
        self.input_tokens += r.input_tokens.unwrap_or(0);
        self.cache_hit_tokens += r.cache_hit_tokens.unwrap_or(0);
        self.output_tokens += r.output_tokens.unwrap_or(0);
        self.characters += r.characters.unwrap_or(0);
        self.audio_ms += r.audio_ms.unwrap_or(0);
        self.images += r.images.unwrap_or(0);
        if let Some(cost) = r.cost {
            let currency = if r.currency.is_empty() {
                "USD".to_string()
            } else {
                r.currency.clone()
            };
            *self.cost.entry(currency).or_default() += cost;
        }
    }

    /// 把另一组合计加进来。
    pub fn merge(&mut self, other: &UsageTotals) {
        self.requests += other.requests;
        self.input_tokens += other.input_tokens;
        self.cache_hit_tokens += other.cache_hit_tokens;
        self.output_tokens += other.output_tokens;
        self.characters += other.characters;
        self.audio_ms += other.audio_ms;
        self.images += other.images;
        for (currency, cost) in &other.cost {
            *self.cost.entry(currency.clone()).or_default() += cost;
        }
        self.unpriced += other.unpriced;
    }

    /// 命中率 = 命中 / 输入（照 DeepSeek Harness：只算报了 token 的请求）。没有输入时为 None。
    pub fn hit_rate(&self) -> Option<f64> {
        (self.input_tokens > 0).then(|| self.cache_hit_tokens as f64 / self.input_tokens as f64)
    }
}

/// 汇总：今天、本月、按用途、按模型、最近几天。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    pub today: UsageTotals,
    pub month: UsageTotals,
    /// 本月按用途。
    pub by_kind: Vec<(UsageKind, UsageTotals)>,
    /// 本月按模型（`provider/model`）。
    pub by_model: Vec<(String, UsageTotals)>,
    /// 本月按来源（ADR 067，[`by_source`]）。
    pub by_source: Vec<SourceUsage>,
    /// 最近 [`DAYS`] 天，每天一项（旧的在前；没用量的天不列）。
    pub days: Vec<DayUsage>,
    pub price_source: &'static str,
}

/// 「用量」页按来源分的组（ADR 067：伙伴、每个插件、玩家写的自动化、外部 Agent）。排在前面的先显示。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SourceGroup {
    /// 伙伴自己：主会话、后台的事。
    Companion,
    /// 一个插件：它自己（例如游戏库的对局复盘）和它带的自动化。
    Plugin { id: String },
    /// 玩家写的自动化（含玩家设的热键直接调工具）。
    PlayerAutomations,
    /// 伙伴写的自动化。
    CompanionAutomations,
    /// 一个外部 Agent：它自己和它写的自动化。
    ExternalAgent { name: String },
    /// 玩家自己（试听声音、页面上点的）。
    Player,
    /// Kotone 自己（地基；没人认领的也记在这里，见日志）。
    Kotone,
    /// 以前的（没记来源）：ADR 067 以前的旧记录。
    Legacy,
}

impl SourceGroup {
    pub fn of(source: Option<&Caller>) -> Self {
        match source {
            None => Self::Legacy,
            Some(Caller::Companion { .. }) => Self::Companion,
            Some(Caller::Plugin { id }) => Self::Plugin { id: id.clone() },
            Some(Caller::ExternalAgent { name, .. }) => Self::ExternalAgent { name: name.clone() },
            Some(Caller::Player) => Self::Player,
            Some(Caller::Kotone) => Self::Kotone,
            Some(Caller::Automation { author, .. }) => match author {
                Author::Player => Self::PlayerAutomations,
                Author::Companion => Self::CompanionAutomations,
                Author::Plugin { id } => Self::Plugin { id: id.clone() },
                Author::ExternalAgent { name } => Self::ExternalAgent { name: name.clone() },
            },
        }
    }
}

/// 一组来源的用量：合计，和组里每一方的（`None` 只在“以前的”那组里）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceUsage {
    pub group: SourceGroup,
    pub totals: UsageTotals,
    /// 组里每一方：组本身那一方在前（伙伴的主会话、插件自己、外部 Agent 自己），自动化按 id。
    pub items: Vec<(Option<Caller>, UsageTotals)>,
}

/// 按来源分组（组按 [`SourceGroup`] 的顺序）。
pub fn by_source<'a>(records: impl IntoIterator<Item = &'a UsageRecord>) -> Vec<SourceUsage> {
    use std::collections::BTreeMap;
    let mut groups: BTreeMap<SourceGroup, Vec<(Option<Caller>, UsageTotals)>> = BTreeMap::new();
    for r in records {
        let source = r.source.clone().map(normalize);
        let items = groups.entry(SourceGroup::of(source.as_ref())).or_default();
        match items.iter_mut().find(|(s, _)| *s == source) {
            Some((_, totals)) => totals.add(r),
            None => {
                let mut totals = UsageTotals::default();
                totals.add(r);
                items.push((source, totals));
            }
        }
    }
    groups
        .into_iter()
        .map(|(group, mut items)| {
            items.sort_by_key(|(source, _)| {
                let automation = matches!(source, Some(Caller::Automation { .. }));
                (automation, source.as_ref().map(Caller::label))
            });
            let mut totals = UsageTotals::default();
            for (_, t) in &items {
                totals.merge(t);
            }
            SourceUsage {
                group,
                totals,
                items,
            }
        })
        .collect()
}

/// 「用量」页上合成一项的“临时程序”（[`fold_adhoc`]）：自动化 id 写成这个。
pub const ADHOC_AUTOMATION: &str = "adhoc";

/// 账本里临时程序（没存成自动化的）记的是它那次执行的 id（`run-12`），每跑一次一个、重启还会重复：页面上不按 id 一项一项
/// 列，按作者合成一项“临时程序”（[`ADHOC_AUTOMATION`]）。`saved` 认得出自动化库里有的 id；热键直接调工具的那一项
/// （[`crate::catalog::caller::HOTKEY_AUTOMATION`]）照旧单列。账本本身照记执行 id，不改。
pub fn fold_adhoc(groups: Vec<SourceUsage>, saved: impl Fn(&str) -> bool) -> Vec<SourceUsage> {
    groups
        .into_iter()
        .map(|mut group| {
            let mut items: Vec<(Option<Caller>, UsageTotals)> = Vec::new();
            for (source, totals) in std::mem::take(&mut group.items) {
                let source = match source {
                    Some(Caller::Automation { id, author })
                        if id != crate::catalog::caller::HOTKEY_AUTOMATION && !saved(&id) =>
                    {
                        Some(Caller::automation(ADHOC_AUTOMATION, author))
                    }
                    other => other,
                };
                match items.iter_mut().find(|(s, _)| *s == source) {
                    Some((_, t)) => t.merge(&totals),
                    None => items.push((source, totals)),
                }
            }
            // “临时程序”排在组里最后
            items.sort_by_key(
                |(s, _)| matches!(s, Some(Caller::Automation { id, .. }) if id == ADHOC_AUTOMATION),
            );
            group.items = items;
            group
        })
        .collect()
}

/// 统计最近几天（界面按天列出）。
pub const DAYS: i64 = 60;

/// 一天的用量：合计、按用途、按模型。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayUsage {
    /// `YYYY-MM-DD`（本地时间）。
    pub day: String,
    pub totals: UsageTotals,
    pub by_kind: Vec<(UsageKind, UsageTotals)>,
    pub by_model: Vec<(String, UsageTotals)>,
}

fn model_key(r: &UsageRecord) -> String {
    if r.provider.is_empty() {
        r.model.clone()
    } else if r.model.is_empty() {
        r.provider.clone()
    } else {
        format!("{}/{}", r.provider, r.model)
    }
}

fn local_day(ms: u64) -> String {
    Local
        .timestamp_millis_opt(ms as i64)
        .single()
        .map(|t| t.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// 本地时间的今天 0 点、本月 1 日 0 点、[`DAYS`] 天前 0 点（毫秒）。
fn boundaries(now_ms: u64) -> (u64, u64, u64) {
    let now = Local
        .timestamp_millis_opt(now_ms as i64)
        .single()
        .unwrap_or_else(Local::now);
    let midnight = |date: chrono::NaiveDate| -> u64 {
        date.and_hms_opt(0, 0, 0)
            .and_then(|t| Local.from_local_datetime(&t).earliest())
            .map(|t| t.timestamp_millis().max(0) as u64)
            .unwrap_or(0)
    };
    let today = now.date_naive();
    let month = today.with_day(1).unwrap_or(today);
    let days30 = today - chrono::Duration::days(DAYS - 1);
    (midnight(today), midnight(month), midnight(days30))
}

pub fn summarize(records: &[UsageRecord], now_ms: u64) -> UsageSummary {
    let (today, month, days30) = boundaries(now_ms);
    let mut summary = UsageSummary {
        price_source: PRICE_SOURCE,
        ..Default::default()
    };
    let mut by_kind: std::collections::BTreeMap<String, (UsageKind, UsageTotals)> =
        Default::default();
    let mut by_model: std::collections::BTreeMap<String, UsageTotals> = Default::default();
    #[allow(clippy::type_complexity)]
    let mut days: std::collections::BTreeMap<
        String,
        (
            UsageTotals,
            std::collections::BTreeMap<String, (UsageKind, UsageTotals)>,
            std::collections::BTreeMap<String, UsageTotals>,
        ),
    > = Default::default();
    for r in records {
        if r.at_ms >= today {
            summary.today.add(r);
        }
        if r.at_ms >= month {
            summary.month.add(r);
            let kind = r.kind.unwrap_or(UsageKind::Other);
            by_kind
                .entry(kind.label().to_string())
                .or_insert_with(|| (kind, UsageTotals::default()))
                .1
                .add(r);
            by_model.entry(model_key(r)).or_default().add(r);
        }
        if r.at_ms >= days30 {
            let kind = r.kind.unwrap_or(UsageKind::Other);
            let day = days.entry(local_day(r.at_ms)).or_default();
            day.0.add(r);
            day.1
                .entry(kind.label().to_string())
                .or_insert_with(|| (kind, UsageTotals::default()))
                .1
                .add(r);
            day.2.entry(model_key(r)).or_default().add(r);
        }
    }
    summary.by_kind = by_kind.into_values().collect();
    summary.by_model = by_model.into_iter().collect();
    summary.by_source = by_source(records.iter().filter(|r| r.at_ms >= month));
    summary.days = days
        .into_iter()
        .map(|(day, (totals, kinds, models))| DayUsage {
            day,
            totals,
            by_kind: kinds.into_values().collect(),
            by_model: models.into_iter().collect(),
        })
        .collect();
    summary
}

/// 汇总时从哪天读起（本月 1 日与 [`DAYS`] 天前取更早的）。
pub fn summary_since(now_ms: u64) -> u64 {
    let (_, month, days30) = boundaries(now_ms);
    month.min(days30)
}

/// 某段对话在窗口内的用量汇总（导出诊断包时按费用降序排列，方便定位高消耗对话）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConversationUsage {
    pub conversation_id: String,
    pub totals: UsageTotals,
    pub by_category: Vec<(CostCategory, UsageTotals)>,
}

/// 指定时间窗口内的完整用量汇总（写入诊断包 `usage-summary.json`）。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowUsageSummary {
    pub window: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
    pub record_count: usize,
    pub totals: UsageTotals,
    pub by_day: Vec<DayUsage>,
    pub by_kind: Vec<(UsageKind, UsageTotals)>,
    pub by_model: Vec<(String, UsageTotals)>,
    pub by_source: Vec<SourceUsage>,
    pub by_conversation: Vec<ConversationUsage>,
    pub price_source: &'static str,
}

/// 汇总已按时间窗口筛过的账本记录（供诊断包导出与内测用量核对）。
pub fn summarize_window(
    records: &[UsageRecord],
    window: &str,
    since_ms: Option<u64>,
    saved_automation: impl Fn(&str) -> bool,
) -> WindowUsageSummary {
    use std::collections::BTreeMap;

    let mut summary = WindowUsageSummary {
        window: window.to_string(),
        since_ms,
        record_count: records.len(),
        price_source: PRICE_SOURCE,
        ..Default::default()
    };
    let mut by_kind: BTreeMap<String, (UsageKind, UsageTotals)> = BTreeMap::new();
    let mut by_model: BTreeMap<String, UsageTotals> = BTreeMap::new();
    #[allow(clippy::type_complexity)]
    let mut days: BTreeMap<
        String,
        (
            UsageTotals,
            BTreeMap<String, (UsageKind, UsageTotals)>,
            BTreeMap<String, UsageTotals>,
        ),
    > = BTreeMap::new();
    let mut conversations: BTreeMap<String, (UsageTotals, BTreeMap<CostCategory, UsageTotals>)> =
        BTreeMap::new();

    for r in records {
        summary.totals.add(r);
        let kind = r.kind.unwrap_or(UsageKind::Other);
        by_kind
            .entry(kind.label().to_string())
            .or_insert_with(|| (kind, UsageTotals::default()))
            .1
            .add(r);
        by_model.entry(model_key(r)).or_default().add(r);

        let day = days.entry(local_day(r.at_ms)).or_default();
        day.0.add(r);
        day.1
            .entry(kind.label().to_string())
            .or_insert_with(|| (kind, UsageTotals::default()))
            .1
            .add(r);
        day.2.entry(model_key(r)).or_default().add(r);

        if let Some(conv_id) = r.conversation.as_deref().filter(|id| !id.is_empty()) {
            let entry = conversations.entry(conv_id.to_string()).or_default();
            entry.0.add(r);
            entry
                .1
                .entry(CostCategory::of_record(r))
                .or_default()
                .add(r);
        }
    }

    summary.by_kind = by_kind.into_values().collect();
    summary.by_model = by_model.into_iter().collect();
    summary.by_source = fold_adhoc(by_source(records), saved_automation);
    summary.by_day = days
        .into_iter()
        .map(|(day, (totals, kinds, models))| DayUsage {
            day,
            totals,
            by_kind: kinds.into_values().collect(),
            by_model: models.into_iter().collect(),
        })
        .collect();
    let mut by_conversation: Vec<ConversationUsage> = conversations
        .into_iter()
        .map(|(conversation_id, (totals, cats))| ConversationUsage {
            conversation_id,
            totals,
            by_category: cats.into_iter().collect(),
        })
        .collect();
    by_conversation.sort_by(|a, b| {
        let cost_a: f64 = a.totals.cost.values().sum();
        let cost_b: f64 = b.totals.cost.values().sum();
        cost_b
            .total_cmp(&cost_a)
            .then_with(|| b.totals.requests.cmp(&a.totals.requests))
            .then_with(|| a.conversation_id.cmp(&b.conversation_id))
    });
    summary.by_conversation = by_conversation;
    summary
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(at_ms: u64, input: u64, hit: u64, output: u64) -> UsageRecord {
        let cost = estimate(&DEEPSEEK_FLASH_PEAK, Some(input), Some(hit), Some(output));
        UsageRecord {
            at_ms,
            kind: Some(UsageKind::Chat),
            provider: "deepseek".into(),
            model: "deepseek-chat".into(),
            input_tokens: Some(input),
            cache_hit_tokens: Some(hit),
            output_tokens: Some(output),
            cost,
            currency: "CNY".into(),
            ..Default::default()
        }
    }

    #[test]
    fn deepseek_cost_splits_hit_and_miss() {
        // 100 万命中 + 100 万未命中 + 100 万输出（Flash 高峰价）= 0.04 + 2 + 8
        let cost = estimate(
            &DEEPSEEK_FLASH_PEAK,
            Some(2_000_000),
            Some(1_000_000),
            Some(1_000_000),
        );
        assert!((cost.unwrap() - 10.04).abs() < 1e-9);
        // 命中数大于输入（不应出现）按输入封顶
        let cost = estimate(&DEEPSEEK_FLASH_PEAK, Some(10), Some(20), Some(0)).unwrap();
        assert!((cost - 10.0 * 0.04 / 1e6).abs() < 1e-12);
        assert_eq!(estimate(&DEEPSEEK_FLASH_PEAK, None, None, Some(1)), None);
    }

    /// 北京时间的某个时刻（毫秒）。
    fn beijing(y: i32, m: u32, d: u32, h: u32) -> u64 {
        chrono::NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, 0, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis() as u64
            - 8 * 3_600_000
    }

    #[test]
    fn deepseek_peak_hours_are_beijing_weekday_daytime() {
        // 2026-11-18 是周三
        assert!(deepseek_peak(beijing(2026, 11, 18, 9)));
        assert!(deepseek_peak(beijing(2026, 11, 18, 17)));
        assert!(!deepseek_peak(beijing(2026, 11, 18, 12)));
        assert!(!deepseek_peak(beijing(2026, 11, 18, 18)));
        assert!(!deepseek_peak(beijing(2026, 11, 18, 23)));
        // 周六全天空闲
        assert!(!deepseek_peak(beijing(2026, 11, 21, 10)));
        let peak = price_for("deepseek", "deepseek-flash", beijing(2026, 11, 18, 10)).unwrap();
        let idle = price_for("deepseek", "deepseek-flash", beijing(2026, 11, 18, 20)).unwrap();
        assert_eq!(peak, DEEPSEEK_FLASH_PEAK);
        assert!((idle.cache_miss_per_m - 1.0).abs() < 1e-12);
        assert!((idle.cache_hit_per_m - 0.02).abs() < 1e-12);
    }

    #[test]
    fn only_checked_models_are_priced() {
        assert!(price_for("deepseek", "deepseek-flash", 0).is_some());
        assert!(price_for("deepseek", "DeepSeek-V4-Pro", 0).is_some());
        assert!(price_for("deepseek", "deepseek-chat", 0).is_some());
        assert!(price_for("openai", "gpt-5", 0).is_none());
        assert!(price_for("deepseek", "deepseek-future", 0).is_none());
    }

    #[test]
    fn asr_is_billed_per_started_second() {
        assert!((deepseek_asr_cost(1) - 0.39 / 3600.0).abs() < 1e-12);
        assert!((deepseek_asr_cost(1_001) - 2.0 * 0.39 / 3600.0).abs() < 1e-12);
    }

    #[test]
    fn tts_characters_count_cjk_twice() {
        assert_eq!(deepseek_tts_characters("好的 ok"), 2 + 2 + 1 + 2);
    }

    #[test]
    fn tts_cost_follows_each_provider_price() {
        let text = "好好好好好"; // 10 个计费字符
        let close = |a: Option<f64>, b: f64| (a.unwrap() - b).abs() < 1e-12;
        assert!(close(
            tts_cost("deepseek", "", text).1,
            10.0 / 10_000.0 * 1.5
        ));
        assert!(close(
            tts_cost("minimax", "speech-2.8-turbo", text).1,
            10.0 / 10_000.0 * 2.0
        ));
        assert!(close(
            tts_cost("minimax", "speech-2.8-hd", text).1,
            10.0 / 10_000.0 * 3.5
        ));
        assert!(close(
            tts_cost("dashscope", "qwen3-tts-flash", text).1,
            10.0 / 10_000.0 * 0.8
        ));
        assert_eq!(tts_cost("minimax", "speech-2.8-hd", text).0, 10);
        // 不知道价钱的只记字数
        assert_eq!(tts_cost("siliconflow", "x", text), (5, None));
    }

    fn owner(turn: u64) -> Owner {
        Owner::companion("c1", Some(turn))
    }

    /// 一条带对话的登记（ADR 067 以前登记是 (文字, 归谁, 时间) 三元组）。
    fn claim_at(text: &str, owner: Owner, at: u64) -> SpeechClaim {
        SpeechClaim {
            text: text.into(),
            source: owner.source.clone(),
            owner: Some(owner),
            at,
        }
    }

    /// 认领到的第一份的对话归属（ADR 067 以前的 `speech_owner`）。
    fn speech_owner(claims: &mut Vec<SpeechClaim>, text: &str, now: u64) -> Option<Owner> {
        speech_claims(claims, text, now)
            .into_iter()
            .next()
            .and_then(|c| c.owner)
    }

    #[test]
    fn speech_is_claimed_by_its_text_and_unclaimed_fillers_belong_to_nobody() {
        let mut claims = vec![
            claim_at("好的，已经帮你设好了。", owner(1), 1_000),
            claim_at("我看看", owner(2), 1_000),
        ];
        // 预先生成的填充话没有登记
        assert_eq!(speech_owner(&mut claims, "稍等哈", 2_000), None);
        // 整句对上：用掉这条登记
        assert_eq!(speech_owner(&mut claims, "我看看", 2_000), Some(owner(2)));
        assert_eq!(speech_owner(&mut claims, "我看看", 2_000), None);
        // 分句合成：每一句都认领到整段的归属，登记保留
        assert_eq!(speech_owner(&mut claims, "好的，", 2_000), Some(owner(1)));
        assert_eq!(
            speech_owner(&mut claims, "已经帮你设好了。", 2_000),
            Some(owner(1))
        );
        assert_eq!(claims.len(), 1);
        // 过期的登记丢掉
        assert_eq!(
            speech_owner(&mut claims, "好的，", 1_000 + SPEECH_CLAIM_MS),
            None
        );
        assert!(claims.is_empty());
        assert_eq!(speech_owner(&mut claims, "  ", 0), None);
        // 合成那边念的是去掉了挨着中文空格的话：照样认得出是谁的
        claims.push(claim_at("对面卡萨丁 16 级了", owner(3), 5_000));
        assert_eq!(
            speech_owner(&mut claims, "对面卡萨丁16级了", 5_000),
            Some(owner(3))
        );
    }

    #[test]
    fn held_recognition_waits_for_its_conversation() {
        // 没开账本（测试里不写文件）：只看扣留与归属。
        hold_asr();
        record_asr("deepseek", "deepseek-asr", 1_500);
        let held = ATTRIBUTION.lock().unwrap().held_asr.clone().unwrap().1;
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].conversation, None);
        let owned = with_owner(held[0].clone(), Some(&owner(42)));
        assert_eq!(owned.conversation.as_deref(), Some("c1"));
        assert_eq!(owned.turn, Some(42));
        release_asr(Some(owner(42)));
        assert!(ATTRIBUTION.lock().unwrap().held_asr.is_none());
    }

    #[test]
    fn conversation_costs_split_by_category_and_turn() {
        let at = |kind, cost: f64, conversation: &str, turn: Option<u64>| UsageRecord {
            at_ms: 1,
            kind: Some(kind),
            conversation: Some(conversation.into()),
            turn,
            cost: Some(cost),
            currency: "CNY".into(),
            ..Default::default()
        };
        let records = vec![
            at(UsageKind::Chat, 0.002, "c1", None),
            at(UsageKind::Compaction, 0.001, "c1", None),
            at(UsageKind::Tts, 0.004, "c1", Some(10)),
            at(UsageKind::Asr, 0.001, "c1", Some(10)),
            at(UsageKind::Ocr, 0.0015, "c1", Some(10)),
            at(UsageKind::Search, 0.005, "c1", Some(20)),
            at(UsageKind::Tts, 0.9, "c2", Some(10)),
            UsageRecord {
                kind: Some(UsageKind::Tts),
                cost: Some(0.01),
                ..Default::default()
            },
        ];
        let costs = conversation_costs(&records, "c1");
        let total: Vec<(CostCategory, f64)> = costs
            .total
            .iter()
            .map(|(c, t)| (*c, t.cost["CNY"]))
            .collect();
        assert_eq!(total.len(), 4);
        assert_eq!(total[0].0, CostCategory::Chat);
        assert!((total[0].1 - 0.003).abs() < 1e-12);
        assert_eq!(total[1].0, CostCategory::Voice);
        assert!((total[1].1 - 0.005).abs() < 1e-12);
        assert_eq!(costs.turns.len(), 2);
        assert_eq!(costs.turns[0].0, 10);
        assert_eq!(
            costs.turns[0]
                .1
                .iter()
                .map(|(c, _)| c.label())
                .collect::<Vec<_>>(),
            vec!["语音", "读屏"]
        );
        assert_eq!(costs.turns[1].1[0].0, CostCategory::Search);
        assert_eq!(CostCategory::of(None), CostCategory::Other);
    }

    #[test]
    fn background_model_costs_show_up_per_turn_as_background() {
        let chat = |background: bool, cost: f64, turn: Option<u64>| UsageRecord {
            at_ms: 1,
            kind: Some(UsageKind::Chat),
            conversation: Some("c1".into()),
            turn,
            background,
            cost: Some(cost),
            currency: "CNY".into(),
            ..Default::default()
        };
        let records = vec![
            // 这一轮自己的模型调用（在消息里，不记轮次）
            chat(false, 0.002, None),
            // 派出去的后台任务的模型调用，记到派它的那一轮
            chat(true, 0.003, Some(10)),
            chat(true, 0.001, Some(10)),
        ];
        let costs = conversation_costs(&records, "c1");
        let total: Vec<CostCategory> = costs.total.iter().map(|(c, _)| *c).collect();
        assert_eq!(total, vec![CostCategory::Chat, CostCategory::Background]);
        assert_eq!(costs.turns.len(), 1);
        let (category, totals) = &costs.turns[0].1[0];
        assert_eq!(category.label(), "后台");
        assert!((totals.cost["CNY"] - 0.004).abs() < 1e-12);
        // 旧记录没有这一项：照旧算“对话”。
        let old: UsageRecord =
            serde_json::from_str(r#"{"atMs":1,"kind":"chat","provider":"p","model":"m"}"#).unwrap();
        assert!(!old.background);
        assert_eq!(CostCategory::of_record(&old), CostCategory::Chat);
        assert!(!serde_json::to_string(&old).unwrap().contains("background"));
    }

    #[test]
    fn records_without_a_turn_still_parse() {
        let old: UsageRecord =
            serde_json::from_str(r#"{"atMs":1,"kind":"tts","characters":4}"#).unwrap();
        assert_eq!(old.turn, None);
        let line = serde_json::to_string(&UsageRecord {
            turn: Some(7),
            conversation: Some("c".into()),
            ..Default::default()
        })
        .unwrap();
        assert!(line.contains("\"turn\":7"));
    }

    #[test]
    fn ledger_appends_and_summarizes() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = UsageLedger::new(dir.path().join(FILE_NAME));
        let now = Local::now().timestamp_millis() as u64;
        ledger.append(&rec(now - 1_000, 1_000, 900, 100)).unwrap();
        ledger.append(&rec(now, 1_000, 0, 100)).unwrap();
        ledger
            .append(&UsageRecord {
                at_ms: now,
                kind: Some(UsageKind::Tts),
                provider: "openai".into(),
                characters: Some(30),
                ..Default::default()
            })
            .unwrap();
        // 坏行跳过
        std::fs::OpenOptions::new()
            .append(true)
            .open(ledger.path())
            .unwrap()
            .write_all(b"not json\n")
            .unwrap();
        let records = ledger.read_since(summary_since(now));
        assert_eq!(records.len(), 3);
        let summary = summarize(&records, now);
        assert_eq!(summary.today.requests, 3);
        assert_eq!(summary.today.input_tokens, 2_000);
        assert_eq!(summary.today.cache_hit_tokens, 900);
        assert!((summary.today.hit_rate().unwrap() - 0.45).abs() < 1e-9);
        assert_eq!(summary.today.unpriced, 1);
        assert_eq!(summary.today.characters, 30);
        assert!(summary.today.cost["CNY"] > 0.0);
        assert_eq!(summary.by_kind.len(), 2);
        assert_eq!(summary.days.len(), 1);
        assert_eq!(summary.days[0].totals.requests, 3);
        assert_eq!(summary.days[0].by_kind.len(), 2);
        assert!(summary.days[0]
            .by_model
            .iter()
            .any(|(m, t)| m == "deepseek/deepseek-chat" && t.requests == 2));
    }

    // ---------- ADR 067：每一条都有来源 ----------

    fn plugin_automation() -> Caller {
        Caller::automation("lol.enemy-item", Author::Plugin { id: "lol".into() })
    }

    #[test]
    fn speech_claims_keep_who_speaks_and_the_latest_wins() {
        let mut claims = Vec::new();
        // 她带着对话登记了这一句，说话队列开口时又按她登记一次：合成一条，对话留着
        add_claim(
            &mut claims,
            "好的",
            Some(owner(1)),
            Caller::companion(),
            1_000,
        );
        add_claim(&mut claims, "好的", None, Caller::companion(), 1_100);
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].owner, Some(owner(1)));
        // 插件也说了同一句：最近登记的那一方认领
        add_claim(&mut claims, "好的", None, Caller::plugin("lol"), 1_200);
        let got = speech_claims(&mut claims, "好的", 1_300);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].source, Caller::plugin("lol"));
        assert_eq!(got[0].owner, None);
        let got = speech_claims(&mut claims, "好的", 1_300);
        assert_eq!(got[0].source, Caller::companion());
        assert_eq!(got[0].owner, Some(owner(1)));
        // 外部 Agent 只记名字
        add_claim(
            &mut claims,
            "收到",
            None,
            Caller::external_connection("Claude", "c-123"),
            1_400,
        );
        assert_eq!(claims[0].source, Caller::external_agent("Claude"));
    }

    #[test]
    fn merged_speech_is_split_between_its_speakers() {
        let mut claims = Vec::new();
        let player_automation = Caller::automation("a-1", Author::Player);
        add_claim(&mut claims, "大龙刷新了", None, plugin_automation(), 1_000);
        add_claim(
            &mut claims,
            "该买眼了",
            None,
            player_automation.clone(),
            1_000,
        );
        let text = merge_texts_for_test(&["大龙刷新了", "该买眼了"]);
        let got = speech_claims(&mut claims, &text, 1_100);
        assert_eq!(
            got.iter().map(|c| c.source.clone()).collect::<Vec<_>>(),
            vec![plugin_automation(), player_automation.clone()]
        );
        assert!(claims.is_empty(), "合并念的几句用掉了各自的登记");
        let rows = tts_records("deepseek", "", &text, 1_100, got);
        assert_eq!(rows.len(), 2);
        let (total_chars, total_cost) = tts_cost("deepseek", "", &text);
        assert_eq!(
            rows.iter().map(|r| r.characters.unwrap()).sum::<u64>(),
            total_chars
        );
        let cost: f64 = rows.iter().map(|r| r.cost.unwrap()).sum();
        assert!((cost - total_cost.unwrap()).abs() < 1e-12);
        assert_eq!(
            rows[1].characters,
            Some(deepseek_tts_characters("该买眼了"))
        );
        assert!(rows.iter().all(|r| r.source.is_some()));
        // 合成只请求了一次：拆成两行以后合计还是一次调用（第二行只算字数和费用），按来源分组加起来也是一次
        assert!(!rows[0].shared && rows[1].shared);
        let mut totals = UsageTotals::default();
        rows.iter().for_each(|r| totals.add(r));
        assert_eq!(totals.requests, 1);
        assert_eq!(totals.characters, total_chars);
        assert_eq!(
            by_source(&rows)
                .iter()
                .map(|g| g.totals.requests)
                .sum::<u64>(),
            1
        );
        let line = serde_json::to_string(&rows[1]).unwrap();
        assert!(line.contains(r#""shared":true"#), "{line}");
        assert!(!serde_json::to_string(&rows[0]).unwrap().contains("shared"));
    }

    /// 合并念的一句里有没人登记的话（找到的只是早先念过、走了缓存没花钱的旧登记）：盖不满整句就当没人认领，旧登记留着。
    #[test]
    fn a_merged_line_is_claimed_only_when_its_pieces_cover_it() {
        let mut claims = Vec::new();
        add_claim(
            &mut claims,
            "大龙刷新了",
            None,
            Caller::plugin("lol"),
            1_000,
        );
        let got = speech_claims(&mut claims, "大龙刷新了；对面在推中路塔。", 1_100);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(claims.len(), 1, "盖不满时不用掉登记");
        let rows = tts_records("deepseek", "", "大龙刷新了；对面在推中路塔。", 1_100, got);
        assert_eq!(rows[0].source, Some(Caller::Kotone));
        // 盖满了（标点、空白不算）：各归各的
        add_claim(
            &mut claims,
            "对面在推中路塔",
            None,
            Caller::plugin("lol-2"),
            1_200,
        );
        let got = speech_claims(&mut claims, "大龙刷新了； 对面在推中路塔。", 1_300);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(claims.is_empty());
    }

    fn merge_texts_for_test(texts: &[&str]) -> String {
        crate::output::queue::merge_texts(texts)
    }

    #[test]
    fn unclaimed_speech_is_kotone_not_nobody() {
        let rows = tts_records("deepseek", "", "稍等哈", 1, Vec::new());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].source, Some(Caller::Kotone));
        assert_eq!(rows[0].conversation, None);
        // 认领到的带上对话和那一方
        let rows = tts_records(
            "minimax",
            "speech-2.8-turbo",
            "我看看",
            1,
            vec![Claimed {
                text: "我看看".into(),
                owner: Some(owner(7)),
                source: Caller::companion(),
            }],
        );
        assert_eq!(rows[0].source, Some(Caller::companion()));
        assert_eq!(rows[0].conversation.as_deref(), Some("c1"));
        assert_eq!(rows[0].turn, Some(7));
    }

    fn attribution() -> Attribution {
        Attribution {
            turn: None,
            speech: Vec::new(),
            held_asr: None,
            listener: None,
        }
    }

    fn asr(at_ms: u64) -> UsageRecord {
        UsageRecord {
            at_ms,
            kind: Some(UsageKind::Asr),
            audio_ms: Some(1_000),
            ..Default::default()
        }
    }

    #[test]
    fn recognition_goes_to_whoever_is_listening() {
        let listening = Caller::automation("voice-input", Author::Player);
        // 自动化的“听一句”在听：直接记给它
        let mut a = attribution();
        a.listener = Some(listening.clone());
        let out = route_asr(&mut a, asr(1), None);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].source, Some(listening.clone()));
        // 她在听（扣着）：先放着；交给对话时归那一轮的那一方（自动化叫她跑的这一轮）
        let mut a = attribution();
        a.held_asr = Some((1, Vec::new()));
        assert!(route_asr(&mut a, asr(2), None).is_empty());
        let held = a.held_asr.take().unwrap().1;
        let asked = Owner::new("c1", Some(5), plugin_automation());
        let owned = with_owner(held[0].clone(), Some(&asked));
        assert_eq!(owned.source, Some(plugin_automation()));
        assert_eq!(owned.turn, Some(5));
        // 没交给对话、扣过期了、谁都没在扣：都是她的会话
        assert_eq!(with_owner(asr(3), None).source, Some(Caller::companion()));
        let mut a = attribution();
        a.held_asr = Some((0, vec![asr(1)]));
        let out = route_asr(&mut a, asr(ASR_HOLD_MS + 1), None);
        assert_eq!(out.len(), 2, "过期的扣留记掉，这一条没人扣着也直接记");
        assert!(out.iter().all(|r| r.source == Some(Caller::companion())));
        let mut a = attribution();
        let out = route_asr(&mut a, asr(1), None);
        assert_eq!(out[0].source, Some(Caller::companion()));
        // 线程上替谁识别的（同传自己录音、自己识别）先算：哪怕“听一句”在听、她在扣
        let mut a = attribution();
        a.listener = Some(listening.clone());
        a.held_asr = Some((1, Vec::new()));
        let out = route_asr(&mut a, asr(2), Some(Caller::companion()));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].source, Some(Caller::companion()));
        assert!(a.held_asr.as_ref().unwrap().1.is_empty(), "不扣给她");
    }

    /// 读不懂的来源（以后的新写法、写坏了的）不让整行被当坏行跳过：当没记来源，算“以前的”那组。
    #[test]
    fn an_unreadable_source_reads_as_unrecorded() {
        for line in [
            r#"{"atMs":1,"kind":"chat","cost":0.5,"currency":"CNY","source":{"kind":"martian"}}"#,
            r#"{"atMs":1,"kind":"chat","cost":0.5,"currency":"CNY","source":"plugin:lol"}"#,
            r#"{"atMs":1,"kind":"chat","cost":0.5,"currency":"CNY","source":null}"#,
        ] {
            let record: UsageRecord = serde_json::from_str(line).unwrap();
            assert_eq!(record.source, None, "{line}");
            assert_eq!(record.cost, Some(0.5));
            assert_eq!(by_source(&[record])[0].group, SourceGroup::Legacy);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.jsonl");
        std::fs::write(
            &path,
            concat!(
                r#"{"atMs":1,"kind":"chat","source":{"kind":"martian"}}"#,
                "
",
                r#"{"atMs":2,"kind":"chat","source":{"kind":"plugin","id":"lol"}}"#,
                "
"
            ),
        )
        .unwrap();
        let records = UsageLedger::new(&path).read_since(0);
        assert_eq!(records.len(), 2, "两行都读进来");
        assert_eq!(records[1].source, Some(Caller::plugin("lol")));
    }

    /// 临时程序每跑一次一个执行 id：页面上按作者合成一项“临时程序”，库里有的自动化、热键照旧单列，合计不变。
    #[test]
    fn temporary_programs_fold_into_one_item_per_author() {
        let at = |source: Caller| UsageRecord {
            at_ms: 1,
            kind: Some(UsageKind::Chat),
            cost: Some(0.1),
            currency: "CNY".into(),
            source: Some(source),
            ..Default::default()
        };
        let records = vec![
            at(Caller::automation("a-saved", Author::Player)),
            at(Caller::automation("run-12", Author::Player)),
            at(Caller::automation("run-13", Author::Player)),
            at(Caller::hotkey()),
            at(Caller::automation("run-3", Author::Companion)),
            at(Caller::automation(
                "run-4",
                Author::ExternalAgent {
                    name: "Claude".into(),
                },
            )),
        ];
        let before = by_source(&records);
        let folded = fold_adhoc(before.clone(), |id| id == "a-saved");
        assert_eq!(
            before.iter().map(|g| g.totals.clone()).collect::<Vec<_>>(),
            folded.iter().map(|g| g.totals.clone()).collect::<Vec<_>>()
        );
        let ids = |g: &SourceUsage| -> Vec<String> {
            g.items
                .iter()
                .map(|(s, _)| match s {
                    Some(Caller::Automation { id, .. }) => id.clone(),
                    other => format!("{other:?}"),
                })
                .collect()
        };
        let mine = &folded[0];
        assert_eq!(mine.group, SourceGroup::PlayerAutomations);
        assert_eq!(ids(mine), vec!["a-saved", "hotkey", ADHOC_AUTOMATION]);
        assert_eq!(mine.items[2].1.requests, 2);
        assert_eq!(ids(&folded[1]), vec![ADHOC_AUTOMATION]);
        assert_eq!(ids(&folded[2]), vec![ADHOC_AUTOMATION]);
        assert!(folded
            .iter()
            .flat_map(ids)
            .all(|id| !id.starts_with("run-")));
    }

    #[test]
    fn text_recognition_goes_to_whoever_looks() {
        let turn = Owner::new("c1", Some(9), Caller::tool_service());
        // 别人看的：只记给它，不归她的对话
        let (owner, source) = ocr_owner(Some(Caller::plugin("lol")), Some(turn.clone()));
        assert_eq!((owner, source), (None, Caller::plugin("lol")));
        // 她看的：记到这一轮，算这一轮的那一方（外部 Agent 交给她的）
        let (owner, source) = ocr_owner(Some(Caller::companion()), Some(turn.clone()));
        assert_eq!(owner, Some(turn.clone()));
        assert_eq!(source, Caller::tool_service());
        let (owner, source) = ocr_owner(Some(Caller::companion()), None);
        assert_eq!((owner, source), (None, Caller::companion()));
        // 谁都没说、也没有正在跑的一轮：Kotone 自己
        assert_eq!(ocr_owner(None, None), (None, Caller::Kotone));
        // 线程上替谁做，出来还原
        let inner = with_source(&Caller::plugin("a"), || {
            with_source(&Caller::plugin("b"), scoped_source)
        });
        assert_eq!(inner, Some(Caller::plugin("b")));
        assert_eq!(scoped_source(), None);
    }

    #[test]
    fn usage_groups_by_source_and_old_records_are_legacy() {
        let at = |source: Option<Caller>, cost: f64| UsageRecord {
            at_ms: 1,
            kind: Some(UsageKind::Chat),
            cost: Some(cost),
            currency: "CNY".into(),
            source,
            ..Default::default()
        };
        // 旧账本的一行：没有 source，读得进来
        let old: UsageRecord =
            serde_json::from_str(r#"{"atMs":1,"kind":"chat","cost":0.5,"currency":"CNY"}"#)
                .unwrap();
        assert_eq!(old.source, None);
        let records = vec![
            at(Some(Caller::companion()), 0.1),
            at(Some(Caller::Companion { background: true }), 0.2),
            at(Some(Caller::plugin("game-library")), 0.3),
            at(Some(plugin_automation()), 0.4),
            at(Some(Caller::plugin("lol")), 0.5),
            at(Some(Caller::automation("a-1", Author::Player)), 0.6),
            at(Some(Caller::hotkey()), 0.7),
            at(Some(Caller::automation("b-1", Author::Companion)), 0.8),
            at(Some(Caller::external_connection("Claude", "c-1")), 0.9),
            at(
                Some(Caller::automation(
                    "c-1",
                    Author::ExternalAgent {
                        name: "Claude".into(),
                    },
                )),
                1.0,
            ),
            at(Some(Caller::Player), 1.1),
            at(Some(Caller::Kotone), 1.2),
            old,
        ];
        let groups = by_source(&records);
        let kinds: Vec<SourceGroup> = groups.iter().map(|g| g.group.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                SourceGroup::Companion,
                SourceGroup::Plugin {
                    id: "game-library".into()
                },
                SourceGroup::Plugin { id: "lol".into() },
                SourceGroup::PlayerAutomations,
                SourceGroup::CompanionAutomations,
                SourceGroup::ExternalAgent {
                    name: "Claude".into()
                },
                SourceGroup::Player,
                SourceGroup::Kotone,
                SourceGroup::Legacy,
            ]
        );
        let cny = |t: &UsageTotals| t.cost["CNY"];
        assert!((cny(&groups[0].totals) - 0.3).abs() < 1e-12);
        assert_eq!(groups[0].items.len(), 2);
        // 插件那组：插件自己在前，它带的自动化在后
        assert_eq!(groups[2].items[0].0, Some(Caller::plugin("lol")));
        assert_eq!(groups[2].items[1].0, Some(plugin_automation()));
        assert!((cny(&groups[2].totals) - 0.9).abs() < 1e-12);
        // 外部 Agent 只按名字分（连接编号不分开）
        assert_eq!(groups[5].items[0].0, Some(Caller::external_agent("Claude")));
        assert_eq!(groups[3].items.len(), 2);
        assert_eq!(groups[8].items, vec![(None, groups[8].totals.clone())]);
        // 汇总里本月那份按来源分
        let now = Local::now().timestamp_millis() as u64;
        let recent: Vec<UsageRecord> = records
            .iter()
            .cloned()
            .map(|r| UsageRecord { at_ms: now, ..r })
            .collect();
        assert_eq!(summarize(&recent, now).by_source.len(), 9);
        // 来源照 Caller 的写法存（ADR 057）
        let line = serde_json::to_string(&at(Some(plugin_automation()), 0.1)).unwrap();
        assert!(line.contains(r#""source":{"kind":"automation","id":"lol.enemy-item","author":{"kind":"plugin","id":"lol"}}"#), "{line}");
    }

    #[test]
    fn summarize_window_aggregates_totals_sources_and_ranks_conversations() {
        let now = Local::now().timestamp_millis() as u64;
        let records = vec![
            UsageRecord {
                at_ms: now - 10_000,
                kind: Some(UsageKind::Chat),
                provider: "deepseek".into(),
                model: "deepseek-flash".into(),
                conversation: Some("c-cheap".into()),
                input_tokens: Some(10_000),
                cache_hit_tokens: Some(8_000),
                output_tokens: Some(200),
                cost: Some(0.02),
                currency: "CNY".into(),
                source: Some(Caller::companion()),
                ..Default::default()
            },
            UsageRecord {
                at_ms: now - 5_000,
                kind: Some(UsageKind::Chat),
                provider: "deepseek".into(),
                model: "deepseek-flash".into(),
                conversation: Some("c-heavy".into()),
                background: true,
                input_tokens: Some(500_000),
                cache_hit_tokens: Some(450_000),
                output_tokens: Some(5_000),
                cost: Some(1.50),
                currency: "CNY".into(),
                source: Some(Caller::Companion { background: true }),
                ..Default::default()
            },
            UsageRecord {
                at_ms: now - 1_000,
                kind: Some(UsageKind::Tts),
                provider: "deepseek".into(),
                model: "tts".into(),
                conversation: Some("c-heavy".into()),
                characters: Some(400),
                cost: Some(0.06),
                currency: "CNY".into(),
                source: Some(Caller::companion()),
                ..Default::default()
            },
        ];

        let summary = summarize_window(&records, "7d", Some(now - 60_000), |_| false);
        assert_eq!(summary.window, "7d");
        assert_eq!(summary.record_count, 3);
        assert_eq!(summary.totals.requests, 3);
        assert!((summary.totals.cost["CNY"] - 1.58).abs() < 1e-12);
        assert_eq!(summary.by_conversation.len(), 2);
        assert_eq!(summary.by_conversation[0].conversation_id, "c-heavy");
        assert!((summary.by_conversation[0].totals.cost["CNY"] - 1.56).abs() < 1e-12);
        assert_eq!(summary.by_conversation[1].conversation_id, "c-cheap");
        assert!(!summary.by_day.is_empty());
        assert_eq!(summary.by_source.len(), 1);
    }
}
