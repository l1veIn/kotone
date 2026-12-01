use super::*;

struct NoopPorts;

impl AudioBackend for NoopPorts {
    fn start(&self, _: &str) -> Result<crate::hearing::audio::AudioHandle, String> {
        Err("audio must not open in an admission test".into())
    }
}

impl Emitter for NoopPorts {
    fn emit(&self, _: &str, _: serde_json::Value) {}
}

fn admission_test_orchestrator() -> Arc<Orchestrator> {
    Orchestrator::new(
        Arc::new(RwLock::new(Settings::default())),
        Arc::new(EngineRegistry::new()),
        Arc::new(NoopPorts),
        Arc::new(NoopPorts),
    )
    .into_arc()
}

#[tokio::test]
async fn automatic_end_rechecks_generation_after_waiting_for_state_lock() {
    let orch = admission_test_orchestrator();
    {
        let mut inner = orch.inner.lock().unwrap();
        inner.gen = 4;
        inner.state = OrchestratorState::Listening;
    }
    let guard = orch.op.lock().await;
    let old = orch.clone();
    let ending = tokio::spawn(async move { old.end_inner(Some(4), None).await });
    tokio::task::yield_now().await;
    assert!(!ending.is_finished());
    // Model cancel + a new capture winning the lock before an old VAD/release callback.
    orch.inner.lock().unwrap().gen = 6;
    drop(guard);
    ending.await.unwrap().unwrap();
    assert_eq!(orch.state(), OrchestratorState::Listening);
    assert_eq!(orch.inner.lock().unwrap().gen, 6);
}

#[tokio::test]
async fn queued_audio_error_cannot_abort_replacement_capture() {
    let orch = admission_test_orchestrator();
    let lock = orch.op.lock().await;
    {
        let mut inner = orch.inner.lock().unwrap();
        inner.gen = 4;
        inner.state = OrchestratorState::Listening;
    }
    let old = orch.clone();
    let aborting = tokio::spawn(async move {
        old.abort_with_code("录音已中断", "AUDIO_DEVICE_ERROR", Some(4))
            .await;
    });
    tokio::task::yield_now().await;
    assert!(!aborting.is_finished());
    orch.inner.lock().unwrap().gen = 6;
    drop(lock);
    aborting.await.unwrap();
    let inner = orch.inner.lock().unwrap();
    assert_eq!(inner.state, OrchestratorState::Listening);
    assert_eq!(inner.gen, 6);
}

#[tokio::test]
async fn queued_old_hotkey_actions_cannot_end_or_cancel_a_new_session() {
    for action in 0..2 {
        let orch = admission_test_orchestrator();
        {
            let mut inner = orch.inner.lock().unwrap();
            inner.gen = 4;
            inner.state = OrchestratorState::Listening;
        }
        let ticket = orch.hotkey_input_ticket();
        let guard = orch.op.lock().await;
        let old = orch.clone();
        let task = tokio::spawn(async move {
            match action {
                0 => old.cancel_inner(Some(ticket), Some(4)).await,
                _ => {
                    old.end_inner(Some(4), Some(ticket)).await.unwrap();
                }
            }
        });
        tokio::task::yield_now().await;
        assert!(!task.is_finished());
        orch.invalidate_hotkey_inputs();
        {
            let mut inner = orch.inner.lock().unwrap();
            inner.gen = 6;
            inner.state = OrchestratorState::Listening;
        }
        drop(guard);
        task.await.unwrap();
        assert_eq!(orch.state(), OrchestratorState::Listening);
        assert_eq!(orch.inner.lock().unwrap().gen, 6);
    }
}

#[test]
fn input_configuration_guard_rejects_all_active_phases() {
    let orch = admission_test_orchestrator();
    for state in [
        OrchestratorState::Listening,
        OrchestratorState::Transcribing,
        OrchestratorState::Processing,
    ] {
        orch.inner.lock().unwrap().state = state;
        assert!(orch.try_input_configuration_guard().is_err());
    }
    for state in [
        OrchestratorState::Idle,
        OrchestratorState::Success,
        OrchestratorState::Error,
    ] {
        orch.inner.lock().unwrap().state = state;
        let guard = orch.try_input_configuration_guard().unwrap();
        assert!(orch.op.try_lock().is_err());
        drop(guard);
    }
}

/// 热词端到端链路的 core 段：profile.hotwords 原样进 SessionConfig
/// （stt 段见 online_transducer 的 format_hotwords 测试）
#[test]
fn session_config_carries_profile_hotwords() {
    let settings = Settings::default();
    let profile = GameProfile::builtin_lol();
    let cfg = build_session_config(&settings, "sherpa-onnx-x-asr-zh-en", &profile);
    assert_eq!(cfg.hotwords, profile.hotwords);
    assert!(cfg.hotwords.contains(&"打野".to_string()));
    assert_eq!(cfg.language, "zh");
    assert_eq!(
        cfg.hotwords_score, settings.hotwords_score,
        "热词权重原样携带"
    );
}

#[test]
fn session_config_carries_custom_hotwords_score() {
    let settings = Settings {
        hotwords_score: 1.5,
        ..Settings::default()
    };
    let generic = GameProfile::builtin_generic();
    let cfg = build_session_config(&settings, "sherpa-onnx-x-asr-zh-en", &generic);
    assert_eq!(cfg.hotwords_score, 1.5);
}

#[test]
fn session_config_merges_model_schema_values() {
    let mut settings = Settings {
        active_model_id: "sense-voice-zh-en-ja-ko-yue-2024-07-17".into(),
        ..Settings::default()
    };
    settings.model_configs.insert(
        "sense-voice-zh-en-ja-ko-yue-2024-07-17".into(),
        serde_json::json!({ "language": "yue" }),
    );
    let cfg = build_session_config(
        &settings,
        "sherpa-onnx-sensevoice",
        &GameProfile::builtin_generic(),
    );
    assert_eq!(cfg.options["language"], "yue");
}

#[test]
fn session_config_options_fallback_null() {
    let mut settings = Settings::default();
    settings.engine_options["sherpa-onnx-x-asr-zh-en"]["provider"] = serde_json::json!("cpu");
    let generic = GameProfile::builtin_generic();
    let cfg = build_session_config(&settings, "sherpa-onnx-x-asr-zh-en", &generic);
    assert_eq!(cfg.options["provider"], "cpu");
    assert!(cfg.hotwords.is_empty(), "generic 无热词");
    // 未配置的引擎 → 空对象（可再合并模型 configSchema）
    let cfg2 = build_session_config(&settings, "mock-stream", &generic);
    assert!(cfg2.options.as_object().is_some_and(|o| o.is_empty()));
}

/// “呼叫要开始”的位置（ADR 056 第 4 期审查后）：占位计数的锁中毒了，呼叫照样能占位、放开（`Drop` 里不 panic）；“听一句”
/// 开麦里 panic 了，“正在开麦”的登记也跟着撤掉，之后的占位不会一直等。
#[test]
fn a_poisoned_call_lock_still_lets_calls_take_and_release_the_place() {
    let orch = admission_test_orchestrator();
    let poisoner = orch.clone();
    let _ = std::thread::spawn(move || {
        let _guard = poisoner.calls.lock().unwrap();
        panic!("拿着占位计数的锁时出错");
    })
    .join();
    assert!(orch.calls.is_poisoned());
    {
        let _hold = orch.hold_call();
        let _reserved = orch.reserve_call();
        assert_eq!(orch.calls().waiting, 2);
        assert!(orch.start_opening().is_none(), "有人占着：“听一句”不开麦");
    }
    assert_eq!(orch.calls().waiting, 0, "放开了");
    // 开麦里 panic：登记撤掉、等着的被叫醒
    let opener = orch.clone();
    let _ = std::thread::spawn(move || {
        let _opening = opener.start_opening().expect("没人占位，可以开麦");
        panic!("开麦里出错");
    })
    .join();
    assert!(!orch.calls().opening);
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let caller = orch.clone();
    std::thread::spawn(move || {
        let reserved = caller.reserve_call();
        drop(reserved);
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("占位不会一直等");
    // 正在开麦时来的占位等它开完
    let opening = orch.start_opening().unwrap();
    let caller = orch.clone();
    let (took_tx, took_rx) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let _reserved = caller.reserve_call();
        let _ = took_tx.send(());
    });
    assert!(
        took_rx.recv_timeout(Duration::from_millis(200)).is_err(),
        "开麦期间占不上"
    );
    drop(opening);
    took_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("开完麦就占上了");
    waiter.join().unwrap();
    assert_eq!(orch.calls().waiting, 0);
}
