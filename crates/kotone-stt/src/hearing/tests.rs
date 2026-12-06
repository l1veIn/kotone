//! `Hearing` 的边界（ADR 056 第 1 期）：在线识别有 Key 就一直就绪、不用“启动”；本地模型没加载时不就绪、编排器拒绝
//! 开始会话；加载以后就绪；卸下以后引擎被释放、不再就绪；换了模型要重新加载。就绪只有一份缓存：设置 / 凭据变了
//! 宿主调 `refresh_ready`（这里的测试照样调），`ready()`、编排器、钩子读的都是它，热路径上不读盘。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use tokio::sync::mpsc;

use super::*;
use crate::hearing::audio::AudioHandle;
use crate::hearing::orchestrator::{Emitter, NOT_READY_BEGIN};
use crate::hearing::stt::{EngineCapabilities, SttEngine, SttEvent, SttSession};

/// 假引擎：记下预热、释放了几次，`ready` 控制“模型下好了 / Key 填好了”。`is_ready`（真引擎里是读盘的那条路）
/// 和 `ready_with`（照内存里的设置判断）各调了几次也记下。
struct FakeEngine {
    id: &'static str,
    ready: Arc<AtomicBool>,
    disk_checks: Arc<AtomicUsize>,
    memory_checks: Arc<AtomicUsize>,
    warmups: Arc<AtomicUsize>,
    unloads: Arc<AtomicUsize>,
    /// 内存里有没有模型（预热进来、释放出去）
    resident: Arc<AtomicBool>,
    warmed_with: Arc<Mutex<Vec<SessionConfig>>>,
}

#[derive(Clone)]
struct Probe {
    ready: Arc<AtomicBool>,
    disk_checks: Arc<AtomicUsize>,
    memory_checks: Arc<AtomicUsize>,
    warmups: Arc<AtomicUsize>,
    unloads: Arc<AtomicUsize>,
    resident: Arc<AtomicBool>,
    warmed_with: Arc<Mutex<Vec<SessionConfig>>>,
}

fn fake(id: &'static str, ready: bool) -> (FakeEngine, Probe) {
    let probe = Probe {
        ready: Arc::new(AtomicBool::new(ready)),
        disk_checks: Arc::new(AtomicUsize::new(0)),
        memory_checks: Arc::new(AtomicUsize::new(0)),
        warmups: Arc::new(AtomicUsize::new(0)),
        unloads: Arc::new(AtomicUsize::new(0)),
        resident: Arc::new(AtomicBool::new(false)),
        warmed_with: Arc::new(Mutex::new(Vec::new())),
    };
    (
        FakeEngine {
            id,
            ready: probe.ready.clone(),
            disk_checks: probe.disk_checks.clone(),
            memory_checks: probe.memory_checks.clone(),
            warmups: probe.warmups.clone(),
            unloads: probe.unloads.clone(),
            resident: probe.resident.clone(),
            warmed_with: probe.warmed_with.clone(),
        },
        probe,
    )
}

impl SttEngine for FakeEngine {
    fn id(&self) -> &'static str {
        self.id
    }
    fn display_name(&self) -> &str {
        self.id
    }
    fn capabilities(&self) -> EngineCapabilities {
        EngineCapabilities {
            streaming: false,
            hotwords: false,
            gpu: false,
            offline: true,
            languages: vec!["zh".into()],
        }
    }
    fn is_ready(&self) -> bool {
        self.disk_checks.fetch_add(1, Ordering::SeqCst);
        self.ready.load(Ordering::SeqCst)
    }
    fn ready_with(&self, _settings: &Settings) -> bool {
        self.memory_checks.fetch_add(1, Ordering::SeqCst);
        self.ready.load(Ordering::SeqCst)
    }
    fn warmup(&self, cfg: &SessionConfig) -> Result<(), String> {
        self.warmups.fetch_add(1, Ordering::SeqCst);
        self.resident.store(true, Ordering::SeqCst);
        self.warmed_with.lock().unwrap().push(cfg.clone());
        Ok(())
    }
    fn unload(&self) {
        self.unloads.fetch_add(1, Ordering::SeqCst);
        self.resident.store(false, Ordering::SeqCst);
    }
    fn start_session(
        &self,
        _cfg: &SessionConfig,
        _events: mpsc::UnboundedSender<SttEvent>,
    ) -> Result<Box<dyn SttSession>, String> {
        Err("测试不开会话".into())
    }
}

struct NoopPorts;

impl AudioBackend for NoopPorts {
    fn start(&self, _: &str) -> Result<AudioHandle, String> {
        Err("测试不开麦克风".into())
    }
}

impl Emitter for NoopPorts {
    fn emit(&self, _: &str, _: serde_json::Value) {}
}

/// 本地识别（`mock-stream` 的模型是本地的）+ 在线识别（DeepSeek）各一个假引擎。
struct Fixture {
    hearing: Hearing,
    local: Probe,
    online: Probe,
}

fn fixture(online_key: bool) -> Fixture {
    let (local_engine, local) = fake("mock-stream", true);
    let (online_engine, online) = fake("deepseek-asr", online_key);
    let mut registry = EngineRegistry::new();
    registry.register(Box::new(local_engine));
    registry.register(Box::new(online_engine));
    let settings = Settings {
        stt_engine: "mock-stream".into(),
        active_model_id: String::new(),
        ..Settings::default()
    };
    let settings = Arc::new(RwLock::new(settings));
    let engines = Arc::new(registry);
    let audio: Arc<dyn AudioBackend> = Arc::new(NoopPorts);
    let hearing = Hearing::new(settings.clone(), engines.clone(), audio.clone());
    let orchestrator = Orchestrator::new(settings, engines, audio, Arc::new(NoopPorts)).into_arc();
    hearing.attach_sessions(orchestrator);
    Fixture {
        hearing,
        local,
        online,
    }
}

/// 换成在线识别，然后像宿主保存设置以后那样通知“听”重新算就绪。
fn use_online(hearing: &Hearing) {
    {
        let mut settings = hearing.settings().write().unwrap();
        model::set_active_in(&mut settings, "deepseek-asr", "deepseek-asr").unwrap();
    }
    hearing.refresh_ready();
}

fn no_stage(_: Stage) {}

#[tokio::test]
async fn online_recognition_with_a_key_is_ready_without_any_start() {
    let f = fixture(true);
    use_online(&f.hearing);
    // 打开就就绪：没有加载这一步，相位一直是“没加载”，也不预热任何引擎
    assert!(f.hearing.ready());
    assert_eq!(f.hearing.phase(), LocalModelPhase::Unloaded);
    let settings = f.hearing.settings().read().unwrap().clone();
    let status = f.hearing.status(&settings, None);
    assert!(status.ready);
    assert!(!status.asr_local);
    assert_eq!(status.phase, "unloaded");
    assert_eq!(status.error, None);
    assert!(!status.restart_needed);
    // 编排器问到的就绪和这里一样
    assert!(f.hearing.sessions().unwrap().hearing_ready());
    // 加载对在线识别什么都不做（成功返回，不预热、不改相位）
    f.hearing.load(&no_stage).await.unwrap();
    assert_eq!(f.hearing.phase(), LocalModelPhase::Unloaded);
    assert_eq!(f.online.warmups.load(Ordering::SeqCst), 0);
    assert_eq!(f.local.warmups.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn online_recognition_without_a_key_is_not_ready_and_says_why() {
    let f = fixture(false);
    use_online(&f.hearing);
    assert!(!f.hearing.ready());
    assert!(!f.hearing.sessions().unwrap().hearing_ready());
    let settings = f.hearing.settings().read().unwrap().clone();
    let status = f.hearing.status(&settings, None);
    assert!(!status.ready);
    assert!(status
        .error
        .as_deref()
        .is_some_and(|e| e.contains("未就绪") && e.contains("Key")));
    let error = f.hearing.load(&no_stage).await.unwrap_err();
    assert!(error.contains("未就绪"), "{error}");
    // 填好 Key 以后不用做任何事就就绪（宿主存了连接 / Key 以后通知重新算一次）
    f.online.ready.store(true, Ordering::SeqCst);
    f.hearing.refresh_ready();
    assert!(f.hearing.ready());
    assert!(f.hearing.sessions().unwrap().hearing_ready());
}

#[tokio::test]
async fn local_model_not_loaded_is_not_ready_and_sessions_refuse_to_begin() {
    let f = fixture(true);
    assert!(!f.hearing.ready());
    assert_eq!(f.hearing.phase(), LocalModelPhase::Unloaded);
    let settings = f.hearing.settings().read().unwrap().clone();
    let status = f.hearing.status(&settings, None);
    assert!(!status.ready);
    assert!(status.asr_local);
    // 没加载过、没失败过：没有原因（外壳的提示是“本地语音识别未启动”）
    assert_eq!(status.error, None);
    // 呼叫、唤醒的会话都从这里开始：没就绪不开麦克风
    let sessions = f.hearing.sessions().unwrap();
    assert!(!sessions.hearing_ready());
    let error = sessions.begin_assistant_wake(5_000).await.unwrap_err();
    assert_eq!(error, NOT_READY_BEGIN);
    assert_eq!(f.local.warmups.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn loading_makes_it_ready_and_unloading_releases_the_engine() {
    let f = fixture(true);
    let stages = Arc::new(Mutex::new(Vec::new()));
    let probe = f.hearing.ready_probe();
    let seen = stages.clone();
    let probe_in_stage = probe.clone();
    let record = move |stage: Stage| {
        // 进度回调时相位已经变了：加载中、卸下中都不就绪
        seen.lock().unwrap().push((stage, probe_in_stage()));
    };
    f.hearing.load(&record).await.unwrap();
    assert_eq!(f.hearing.phase(), LocalModelPhase::Loaded);
    assert!(f.hearing.ready());
    assert!(probe());
    assert!(f.local.resident.load(Ordering::SeqCst), "模型进了内存");
    assert_eq!(f.local.warmups.load(Ordering::SeqCst), 1);
    let loaded = f.hearing.loaded().unwrap();
    assert_eq!(loaded.engine_id, "mock-stream");
    assert_eq!(
        f.local.warmed_with.lock().unwrap()[0],
        loaded.session_config,
        "预热和会话用同一份配置"
    );
    // 已经加载、配置没变：再加载什么都不做
    f.hearing.load(&record).await.unwrap();
    assert_eq!(f.local.warmups.load(Ordering::SeqCst), 1);

    assert!(f.hearing.unload(&record).await.unwrap());
    assert_eq!(f.hearing.phase(), LocalModelPhase::Unloaded);
    assert!(!f.hearing.ready());
    assert!(!probe());
    assert!(
        !f.local.resident.load(Ordering::SeqCst),
        "卸下以后模型内存释放了"
    );
    assert!(f.local.unloads.load(Ordering::SeqCst) >= 1);
    assert_eq!(f.hearing.loaded(), None);
    // 没加载时卸下是幂等的
    assert!(!f.hearing.unload(&record).await.unwrap());
    assert_eq!(
        *stages.lock().unwrap(),
        vec![(Stage::Warmup, false), (Stage::Unload, false)]
    );
}

#[tokio::test]
async fn changing_the_model_while_loaded_needs_a_reload() {
    let f = fixture(true);
    f.hearing.load(&no_stage).await.unwrap();
    let settings = f.hearing.settings().read().unwrap().clone();
    assert!(!f.hearing.reload_needed(&settings));
    {
        let mut settings = f.hearing.settings().write().unwrap();
        settings.engine_options["mock-stream"] = serde_json::json!({ "model": "another" });
    }
    let settings = f.hearing.settings().read().unwrap().clone();
    assert!(f.hearing.reload_needed(&settings));
    let status = f.hearing.status(&settings, None);
    assert!(status.restart_needed);
    assert!(status.ready, "重新加载之前照旧能听（用加载时的那一份）");
    // 再加载 = 卸下 + 加载
    f.hearing.load(&no_stage).await.unwrap();
    assert_eq!(f.local.warmups.load(Ordering::SeqCst), 2);
    assert!(f.local.unloads.load(Ordering::SeqCst) >= 1);
    assert_eq!(f.hearing.loaded().unwrap().model_id, "another");
    let settings = f.hearing.settings().read().unwrap().clone();
    assert!(!f.hearing.reload_needed(&settings));
    // 在线识别没有“重新加载”
    use_online(&f.hearing);
    let settings = f.hearing.settings().read().unwrap().clone();
    assert!(!f.hearing.reload_needed(&settings));
}

#[tokio::test]
async fn changing_hotwords_while_loaded_does_not_require_reload() {
    kotone_core::hotwords::set(vec!["大龙".into()]);
    let f = fixture(true);
    f.hearing.load(&no_stage).await.unwrap();
    let settings = f.hearing.settings().read().unwrap().clone();
    assert!(!f.hearing.reload_needed(&settings));

    // 动态推送新热词列表：不触发需要重载本地模型
    kotone_core::hotwords::set(vec!["大龙".into(), "闪现".into(), "肉山".into()]);
    assert!(!f.hearing.reload_needed(&settings));
    assert!(!f.hearing.status(&settings, None).restart_needed);

    // 但改语言等会话配置依然需要重载
    let mut lang_changed = settings.clone();
    lang_changed.language = "en".into();
    assert!(f.hearing.reload_needed(&lang_changed));
    kotone_core::hotwords::clear_pushed();
}

#[tokio::test]
async fn failed_load_rolls_back_and_keeps_the_reason_until_next_attempt() {
    let f = fixture(true);
    f.local.ready.store(false, Ordering::SeqCst);
    let error = f.hearing.load(&no_stage).await.unwrap_err();
    assert!(error.contains("文件不齐备"), "{error}");
    assert_eq!(f.hearing.phase(), LocalModelPhase::Unloaded);
    assert!(!f.hearing.ready());
    assert_eq!(f.local.warmups.load(Ordering::SeqCst), 0);
    let settings = f.hearing.settings().read().unwrap().clone();
    assert_eq!(f.hearing.status(&settings, None).error, Some(error));
    // 模型下好了再加载：成功，原因清掉
    f.local.ready.store(true, Ordering::SeqCst);
    f.hearing.load(&no_stage).await.unwrap();
    assert!(f.hearing.ready());
    let settings = f.hearing.settings().read().unwrap().clone();
    assert_eq!(f.hearing.status(&settings, None).error, None);
}

/// 就绪只有一份：`ready()`、编排器的就绪判断、外壳钩子读的那个原子量看到的永远一样；设置变了、宿主通知以后
/// 三处一起变，没通知之前三处一起不变（不会一处现场判断、一处读缓存）。
#[tokio::test]
async fn one_cached_ready_is_what_hearing_sessions_and_the_hook_cell_all_see() {
    let cell: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(true)));
    let (local_engine, _local) = fake("mock-stream", true);
    let (online_engine, online) = fake("deepseek-asr", true);
    let mut registry = EngineRegistry::new();
    registry.register(Box::new(local_engine));
    registry.register(Box::new(online_engine));
    let settings = Arc::new(RwLock::new(Settings {
        stt_engine: "mock-stream".into(),
        active_model_id: String::new(),
        ..Settings::default()
    }));
    let engines = Arc::new(registry);
    let audio: Arc<dyn AudioBackend> = Arc::new(NoopPorts);
    let hearing = Hearing::with_ready_cell(settings.clone(), engines.clone(), audio.clone(), cell);
    let orchestrator =
        Orchestrator::new(settings.clone(), engines, audio, Arc::new(NoopPorts)).into_arc();
    hearing.attach_sessions(orchestrator);
    let probe = hearing.ready_probe();
    let sessions = hearing.sessions().unwrap().clone();
    let all = || {
        [
            hearing.ready(),
            probe(),
            sessions.hearing_ready(),
            cell.load(Ordering::SeqCst),
        ]
    };
    // 建的时候就算了一次：本地识别没加载，钩子那个原子量也跟着写成没就绪
    assert_eq!(all(), [false; 4]);

    // 换成在线识别（有 Key）：宿主通知之前谁都还是旧值，通知以后一起就绪
    model::set_active_in(
        &mut settings.write().unwrap(),
        "deepseek-asr",
        "deepseek-asr",
    )
    .unwrap();
    assert_eq!(all(), [false; 4]);
    assert!(hearing.refresh_ready());
    assert_eq!(all(), [true; 4]);

    // 删了 Key（宿主存 / 删连接以后通知）：一起变成没就绪
    online.ready.store(false, Ordering::SeqCst);
    assert_eq!(all(), [true; 4], "没通知之前不现场判断");
    assert!(!hearing.refresh_ready());
    assert_eq!(all(), [false; 4]);

    // 换回本地识别再加载：加载自己会重新算，不用通知
    {
        let mut settings = settings.write().unwrap();
        settings.stt_engine = "mock-stream".into();
        settings.active_model_id.clear();
    }
    hearing.refresh_ready();
    assert_eq!(all(), [false; 4]);
    hearing.load(&no_stage).await.unwrap();
    assert_eq!(all(), [true; 4]);
    hearing.unload(&no_stage).await.unwrap();
    assert_eq!(all(), [false; 4]);
}

/// 在线识别的就绪在热路径上不碰引擎、不读盘：`ready()`、编排器开会话前的判断、组装状态都只读缓存；
/// 只有重新算的那一次问引擎，问的也是“照内存里的设置判断”（`ready_with`），不走读 config.json 的 `is_ready`。
#[tokio::test]
async fn online_ready_on_the_hot_path_never_reads_settings_from_disk() {
    let f = fixture(true);
    use_online(&f.hearing);
    assert_eq!(
        f.online.memory_checks.load(Ordering::SeqCst),
        1,
        "通知以后算了一次"
    );
    let sessions = f.hearing.sessions().unwrap();
    let probe = f.hearing.ready_probe();
    let settings = f.hearing.settings().read().unwrap().clone();
    for _ in 0..100 {
        assert!(f.hearing.ready());
        assert!(probe());
        assert!(sessions.hearing_ready());
        assert!(f.hearing.status(&settings, None).ready);
        assert_eq!(f.hearing.not_ready_reason(&settings), None);
    }
    assert_eq!(
        f.online.disk_checks.load(Ordering::SeqCst),
        0,
        "没走读盘的 is_ready"
    );
    assert_eq!(
        f.online.memory_checks.load(Ordering::SeqCst),
        1,
        "热路径上没再问引擎"
    );
    assert_eq!(f.local.disk_checks.load(Ordering::SeqCst), 0);
}

/// 真的在线引擎（DeepSeek）照内存里的设置判断：有没有 DeepSeek 连接看的是传进来的那份，不是磁盘上的 config.json
/// （两个方向都试：要是读了盘，总有一个方向对不上）。
#[test]
fn the_real_deepseek_engine_judges_by_the_settings_in_memory() {
    let mut registry = EngineRegistry::new();
    registry.register(Box::new(crate::remote_openai::RemoteDeepseekEngine));
    let mut settings = Settings::default();
    model::set_active_in(&mut settings, "deepseek-asr", "deepseek-asr").unwrap();
    settings.connections.clear();
    let settings = Arc::new(RwLock::new(settings));
    let audio: Arc<dyn AudioBackend> = Arc::new(NoopPorts);
    let hearing = Hearing::new(settings.clone(), Arc::new(registry), audio);
    assert!(!hearing.ready(), "内存里没有 DeepSeek 连接");
    settings
        .write()
        .unwrap()
        .connections
        .push(kotone_core::connection::Connection {
            id: "ds".into(),
            display_name: "DeepSeek".into(),
            kind: Default::default(),
            provider: "deepseek".into(),
            base_url: "https://api.deepseek.com".into(),
            model: "deepseek-chat".into(),
        });
    assert!(!hearing.ready(), "存了连接、还没通知：照旧");
    assert!(hearing.refresh_ready(), "内存里有 DeepSeek 连接就就绪");
    settings.write().unwrap().connections.clear();
    assert!(!hearing.refresh_ready());
}

/// ADR 057 第 2 期：`hearing.status` 整份发到事件总线上（外部 Agent 从对外事件流读），每个字段都要在事件目录里登记
/// （开发模式下总线照目录查 Schema，多出来的字段会让这件事发不出去）。
#[test]
fn every_status_field_is_in_the_event_catalog() {
    let status = HearingStatus {
        ready: true,
        phase: "loaded".into(),
        restart_needed: false,
        engine_id: Some("e".into()),
        engine_name: Some("引擎".into()),
        model_id: Some("m".into()),
        stage: Some("warmup".into()),
        asr_local: true,
        error: Some("x".into()),
        listen_model_id: Some("m".into()),
        listen_online: false,
        listen_error: Some("y".into()),
    };
    let data = serde_json::to_value(&status).unwrap();
    kotone_core::catalog::EventCatalog::generic()
        .info("hearing.status")
        .unwrap()
        .check_data("hearing.status", &data)
        .unwrap();
}
