//! ADR 067“用量按来源记”：自动化的“听一句”期间的在线识别记给那条自动化；编排器回到空闲以后，别的识别（同传、她的
//! “耳朵”……）不再记给它。走编排器真的生命周期：开始听 → 识别 → 空闲 → 再来一条识别。
//!
//! 进程里的用量账本只能开一次（`usage::enable`），别的测试也会开 / 关“听一句”，所以单独一个测试文件、只有一个测试。

use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use kotone_core::catalog::caller::{Author, Caller};
use kotone_core::listen_once::{ListenArgs, Until};
use kotone_core::settings::Settings;
use kotone_core::usage::{UsageKind, UsageLedger};
use kotone_stt::hearing::audio::{AudioBackend, AudioHandle};
use kotone_stt::hearing::orchestrator::{Emitter, ListenRequest, Orchestrator, OrchestratorState};
use kotone_stt::hearing::stt::{
    EngineCapabilities, EngineRegistry, SessionConfig, SttEngine, SttEvent, SttSession, Transcript,
};
use kotone_stt::hearing::Hearing;
use tokio::sync::mpsc;

/// 10 倍速推送假音频。
struct MockAudioBackend;

impl AudioBackend for MockAudioBackend {
    fn start(&self, _device_id: &str) -> Result<AudioHandle, String> {
        let (pcm_tx, pcm_rx) = mpsc::unbounded_channel::<Vec<f32>>();
        let (level_tx, level_rx) = mpsc::unbounded_channel::<f32>();
        tokio::spawn(async move {
            loop {
                if pcm_tx.send(vec![0.1f32; 800]).is_err() || level_tx.send(0.1).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        Ok(AudioHandle::detached(pcm_rx, level_rx))
    }
}

/// 脚本化的静音判停：前 n 帧在说，之后一直静音。
struct ScriptVad {
    speech: usize,
    idx: usize,
}

impl kotone_stt::hearing::vad::Vad for ScriptVad {
    fn push_frame(&mut self, _frame: &[f32]) -> Result<bool, String> {
        self.idx += 1;
        Ok(self.idx <= self.speech)
    }
    fn reset(&mut self) {
        self.idx = 0;
    }
}

struct NoEmitter;

impl Emitter for NoEmitter {
    fn emit(&self, _event: &str, _payload: serde_json::Value) {}
}

/// 像在线识别一样：识别完记一笔用量（`remote_openai` 就是在识别的那一刻记的）。
struct BilledEngine;

impl SttEngine for BilledEngine {
    fn id(&self) -> &'static str {
        "billed"
    }
    fn display_name(&self) -> &str {
        "记账的识别"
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
        true
    }
    fn start_session(
        &self,
        _cfg: &SessionConfig,
        _events: mpsc::UnboundedSender<SttEvent>,
    ) -> Result<Box<dyn SttSession>, String> {
        Ok(Box::new(Billed))
    }
}

struct Billed;

impl SttSession for Billed {
    fn push_audio(&mut self, _pcm: &[f32]) -> Result<(), String> {
        Ok(())
    }
    fn finalize(self: Box<Self>) -> Result<Transcript, String> {
        kotone_core::usage::record_asr("deepseek", "listen-once", 1_000);
        Ok(Transcript {
            text: "买眼".into(),
            latency_ms: 1,
        })
    }
    fn cancel(&mut self) {}
}

#[tokio::test]
async fn a_listen_stops_being_billed_to_the_automation_once_idle() {
    let dir = tempfile::tempdir().unwrap();
    let ledger = dir.path().join("usage.jsonl");
    kotone_core::usage::enable(&ledger);

    let settings = Settings {
        stt_engine: "billed".into(),
        active_profile_id: None, // 不碰真的 ~/.kotone
        vad_silence_ms: 210,     // 7 帧静音即判停（测试快进）
        ..Settings::default()
    };
    let settings = Arc::new(RwLock::new(settings));
    let mut engines = EngineRegistry::new();
    engines.register(Box::new(BilledEngine));
    let engines = Arc::new(engines);
    let audio: Arc<dyn AudioBackend> = Arc::new(MockAudioBackend);
    let mut orch = Orchestrator::new(
        settings.clone(),
        engines.clone(),
        audio.clone(),
        Arc::new(NoEmitter),
    );
    orch.vad_factory = Some(Arc::new(|_| {
        Ok(Box::new(ScriptVad { speech: 20, idx: 0 }) as Box<dyn kotone_stt::hearing::vad::Vad>)
    }));
    let orch = orch.into_arc();
    let hearing = Arc::new(Hearing::new(settings, engines, audio));
    hearing.attach_sessions(orch.clone());
    hearing.load(&|_| {}).await.expect("假引擎加载");

    // 1. 自动化“听一句”：说完自动停，识别的那一笔记给它
    let automation = Caller::automation("voice-input", Author::Player);
    let args = ListenArgs::check(Some(Until::Silence.as_str()), Some(5.0), Vec::new()).unwrap();
    let request = ListenRequest::new(&args, "自动化：语音输入").with_source(automation.clone());
    let heard = hearing.listen_once(request).await.unwrap();
    assert!(!heard.cancelled, "{heard:?}");
    assert_eq!(heard.text, "买眼");
    let start = Instant::now();
    while orch.state() != OrchestratorState::Idle {
        assert!(start.elapsed() < Duration::from_secs(3), "没回到空闲");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // 2. 回到空闲以后又来一条识别（同传、她的“耳朵”那样不经编排器的）：不再记给那条自动化
    kotone_core::usage::record_asr("deepseek", "later", 500);

    let records = UsageLedger::new(&ledger).read_since(0);
    let asr: Vec<_> = records
        .iter()
        .filter(|r| r.kind == Some(UsageKind::Asr))
        .collect();
    assert_eq!(asr.len(), 2, "{records:?}");
    assert_eq!(asr[0].model, "listen-once");
    assert_eq!(asr[0].source, Some(automation.clone()));
    assert_eq!(asr[1].model, "later");
    assert_ne!(
        asr[1].source,
        Some(automation),
        "空闲以后的识别不归那条自动化"
    );
    assert_eq!(asr[1].source, Some(Caller::companion()));
}
