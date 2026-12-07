//! 游戏语音（ADR 020、068）：她用虚拟麦克风替玩家在游戏语音里说话。插件页面、她、自动化、外部 Agent 用同一份实现。
//!
//! - 插件开着且装了 VB-CABLE 时，转发器把真麦克风（经过实时 DSP 变声器）转进 CABLE Input（[`GameVoice::sync`]：启动时、每次改
//!   设置、装好以后，另外每 [`REFRESH_EVERY`] 看一眼设备和 Windows 默认麦克风变没变）；转发在不在跑、装没装、默认麦克风是不是 CABLE
//!   写进状态表（ADR 075，[`GameVoice::publish`]）；
//! - 转发器跑着时每 [`DUCK_POLL`]（120 ms）询问一次 `bridge.companion_audible()`，琴音正在本体扬声器出声时平滑闪避真麦克风音量；
//! - [`install`]：没装 VB-CABLE 时自动安装——经插件桥的下载服务下官网原版 `VBCABLE_Driver_Pack46.zip`（固定 SHA-256）到插件数据
//!   目录，解压，请宿主以管理员身份运行 `VBCABLE_Setup_x64.exe -h -i`（照 Soundux 的安装脚本；插件自己不提权，宿主弹 UAC，
//!   `kotone/elevated.run`），等设备出现；
//! - [`default_mic`]：把 Windows 默认麦克风设成 CABLE Output（先记下原来的，[`crate::remembered`]），或改回；[`cleanup`] 卸载时改回；
//! - [`say`]：用她的声音合成这一句一次，送进虚拟麦克风，发事件 `game-voice.said`；
//! - [`test`]：往虚拟麦克风放 1 秒测试音，同时从 CABLE Output 录回来；
//! - [`changer_set`] / [`changer_status`]：实时切换变声预设、音高微调与本地耳返试听，热更新到 [`Route`] 并持久化到
//!   `data/changer.json` 与插件设置。
//!
//! 碰系统的那几样（检测、默认麦克风、打开转发、录音）在 [`System`] 后面：真的是 [`Windows`]，测试换成假的（不碰真设备）。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use kotone_plugin::sdk::{Bridge, Context, LogLevel};
use serde_json::{json, Map, Value};

use crate::cable::{self, CableDevices, CaptureEndpoint};
use crate::changer::{
    ChangerConfig, ChangerPreset, MAX_PITCH_SEMITONES, MIN_PITCH_SEMITONES,
};
use crate::config::{
    self, VoiceChatConfig, CHANGER_MONITOR, CHANGER_PITCH, CHANGER_PRESET,
};
use crate::remembered::{self, Remembered};
use crate::router::{self, RouterConfig, VoiceRouter};

/// VB-CABLE 官方安装包（VB-Audio 捐赠软件，https://vb-cable.com）。
pub const PACK_URL: &str = "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack46.zip";
/// 下到插件数据目录的哪里（插件桥的下载服务只收 `data/…` / `cache/…`）。
pub const PACK_DEST: &str = "data/drivers/vbcable/VBCABLE_Driver_Pack46.zip";
/// 解压到哪（插件数据目录下）。
pub const PACK_DIR: &str = "drivers/vbcable/pack";
/// 安装程序（解压出来的，相对插件目录：交给 `kotone/elevated.run`）。
pub const SETUP: &str = "data/drivers/vbcable/pack/VBCABLE_Setup_x64.exe";
/// 2026-11-17 从官网下载后计算。官网换了新版本时校验会失败，要在这里更新版本与哈希。
pub const PACK_SHA256: &str = "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90";
/// 静默安装参数（Soundux 的安装脚本：`Parameters: "-h -i"`）。
pub const SETUP_ARGS: &str = "-h -i";
/// 告诉玩家这是谁的软件（VB-Audio 的分发要求）。
pub const ATTRIBUTION: &str = "VB-CABLE 是 VB-Audio 的捐赠软件（https://vb-cable.com），安装即表示同意它的许可；欢迎到官网捐助作者。";
/// 事件：她对队友说了一句。
pub const EVENT_SAID: &str = "game-voice.said";
/// `game-voice.said` 的 `recent` 里留到上一句前多久（比自带自动化的合并窗口上限 5 分钟长一点也不用：隔了这么久的一定另起一张）。
pub const RECENT_GAP_MS: u64 = 5 * 60 * 1000;
/// 一串最多几句（`recent`，事件内容每层最多 50 项）：满了，下一句另起一串（和隔了 5 分钟一样从它重新数）。
pub const RECENT_MAX: usize = 40;
/// 一句话最多几个字（和以前的 `voice_chat.say` 一样）。
pub const MAX_TEXT: usize = 200;
/// 后台每隔多久看一眼设备、设置、Windows 默认麦克风。
pub const REFRESH_EVERY: Duration = Duration::from_secs(10);
/// 轮询琴音本地出声状态（闪避）的间隔。
pub const DUCK_POLL: Duration = Duration::from_millis(120);
/// 装 VB-CABLE 的工具最多等多久就先回（工具总上限 60 秒；没装完的照样在后台装，`game-voice.status` 看 `installing`）。
pub const INSTALL_WAIT: Duration = Duration::from_secs(50);

/// 碰系统的那几样（测试换成假的）。
pub trait System: Send + Sync + 'static {
    /// VB-CABLE 的两端（按设备名）。
    fn detect(&self) -> CableDevices;
    /// 录音设备（MMDevice）。
    fn capture_endpoints(&self) -> Result<Vec<CaptureEndpoint>, String>;
    /// 现在的默认录音设备、默认通信录音设备。
    fn default_capture(
        &self,
    ) -> Result<(Option<CaptureEndpoint>, Option<CaptureEndpoint>), String>;
    /// 设成默认录音设备（`communications`：也设成默认通信设备）。
    fn set_default_capture(&self, id: &str, communications: bool) -> Result<(), String>;
    /// 打开转发。
    fn start(&self, config: RouterConfig) -> Result<Arc<dyn Route>, String>;
    /// 从一个录音设备录 `ms` 毫秒，返回最大振幅（0–1）。
    fn measure_peak(&self, device: &str, ms: u64) -> Result<f32, String>;
}

/// 开着的转发。
pub trait Route: Send + Sync + 'static {
    /// 把一句语音（任意采样率，单声道）送进虚拟麦克风；回要放多少毫秒。
    fn say(&self, samples: &[f32], sample_rate: u32) -> u64;
    /// 停掉还没放完的她的话（玩家的声音照常转发）。
    fn hush(&self);
    /// 设备出过的错。
    fn error(&self) -> Option<String>;
    /// 真正打开的真麦克风。
    fn active_mic(&self) -> Option<String>;
    fn sample_rate(&self) -> u32;
    /// 热更新变声器参数（不重启音频流）。
    fn set_changer(&self, config: ChangerConfig);
    /// 重置变声器内部状态。
    fn reset_changer(&self);
    /// 实时麦克风输入电平（`0.0..=1.0`）。
    fn mic_level(&self) -> f32;
    /// 设置琴音是否正在本地出声（触发平滑闪避）。
    fn set_companion_speaking(&self, speaking: bool);
    fn companion_speaking(&self) -> bool;
}

/// 真的系统（cpal、MMDevice）。
pub struct Windows;

impl System for Windows {
    fn detect(&self) -> CableDevices {
        cable::detect()
    }
    fn capture_endpoints(&self) -> Result<Vec<CaptureEndpoint>, String> {
        cable::capture_endpoints()
    }
    fn default_capture(
        &self,
    ) -> Result<(Option<CaptureEndpoint>, Option<CaptureEndpoint>), String> {
        cable::default_capture()
    }
    fn set_default_capture(&self, id: &str, communications: bool) -> Result<(), String> {
        cable::set_default_capture(id, communications)
    }
    fn start(&self, config: RouterConfig) -> Result<Arc<dyn Route>, String> {
        VoiceRouter::start(config).map(|r| Arc::new(r) as Arc<dyn Route>)
    }
    fn measure_peak(&self, device: &str, ms: u64) -> Result<f32, String> {
        router::measure_peak(device, ms)
    }
}

impl Route for VoiceRouter {
    fn say(&self, samples: &[f32], sample_rate: u32) -> u64 {
        VoiceRouter::say(self, samples, sample_rate)
    }
    fn hush(&self) {
        VoiceRouter::hush(self)
    }
    fn error(&self) -> Option<String> {
        VoiceRouter::error(self)
    }
    fn active_mic(&self) -> Option<String> {
        self.active_mic.clone()
    }
    fn sample_rate(&self) -> u32 {
        VoiceRouter::sample_rate(self)
    }
    fn set_changer(&self, config: ChangerConfig) {
        VoiceRouter::set_changer(self, config)
    }
    fn reset_changer(&self) {
        VoiceRouter::reset_changer(self)
    }
    fn mic_level(&self) -> f32 {
        VoiceRouter::mic_level(self)
    }
    fn set_companion_speaking(&self, speaking: bool) {
        VoiceRouter::set_companion_speaking(self, speaking)
    }
    fn companion_speaking(&self) -> bool {
        VoiceRouter::companion_speaking(self)
    }
}

/// 转发器的配置（变了才重开流；变声器参数热更新，不进这个 Key）。
#[derive(Debug, Clone, PartialEq)]
pub struct RouterKey {
    pub output: String,
    pub mic: Option<String>,
    pub gain: u16,
}

#[derive(Default)]
struct Inner {
    router: Option<(RouterKey, Arc<dyn Route>)>,
    /// 最近一次打开转发失败的原因。
    error: Option<String>,
    installing: bool,
    /// 上一次装 VB-CABLE 没成的原因（状态表 `error`、`game-voice.status` 的 `error` 写它；再装一次、或者装好了就清掉）。
    install_error: Option<String>,
    /// 现在的设置（启动、改设置、每次看一眼时从桥读）。
    config: VoiceChatConfig,
    /// 插件数据目录（供 RVC 运行时与模型路径定位）。
    data_dir: Option<PathBuf>,
    /// 琴音正在本地出声（触发闪避）。
    companion_ducking: bool,
    /// 最近一次写进状态表的。
    published: Option<Map<String, Value>>,
}

/// 游戏语音插件的状态（一次启动一份）。
pub struct GameVoice {
    system: Arc<dyn System>,
    inner: Mutex<Inner>,
    /// `sync` 一次一个（打开设备要一点时间）。
    syncing: Mutex<()>,
    /// 最近说给队友的几句（`game-voice.said` 的 `recent`）：（说的话，什么时候说的）。
    said: Mutex<VecDeque<(String, u64)>>,
    /// 装 VB-CABLE 的工具最多等多久就先回（[`INSTALL_WAIT`]；测试改短）。
    install_wait: Duration,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 转发开没开、开哪两个设备（插件开着才会跑到这里：`enabled` 就是插件开关）。
pub fn desired(enabled: bool, config: &VoiceChatConfig, cable: &CableDevices) -> Option<RouterKey> {
    if !enabled {
        return None;
    }
    Some(RouterKey {
        output: cable.input.clone()?,
        mic: config.include_mic.then(|| {
            let id = config.mic_device_id.trim();
            if id.is_empty() {
                "default".to_string()
            } else {
                id.to_string()
            }
        }),
        gain: config.mic_gain,
    })
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| format!("游戏语音任务异常：{e}"))?
}

fn data_dir(bridge: &Bridge) -> Result<PathBuf, String> {
    bridge
        .dirs()
        .map(|d| PathBuf::from(d.data))
        .ok_or_else(|| "Kotone 没给游戏语音数据目录".to_string())
}

fn presets_json() -> Vec<Value> {
    ChangerPreset::ALL
        .iter()
        .map(|p| {
            json!({
                "id": p.id(),
                "label": p.label(),
                "baseSemitones": p.base_semitones(),
            })
        })
        .collect()
}

fn changer_status_json(
    changer: &ChangerConfig,
    mic_level: f32,
    companion_ducking: bool,
) -> Value {
    let mic_level = (f64::from(mic_level.clamp(0.0, 1.0)) * 1000.0).round() / 1000.0;
    json!({
        "enabled": changer.is_enabled(),
        "preset": changer.preset.id(),
        "presetLabel": changer.preset.label(),
        "pitchSemitones": changer.sanitized_pitch(),
        "effectiveSemitones": changer.effective_semitones(),
        "monitor": changer.monitor,
        "micLevel": mic_level,
        "companionDucking": companion_ducking,
        "presets": presets_json(),
    })
}

impl GameVoice {
    pub fn new(system: Arc<dyn System>) -> Arc<Self> {
        Arc::new(Self {
            system,
            inner: Mutex::new(Inner::default()),
            syncing: Mutex::new(()),
            said: Mutex::new(VecDeque::new()),
            install_wait: INSTALL_WAIT,
        })
    }

    /// [`Self::new`]，装 VB-CABLE 的工具最多等 `install_wait` 就先回（测试用：不用真等 [`INSTALL_WAIT`]）。
    pub fn with_install_wait(system: Arc<dyn System>, install_wait: Duration) -> Arc<Self> {
        let mut gv = Self::new(system);
        Arc::get_mut(&mut gv).expect("刚建的").install_wait = install_wait;
        gv
    }

    /// 状态表 / `game-voice.status` 的 `error`：转发设备报的错、上一次装 VB-CABLE 没成的原因、打开转发失败的原因，先有哪个写哪个。
    fn error_now(inner: &Inner) -> Option<String> {
        inner
            .router
            .as_ref()
            .and_then(|(_, r)| r.error())
            .or_else(|| inner.install_error.clone())
            .or_else(|| inner.error.clone())
    }

    fn router(&self) -> Option<Arc<dyn Route>> {
        self.inner
            .lock()
            .unwrap()
            .router
            .as_ref()
            .map(|(_, r)| r.clone())
    }

    /// 停掉还没对队友说完的话（玩家按“停下”）。
    pub fn hush(&self) {
        if let Some(router) = self.router() {
            router.hush();
        }
    }

    /// 关掉转发（插件关了）。
    pub fn shut(&self) {
        let _serial = self.syncing.lock().unwrap();
        let mut inner = self.inner.lock().unwrap();
        inner.companion_ducking = false;
        let old = inner.router.take();
        drop(old);
    }

    /// 从桥读一遍设置；合并 `data/changer.json`（若设置没有显式写入变声器字段或设置了默认值，数据目录持久化照样生效）。
    async fn read_settings(&self, bridge: &Bridge, changed_keys: Option<&[String]>) {
        let data = data_dir(bridge).ok();
        match bridge.settings().await {
            Ok(values) => {
                let mut parsed = VoiceChatConfig::from_settings(&values.values);
                let changer_fields_edited = changed_keys.is_some_and(|keys| {
                    keys.iter()
                        .any(|k| matches!(k.as_str(), CHANGER_PRESET | CHANGER_PITCH | CHANGER_MONITOR))
                });
                if changer_fields_edited {
                    // 玩家刚在设置页修改了变声设置：覆盖持久化文件并立即热更新
                    if let Some(d) = data.as_deref() {
                        let _ = config::save_changer(d, &parsed.changer);
                    }
                } else if parsed.changer == ChangerConfig::default() {
                    if let Some(persisted) = data.as_deref().and_then(config::load_changer) {
                        parsed.changer = persisted;
                    }
                }
                let active_changer = parsed.changer.clone();
                let router = {
                    let mut inner = self.inner.lock().unwrap();
                    inner.config = parsed;
                    if data.is_some() {
                        inner.data_dir = data.clone();
                    }
                    inner.router.as_ref().map(|(_, r)| r.clone())
                };
                if let Some(r) = router {
                    r.set_changer(active_changer);
                }
            }
            Err(e) => {
                bridge
                    .log(LogLevel::Warning, format!("读不到游戏语音的设置：{e}"))
                    .await
            }
        }
    }

    /// 设置页改了字段时调用：即时热更新变声器，并按需重开转发流。
    pub async fn settings_changed(self: &Arc<Self>, bridge: &Bridge, changed: &[String]) {
        self.read_settings(bridge, Some(changed)).await;
        let me = self.clone();
        let started = blocking(move || Ok(me.sync_now())).await;
        match started {
            Ok(Some(Ok(line))) => bridge.log(LogLevel::Info, line).await,
            Ok(Some(Err(e))) => {
                bridge
                    .log(LogLevel::Warning, format!("游戏语音：转发打不开：{e}"))
                    .await
            }
            Ok(None) => {}
            Err(e) => bridge.log(LogLevel::Warning, e).await,
        }
        self.publish(bridge).await;
    }

    /// 按设置启停转发（幂等；在阻塞线程里做），再把状态写进状态表。
    pub async fn sync(self: &Arc<Self>, bridge: &Bridge) {
        self.read_settings(bridge, None).await;
        let me = self.clone();
        let started = blocking(move || Ok(me.sync_now())).await;
        match started {
            Ok(Some(Ok(line))) => bridge.log(LogLevel::Info, line).await,
            Ok(Some(Err(e))) => {
                bridge
                    .log(LogLevel::Warning, format!("游戏语音：转发打不开：{e}"))
                    .await
            }
            Ok(None) => {}
            Err(e) => bridge.log(LogLevel::Warning, e).await,
        }
        self.publish(bridge).await;
    }

    /// 回 Some：这一次开了转发（日志一行）或者开不了（原因）。
    fn sync_now(&self) -> Option<Result<String, String>> {
        let _serial = self.syncing.lock().unwrap();
        let (config, ducking, data_dir) = {
            let inner = self.inner.lock().unwrap();
            (
                inner.config.clone(),
                inner.companion_ducking,
                inner.data_dir.clone(),
            )
        };
        let cable = self.system.detect();
        let want = desired(true, &config, &cable);
        let current = self
            .inner
            .lock()
            .unwrap()
            .router
            .as_ref()
            .map(|(k, _)| k.clone());
        if want.is_none() {
            self.inner.lock().unwrap().error =
                (!cable.installed()).then(|| "还没有安装 VB-CABLE".to_string());
        }
        if cable.installed() {
            self.inner.lock().unwrap().install_error = None;
        }
        if want == current {
            if let Some((_, r)) = &self.inner.lock().unwrap().router {
                r.set_changer(config.changer);
            }
            return None;
        }
        // 先关旧的（同一个设备不能开两次）
        let old = self.inner.lock().unwrap().router.take();
        drop(old);
        let key = want?;
        let started = self.system.start(RouterConfig {
            output: key.output.clone(),
            mic: key.mic.clone(),
            mic_gain: config.mic_gain_factor(),
            changer: config.changer.clone(),
            data_dir,
        });
        let mut inner = self.inner.lock().unwrap();
        Some(match started {
            Ok(route) => {
                route.set_companion_speaking(ducking);
                let line = format!(
                    "游戏语音：转发 {:?} → {}（{} Hz）",
                    key.mic,
                    key.output,
                    route.sample_rate()
                );
                inner.router = Some((key, route));
                inner.error = None;
                Ok(line)
            }
            Err(e) => {
                inner.error = Some(e.clone());
                Err(e)
            }
        })
    }

    /// 状态表里的那一份（ADR 075）：转发在不在跑、装没装、在不在装、Windows 默认麦克风是不是 CABLE、转发的真麦克风、出了什么错。
    fn snapshot(&self, cable: &CableDevices, default_is_cable: bool) -> Map<String, Value> {
        let inner = self.inner.lock().unwrap();
        let mut state = Map::new();
        state.insert("forwarding".into(), json!(inner.router.is_some()));
        state.insert("installed".into(), json!(cable.installed()));
        state.insert("installing".into(), json!(inner.installing));
        state.insert("defaultIsCable".into(), json!(default_is_cable));
        if let Some(mic) = inner.router.as_ref().and_then(|(_, r)| r.active_mic()) {
            state.insert("activeMic".into(), json!(mic));
        }
        if let Some(error) = Self::error_now(&inner) {
            state.insert("error".into(), json!(error));
        }
        state
    }

    /// Windows 默认麦克风（默认、通信两个角色）现在都是 CABLE Output。
    fn default_is_cable(&self) -> bool {
        let (console, communications) = self.system.default_capture().unwrap_or((None, None));
        uses_cable(&console) && uses_cable(&communications)
    }

    /// 写状态表（变了才写：第一次整份 `state.put`，之后只写变了的那几项 `state.patch`，去掉的写 null）。
    pub async fn publish(self: &Arc<Self>, bridge: &Bridge) {
        let me = self.clone();
        let Ok(now) = blocking(move || {
            let cable = me.system.detect();
            let default = me.default_is_cable();
            Ok(me.snapshot(&cable, default))
        })
        .await
        else {
            return;
        };
        let before = self.inner.lock().unwrap().published.clone();
        let written = match &before {
            None => bridge.state_put(Value::Object(now.clone())).await,
            Some(before) if *before == now => return,
            Some(before) => {
                let mut patch: Map<String, Value> = now
                    .iter()
                    .filter(|(k, v)| before.get(*k) != Some(*v))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                for gone in before.keys().filter(|k| !now.contains_key(*k)) {
                    patch.insert(gone.clone(), Value::Null);
                }
                bridge.state_patch(Value::Object(patch)).await
            }
        };
        match written {
            Ok(()) => self.inner.lock().unwrap().published = Some(now),
            Err(e) => {
                bridge
                    .log(LogLevel::Warning, format!("游戏语音的状态没写进去：{e}"))
                    .await
            }
        }
    }

    /// 插件开着时一直跑：一开始开转发，每 [`DUCK_POLL`]（120 ms）查一次琴音本地出声状态做自动闪避，
    /// 每 [`REFRESH_EVERY`] 看一眼设备与默认麦克风；插件关了（桥断了）就关掉转发。
    pub async fn run(self: Arc<Self>, bridge: Bridge) {
        self.sync(&bridge).await;
        let mut last = Instant::now();
        let mut ducked = false;
        while !bridge.is_closed() {
            tokio::time::sleep(DUCK_POLL).await;
            if bridge.is_closed() {
                break;
            }
            if let Some(router) = self.router() {
                let audible = bridge.companion_audible().await.unwrap_or(false);
                if audible != ducked {
                    ducked = audible;
                    self.inner.lock().unwrap().companion_ducking = audible;
                    router.set_companion_speaking(audible);
                }
            } else if ducked {
                ducked = false;
                self.inner.lock().unwrap().companion_ducking = false;
            }
            if last.elapsed() >= REFRESH_EVERY && !bridge.is_closed() {
                last = Instant::now();
                self.sync(&bridge).await;
            }
        }
        let me = self.clone();
        let _ = blocking(move || {
            me.shut();
            Ok(())
        })
        .await;
    }

    /// 她（或外部 Agent）对队友说了一句：记进最近几句，回事件的数据（`game-voice.said` 的 data；外壳的回放测试照它造事件）。
    pub fn remember_said(&self, text: &str, at_ms: u64) -> Value {
        let mut said = self.said.lock().unwrap();
        if said.len() >= RECENT_MAX
            || said
                .back()
                .is_some_and(|(_, last)| at_ms.saturating_sub(*last) > RECENT_GAP_MS)
        {
            said.clear();
        }
        said.push_back((text.to_string(), at_ms));
        let recent: Vec<Value> = said
            .iter()
            .map(|(text, at)| json!({"text": text, "atMs": at}))
            .collect();
        json!({"text": text, "atMs": at_ms, "recent": recent})
    }
}

fn uses_cable(endpoint: &Option<CaptureEndpoint>) -> bool {
    endpoint
        .as_ref()
        .is_some_and(|e| cable::is_cable_output(&e.name))
}

/// `game-voice.status`：装没装、两个设备、开没开、转发在不在跑、Windows 默认麦克风、当前语音引擎能不能送进去、实时变声器状态与频道共享唤醒状态。
pub async fn status(gv: &Arc<GameVoice>, bridge: &Bridge) -> Result<Value, String> {
    let can_speak = bridge.can_synthesize().await.unwrap_or(false);
    let kotone_state = bridge.state_get("kotone").await.ok();
    let hearing = kotone_state.as_ref().and_then(|v| v.get("hearing"));
    let wake_model_ready = hearing
        .and_then(|h| h.get("wakeModelReady"))
        .and_then(Value::as_bool);
    let channel_share = hearing.and_then(|h| h.get("channelShare")).cloned();
    let data = data_dir(bridge).ok();
    let me = gv.clone();
    blocking(move || {
        let cable = me.system.detect();
        let (default_mic, communications_mic) = me.system.default_capture().unwrap_or((None, None));
        let restorable = data
            .as_deref()
            .is_some_and(|d| remembered::load(d).previous_default_mic.is_some());
        let inner = me.inner.lock().unwrap();
        let mic_level = inner
            .router
            .as_ref()
            .map(|(_, r)| r.mic_level())
            .unwrap_or(0.0);
        let ducking = inner
            .router
            .as_ref()
            .map(|(_, r)| r.companion_speaking())
            .unwrap_or(inner.companion_ducking);
        let changer_val = changer_status_json(&inner.config.changer, mic_level, ducking);
        let mic_level_rounded = changer_val["micLevel"].clone();
        let wake_summary = match (wake_model_ready, &channel_share) {
            (None, None) => Value::Null,
            (model_ready, ch) => json!({
                "modelReady": model_ready,
                "enabled": ch.as_ref().and_then(|v| v.get("enabled")).and_then(Value::as_bool).unwrap_or(false),
                "active": ch.as_ref().and_then(|v| v.get("active")).and_then(Value::as_bool).unwrap_or(false),
                "listeningProcesses": ch.as_ref().and_then(|v| v.get("listeningProcesses")).cloned().unwrap_or_else(|| json!([])),
                "mirrorDevice": ch.as_ref().and_then(|v| v.get("mirrorDevice")).cloned().unwrap_or(Value::Null),
                "mirrorReady": ch.as_ref().and_then(|v| v.get("mirrorReady")).and_then(Value::as_bool).unwrap_or(false),
                "permissionMode": ch.as_ref().and_then(|v| v.get("permissionMode")).cloned().unwrap_or(Value::Null),
                "error": ch.as_ref().and_then(|v| v.get("error")).cloned().unwrap_or(Value::Null),
            }),
        };
        Ok(json!({
            "driverInstalled": cable.installed(),
            "installing": inner.installing,
            "devices": {"cableInput": cable.input, "cableOutput": cable.output},
            "enabled": true,
            "includeMic": inner.config.include_mic,
            "micDeviceId": inner.config.mic_device_id,
            "micGain": inner.config.mic_gain,
            "running": inner.router.is_some(),
            "activeMic": inner.router.as_ref().and_then(|(_, r)| r.active_mic()),
            "error": GameVoice::error_now(&inner),
            "windowsDefaultMic": default_mic,
            "windowsCommunicationsMic": communications_mic,
            "windowsDefaultIsCable": uses_cable(&default_mic) && uses_cable(&communications_mic),
            "canRestoreDefaultMic": restorable,
            "ttsCanSpeak": can_speak,
            "micLevel": mic_level_rounded,
            "companionDucking": ducking,
            "changer": changer_val,
            "wakeModelReady": wake_model_ready,
            "channelShare": channel_share,
            "wake": wake_summary,
            "attribution": ATTRIBUTION,
        }))
    })
    .await
}

/// `game-voice.changer_status`：返回实时变声器状态与内置预设列表。
pub async fn changer_status(gv: &Arc<GameVoice>) -> Result<Value, String> {
    let me = gv.clone();
    blocking(move || {
        let inner = me.inner.lock().unwrap();
        let mic_level = inner
            .router
            .as_ref()
            .map(|(_, r)| r.mic_level())
            .unwrap_or(0.0);
        let ducking = inner
            .router
            .as_ref()
            .map(|(_, r)| r.companion_speaking())
            .unwrap_or(inner.companion_ducking);
        Ok(changer_status_json(&inner.config.changer, mic_level, ducking))
    })
    .await
}

/// `game-voice.changer_set`：实时更新变声预设、音高微调或耳返开关，立即生效并持久化。
pub async fn changer_set(
    gv: &Arc<GameVoice>,
    bridge: &Bridge,
    args: &Value,
) -> Result<Value, String> {
    let preset_arg = match args.get("preset") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let p = ChangerPreset::from_id(s).ok_or_else(|| {
                format!(
                    "不支持的变声预设「{s}」，可选：off、loli、uncle、robot、radio、ethereal"
                )
            })?;
            Some(p)
        }
        Some(_) => return Err("preset 必须是字符串".into()),
    };
    let pitch_arg = match args.get("pitchSemitones") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let p = v
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| "pitchSemitones 必须是有效数字".to_string())?;
            let clamped = (p as f32).clamp(MIN_PITCH_SEMITONES, MAX_PITCH_SEMITONES);
            Some(if clamped == 0.0 { 0.0 } else { clamped })
        }
    };
    let monitor_arg = match args.get("monitor") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("monitor 必须是布尔值".into()),
    };

    let data = data_dir(bridge).ok();
    let me = gv.clone();
    let (new_cfg, status_val) = blocking(move || {
        let (router, new_cfg, mic_level, ducking) = {
            let mut inner = me.inner.lock().unwrap();
            let mut next = inner.config.changer.clone();
            if let Some(p) = preset_arg {
                next.preset = p;
            }
            if let Some(pitch) = pitch_arg {
                next.pitch_semitones = pitch;
            }
            if let Some(mon) = monitor_arg {
                next.monitor = mon;
            }
            inner.config.changer = next.clone();
            let router = inner.router.as_ref().map(|(_, r)| r.clone());
            let mic_level = router.as_ref().map(|r| r.mic_level()).unwrap_or(0.0);
            let ducking = router
                .as_ref()
                .map(|r| r.companion_speaking())
                .unwrap_or(inner.companion_ducking);
            (router, next, mic_level, ducking)
        };
        if let Some(r) = router {
            r.set_changer(new_cfg.clone());
        }
        if let Some(d) = data.as_deref() {
            config::save_changer(d, &new_cfg)?;
        }
        Ok((new_cfg.clone(), changer_status_json(&new_cfg, mic_level, ducking)))
    })
    .await?;

    // 同步写入宿主插件设置，保证设置表单与重启后一致（失败不阻塞热更新）
    let mut patch = Map::new();
    patch.insert(CHANGER_PRESET.into(), json!(new_cfg.preset.id()));
    patch.insert(CHANGER_PITCH.into(), json!(new_cfg.sanitized_pitch()));
    patch.insert(CHANGER_MONITOR.into(), json!(new_cfg.monitor));
    let _ = bridge.settings_update(patch).await;

    Ok(status_val)
}

/// 解压官方安装包（只取包里的普通文件，防路径穿越）。
pub fn extract(zip_path: &Path, dir: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip_path).map_err(|e| format!("打开安装包失败：{e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("安装包损坏：{e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("安装包损坏：{e}"))?;
        let Some(name) = entry.enclosed_name() else {
            continue;
        };
        let target = dir.join(name);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = std::fs::File::create(&target).map_err(|e| format!("解压失败：{e}"))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| format!("解压失败：{e}"))?;
    }
    Ok(())
}

struct InstallingFlag(Arc<GameVoice>);

impl Drop for InstallingFlag {
    fn drop(&mut self) {
        self.0.inner.lock().unwrap().installing = false;
    }
}

/// 自动安装 VB-CABLE：下载官方安装包 → 校验（桥的下载服务）→ 解压 → 请宿主以管理员身份静默安装 → 等设备出现。已经装了就
/// 什么也不做。装得久的（下得慢、玩家迟迟不点 UAC）[`INSTALL_WAIT`] 以后先回 `installing`，后台照样装完。
pub async fn install(gv: &Arc<GameVoice>, ctx: &Context) -> Result<Value, String> {
    let me = gv.clone();
    if blocking(move || Ok(me.system.detect().installed())).await? {
        return Ok(json!({"installed": true, "alreadyInstalled": true}));
    }
    let bridge = ctx.bridge().clone();
    let ticket = bridge
        .elevated_ticket()
        .await
        .map_err(|e| format!("Kotone 不让游戏语音请管理员权限：{}", e.message))?;
    {
        let mut inner = gv.inner.lock().unwrap();
        if inner.installing {
            return Err("正在安装 VB-CABLE".into());
        }
        inner.installing = true;
        inner.install_error = None;
    }
    let flag = InstallingFlag(gv.clone());
    gv.publish(&bridge).await;
    let me = gv.clone();
    let mut task = tokio::spawn(async move {
        let _flag = flag;
        let result = install_now(&me, &bridge, &ticket).await;
        if let Err(e) = &result {
            me.inner.lock().unwrap().install_error = Some(format!("VB-CABLE 没装上：{e}"));
            bridge
                .log(LogLevel::Warning, format!("游戏语音：VB-CABLE 没装上：{e}"))
                .await;
        }
        drop(_flag);
        me.sync(&bridge).await;
        result
    });
    let deadline = tokio::time::Instant::now() + gv.install_wait;
    loop {
        tokio::select! {
            joined = &mut task => {
                return joined.map_err(|e| format!("游戏语音任务异常：{e}"))?;
            }
            _ = tokio::time::sleep_until(deadline) => {
                return Ok(json!({
                    "installed": false,
                    "installing": true,
                    "note": "还在安装（可能还在下载，或者在等你在 Windows 的授权窗口里点“是”）：装完以后 game-voice.status 的 driverInstalled 会变成 true；没装上的话 error 写着原因",
                }));
            }
            _ = tokio::time::sleep(Duration::from_secs(4)) => {
                ctx.progress("正在安装 VB-CABLE").await;
            }
        }
    }
}

async fn install_now(gv: &Arc<GameVoice>, bridge: &Bridge, ticket: &str) -> Result<Value, String> {
    let zip_path = bridge
        .download(PACK_URL, PACK_DEST, Some(PACK_SHA256))
        .await
        .map_err(|e| format!("下载 VB-CABLE 失败：{e}"))?;
    let pack = data_dir(bridge)?.join(PACK_DIR);
    blocking(move || {
        let _ = std::fs::remove_dir_all(&pack);
        extract(&zip_path, &pack)?;
        if !pack.join("VBCABLE_Setup_x64.exe").is_file() {
            return Err("安装包里没有 VBCABLE_Setup_x64.exe".into());
        }
        Ok(())
    })
    .await?;
    bridge
        .log(
            LogLevel::Info,
            "游戏语音：以管理员身份运行 VB-CABLE 安装程序",
        )
        .await;
    let code = bridge
        .run_elevated_with_ticket(SETUP, SETUP_ARGS, ticket)
        .await
        .map_err(|e| e.message)?;
    let me = gv.clone();
    let appeared = blocking(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if me.system.detect().installed() {
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Ok(false)
    })
    .await?;
    if appeared {
        return Ok(json!({"installed": true, "setupExitCode": code, "needsReboot": false}));
    }
    Ok(json!({
        "installed": false,
        "setupExitCode": code,
        "needsReboot": true,
        "note": "安装程序已运行，但设备还没出现：按 VB-Audio 的说明需要重启电脑后才能用",
    }))
}

/// `game-voice.default_mic`：把 Windows 默认麦克风设成 CABLE Output（先记下原来的），或改回原来的。
pub async fn default_mic(
    gv: &Arc<GameVoice>,
    bridge: &Bridge,
    use_cable: bool,
) -> Result<Value, String> {
    let data = data_dir(bridge)?;
    let me = gv.clone();
    let result = blocking(move || {
        if use_cable {
            to_cable(me.system.as_ref(), &data)
        } else {
            restore(me.system.as_ref(), &data)
        }
    })
    .await?;
    bridge
        .log(
            LogLevel::Info,
            if use_cable {
                "游戏语音：Windows 默认麦克风 → CABLE Output"
            } else {
                "游戏语音：Windows 默认麦克风改回原来的"
            },
        )
        .await;
    gv.publish(bridge).await;
    Ok(result)
}

fn to_cable(system: &dyn System, data: &Path) -> Result<Value, String> {
    let cable = system
        .capture_endpoints()?
        .into_iter()
        .find(|e| cable::is_cable_output(&e.name))
        .ok_or("没有找到 CABLE Output：先安装 VB-CABLE")?;
    let (console, communications) = system.default_capture()?;
    if !uses_cable(&console) || !uses_cable(&communications) {
        let mut remembered = remembered::load(data);
        if let Some(e) = console.filter(|e| !cable::is_cable_output(&e.name)) {
            remembered.previous_default_mic = Some(e.id);
        }
        if let Some(e) = communications.filter(|e| !cable::is_cable_output(&e.name)) {
            remembered.previous_communications_mic = Some(e.id);
        }
        remembered::save(data, &remembered)?;
    }
    system.set_default_capture(&cable.id, true)?;
    Ok(json!({"defaultMic": cable.name, "restorable": true}))
}

fn restore(system: &dyn System, data: &Path) -> Result<Value, String> {
    let remembered = remembered::load(data);
    let prev = remembered
        .previous_default_mic
        .ok_or("没有记下原来的默认麦克风（Kotone 没有改过它）")?;
    let prev_comm = remembered.previous_communications_mic;
    system.set_default_capture(&prev, prev_comm.is_none())?;
    if let Some(comm) = &prev_comm {
        system.set_default_capture(comm, true)?;
        system.set_default_capture(&prev, false)?;
    }
    remembered::save(data, &Remembered::default())?;
    let (console, _) = system.default_capture()?;
    Ok(json!({"defaultMic": console.map(|e| e.name), "restored": true}))
}

/// `game-voice.cleanup`（卸载时，清单 `[declares] cleanup`）：Windows 默认麦克风是插件改的就改回去；VB-CABLE 不卸。
pub async fn cleanup(gv: &Arc<GameVoice>, bridge: &Bridge) -> Result<Value, String> {
    let data = data_dir(bridge)?;
    let me = gv.clone();
    blocking(move || {
        if remembered::load(&data).previous_default_mic.is_none() {
            return Ok(json!({"restored": false, "note": "Windows 默认麦克风不是游戏语音改的，没动；VB-CABLE 留着（要卸在 Windows 的“应用”里卸）"}));
        }
        restore(me.system.as_ref(), &data)?;
        Ok(json!({"restored": true, "note": "Windows 默认麦克风改回了原来的；VB-CABLE 留着（要卸在 Windows 的“应用”里卸）"}))
    })
    .await
}

fn running_router(gv: &GameVoice) -> Result<Arc<dyn Route>, String> {
    gv.router().ok_or_else(|| {
        if !gv.system.detect().installed() {
            "还没有安装 VB-CABLE（game-voice.install）".to_string()
        } else {
            gv.inner
                .lock()
                .unwrap()
                .error
                .clone()
                .unwrap_or_else(|| "开黑语音还没准备好，稍后再试".to_string())
        }
    })
}

/// `game-voice.say`：用她的声音合成这一句一次，送进虚拟麦克风；发事件 `game-voice.said`。
pub async fn say(gv: &Arc<GameVoice>, ctx: &Context, args: &Value) -> Result<Value, String> {
    let text = args.get("text").and_then(Value::as_str).unwrap_or("");
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_TEXT {
        return Err(format!("text 不能为空、不超过 {MAX_TEXT} 字"));
    }
    let me = gv.clone();
    let router = blocking(move || running_router(&me)).await?;
    let (samples, rate) = ctx.bridge().synthesize(trimmed).await.map_err(|e| e.message)?;
    let duration_ms = router.say(&samples, rate);
    let bridge = ctx.bridge();
    let data = gv.remember_said(trimmed, now_ms());
    if let Err(e) = bridge.emit(EVENT_SAID, data).await {
        bridge
            .log(
                LogLevel::Warning,
                format!("开黑语音：{EVENT_SAID} 没发出去：{e}"),
            )
            .await;
    }
    bridge
        .log(
            LogLevel::Info,
            format!("开黑语音：对队友说了 {} 个字", trimmed.chars().count()),
        )
        .await;
    Ok(json!({"sent": true, "durationMs": duration_ms}))
}

/// `game-voice.test`：往虚拟麦克风放 1 秒测试音，同时从 CABLE Output 录回来（约 1.5 秒）。
pub async fn test(gv: &Arc<GameVoice>) -> Result<Value, String> {
    let me = gv.clone();
    blocking(move || {
        let router = running_router(&me)?;
        let output = me.system.detect().output.ok_or("没有找到 CABLE Output")?;
        let (tone, rate) = router::test_tone(1.0);
        let system = me.system.clone();
        let probe = std::thread::spawn(move || system.measure_peak(&output, 1_500));
        std::thread::sleep(Duration::from_millis(150));
        router.say(&tone, rate);
        let peak = probe.join().map_err(|_| "录音线程异常".to_string())??;
        let ok = peak > 0.15;
        Ok(json!({
            "ok": ok,
            "peak": (f64::from(peak) * 1000.0).round() / 1000.0,
            "note": if ok {
                "通了：游戏或语音软件的麦克风选 CABLE Output，队友就能听到"
            } else {
                "没录到测试音：检查 VB-CABLE 是否装好（可能要重启电脑）"
            },
        }))
    })
    .await
}

/// `game-voice.mics`（只给首页）：这台电脑的录音设备里能写进设置 `mic_device` 的（按设备名，不含 CABLE Output），
/// 哪个是现在的 Windows 默认录音设备。
pub async fn mics(gv: &Arc<GameVoice>) -> Result<Value, String> {
    let me = gv.clone();
    blocking(move || {
        let endpoints = me.system.capture_endpoints()?;
        let default = me
            .system
            .default_capture()
            .ok()
            .and_then(|(console, _)| console)
            .map(|e| e.id);
        let mics: Vec<Value> = endpoints
            .into_iter()
            .filter(|e| !cable::is_cable_output(&e.name))
            .map(
                |e| json!({"name": e.name, "isDefault": default.as_deref() == Some(e.id.as_str())}),
            )
            .collect();
        Ok(json!({ "mics": mics }))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cable() -> CableDevices {
        CableDevices {
            input: Some("CABLE Input (VB-Audio Virtual Cable)".into()),
            output: Some("CABLE Output (VB-Audio Virtual Cable)".into()),
        }
    }

    #[test]
    fn routes_only_when_enabled_and_installed() {
        let mut config = VoiceChatConfig::default();
        assert_eq!(desired(false, &config, &cable()), None, "off by default");
        let key = desired(true, &config, &cable()).unwrap();
        assert_eq!(key.output, "CABLE Input (VB-Audio Virtual Cable)");
        assert_eq!(key.mic.as_deref(), Some("default"));
        config.include_mic = false;
        assert_eq!(desired(true, &config, &cable()).unwrap().mic, None);
        assert_eq!(
            desired(true, &config, &CableDevices::default()),
            None,
            "no cable"
        );
    }

    /// `recent`：和上一句隔不到 5 分钟的连着的几句（含这一句）；隔久了从这一句重新数；一串满了 40 句，下一句另起一串。
    #[test]
    fn recent_lines_go_back_to_the_last_long_pause() {
        let gv = GameVoice::new(Arc::new(Windows));
        let t = 1_800_000_000_000u64;
        gv.remember_said("a", t);
        let data = gv.remember_said("b", t + RECENT_GAP_MS);
        assert_eq!(data["recent"].as_array().unwrap().len(), 2);
        assert_eq!(
            (data["text"].as_str(), data["atMs"].as_u64()),
            (Some("b"), Some(t + RECENT_GAP_MS))
        );
        let data = gv.remember_said("c", t + 2 * RECENT_GAP_MS + 1);
        assert_eq!(
            data["recent"],
            json!([{"text": "c", "atMs": t + 2 * RECENT_GAP_MS + 1}])
        );
        let start = t + 4 * RECENT_GAP_MS;
        for i in 0..RECENT_MAX as u64 {
            let data = gv.remember_said(&format!("x{i}"), start + i);
            let recent = data["recent"].as_array().unwrap();
            assert_eq!(recent.len(), i as usize + 1);
            assert_eq!(recent[0]["text"], "x0");
        }
        let data = gv.remember_said("y", start + RECENT_MAX as u64);
        assert_eq!(
            data["recent"],
            json!([{"text": "y", "atMs": start + RECENT_MAX as u64}])
        );
        let data = gv.remember_said("z", start + RECENT_MAX as u64 + 1);
        assert_eq!(data["recent"].as_array().unwrap().len(), 2);
    }
}
