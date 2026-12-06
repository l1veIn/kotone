//! 网易云音乐插件在插件桥上的那一半（ADR 034、038、068）：播放器、网易云账号、登录、她的 `music.player` 和音乐页的 `music.*`。
//! 第 4 步 4a 以前是老插件表的 `Host`；现在宿主的事都经桥（[`Bridge`]）：
//!
//! - 音乐页用只给页面的 `music.*` 工具，她用 `music.player`（以前叫 `music`），一次调用就出声；
//! - 状态：页面（音乐页、小播放条、卡片，第 4 步 4b 起是这个插件的 MCP App）经 `music.state` 读整份，点了按钮用那一次工具结果里的
//!   新状态（照游戏语音、游戏库页面的先例：隔几秒读一次自己的页面工具）；核心的实时态（在不在放、哪首、进度、音量、登录）写进
//!   状态表（ADR 075，推送型 `state.patch`，清单 `[state]` 写着字段和单位）；
//! - 登录：网易云官网的登录页（宿主开的无痕小窗，`web_window.*`），或者插件自己出的二维码（`method = "qr"`）；登录凭据存进
//!   凭据库（`secret.*`，短名 `netease`，外壳接到搬上桥以前的条目 `music:netease`，升级后不用重新登录）；
//! - 她出声时（边生成边念的回答、应答、提醒）音乐压低到 25%，说完恢复（D7）：在放的时候每 150 毫秒问一次桥“伙伴在不在出声”；
//! - 登录过期了（以前登录过、网易云说要重新登录）发 `music.login_expired`，登好了发 `music.logged_in`（[`crate::login`]）；
//! - 玩家点了放、她处理玩家亲口的话时放的歌标“玩家开的”（ADR 062：在开始放的那一次工具调用的结果里声明，宿主照那一次调用的
//!   来历认），“停下”不停它；没标上的“停下”时停掉；暂停了、放完了经桥去掉；
//! - 插件被停下（玩家关了插件、Kotone 退出）：歌停掉。
//!
//! 网易云和播放器在 [`Netease`]、[`Deck`] 后面（[`real`] 是真的），测试换成假的：不连网易云、不出声。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use kotone_plugin::sdk::{BoxFuture, Bridge, Context, PluginServer, ToolError, ToolOutput};
use serde_json::{json, Map, Value};
use tokio::sync::mpsc;

use crate::log::log;
use crate::login::{
    expired_account, expired_event, logged_in_event, lost_login, needed_event, with_needed, Expiry,
    Needed,
};
use crate::*;

/// 扫码最多等多久。
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const LOGIN_POLL: Duration = Duration::from_millis(1500);
/// 网易云官网的登录页。
const LOGIN_URL: &str = "https://music.163.com/#/login";
/// 在放的时候多久看一次“伙伴在不在出声”。
const DUCK_POLL: Duration = Duration::from_millis(150);
/// 状态表里的进度多久写一次（别的字段变了马上写）。
const POSITION_EVERY: Duration = Duration::from_secs(5);

/// 插件自己的设置（`plugins.music.settings`；以前是 config.json 的 `music` 段）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MusicSettings {
    /// 音质：`standard` / `exhigh`（默认，非 VIP 的上限）/ `lossless`（要 VIP）。不认识的值按默认。
    pub quality: String,
    /// 音量 0–100。
    pub volume: u8,
}

/// 音质的取值：(值, 名字)。第一个是默认。
pub const QUALITIES: &[(&str, &str)] = &[
    ("exhigh", "极高"),
    ("standard", "标准"),
    ("lossless", "无损（要 VIP）"),
];

/// 默认音量。
pub const DEFAULT_VOLUME: u8 = 70;

impl Default for MusicSettings {
    fn default() -> Self {
        Self {
            quality: QUALITIES[0].0.into(),
            volume: DEFAULT_VOLUME,
        }
    }
}

impl MusicSettings {
    pub fn from_settings(settings: &Value) -> Self {
        // 一个字段读不懂不让别的也作废
        let mut out = Self::default();
        if let Some(q) = settings.get("quality").and_then(Value::as_str) {
            out.quality = q.to_string();
        }
        if let Some(v) = settings.get("volume").and_then(Value::as_f64) {
            out.volume = v.clamp(0.0, 100.0).round() as u8;
        }
        out
    }

    /// 认识的音质（不认识的按默认）。
    pub fn quality(&self) -> &str {
        QUALITIES
            .iter()
            .map(|(value, _)| *value)
            .find(|value| *value == self.quality)
            .unwrap_or(QUALITIES[0].0)
    }
}

fn quality_of(value: &str) -> Quality {
    match value {
        "standard" => Quality::Standard,
        "lossless" => Quality::Lossless,
        _ => Quality::Exhigh,
    }
}

fn quality_name(quality: Quality) -> &'static str {
    match quality {
        Quality::Standard => "standard",
        Quality::Lossless => "lossless",
        Quality::Exhigh => "exhigh",
    }
}

/// 这份登录状态里有没有登录凭据。
pub fn has_login(blob: &str) -> bool {
    blob.contains("MUSIC_U")
}

// ---------- 网易云和播放器（测试换成假的） ----------

/// 网易云：接口（[`MusicProvider`]）加上账号那几样。
#[async_trait]
pub trait Netease: MusicProvider {
    /// 存着登录凭据（登录过；凭据可能已经过期了）。
    fn logged_in(&self) -> bool;
    /// 网易云说登录过期了：忘掉缓存的账号，之后当没登录（凭据先留着）。
    fn expire(&self);
    /// 用官网登录页拿到的 Cookie 登录。
    async fn login_with_cookies(&self, cookies: &[(String, String)])
        -> Result<Account, MusicError>;
}

#[async_trait]
impl Netease for NeteaseProvider {
    fn logged_in(&self) -> bool {
        NeteaseProvider::logged_in(self)
    }
    fn expire(&self) {
        NeteaseProvider::expire(self)
    }
    async fn login_with_cookies(
        &self,
        cookies: &[(String, String)],
    ) -> Result<Account, MusicError> {
        NeteaseProvider::login_with_cookies(self, cookies).await
    }
}

/// 播放器（[`Player`]）。
#[async_trait]
pub trait Deck: Send + Sync {
    fn set_quality(&self, quality: Quality);
    fn set_volume(&self, volume: u8);
    fn mode(&self) -> PlayMode;
    fn set_mode(&self, mode: PlayMode);
    fn duck(&self, on: bool);
    async fn play(
        &self,
        tracks: Vec<Track>,
        index: usize,
        source: Option<String>,
    ) -> Result<PlayOutcome, MusicError>;
    async fn play_query(&self, query: &str) -> Result<PlayOutcome, MusicError>;
    async fn play_fm(&self, source: Option<String>) -> Result<PlayOutcome, MusicError>;
    fn pause(&self);
    fn resume(&self);
    fn toggle(&self);
    fn stop(&self);
    async fn next(&self) -> Result<PlayOutcome, MusicError>;
    async fn previous(&self) -> Result<PlayOutcome, MusicError>;
    fn seek(&self, ms: u64);
    async fn play_index(&self, index: usize) -> Result<PlayOutcome, MusicError>;
    async fn remove_at(&self, index: usize) -> Result<PlayOutcome, MusicError>;
    fn clear_queue(&self);
    async fn like(&self, like: bool) -> Result<(), MusicError>;
    fn state(&self) -> PlayerState;
    fn queue(&self) -> (Vec<Track>, usize);
}

#[async_trait]
impl Deck for Player {
    fn set_quality(&self, quality: Quality) {
        Player::set_quality(self, quality)
    }
    fn set_volume(&self, volume: u8) {
        Player::set_volume(self, volume)
    }
    fn mode(&self) -> PlayMode {
        Player::mode(self)
    }
    fn set_mode(&self, mode: PlayMode) {
        Player::set_mode(self, mode)
    }
    fn duck(&self, on: bool) {
        Player::duck(self, on)
    }
    async fn play(
        &self,
        tracks: Vec<Track>,
        index: usize,
        source: Option<String>,
    ) -> Result<PlayOutcome, MusicError> {
        Player::play(self, tracks, index, source).await
    }
    async fn play_query(&self, query: &str) -> Result<PlayOutcome, MusicError> {
        Player::play_query(self, query).await
    }
    async fn play_fm(&self, source: Option<String>) -> Result<PlayOutcome, MusicError> {
        Player::play_fm(self, source).await
    }
    fn pause(&self) {
        Player::pause(self)
    }
    fn resume(&self) {
        Player::resume(self)
    }
    fn toggle(&self) {
        Player::toggle(self)
    }
    fn stop(&self) {
        Player::stop(self)
    }
    async fn next(&self) -> Result<PlayOutcome, MusicError> {
        Player::next(self).await
    }
    async fn previous(&self) -> Result<PlayOutcome, MusicError> {
        Player::previous(self).await
    }
    fn seek(&self, ms: u64) {
        Player::seek(self, ms)
    }
    async fn play_index(&self, index: usize) -> Result<PlayOutcome, MusicError> {
        Player::play_index(self, index).await
    }
    async fn remove_at(&self, index: usize) -> Result<PlayOutcome, MusicError> {
        Player::remove_at(self, index).await
    }
    fn clear_queue(&self) {
        Player::clear_queue(self)
    }
    async fn like(&self, like: bool) -> Result<(), MusicError> {
        Player::like(self, like).await
    }
    fn state(&self) -> PlayerState {
        Player::state(self)
    }
    fn queue(&self) -> (Vec<Track>, usize) {
        Player::queue(self)
    }
}

/// 播放器的状态变了（在任意线程上调，要快）。
pub type OnState = Arc<dyn Fn(PlayerState) + Send + Sync>;
/// 建网易云和播放器：登录状态存在 `session` 里，播放器的状态变了调 `on_state`。
pub type Build =
    Arc<dyn Fn(Arc<dyn SessionStore>, OnState) -> (Arc<dyn Netease>, Arc<dyn Deck>) + Send + Sync>;

/// 真的网易云和真的播放器（系统默认扬声器）。
pub fn real() -> Build {
    Arc::new(|session, on_state| {
        let provider = Arc::new(NeteaseProvider::new(session));
        let player = Player::new(provider.clone() as Arc<dyn MusicProvider>, on_state);
        (
            provider as Arc<dyn Netease>,
            Arc::new(player) as Arc<dyn Deck>,
        )
    })
}

// ---------- 经桥的那几样：按先后发 ----------

/// 要经桥发出去的（在一个任务里按先后发：凭据、状态表、事件不乱序）。
enum Out {
    Secret(Option<String>),
    State(Value),
    Emit(&'static str, Value),
    Unmark,
}

fn outbox(bridge: Bridge) -> mpsc::UnboundedSender<Out> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Out>();
    tokio::spawn(async move {
        while let Some(out) = rx.recv().await {
            if bridge.is_closed() {
                break;
            }
            let result = match out {
                Out::Secret(value) => bridge
                    .secret_set(SECRET, value.as_deref())
                    .await
                    .map_err(|e| format!("登录状态没能存进凭据库：{e}")),
                Out::State(value) => bridge
                    .state_patch(value)
                    .await
                    .map_err(|e| format!("状态表没写进去：{e}")),
                Out::Emit(event, data) => bridge
                    .emit(event, data)
                    .await
                    .map(drop)
                    .map_err(|e| format!("{event} 没发出去：{e}")),
                Out::Unmark => bridge
                    .player_started_clear(PLAYING)
                    .await
                    .map_err(|e| format!("“玩家开的”标记没去掉：{e}")),
            };
            if let Err(why) = result {
                log(&format!("music: {why}"));
            }
        }
    });
    tx
}

/// 登录凭据存在 Windows 凭据库（经桥，短名 `netease`）。内容是 `{"cookies":{"MUSIC_U":…,"__csrf":…},"deviceId":…}`，是登录凭据：
/// 不进日志、不进 config.json。从没登录过的玩家不往凭据库里写（只在内存里留一个设备号）。
struct BridgeSession {
    memory: Mutex<Option<String>>,
    /// 凭据库里存着一份。
    stored: AtomicBool,
    out: mpsc::UnboundedSender<Out>,
}

impl SessionStore for BridgeSession {
    fn load(&self) -> Option<String> {
        self.memory.lock().unwrap().clone()
    }

    fn save(&self, blob: &str) {
        let same = self.memory.lock().unwrap().as_deref() == Some(blob);
        *self.memory.lock().unwrap() = Some(blob.to_string());
        let stored = self.stored.load(Ordering::SeqCst);
        if (!has_login(blob) && !stored) || (same && stored) {
            return;
        }
        self.stored.store(true, Ordering::SeqCst);
        let _ = self.out.send(Out::Secret(Some(blob.to_string())));
    }

    fn clear(&self) {
        *self.memory.lock().unwrap() = None;
        self.stored.store(false, Ordering::SeqCst);
        let _ = self.out.send(Out::Secret(None));
    }
}

// ---------- 插件 ----------

#[derive(Clone, Default)]
struct Login {
    /// `idle` / `waiting` / `scanned` / `needed` / `expired` / `failed`
    stage: &'static str,
    qr_svg: Option<String>,
    message: Option<String>,
}

pub struct Music {
    bridge: Bridge,
    out: mpsc::UnboundedSender<Out>,
    netease: Arc<dyn Netease>,
    deck: Arc<dyn Deck>,
    account: Mutex<Option<Account>>,
    /// 启动时查过一次账号了吗（没查完时不急着说“没登录”）。
    checked: Mutex<bool>,
    login: Mutex<Login>,
    login_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// 这一次登录过期（还没重新登好）的编号。
    expiry: Expiry,
    /// 没登录时她要放歌的“要登录”（`music.login_needed` 的防抖）。
    needed: Needed,
    /// 这一次启动里已经发过这次过期的 `music.login_expired` 了。
    announced: AtomicBool,
    /// 上次用到播放器上的设置（设置变了才改播放器）。
    applied: Mutex<MusicSettings>,
    /// 声明过“玩家开的”（宿主认没认插件不知道；去掉时才经桥说一声，宿主那边没有的去掉了也不要紧）。
    marked: AtomicBool,
    /// 上次写进状态表的（不算进度）、进度、什么时候写的。
    written: Mutex<Option<(Value, u64, Instant)>>,
}

async fn read_settings(bridge: &Bridge) -> MusicSettings {
    match bridge.settings().await {
        Ok(values) => MusicSettings::from_settings(&Value::Object(values.values)),
        Err(e) => {
            log(&format!("music: 读不到设置，照默认：{e}"));
            MusicSettings::default()
        }
    }
}

impl Music {
    /// 插件连上宿主以后建一次（第一次调工具或者 `on_start`，哪个先到哪个建）：读登录凭据和设置、建播放器、查一次账号（不阻塞）、
    /// 开始“她出声时压低”和“插件停了就停歌”的检查。
    pub async fn start(bridge: Bridge, build: Build) -> Arc<Self> {
        crate::log::install(&bridge);
        let secret = match bridge.secret_get(SECRET).await {
            Ok(secret) => secret,
            Err(e) => {
                log(&format!("music: 读不到凭据库里的登录状态：{e}"));
                None
            }
        };
        let logged_in_before = secret.as_deref().is_some_and(has_login);
        let out = outbox(bridge.clone());
        let session = Arc::new(BridgeSession {
            stored: AtomicBool::new(secret.is_some()),
            memory: Mutex::new(secret),
            out: out.clone(),
        });
        let config = read_settings(&bridge).await;
        let data = bridge.dirs().map(|d| PathBuf::from(d.data));
        let music = Arc::new_cyclic(|weak: &Weak<Music>| {
            let weak = weak.clone();
            let on_state: OnState = Arc::new(move |player| {
                if let Some(music) = weak.upgrade() {
                    music.player_changed(player);
                }
            });
            let (netease, deck) = build(session as Arc<dyn SessionStore>, on_state);
            deck.set_quality(quality_of(config.quality()));
            deck.set_volume(config.volume.min(100));
            Music {
                bridge: bridge.clone(),
                out,
                netease,
                deck,
                account: Mutex::new(None),
                checked: Mutex::new(false),
                login: Mutex::new(Login {
                    stage: "idle",
                    ..Login::default()
                }),
                login_task: Mutex::new(None),
                expiry: Expiry::load(data),
                needed: Needed::default(),
                announced: AtomicBool::new(false),
                applied: Mutex::new(config),
                marked: AtomicBool::new(false),
                written: Mutex::new(None),
            }
        });
        // 登录过才联网查账号（没用过放歌的玩家，启动时不连网易云）。插件关着时它根本不起。
        let first = music.clone();
        tokio::spawn(async move {
            if logged_in_before {
                first.refresh_account().await;
            } else {
                *first.checked.lock().unwrap() = true;
                first.write_state(None);
            }
        });
        let watching = music.clone();
        tokio::spawn(async move { watching.watch().await });
        music
    }

    async fn refresh_account(&self) {
        let stored = self.netease.logged_in();
        let result = self.netease.account().await;
        if expired_account(stored, &result) {
            self.login_expired();
        }
        match result {
            Ok(account) => {
                if account.is_some() {
                    // 存着的凭据能用：以前记着的那一次过期（例如在别处登好了）不再算
                    if let Some(at) = self.expiry.logged_in() {
                        log(&format!("music: 登录又能用了（过期编号 {at} 不再提醒）"));
                    }
                }
                *self.account.lock().unwrap() = account;
            }
            Err(error) => log(&format!("music: 查账号失败：{error}")),
        }
        *self.checked.lock().unwrap() = true;
        self.write_state(None);
    }

    /// 登录过期了（以前登录过、网易云说要重新登录）：当没登录，发 `music.login_expired`（这一次启动里同一次过期只发一次；
    /// 自带的“登录过期提醒”照它放卡片，同一次过期只有一张）。
    fn login_expired(&self) {
        let fresh = self.expiry.pending().is_none();
        if fresh {
            log("music: 网易云的登录过期了");
        }
        *self.account.lock().unwrap() = None;
        self.netease.expire();
        let at = self.expiry.expired();
        if fresh || !self.announced.swap(true, Ordering::SeqCst) {
            self.announced.store(true, Ordering::SeqCst);
            let _ = self
                .out
                .send(Out::Emit(EVENT_LOGIN_EXPIRED, expired_event(at)));
        }
        self.write_state(None);
    }

    /// 登好了：记下账号，以前那一次过期、“要登录”那一回不再管；发 `music.logged_in`（带它们的编号，“登录过期”“要登录”卡片
    /// 原地变成“已登录”）。
    fn logged_in(&self, account: Account) {
        let expired_at = self.expiry.logged_in();
        let needed_at = self.needed.logged_in();
        self.announced.store(false, Ordering::SeqCst);
        let _ = self.out.send(Out::Emit(
            EVENT_LOGGED_IN,
            with_needed(logged_in_event(&account, expired_at), needed_at),
        ));
        *self.account.lock().unwrap() = Some(account);
    }

    /// 网易云接口出的错 → 给人看的一句；是因为登录过期了，就照 [`Music::login_expired`] 处理。
    fn failed(&self, error: MusicError) -> String {
        if lost_login(self.netease.logged_in(), &error) {
            self.login_expired();
        }
        error.to_string()
    }

    /// 在放的时候每 150 毫秒问一次“伙伴在不在出声”，变了才通知播放器（D7；没在放、也没压着时不问）。插件被停下了（连接断了：
    /// 玩家关了插件、Kotone 退出）就把歌停掉、不再看。
    async fn watch(self: Arc<Self>) {
        let mut ducked = false;
        loop {
            tokio::time::sleep(DUCK_POLL).await;
            if self.bridge.is_closed() {
                if self.deck.state().track.is_some() {
                    log("music: 插件停了，歌停掉");
                }
                self.deck.stop();
                if let Some(task) = self.login_task.lock().unwrap().take() {
                    task.abort();
                }
                break;
            }
            if !sounding(self.deck.state().status) && !ducked {
                continue;
            }
            // 问不到（桥断了）当她没出声：不压低
            let audible: bool = self.bridge.companion_audible().await.unwrap_or_default();
            if audible != ducked {
                ducked = audible;
                self.deck.duck(audible);
            }
        }
    }

    // ---------- 状态 ----------

    fn state_with(&self, player: Option<PlayerState>) -> Value {
        let player = player.unwrap_or_else(|| self.deck.state());
        let login = self.login.lock().unwrap().clone();
        json!({
            "provider": "netease",
            "account": *self.account.lock().unwrap(),
            "login": {"stage": login.stage, "qrSvg": login.qr_svg, "message": login.message},
            "player": serde_json::to_value(&player).unwrap_or(Value::Null),
            "quality": self.applied.lock().unwrap().quality(),
        })
    }

    pub fn state(&self) -> Value {
        self.state_with(None)
    }

    /// 正在出声（在放、在加载下一首）。
    pub fn sounding(&self) -> bool {
        sounding(self.deck.state().status)
    }

    /// 状态表里的核心实时态（清单 `[state]`）：没有的字段写 null（合并时去掉）。
    fn live(&self, player: &PlayerState) -> Value {
        json!({
            "status": player.status,
            "playing": sounding(player.status),
            "track": player.track.as_ref().map(Track::title),
            "source": player.source,
            "mode": player.mode,
            "durationSec": player.duration_ms / 1000,
            "durationMs": player.duration_ms,
            "volume": player.volume,
            "loggedIn": self.account.lock().unwrap().is_some(),
            "loginExpired": self.expiry.pending().is_some(),
        })
    }

    /// 写状态表：别的字段变了马上写；只有进度变了的，隔 [`POSITION_EVERY`] 写一次。
    fn write_state(&self, player: Option<PlayerState>) {
        self.write_state_inner(player, false);
    }

    fn write_state_inner(&self, player: Option<PlayerState>, force: bool) {
        let player = player.unwrap_or_else(|| self.deck.state());
        let live = self.live(&player);
        let position = player.position_ms / 1000;
        let mut written = self.written.lock().unwrap();
        let due = force
            || match written.as_ref() {
                None => true,
                Some((last, at_position, at)) => {
                    *last != live || (*at_position != position && at.elapsed() >= POSITION_EVERY)
                }
            };
        if !due {
            return;
        }
        let mut patch = live.clone();
        patch["positionSec"] = json!(position);
        patch["positionMs"] = json!(player.position_ms);
        *written = Some((live, position, Instant::now()));
        let _ = self.out.send(Out::State(patch));
    }

    /// 播放器的状态变了：不出声了（放完、出错、暂停、停了）去掉“玩家开的”标记（ADR 062 第 2 期；切歌时是“加载中”，不算），
    /// 写状态表。
    fn player_changed(&self, player: PlayerState) {
        if !sounding(player.status) && self.marked.swap(false, Ordering::SeqCst) {
            let _ = self.out.send(Out::Unmark);
        }
        self.write_state(Some(player));
    }

    /// 去掉“音乐在放”的标记（ADR 062 第 2 期：暂停了、停了）。标上不在这里：在这一次工具调用的结果里声明（[`Music::call`]
    /// 返回 true，`Context::player_started`），宿主照这一次调用的来历认。
    async fn unmark(&self) {
        if !self.marked.swap(false, Ordering::SeqCst) {
            return;
        }
        if let Err(e) = self.bridge.player_started_clear(PLAYING).await {
            log(&format!("music: “玩家开的”标记没去掉：{e}"));
        }
    }

    // ---------- 登录：网易云官网的登录页（ADR 034 实现情况）或者插件自己出的二维码 ----------
    //
    // 第三方扫码（`type: 3`）在玩家手机上提示“检测到当前设备环境异常”（2026-11-23 真机，带 chainId 也一样；
    // api-enhanced #1 / #6、YesPlayMusic #2493）。官网的扫码可以：宿主弹一个小窗口打开 music.163.com 的登录页，
    // 玩家用网易云音乐 App 扫官网的二维码，Kotone 从这个窗口的 Cookie 里拿 MUSIC_U（SPlayer 也这么做）。
    // 窗口是无痕的：网页数据关窗口就没了，登录凭据只在 Kotone 自己这边（凭据库）。插件自己出二维码（`method = "qr"`）留着给
    // 4b 的扫码登录页试（手机上可能被风控）。

    fn is_logged_in(&self) -> bool {
        self.account.lock().unwrap().is_some()
    }

    /// 开始登录（已经在等就只是把窗口调到前面）。`qr`：插件自己出二维码。登好了关窗口、存凭据、发事件。
    pub async fn login_start(self: &Arc<Self>, qr: bool) -> Result<Value, String> {
        if self.is_logged_in() {
            return Ok(self.state());
        }
        if qr {
            return self.login_qr().await;
        }
        self.bridge
            .web_window_open(LOGIN_URL, "登录网易云音乐")
            .await
            .map_err(|e| e.to_string())?;
        let waiting = self.login.lock().unwrap().stage == "waiting";
        if waiting {
            return Ok(self.state());
        }
        self.set_login(
            "waiting",
            Some("在弹出的网易云音乐窗口里，用网易云音乐 App 扫码登录".into()),
            None,
        );
        log("music: 打开网易云官网登录窗口");
        let music = self.clone();
        let task = tokio::spawn(async move { music.wait_for_window_login().await });
        if let Some(old) = self.login_task.lock().unwrap().replace(task) {
            old.abort();
        }
        Ok(self.state())
    }

    async fn wait_for_window_login(&self) {
        let started = Instant::now();
        let mut seen = String::new();
        loop {
            tokio::time::sleep(LOGIN_POLL).await;
            if !self.bridge.web_window_is_open().await.unwrap_or(false) {
                // 玩家把窗口关了：不登了
                log(&format!(
                    "music: 登录窗口关了（{} 秒后），不登了",
                    started.elapsed().as_secs()
                ));
                self.set_login("idle", None, None);
                break;
            }
            if started.elapsed() > LOGIN_TIMEOUT {
                log("music: 登录窗口开了 5 分钟没登上，关掉");
                let _ = self.bridge.web_window_close().await;
                self.set_login("expired", Some("等太久了，再点一次登录".into()), None);
                break;
            }
            // 诊断：读到的 Cookie 名字变了才记一次（只记名字，不记值：MUSIC_U 是登录凭据）
            let cookies = match self
                .bridge
                .web_window_cookies("https://music.163.com/")
                .await
            {
                Ok(cookies) => cookies,
                Err(error) => {
                    let error = error.to_string();
                    if seen != error {
                        log(&format!("music: 登录窗口 {error}"));
                        seen = error;
                    }
                    continue;
                }
            };
            let mut names: Vec<&str> = cookies.iter().map(|(name, _)| name.as_str()).collect();
            names.sort_unstable();
            let names = names.join(",");
            if seen != names {
                log(&format!("music: 登录窗口里的 Cookie：{names}"));
                seen = names;
            }
            if !cookies
                .iter()
                .any(|(name, value)| name == "MUSIC_U" && !value.is_empty())
            {
                continue;
            }
            match self.netease.login_with_cookies(&cookies).await {
                Ok(account) => {
                    log("music: 网易云登录好了");
                    self.logged_in(account);
                    let _ = self.bridge.web_window_close().await;
                    self.set_login("idle", None, None);
                }
                Err(error) => {
                    log(&format!("music: 拿到了登录凭据但登录没成功：{error}"));
                    let _ = self.bridge.web_window_close().await;
                    self.set_login("failed", Some(error.to_string()), None);
                }
            }
            break;
        }
    }

    /// 插件自己出二维码（`method = "qr"`）：二维码在 `music.state` 的 `login.qrSvg` 里，轮询扫码结果。
    async fn login_qr(self: &Arc<Self>) -> Result<Value, String> {
        let qr = self
            .netease
            .login_qr_start()
            .await
            .map_err(|e| self.failed(e))?;
        self.set_login(
            "waiting",
            Some("用网易云音乐 App 扫这个二维码".into()),
            Some(qr.svg),
        );
        log("music: 出了一个登录二维码");
        let music = self.clone();
        let key = qr.key;
        let task = tokio::spawn(async move { music.wait_for_qr_login(&key).await });
        if let Some(old) = self.login_task.lock().unwrap().replace(task) {
            old.abort();
        }
        Ok(self.state())
    }

    async fn wait_for_qr_login(&self, key: &str) {
        let started = Instant::now();
        loop {
            tokio::time::sleep(LOGIN_POLL).await;
            if started.elapsed() > LOGIN_TIMEOUT {
                self.set_login("expired", Some("等太久了，再点一次登录".into()), None);
                break;
            }
            match self.netease.login_qr_poll(key).await {
                Ok(QrPoll::Waiting) => {}
                Ok(QrPoll::Scanned) => {
                    let qr = self.login.lock().unwrap().qr_svg.clone();
                    self.set_login("scanned", Some("扫好了，在手机上点确认".into()), qr);
                }
                Ok(QrPoll::Expired) => {
                    self.set_login("expired", Some("二维码过期了，再点一次登录".into()), None);
                    break;
                }
                Ok(QrPoll::Ok(account)) => {
                    log("music: 网易云扫码登录好了");
                    self.logged_in(account);
                    self.set_login("idle", None, None);
                    break;
                }
                Ok(QrPoll::Failed(message)) => {
                    log(&format!("music: 扫码登录没成功：{message}"));
                    self.set_login("failed", Some(message), None);
                    break;
                }
                Err(error) => {
                    log(&format!("music: 问扫码结果失败：{error}"));
                }
            }
        }
    }

    fn set_login(&self, stage: &'static str, message: Option<String>, qr_svg: Option<String>) {
        {
            let mut login = self.login.lock().unwrap();
            login.stage = stage;
            login.message = message;
            login.qr_svg = qr_svg;
        }
        self.write_state(None);
    }

    pub async fn login_cancel(&self) -> Value {
        log("music: 取消登录");
        if let Some(task) = self.login_task.lock().unwrap().take() {
            task.abort();
        }
        let _ = self.bridge.web_window_close().await;
        self.set_login("idle", None, None);
        self.state()
    }

    /// 退出登录：Kotone 这边忘掉（登录窗口是无痕的，网页那边本来就没留东西；下次登录要重新扫码）。
    pub async fn logout(&self) -> Result<Value, String> {
        self.deck.stop();
        self.netease.logout().await.map_err(|e| e.to_string())?;
        *self.account.lock().unwrap() = None;
        let _ = self.bridge.web_window_close().await;
        log("music: 退出登录");
        self.write_state(None);
        Ok(self.state())
    }

    /// 要登录才能放（D5）。`open_window`：玩家在音乐页点的（打开官网登录窗口）；她的工具不弹窗口
    /// （通话里玩家多半在游戏里，弹窗会抢游戏的前台），只把状态设成“要登录”，音乐页上出登录按钮；聊天里的卡片（以前的登录横条，
    /// ADR 066）走自带的自动化：登录过期的发 `music.login_expired`（“登录过期提醒”），没登录的发 `music.login_needed`
    /// （“要登录提醒”，[`Needed`] 防抖）。
    async fn need_login(self: &Arc<Self>, open_window: bool) -> Option<Value> {
        if !*self.checked.lock().unwrap() {
            self.refresh_account().await;
        }
        if self.is_logged_in() {
            return None;
        }
        if open_window {
            if let Err(error) = self.login_start(false).await {
                return Some(json!({"status": "need_login", "error": error}));
            }
            return Some(json!({"status": "need_login",
                "note": "要先登录网易云：已经打开网易云音乐的登录窗口，用网易云音乐 App 扫码"}));
        }
        if !matches!(self.login.lock().unwrap().stage, "waiting" | "scanned") {
            self.set_login("needed", None, None);
        }
        if let Some(at) = self.expiry.pending() {
            // 过期了：这一次启动里还没发过的补发一次（“登录过期提醒”那张卡片；发过的不再发）
            if !self.announced.swap(true, Ordering::SeqCst) {
                let _ = self
                    .out
                    .send(Out::Emit(EVENT_LOGIN_EXPIRED, expired_event(at)));
            }
            return Some(json!({
                "status": "need_login",
                "note": "玩家的网易云登录过期了（以前登录过）：请玩家点聊天里“登录过期”卡片上的“登录网易云音乐”（或者在网易云音乐插件页面点），在弹出的网易云页面里用网易云音乐 App 扫码。登好了再放",
            }));
        }
        // 没登录（不是过期）：发“要登录”（聊天里那张带登录按钮的卡片；10 分钟以内再要还是那一张，不再发）
        if let Some(at) = self.needed.due_now() {
            let _ = self
                .out
                .send(Out::Emit(EVENT_LOGIN_NEEDED, needed_event(at)));
        }
        Some(json!({
            "status": "need_login",
            "note": "玩家还没登录网易云（只要登一次）：请玩家点聊天里“要登录”卡片上的“登录网易云音乐”（或者在 Kotone 的网易云音乐插件页面点），在弹出的网易云页面里用网易云音乐 App 扫码。登好了再放",
        }))
    }

    // ---------- 浏览 ----------

    pub async fn search(&self, query: &str, offset: u32) -> Result<Value, String> {
        let (tracks, has_more) = self
            .netease
            .search(query, offset, 30)
            .await
            .map_err(|e| self.failed(e))?;
        Ok(json!({"tracks": tracks, "hasMore": has_more}))
    }

    pub async fn home(&self) -> Result<Value, String> {
        let daily = self.netease.daily().await.map_err(|e| self.failed(e))?;
        let playlists = self.netease.playlists().await.map_err(|e| self.failed(e))?;
        Ok(json!({"daily": daily, "playlists": playlists}))
    }

    pub async fn playlist(&self, id: &str) -> Result<Value, String> {
        let (playlist, tracks) = self
            .netease
            .playlist(id)
            .await
            .map_err(|e| self.failed(e))?;
        Ok(json!({"playlist": playlist, "tracks": tracks}))
    }

    pub fn queue(&self) -> Value {
        let (tracks, index) = self.deck.queue();
        json!({"tracks": tracks, "index": index})
    }

    // ---------- 放 ----------

    async fn play_request(&self, request: PlayRequest) -> Result<PlayOutcome, String> {
        if let Some(tracks) = request.tracks {
            return self
                .deck
                .play(tracks, request.index, None)
                .await
                .map_err(|e| self.failed(e));
        }
        if let Some(query) = request.query.filter(|q| !q.trim().is_empty()) {
            return self
                .deck
                .play_query(query.trim())
                .await
                .map_err(|e| self.failed(e));
        }
        let netease = &self.netease;
        let (tracks, source) = match request.from.as_deref() {
            Some("daily") => (
                netease.daily().await.map_err(|e| self.failed(e))?,
                "每日推荐".to_string(),
            ),
            Some("liked") => (
                netease.liked().await.map_err(|e| self.failed(e))?,
                "我喜欢的音乐".to_string(),
            ),
            // 私人 FM：放完这一批播放器自己要下一批
            Some("fm") => {
                return self
                    .deck
                    .play_fm(Some("私人 FM".to_string()))
                    .await
                    .map_err(|e| self.failed(e))
            }
            Some("playlist") => {
                let id = match (request.playlist_id, request.playlist_name) {
                    (Some(id), _) => id,
                    (None, Some(name)) => self.find_playlist(&name).await?,
                    (None, None) => return Err("放歌单要说是哪个歌单".into()),
                };
                let (playlist, tracks) = netease.playlist(&id).await.map_err(|e| self.failed(e))?;
                (tracks, playlist.name)
            }
            Some(other) => return Err(format!("不认识的 from：{other}")),
            None => {
                return Err(
                    "要放什么：搜歌（query）、每日推荐、我喜欢的、私人 FM 或某个歌单".into(),
                )
            }
        };
        if tracks.is_empty() {
            return Err(format!("{source}里没有歌"));
        }
        // 音乐页点了列表里的某一首：从那首开始放这一列
        let index = request.index.min(tracks.len() - 1);
        self.deck
            .play(tracks, index, Some(source))
            .await
            .map_err(|e| self.failed(e))
    }

    /// 按名字找歌单（玩家自己的和收藏的）：完全一样的优先，再找包含的。
    async fn find_playlist(&self, name: &str) -> Result<String, String> {
        let lists = self.netease.playlists().await.map_err(|e| self.failed(e))?;
        let want = name.trim().trim_matches(['《', '》', '“', '”', '"']);
        lists
            .iter()
            .find(|p| p.name == want)
            .or_else(|| {
                lists
                    .iter()
                    .find(|p| p.name.contains(want) || want.contains(&p.name))
            })
            .map(|p| p.id.clone())
            .ok_or_else(|| {
                let names: Vec<&str> = lists.iter().take(12).map(|p| p.name.as_str()).collect();
                format!("没找到叫“{want}”的歌单；玩家的歌单有：{}", names.join("、"))
            })
    }

    /// 音乐页的“放”：要登录（D5）；玩家就在音乐页上，没登录就直接打开官网登录窗口。
    pub async fn play(self: &Arc<Self>, request: PlayRequest) -> Result<Value, String> {
        if let Some(login) = self.need_login(true).await {
            return Err(login["note"]
                .as_str()
                .or(login["error"].as_str())
                .unwrap_or("要先登录网易云")
                .to_string());
        }
        let outcome = self.play_request(request).await?;
        if outcome.started.is_none() {
            return Err(nothing_playable(&outcome));
        }
        Ok(self.state())
    }

    /// 播放条和她的控制：`pause` / `resume` / `toggle` / `next` / `previous` / `stop` / `seek` / `volume` / `like` / `mode` / `queue_play` / `queue_remove` / `queue_clear`。
    pub async fn control(&self, action: &str, value: Option<&Value>) -> Result<Value, String> {
        let number = value.and_then(Value::as_f64).unwrap_or(0.0).max(0.0);
        let mut force_state = false;
        match action {
            "pause" => self.deck.pause(),
            "resume" => self.deck.resume(),
            "toggle" => self.deck.toggle(),
            "stop" => self.deck.stop(),
            "next" => {
                self.deck.next().await.map_err(|e| self.failed(e))?;
            }
            "previous" => {
                self.deck.previous().await.map_err(|e| self.failed(e))?;
            }
            "seek" => {
                self.deck.seek(number.round() as u64);
                force_state = true;
            }
            "mode" => {
                let raw = value
                    .and_then(Value::as_str)
                    .ok_or("mode 要传 loop / single / shuffle / order")?;
                let mode =
                    PlayMode::parse(raw).ok_or_else(|| format!("不认识的播放模式：{raw}"))?;
                self.deck.set_mode(mode);
            }
            "queue_play" => {
                let index = number.round() as usize;
                let outcome = self
                    .deck
                    .play_index(index)
                    .await
                    .map_err(|e| self.failed(e))?;
                if outcome.started.is_none() && !outcome.skipped.is_empty() {
                    return Err(nothing_playable(&outcome));
                }
            }
            "queue_remove" => {
                let index = number.round() as usize;
                self.deck
                    .remove_at(index)
                    .await
                    .map_err(|e| self.failed(e))?;
            }
            "queue_clear" => self.deck.clear_queue(),
            "volume" => {
                let volume = number.min(100.0) as u8;
                self.deck.set_volume(volume);
                self.applied.lock().unwrap().volume = volume;
                self.save_setting("volume", json!(volume)).await;
            }
            "like" => {
                if self.deck.state().track.is_none() {
                    return Err("现在没在放歌".into());
                }
                let like = value.and_then(Value::as_bool).unwrap_or(true);
                self.deck.like(like).await.map_err(|e| self.failed(e))?;
            }
            other => return Err(format!("不认识的操作：{other}")),
        }
        self.write_state_inner(None, force_state);
        Ok(self.state())
    }

    /// 播放模式工具 `music.mode`：传 `mode` 则切换，不传则查询当前模式，返回 `{ mode, label }`。
    pub fn mode_tool(&self, arguments: &Value) -> Result<Value, String> {
        if let Some(raw) = str_arg(arguments, "mode") {
            let mode = PlayMode::parse(raw).ok_or_else(|| format!("不认识的播放模式：{raw}"))?;
            self.deck.set_mode(mode);
            self.write_state(None);
        }
        let current = self.deck.mode();
        Ok(json!({
            "mode": current.as_str(),
            "label": current.label(),
        }))
    }

    /// 进度跳转工具 `music.seek`：支持 `positionMs` 或 `positionSeconds`（自动钳位到 `[0, durationMs]`），返回跳转后的状态。
    pub fn seek_tool(&self, arguments: &Value) -> Result<Value, String> {
        let state = self.deck.state();
        if state.track.is_none() {
            return Err("现在没在放歌".into());
        }
        let target_ms = if let Some(ms) = arguments.get("positionMs").and_then(Value::as_f64) {
            if !ms.is_finite() || ms < 0.0 {
                return Err("positionMs 不能为负数".into());
            }
            ms.round() as u64
        } else if let Some(sec) = arguments.get("positionSeconds").and_then(Value::as_f64) {
            if !sec.is_finite() || sec < 0.0 {
                return Err("positionSeconds 不能为负数".into());
            }
            (sec * 1000.0).round() as u64
        } else {
            return Err("请提供 positionMs 或 positionSeconds".into());
        };
        let clamped = if state.duration_ms > 0 {
            target_ms.min(state.duration_ms)
        } else {
            target_ms
        };
        self.deck.seek(clamped);
        self.write_state_inner(None, true);
        Ok(self.now_json())
    }

    /// 歌词工具 `music.lyrics`：可选 `id`（默认当前正在播放的歌曲），返回结构化同步歌词与纯文本。
    pub async fn lyrics_tool(&self, arguments: &Value) -> Result<Value, String> {
        let state = self.deck.state();
        let (song_id, title, artist) = if let Some(id) = str_arg(arguments, "id") {
            let matched = state
                .track
                .as_ref()
                .filter(|t| t.id == id)
                .cloned()
                .or_else(|| self.deck.queue().0.into_iter().find(|t| t.id == id));
            let title = matched.as_ref().map(|t| t.name.clone()).unwrap_or_default();
            let artist = matched
                .as_ref()
                .map(|t| t.artists.join(" / "))
                .unwrap_or_default();
            (id.to_string(), title, artist)
        } else if let Some(track) = state.track {
            (track.id, track.name, track.artists.join(" / "))
        } else {
            return Err("现在没在放歌".into());
        };
        let lyrics = self
            .netease
            .lyrics(&song_id)
            .await
            .map_err(|e| self.failed(e))?;
        Ok(json!({
            "songId": song_id,
            "title": title,
            "artist": artist,
            "synced": lyrics.synced,
            "instrumental": lyrics.instrumental,
            "lines": lyrics.lines,
            "plain": lyrics.plain,
        }))
    }

    /// 页面、她改的音量、音质存进插件设置（`kotone/settings.update`，只在工具调用里；存不进去只记日志，这一次照样生效）。
    async fn save_setting(&self, field: &str, value: Value) {
        let mut values = Map::new();
        values.insert(field.to_string(), value);
        if let Err(e) = self.bridge.settings_update(values).await {
            log(&format!("music: {field} 没存进设置：{e}"));
        }
    }

    pub async fn set_quality(&self, quality: &str) -> Result<Value, String> {
        let quality = quality_of(quality);
        self.applied.lock().unwrap().quality = quality_name(quality).to_string();
        self.deck.set_quality(quality);
        self.save_setting("quality", json!(quality_name(quality)))
            .await;
        self.write_state(None);
        Ok(self.state())
    }

    /// 玩家在插件页、她用 `config.set` 改了设置：音质、音量跟着变（插件开关不经这里：关了插件宿主就停下它）。
    pub async fn settings_changed(&self) {
        let new = read_settings(&self.bridge).await;
        {
            let mut applied = self.applied.lock().unwrap();
            if applied.quality() != new.quality() {
                self.deck.set_quality(quality_of(new.quality()));
            }
            if applied.volume != new.volume {
                self.deck.set_volume(new.volume.min(100));
            }
            *applied = new;
        }
        self.write_state(None);
    }

    /// 玩家按了“停下”（ADR 062）：标着“玩家开的”的音乐宿主不会通知到这里；到这里的（自动化、外部 Agent 放的，或者没标上的）
    /// 停掉。
    pub fn stop_requested(&self, reason: &str) {
        if self.deck.state().track.is_some() && self.deck.state().status != Status::Idle {
            log(&format!("music: 停下（{reason}）"));
            self.deck.stop();
        }
    }

    // ---------- 她的 `music.player` ----------

    fn now_json(&self) -> Value {
        let state = self.deck.state();
        json!({
            "status": state.status,
            "playing": state.track.as_ref().map(Track::title),
            "source": state.source,
            "mode": state.mode,
            "modeLabel": state.mode.label(),
            "position": format!("{} / {}", clock(state.position_ms), clock(state.duration_ms)),
            "positionMs": state.position_ms,
            "durationMs": state.duration_ms,
            "volume": state.volume,
            "liked": state.liked,
            "queue": format!("第 {} 首，共 {} 首", state.index + 1, state.queue_len),
        })
    }

    /// 主会话的 `music.player`（ADR 034 第一节；以前叫 `music`）。
    pub async fn tool(self: &Arc<Self>, arguments: &Value) -> Result<Value, String> {
        let action = str_arg(arguments, "action").unwrap_or("now");
        match action {
            "play" => {
                if let Some(login) = self.need_login(false).await {
                    return Ok(login);
                }
                let request = PlayRequest {
                    tracks: None,
                    index: 0,
                    from: str_arg(arguments, "from").map(str::to_string),
                    playlist_id: None,
                    playlist_name: str_arg(arguments, "playlist").map(str::to_string),
                    query: str_arg(arguments, "query").map(str::to_string),
                };
                let outcome = self.play_request(request).await?;
                if outcome.started.is_none() {
                    return Err(nothing_playable(&outcome));
                }
                let mut out = outcome_json(&outcome);
                out["status"] = json!("playing");
                out["source"] = json!(self.deck.state().source);
                Ok(out)
            }
            "now" => Ok(self.now_json()),
            "volume" => {
                let Some(value) = arguments.get("value") else {
                    return Err("volume 要带 value（0–100）".into());
                };
                self.control("volume", Some(value)).await?;
                Ok(self.now_json())
            }
            "like" => {
                if let Some(login) = self.need_login(false).await {
                    return Ok(login);
                }
                self.control("like", Some(&json!(true))).await?;
                Ok(self.now_json())
            }
            "pause" | "resume" | "next" | "previous" | "stop" => {
                if self.deck.state().track.is_none() && action != "stop" {
                    return Err("现在没在放歌".into());
                }
                self.control(action, None).await?;
                Ok(self.now_json())
            }
            other => Err(format!("action 不认识：{other}")),
        }
    }

    /// 调一个工具（清单里的全名），调完照 [`playback_change`] 改“玩家开的”标记：返回（结果，这一次开始了在放的音乐）——后者
    /// 为 true 时调用方在这一次的结果里声明 [`PLAYING`]（`Context::player_started`，宿主照这一次调用的来历认：玩家刚在页面上
    /// 点的、她处理玩家亲口的话的那一轮里放的标得上，自动化、外部 Agent 放的标不上）；暂停、停了的去掉标记。
    pub async fn call(
        self: &Arc<Self>,
        tool: &str,
        arguments: &Value,
    ) -> Result<(Value, bool), String> {
        let text = |key: &str| arguments.get(key).and_then(Value::as_str).unwrap_or("");
        let value = match tool {
            TOOL_PLAYER => self.tool(arguments).await?,
            TOOL_MODE => self.mode_tool(arguments)?,
            TOOL_SEEK => self.seek_tool(arguments)?,
            TOOL_LYRICS => self.lyrics_tool(arguments).await?,
            TOOL_STATE => self.state(),
            TOOL_LOGIN_START => self.login_start(text("method") == "qr").await?,
            TOOL_LOGIN_CANCEL => self.login_cancel().await,
            TOOL_LOGOUT => self.logout().await?,
            TOOL_SEARCH => {
                let offset = arguments.get("offset").and_then(Value::as_u64).unwrap_or(0);
                self.search(text("query"), offset as u32).await?
            }
            TOOL_HOME => self.home().await?,
            TOOL_PLAYLIST => self.playlist(text("id")).await?,
            TOOL_PLAY => {
                let request: PlayRequest = serde_json::from_value(arguments.clone())
                    .map_err(|e| format!("参数不对：{e}"))?;
                self.play(request).await?
            }
            TOOL_CONTROL => self.control(text("action"), arguments.get("value")).await?,
            TOOL_QUEUE => self.queue(),
            TOOL_SET_QUALITY => self.set_quality(text("quality")).await?,
            other => return Err(format!("{other} 不是放歌的工具")),
        };
        // “玩家开的”（ADR 062 第 2 期）：玩家点了放、或者她替玩家放的，停下不停；标不上（自动化、外部 Agent 放的）就照停
        let started = match playback_change(tool, arguments) {
            Some(true) if self.sounding() => {
                self.marked.store(true, Ordering::SeqCst);
                true
            }
            Some(_) => {
                self.unmark().await;
                false
            }
            None => false,
        };
        Ok((value, started))
    }
}

/// 放什么：音乐页传曲目列表；她传 query 或 from。
#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayRequest {
    pub tracks: Option<Vec<Track>>,
    #[serde(default)]
    pub index: usize,
    pub from: Option<String>,
    pub playlist_id: Option<String>,
    pub playlist_name: Option<String>,
    pub query: Option<String>,
}

fn outcome_json(outcome: &PlayOutcome) -> Value {
    json!({
        "playing": outcome.started.as_ref().map(Track::title),
        "skipped": outcome.skipped.iter().map(|(track, reason)| json!({"title": track.title(), "reason": reason})).collect::<Vec<_>>(),
    })
}

fn nothing_playable(outcome: &PlayOutcome) -> String {
    match outcome.skipped.first() {
        Some((track, reason)) => format!("{}放不了：{reason}", track.title()),
        None => "没有能放的歌".into(),
    }
}

fn clock(ms: u64) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn str_arg<'a>(arguments: &'a Value, key: &str) -> Option<&'a str> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

// ---------- 插件服务 ----------

/// 一个插件进程（这里是进程内的一次启动）里的那一份：第一次用到时建（[`Music::start`]）。
struct Holder {
    build: Build,
    music: tokio::sync::OnceCell<Arc<Music>>,
}

impl Holder {
    async fn music(&self, bridge: &Bridge) -> Arc<Music> {
        self.music
            .get_or_init(|| Music::start(bridge.clone(), self.build.clone()))
            .await
            .clone()
    }
}

/// 清单里的工具（全名）。
const TOOLS: &[&str] = &[
    TOOL_PLAYER,
    TOOL_MODE,
    TOOL_SEEK,
    TOOL_LYRICS,
    TOOL_STATE,
    TOOL_LOGIN_START,
    TOOL_LOGIN_CANCEL,
    TOOL_LOGOUT,
    TOOL_SEARCH,
    TOOL_HOME,
    TOOL_PLAYLIST,
    TOOL_PLAY,
    TOOL_CONTROL,
    TOOL_QUEUE,
    TOOL_SET_QUALITY,
];

fn handler(
    holder: Arc<Holder>,
    tool: &'static str,
) -> impl Fn(Context, Value) -> BoxFuture<Result<ToolOutput, ToolError>> + Send + Sync + 'static {
    move |ctx: Context, args: Value| {
        let holder = holder.clone();
        Box::pin(async move {
            let music = holder.music(ctx.bridge()).await;
            let (value, started) = music.call(tool, &args).await.map_err(ToolError::new)?;
            if started {
                ctx.player_started(PLAYING);
            }
            Ok(ToolOutput::json(value))
        })
    }
}

/// 网易云音乐插件，网易云和播放器用 `build` 建（测试给假的）。
pub fn server_with(build: Build) -> PluginServer {
    let holder = Arc::new(Holder {
        build,
        music: tokio::sync::OnceCell::new(),
    });
    let mut server = PluginServer::from_toml(MANIFEST).expect("plugin.toml");
    for tool in TOOLS {
        server = server.tool(tool, handler(holder.clone(), tool));
    }
    let (start, changed, stop) = (holder.clone(), holder.clone(), holder);
    // 页面上的封面、头像是网易云图床上的图：声明进资源的 `_meta.ui.csp`（宿主照它拼 `img-src`）
    let covers = json!({"csp": {"resourceDomains": COVER_DOMAINS}});
    server
        .app_with_ui(HOME_PAGE, app_html(HOME_APP), covers.clone())
        .app_with_ui(MINI_PAGE, app_html(MINI_APP), covers.clone())
        .app_with_ui(LOGIN_CARD, app_html(LOGIN_APP), covers)
        // 连上就建好（读凭据、查一次账号：登录过期的提醒不等玩家先用到它）
        .on_start(move |bridge| {
            let holder = start.clone();
            async move {
                holder.music(&bridge).await;
            }
        })
        // 改了设置（音质、音量）：播放器跟着变
        .on_settings_changed(move |bridge, _changed| {
            let holder = changed.clone();
            async move {
                holder.music(&bridge).await.settings_changed().await;
            }
        })
        // 玩家让她停下：没标“玩家开的”的歌停掉（标了的宿主不通知到这里）
        .on_stop(move |_bridge, reason| {
            let holder = stop.clone();
            async move {
                if let Some(music) = holder.music.get() {
                    music.stop_requested(&reason);
                }
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_and_unknown_values() {
        let s = MusicSettings::from_settings(&json!({}));
        assert_eq!((s.quality(), s.volume), ("exhigh", 70));
        let s = MusicSettings::from_settings(&json!({"quality": "lossless", "volume": 300}));
        assert_eq!((s.quality(), s.volume), ("lossless", 100));
        // 不认识的音质按默认，音量照样读
        let s = MusicSettings::from_settings(&json!({"quality": "best", "volume": 12}));
        assert_eq!((s.quality(), s.volume), ("exhigh", 12));
    }

    #[test]
    fn a_page_play_request_reads_camel_case() {
        let r: PlayRequest =
            serde_json::from_value(json!({"from": "playlist", "playlistId": "1", "index": 2}))
                .unwrap();
        assert_eq!(r.playlist_id.as_deref(), Some("1"));
        assert_eq!(r.index, 2);
        assert!(r.tracks.is_none());
    }

    #[test]
    fn only_a_stored_login_counts() {
        assert!(has_login(r#"{"cookies":{"MUSIC_U":"x"}}"#));
        assert!(!has_login(r#"{"cookies":{},"deviceId":"A"}"#));
    }
}
