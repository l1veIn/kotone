//! 说话队列桌面那一半的测试：以前 `companion/assistant.rs` 里播报锁、插件的话、推送的语音那几条跟着挪过来
//! （播报锁换成了队列的一轮），加上 ADR 061 的打断、合并、停下。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use kotone_core::cancel::CancellationToken;
use kotone_core::catalog::Caller;
use kotone_core::output::{Offer, Refused, SpeechQueueConfig};
use kotone_core::speech::{SpeechOutput, SpeechRequest};

use super::fakes::{PlayingSpeaker, TestSpeaker};
use super::*;

struct Cleanup(Arc<AtomicBool>);

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn request(text: &str) -> SpeechRequest {
    SpeechRequest {
        text: text.into(),
        voice_id: None,
        volume: 80,
        rate: 0,
    }
}

/// 一个队列（掐掉时停的是被掐那一轮自己用的扬声器）。
fn runtime_for(_speaker: &Arc<PlayingSpeaker>) -> Arc<SpeechRuntime> {
    SpeechRuntime::new(SpeechQueueConfig::default())
}

/// 别人说一句、由队列念（`SpeechRuntime::say`；`plugin()` 是能合并的别人的话，像推送的语音）。插件 `Host::say` 的那一句
/// 不合并、轮到前再查开关，见 `a_queued_plugin_line_is_withdrawn_when_the_plugin_is_switched_off`。
fn says(
    runtime: &Arc<SpeechRuntime>,
    speaker: &Arc<PlayingSpeaker>,
    offer: Offer,
) -> tokio::task::JoinHandle<Said> {
    let runtime = runtime.clone();
    let speaker: Arc<dyn SpeechOutput> = speaker.clone();
    tokio::spawn(async move {
        let text = offer.text.clone();
        runtime.say(offer, speaker, request(&text), |_| {}).await
    })
}

fn plugin(text: &str) -> Offer {
    Offer::others(Caller::plugin("voice-chat"), "插件 · voice-chat", text, 1).mergeable(true)
}

fn plugin_says(
    runtime: &Arc<SpeechRuntime>,
    speaker: &Arc<PlayingSpeaker>,
) -> tokio::task::JoinHandle<Result<(), Unspoken>> {
    let runtime = runtime.clone();
    let speaker: Arc<dyn SpeechOutput> = speaker.clone();
    tokio::spawn(async move {
        runtime
            .say(plugin("我去拿龙了"), speaker, request("我去拿龙了"), |_| {})
            .await
            .result
    })
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(3), "等不到：{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ---------- 停下（以前的 OutputCancellation） ----------

#[tokio::test]
async fn stop_interrupts_output_waiting_for_capture_and_runs_cleanup() {
    let cancel = CancellationToken::default();
    let cleaned = Arc::new(AtomicBool::new(false));
    let (ready, started) = tokio::sync::oneshot::channel();
    let output_cancel = cancel.clone();
    let cleanup = cleaned.clone();
    let task = tokio::spawn(async move {
        until_output_stopped(&output_cancel, async {
            let _cleanup = Cleanup(cleanup);
            let _ = ready.send(());
            std::future::pending::<Result<(), String>>().await
        })
        .await
    });
    started.await.unwrap();
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.unwrap_err(), "提醒输出已停止");
    assert!(cleaned.load(Ordering::SeqCst));
}

#[tokio::test]
async fn stop_wins_over_ready_speech_failure_without_showing_fallback() {
    let cancel = CancellationToken::default();
    let output_cancel = cancel.clone();
    let fallback = Arc::new(AtomicBool::new(false));
    let visible = fallback.clone();
    let (ready, started) = tokio::sync::oneshot::channel();
    let (failure, failed) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        until_output_stopped(&output_cancel, async {
            let _ = ready.send(());
            failed.await.unwrap();
            visible.store(true, Ordering::SeqCst);
            Err::<(), _>("播报已取消".to_string())
        })
        .await
    });
    started.await.unwrap();
    cancel.cancel();
    failure.send(()).unwrap();
    assert_eq!(task.await.unwrap().unwrap_err(), "提醒输出已停止");
    assert!(!fallback.load(Ordering::SeqCst));
}

#[tokio::test]
async fn ordinary_output_failure_is_preserved() {
    let cancel = CancellationToken::default();
    let result = until_output_stopped(&cancel, async {
        Err::<(), _>("语音设备不可用".to_string())
    })
    .await;
    assert_eq!(result.unwrap_err(), "语音设备不可用");
}

#[tokio::test]
async fn stopping_current_output_allows_the_next_reminder() {
    let runtime = SpeechRuntime::new(SpeechQueueConfig::default());
    let current = runtime.hold(Offer::her("打野有闪了。")).await.unwrap();
    let current_token = current.stop_token().clone();
    drop(runtime.stop_current());
    assert!(current_token.is_cancelled());
    drop(current);
    let next = runtime.hold(Offer::her("该打小龙了。")).await.unwrap();
    let result = until_output_stopped(next.stop_token(), async { Ok(()) }).await;
    assert!(result.is_ok());
    assert!(current_token.is_cancelled());
}

#[tokio::test]
async fn stopped_output_cannot_commit_a_late_visual_fallback() {
    let runtime = SpeechRuntime::new(SpeechQueueConfig::default());
    let current = runtime.hold(Offer::her("打野有闪了。")).await.unwrap();
    drop(runtime.stop_current());
    assert!(current
        .stop_token()
        .run_if_active(|| panic!("a stopped reminder must not show a fallback"))
        .is_none());
    drop(current);
    let next = runtime.hold(Offer::her("该打小龙了。")).await.unwrap();
    assert_eq!(
        next.stop_token().run_if_active(|| "next reminder"),
        Some("next reminder")
    );
}

#[tokio::test]
async fn stopped_output_cannot_queue_voice_after_the_engine_was_purged() {
    let runtime = SpeechRuntime::new(SpeechQueueConfig::default());
    let current = runtime.hold(Offer::her("打野有闪了。")).await.unwrap();
    let speaker = Arc::new(TestSpeaker::default());
    {
        let _stop = runtime.stop_current();
        speaker.cancel().unwrap();
    }
    let captures = AtomicUsize::new(0);
    let not_cut = AtomicBool::new(false);
    assert!(queue_speech(
        speaker.clone(),
        request("打野有闪了。"),
        &captures,
        current.stop_token(),
        &not_cut
    )
    .is_err());
    assert_eq!(speaker.spoken.load(Ordering::SeqCst), 0);
    drop(current);
    let next = runtime.hold(Offer::her("打野有闪了。")).await.unwrap();
    queue_speech(
        speaker.clone(),
        request("打野有闪了。"),
        &captures,
        next.stop_token(),
        &not_cut,
    )
    .unwrap()
    .await
    .unwrap()
    .unwrap();
    assert_eq!(speaker.spoken.load(Ordering::SeqCst), 1);
}

// ---------- 插件经宿主出声（`Host::say`，游戏语音“说给队友”时玩家这边听的那一遍）、推送的语音 ----------

#[tokio::test]
async fn plugin_speech_waits_until_she_has_finished() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    // 她正在说（边生成边念的回答、整段念的话、填充话都拿着这一轮）
    let her_words = runtime.hold(Offer::her("先出无尽")).await.unwrap();
    let plugin = plugin_says(&runtime, &speaker);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        speaker.started(),
        0,
        "她还在说：插件的话要排在她后面，不能两段同时放"
    );
    drop(her_words);
    eventually("轮到插件的话", || speaker.started() == 1).await;
    speaker.release();
    plugin.await.unwrap().unwrap();
}

/// 推送的语音（`expires` 5 秒，这里用 150 毫秒）：她一直在说，到期限还没轮到就不放了（过时了），不叠在她的话上，也不占着
/// 队列；期限前轮到了照常放。
#[tokio::test]
async fn a_push_voice_that_waits_past_its_deadline_is_dropped() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let her_words = runtime.hold(Offer::her("先出无尽")).await.unwrap();
    let push = |expires: Duration| {
        plugin("中间那个")
            .expires(Some(expires))
            .fallback(false)
            .key("push:lol:augment")
    };
    let late = says(&runtime, &speaker, push(Duration::from_millis(150)))
        .await
        .unwrap();
    assert_eq!(late.result, Err(Unspoken::TooLate));
    assert_eq!(speaker.started(), 0, "过时了：一个字都不放");
    drop(her_words);
    // 她说完了、期限还没到：照常放
    let on_time = says(&runtime, &speaker, push(Duration::from_secs(5)));
    eventually("轮到推送的语音", || speaker.started() == 1).await;
    speaker.release();
    assert_eq!(on_time.await.unwrap().result, Ok(()));
}

#[tokio::test]
async fn her_next_words_wait_for_plugin_speech() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let plugin = plugin_says(&runtime, &speaker);
    eventually("插件的话开始放", || speaker.started() == 1).await;
    // 她要开口了（边生成边念的回答第一个字到了就排队拿这一轮）
    let her_turn =
        tokio::time::timeout(Duration::from_millis(200), runtime.hold(Offer::her("好"))).await;
    assert!(
        her_turn.is_err(),
        "插件的话还在放：她下一句要等它放完，不能叠在一起（她的话也不掐掉正在念的）"
    );
    speaker.release();
    plugin.await.unwrap().unwrap();
    assert!(!runtime.busy(), "放完了就让出来");
}

/// 插件用她的声音在放：说话队列忙（`plugin_speech_counts_as_her_voice` 在 `companion/assistant.rs`：忙就算她在出声）。
#[tokio::test]
async fn plugin_speech_keeps_the_queue_busy() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    assert!(!runtime.busy());
    let plugin = plugin_says(&runtime, &speaker);
    eventually("插件的话开始放", || speaker.started() == 1).await;
    assert!(runtime.busy());
    speaker.release();
    plugin.await.unwrap().unwrap();
    assert!(!runtime.busy());
}

#[tokio::test]
async fn plugin_speech_is_not_dropped_when_the_speech_queue_is_full() {
    let speaker = PlayingSpeaker::queue_full_for(2);
    let runtime = runtime_for(&speaker);
    speaker.release();
    let result = plugin_says(&runtime, &speaker).await.unwrap();
    assert_eq!(result, Ok(()), "队列满了稍等再放，不丢");
    assert_eq!(speaker.finished(), 1);
}

/// 玩家按着呼叫键（麦克风在收音）时插件的话不出声，松开才放。
#[tokio::test]
async fn plugin_speech_waits_for_the_microphone() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    speaker.release();
    runtime.capture_started();
    let plugin = plugin_says(&runtime, &speaker);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        speaker.started(),
        0,
        "麦克风开着：先不出声，免得把她的声音录成玩家说的"
    );
    runtime.capture_ended();
    plugin.await.unwrap().unwrap();
    assert_eq!(speaker.started(), 1);
}

#[tokio::test]
async fn stopping_her_also_stops_plugin_speech() {
    // 还在等麦克风关：停下就不放了（它是轮到的那一句）
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    runtime.capture_started();
    let waiting = plugin_says(&runtime, &speaker);
    tokio::time::sleep(Duration::from_millis(400)).await;
    drop(runtime.stop_current());
    assert_eq!(waiting.await.unwrap(), Err(Unspoken::Stopped));
    assert_eq!(speaker.started(), 0);
    // 正在放：停下就停（不算“没放出来”，不改用弹幕）
    runtime.capture_ended();
    let playing = plugin_says(&runtime, &speaker);
    eventually("插件的话开始放", || speaker.started() == 1).await;
    drop(runtime.stop_current());
    let stopped = playing.await.unwrap();
    assert_eq!(stopped, Err(Unspoken::Stopped));
    assert!(!stopped.unwrap_err().falls_back());
    assert_eq!(speaker.finished(), 0);
    assert!(!runtime.busy());
}

#[tokio::test]
async fn plugin_speech_stops_when_the_caller_gives_up() {
    // 插件不等了（游戏语音停下时丢掉还在排队、正在放的那一遍）
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let playing = plugin_says(&runtime, &speaker);
    eventually("插件的话开始放", || speaker.started() == 1).await;
    playing.abort();
    eventually("语音被停下", || speaker.generation() > 0).await;
    assert_eq!(speaker.finished(), 0);
    eventually("这一轮让出来", || !runtime.busy()).await;
}

#[tokio::test]
async fn a_failure_other_than_a_stop_is_reported() {
    let speaker = PlayingSpeaker::queue_full_for(usize::MAX);
    let runtime = runtime_for(&speaker);
    let result = plugin_says(&runtime, &speaker).await.unwrap();
    assert_eq!(
        result,
        Err(Unspoken::Failed("本地语音队列已满或服务已停止".into())),
        "一直满（服务停了）：等一会儿还是不行就说出来，宿主改用弹幕、告诉插件"
    );
    assert!(result.unwrap_err().falls_back());
}

#[tokio::test]
async fn capture_prevents_voice_admission_without_stopping_visual_output() {
    let output = CancellationToken::default();
    let speaker = Arc::new(TestSpeaker::default());
    let result = queue_speech(
        speaker.clone(),
        request("打野有闪了。"),
        &AtomicUsize::new(1),
        &output,
        &AtomicBool::new(false),
    );
    assert!(result.unwrap_err().contains("录音已开始"));
    assert_eq!(speaker.spoken.load(Ordering::SeqCst), 0);
    assert!(output.run_if_active(|| "visual fallback").is_some());
}

// ---------- ADR 061 第 3 期：插件的话排着时插件被关掉 ----------

/// 插件 `Host::say` 的话排在别人后面时插件被关掉了：轮到开口前再查一次（`say_unless`），不念、不改弹幕；插件开着时照念。
/// 插件的话不合并（合并进别人领头的那句就问不到它了）。
#[tokio::test]
async fn a_queued_plugin_line_is_withdrawn_when_the_plugin_is_switched_off() {
    use crate::foundation::output::deliver::plugin_offer;
    let caller = Caller::plugin("game-voice");
    let offer = plugin_offer(&caller, "我去拿龙了");
    assert!(!offer.mergeable, "插件的话不和别人的合并");
    assert_eq!(offer.source, "插件 · game-voice");

    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    // 别人正在念，插件的话排着
    let first = says(
        &runtime,
        &speaker,
        Offer::others(
            Caller::automation("报时", kotone_core::catalog::caller::Author::Player),
            "自动化 · 报时",
            "十点了",
            1,
        ),
    );
    eventually("别人那句开始放", || speaker.started() == 1).await;
    let plugin_on = Arc::new(AtomicBool::new(true));
    let queued = {
        let (runtime, speaker) = (runtime.clone(), speaker.clone() as Arc<dyn SpeechOutput>);
        let on = plugin_on.clone();
        tokio::spawn(async move {
            runtime
                .say_unless(
                    offer,
                    speaker,
                    request("我去拿龙了"),
                    |_| {},
                    move || {
                        (!on.load(Ordering::SeqCst)).then(|| "「游戏语音」插件关着".to_string())
                    },
                )
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    plugin_on.store(false, Ordering::SeqCst); // 排着时玩家关了插件
    speaker.release();
    assert_eq!(first.await.unwrap().result, Ok(()));
    let said = queued.await.unwrap();
    assert_eq!(
        said.result,
        Err(Unspoken::Withdrawn("「游戏语音」插件关着".into()))
    );
    assert!(!said.result.unwrap_err().falls_back(), "不改弹幕");
    assert_eq!(speaker.texts(), ["十点了"], "插件的话没念");
    assert!(!runtime.busy(), "撤回的那一轮让出来了");

    // 插件开着：照念
    let on = says(&runtime, &speaker, plugin_offer(&caller, "我去拿龙了"));
    assert_eq!(on.await.unwrap().result, Ok(()));
    assert_eq!(speaker.texts(), ["十点了", "我去拿龙了"]);
}

// ---------- ADR 061：打断、她的话、唤醒应答、合并、停下 ----------

/// urgency 3 掐掉正在念的 urgency 1 插件话：被掐掉的改弹幕（由它自己领头的那句改），不再重念；urgency 3 接着说。
#[tokio::test]
async fn an_urgent_line_cuts_a_low_plugin_line_which_falls_back() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let low = says(&runtime, &speaker, plugin("对面打野六级了"));
    eventually("低紧急度那句开始放", || speaker.started() == 1).await;
    let urgent = says(
        &runtime,
        &speaker,
        Offer::others(Caller::plugin("lol"), "插件 · lol", "对面打野来下路了", 3),
    );
    let low = low.await.unwrap();
    assert_eq!(low.result, Err(Unspoken::Cut));
    assert!(low.led && low.result.as_ref().unwrap_err().falls_back());
    eventually("高紧急度那句开始放", || speaker.started() == 2).await;
    speaker.release();
    assert_eq!(urgent.await.unwrap().result, Ok(()));
    assert_eq!(speaker.texts(), ["对面打野六级了", "对面打野来下路了"]);
    assert_eq!(speaker.finished(), 1, "被掐掉的那句不再重念");
    // 最近的输出（给 ADR 073 的 output.recent）记着被掐掉的和念完的，带来源
    let recent: Vec<_> = runtime
        .recent()
        .into_iter()
        .map(|r| (r.source, r.text, r.what))
        .collect();
    use kotone_core::output::RecentWhat;
    assert_eq!(
        recent,
        [
            (
                "插件 · voice-chat".to_string(),
                "对面打野六级了".to_string(),
                RecentWhat::Cut
            ),
            (
                "插件 · lol".to_string(),
                "对面打野来下路了".to_string(),
                RecentWhat::Spoken
            ),
        ]
    );
}

/// urgency 3 不掐她的回答；urgency 1 什么都不掐。
#[tokio::test]
async fn her_words_and_low_lines_are_never_cut() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let her = runtime.hold(Offer::her("先出无尽")).await.unwrap();
    let urgent = says(
        &runtime,
        &speaker,
        Offer::others(Caller::plugin("lol"), "插件 · lol", "对面打野来下路了", 3),
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!her.was_cut() && !her.stop_token().is_cancelled());
    assert_eq!(speaker.started(), 0, "等她说完");
    drop(her);
    eventually("她说完才轮到", || speaker.started() == 1).await;
    // 正在念 urgency 3 的那句：urgency 1 来了不掐（也不掐 urgency 0）
    let low = says(&runtime, &speaker, plugin("大龙刷新了"));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(speaker.started(), 1);
    speaker.release();
    assert_eq!(urgent.await.unwrap().result, Ok(()));
    assert_eq!(low.await.unwrap().result, Ok(()));
}

/// 唤醒应答照旧掐掉正在念的（她的话、别人的话），马上说；玩家正在说话时不收（“正在录音，不播应答”）。
#[tokio::test]
async fn a_wake_answer_still_cuts_whatever_is_speaking() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let plugin = says(
        &runtime,
        &speaker,
        Offer::others(Caller::plugin("lol"), "插件 · lol", "大龙刷新了", 2),
    );
    eventually("插件的话开始放", || speaker.started() == 1).await;
    let silenced = speaker.clone();
    let answer = {
        let runtime = runtime.clone();
        tokio::task::spawn_blocking(move || {
            runtime.take_now(Offer::cut_in("我在"), || {
                // 唤醒应答自己先停语音（边生成边念的回答、所有语音引擎）
                silenced.cancel()
            })
        })
        .await
        .unwrap()
        .unwrap()
    };
    assert_eq!(plugin.await.unwrap().result, Err(Unspoken::Cut));
    assert_eq!(runtime.speaking(), Some(kotone_core::output::Who::HerCutIn));
    drop(answer);
    // 她的整段回答也一样被掐掉
    let her = runtime.hold(Offer::her("先出无尽")).await.unwrap();
    let cut_her = runtime.clone();
    let answer =
        tokio::task::spawn_blocking(move || cut_her.take_now(Offer::cut_in("嗯？"), || Ok(())))
            .await
            .unwrap()
            .unwrap();
    assert!(her.was_cut());
    drop(her);
    drop(answer);
    // 玩家正在说话：不收
    runtime.capture_started();
    let refused = runtime.take_now(Offer::cut_in("我在"), || Ok(()));
    assert_eq!(
        refused.as_ref().err(),
        Some(&Unspoken::Refused(Refused::PlayerTalking))
    );
    assert!(refused.unwrap_err().reason().contains("正在录音"));
    runtime.capture_ended();
    assert!(!runtime.busy());
}

/// 她的话不被别人排着的话耽误超过正在念的那一句：正在念的念完就轮到她，排在她前面来的别人的话等她说完。
#[tokio::test]
async fn her_words_wait_at_most_for_the_line_being_spoken() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let first = says(&runtime, &speaker, plugin("大龙刷新了").mergeable(false));
    eventually("第一句开始放", || speaker.started() == 1).await;
    let second = says(
        &runtime,
        &speaker,
        Offer::others(
            Caller::automation("买眼", kotone_core::catalog::caller::Author::Player),
            "自动化 · 买眼",
            "该买眼了",
            1,
        ),
    );
    let third = says(
        &runtime,
        &speaker,
        Offer::others(
            Caller::automation("回城", kotone_core::catalog::caller::Author::Player),
            "自动化 · 回城",
            "该回城了",
            1,
        ),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    let her = {
        let runtime = runtime.clone();
        let speaker: Arc<dyn SpeechOutput> = speaker.clone();
        tokio::spawn(async move {
            let turn = runtime.hold(Offer::her("先出无尽")).await.unwrap();
            let result = turn.speak(speaker, request("先出无尽")).await;
            turn.finish(&result);
            result
        })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    speaker.release();
    assert_eq!(her.await.unwrap(), Ok(()));
    for line in [first, second, third] {
        assert_eq!(line.await.unwrap().result, Ok(()));
    }
    assert_eq!(
        speaker.texts(),
        ["大龙刷新了", "先出无尽", "该买眼了", "该回城了"]
    );
}

/// 低紧急度扎堆：合并成一句念，一条都不丢（以前同一个插件 20 秒冷却会丢）。合并在里面的几条照那句的结果回。
#[tokio::test]
async fn lines_that_pile_up_are_merged_not_dropped() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let her = runtime.hold(Offer::her("我看一下")).await.unwrap();
    let lines: Vec<_> = ["对面打野六级了", "大龙刷新了", "该买眼了"]
        .into_iter()
        .map(|text| says(&runtime, &speaker, plugin(text)))
        .collect();
    tokio::time::sleep(Duration::from_millis(100)).await;
    speaker.release();
    drop(her);
    let mut led = 0;
    for line in lines {
        let said = line.await.unwrap();
        assert_eq!(said.result, Ok(()));
        led += usize::from(said.led);
    }
    assert_eq!(led, 1, "只有一条领头念");
    assert_eq!(speaker.texts(), ["对面打野六级了；大龙刷新了；该买眼了。"]);
}

/// “停下”以后队列为空：排着的都不说了（不改弹幕）。
#[tokio::test]
async fn stop_everything_empties_the_queue() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let her = runtime.hold(Offer::her("先出无尽")).await.unwrap();
    let waiting: Vec<_> = ["大龙刷新了", "该买眼了"]
        .into_iter()
        .map(|text| says(&runtime, &speaker, plugin(text)))
        .collect();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(runtime.clear(), 2);
    for line in waiting {
        let said = line.await.unwrap();
        assert_eq!(said.result, Err(Unspoken::Stopped));
        assert!(!said.result.unwrap_err().falls_back());
    }
    drop(her);
    assert!(!runtime.busy());
    assert_eq!(speaker.started(), 0);
}

/// “停下”期间关着门（ADR 062，七件都发起了就开，只关几毫秒）：这时新排的话不说，照 `fallback` 改弹幕（插件的提醒不整句
/// 没了）；唤醒应答也不插进来；门开了照常。
#[tokio::test]
async fn nothing_new_is_spoken_while_stopping() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let closed = runtime.close();
    let said = says(&runtime, &speaker, plugin("大龙刷新了"))
        .await
        .unwrap();
    assert_eq!(said.result, Err(Unspoken::WhileStopping));
    assert!(said.led, "自己一条：由它改弹幕");
    assert!(
        said.result.unwrap_err().falls_back(),
        "标了 fallback 的改弹幕"
    );
    assert_eq!(
        runtime.hold(Offer::her("我再说一句")).await.unwrap_err(),
        Unspoken::WhileStopping
    );
    assert_eq!(
        runtime
            .take_now(Offer::cut_in("在呢"), || Ok(()))
            .unwrap_err(),
        Unspoken::WhileStopping
    );
    assert!(!runtime.busy());
    assert_eq!(speaker.started(), 0);
    drop(closed);
    let after = says(&runtime, &speaker, plugin("该买眼了"));
    eventually("门开了以后照常开口", || speaker.started() == 1).await;
    speaker.release();
    assert_eq!(after.await.unwrap().result, Ok(()));
}

/// 掐掉时只停被掐那一轮自己用的扬声器：别的扬声器（她排着的那一路用的）不动。
#[tokio::test]
async fn a_cut_stops_only_the_speaker_of_the_cut_line() {
    let theirs = Arc::new(PlayingSpeaker::default());
    let hers = Arc::new(TestSpeaker::default());
    let runtime = runtime_for(&theirs);
    let low = says(&runtime, &theirs, plugin("大龙刷新了"));
    eventually("低紧急度那句开始放", || theirs.started() == 1).await;
    let urgent = says(
        &runtime,
        &theirs,
        Offer::others(Caller::plugin("lol"), "插件 · lol", "对面打野来下路了", 3),
    );
    assert_eq!(low.await.unwrap().result, Err(Unspoken::Cut));
    assert!(theirs.generation() > 0, "被掐那句的扬声器停了");
    assert_eq!(hers.generation(), 0, "别的扬声器没动");
    theirs.release();
    assert_eq!(urgent.await.unwrap().result, Ok(()));
}

/// 正在掐掉别人（停语音要一会儿）时来了唤醒应答：等停好就轮到它，不报“正在播报”。
#[tokio::test]
async fn a_wake_answer_during_a_cut_waits_for_it() {
    let speaker = Arc::new(PlayingSpeaker::default());
    speaker.cancel_delay_ms.store(500, Ordering::SeqCst);
    let runtime = runtime_for(&speaker);
    let low = says(&runtime, &speaker, plugin("大龙刷新了"));
    eventually("低紧急度那句开始放", || speaker.started() == 1).await;
    let urgent = says(
        &runtime,
        &speaker,
        Offer::others(Caller::plugin("lol"), "插件 · lol", "对面打野来下路了", 3),
    );
    // 掐掉开始了（停语音要 500 毫秒）
    tokio::time::sleep(Duration::from_millis(100)).await;
    let answer = {
        let runtime = runtime.clone();
        tokio::task::spawn_blocking(move || runtime.take_now(Offer::cut_in("我在"), || Ok(())))
            .await
            .unwrap()
    };
    let answer = answer.expect("停好就轮到唤醒应答");
    assert_eq!(runtime.speaking(), Some(kotone_core::output::Who::HerCutIn));
    assert_eq!(low.await.unwrap().result, Err(Unspoken::Cut));
    drop(answer);
    speaker.release();
    assert_eq!(urgent.await.unwrap().result, Ok(()));
}

/// 合并的几句里有要改弹幕的：`fallback` 不一样的不合并，各自照自己的改不改弹幕（领头的那条只代表一样的几条）。
#[tokio::test]
async fn lines_with_different_fallbacks_are_not_merged() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let her = runtime.hold(Offer::her("我看一下")).await.unwrap();
    let quiet = says(&runtime, &speaker, plugin("大龙刷新了").fallback(false));
    let shown = says(&runtime, &speaker, plugin("该买眼了"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    speaker.release();
    drop(her);
    let (quiet, shown) = (quiet.await.unwrap(), shown.await.unwrap());
    assert!(quiet.led && shown.led, "各念各的");
    assert_eq!(speaker.texts(), ["大龙刷新了", "该买眼了"]);
}

/// ADR 067：念的这一轮知道这句是谁说的，合并念的几条各是谁、各说了哪句（合成费用照它分开记，`claim_turn_speech`）。
/// 她的话算正在跑的那一轮的那一方，玩家点的试听算玩家。
#[tokio::test]
async fn a_turn_knows_who_says_each_line() {
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let her = runtime.hold(Offer::her("我看一下")).await.unwrap();
    assert_eq!(her.by(), [(Caller::companion(), "我看一下".to_string())]);
    let take = |offer: Offer| {
        let runtime = runtime.clone();
        tokio::spawn(async move { runtime.take_turn(offer).await })
    };
    let automation = Caller::automation("a-1", kotone_core::catalog::caller::Author::Player);
    let first = take(plugin("大龙刷新了"));
    tokio::time::sleep(Duration::from_millis(20)).await;
    let second =
        take(Offer::others(automation.clone(), "自动化 · 买眼", "该买眼了", 1).mergeable(true));
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(her);
    let (first, second) = (first.await.unwrap(), second.await.unwrap());
    let turn = match (first, second) {
        (Ok(Granted::Turn(turn)), Ok(Granted::Merged(_))) => turn,
        _ => panic!("两条应该合并成一句、第一条领头"),
    };
    assert_eq!(
        turn.by(),
        [
            (Caller::plugin("voice-chat"), "大龙刷新了".to_string()),
            (automation, "该买眼了".to_string()),
        ]
    );
    drop(turn);
    let preview = runtime
        .hold(Offer::her("试听").by(Caller::Player))
        .await
        .unwrap();
    assert_eq!(preview.by(), [(Caller::Player, "试听".to_string())]);
}

/// 说话队列的参数照设置（ADR 073 `kotone.output.speech.*`）：缺省和以前写死的一样；改了换进正在用的队列。
#[test]
fn queue_parameters_come_from_settings_and_can_be_swapped() {
    use kotone_core::output::settings::SpeechSettings;
    let runtime = SpeechRuntime::new(SpeechSettings::default().queue_config());
    assert_eq!(runtime.config(), SpeechQueueConfig::default());
    let changed = SpeechSettings {
        interrupt_min_urgency: 3,
        merge_window_ms: 800,
        merge_max_items: 5,
        queue_max_len: 4,
    };
    runtime.set_config(changed.queue_config());
    let config = runtime.config();
    assert_eq!(config.interrupt_min_urgency, 3);
    assert_eq!(config.merge_window, Duration::from_millis(800));
    assert_eq!(config.merge_max_items, 5);
    assert_eq!(config.queue_max_len, 4);
}

// ---------- 最近的输出（ADR 073 output.recent 的底座） ----------

/// 最近的输出照这一句怎么结束的记：念到一半玩家按停下算“停下”；调用方不等了、语音合成失败算“没念出来”；念完了才算
/// 发出去了。
#[tokio::test]
async fn recent_outputs_record_how_each_line_ended() {
    use kotone_core::output::OutputStatus;
    let speaker = Arc::new(PlayingSpeaker::default());
    let runtime = runtime_for(&speaker);
    let statuses = |runtime: &Arc<SpeechRuntime>| -> Vec<OutputStatus> {
        runtime
            .outputs()
            .query(std::time::Instant::now(), None, None)
            .iter()
            .map(|e| e.status)
            .collect()
    };
    // 念到一半被停下（玩家按停下，不是被更紧急的掐掉）
    let playing = plugin_says(&runtime, &speaker);
    eventually("第一句开始放", || speaker.started() == 1).await;
    drop(runtime.stop_current());
    assert_eq!(playing.await.unwrap(), Err(Unspoken::Stopped));
    eventually("这一轮让出来", || !runtime.busy()).await;
    assert_eq!(statuses(&runtime), [OutputStatus::Stopped]);
    // 调用方不等了（future 被丢掉）
    let playing = plugin_says(&runtime, &speaker);
    eventually("第二句开始放", || speaker.started() == 2).await;
    playing.abort();
    eventually("这一轮让出来", || !runtime.busy()).await;
    assert_eq!(
        statuses(&runtime),
        [OutputStatus::Stopped, OutputStatus::Unspoken]
    );
    // 语音合成失败
    let failing = PlayingSpeaker::queue_full_for(usize::MAX);
    let failed = plugin_says(&runtime, &failing).await.unwrap();
    assert!(matches!(failed, Err(Unspoken::Failed(_))), "{failed:?}");
    eventually("这一轮让出来", || !runtime.busy()).await;
    assert_eq!(
        statuses(&runtime),
        [
            OutputStatus::Stopped,
            OutputStatus::Unspoken,
            OutputStatus::Unspoken
        ]
    );
    // 念完了：发出去了
    let done = plugin_says(&runtime, &speaker);
    eventually("第四句开始放", || speaker.started() == 3).await;
    speaker.release();
    assert_eq!(done.await.unwrap(), Ok(()));
    eventually("这一轮让出来", || !runtime.busy()).await;
    assert_eq!(
        statuses(&runtime),
        [
            OutputStatus::Stopped,
            OutputStatus::Unspoken,
            OutputStatus::Unspoken,
            OutputStatus::Delivered
        ]
    );
}

/// 地基只有一份最近输出：说话队列写的就是地基建好时的那一份（弹幕、一行字、卡片第 2 期也写它）。
#[test]
fn the_speech_queue_writes_into_the_foundation_buffer() {
    use kotone_core::output::{OutputKind, OutputStatus};
    let output = crate::foundation::output::init(|_| {}, Default::default());
    output.outputs.record(
        std::time::Instant::now(),
        OutputKind::Danmaku,
        Caller::plugin("lol"),
        "大龙还有 30 秒",
        OutputStatus::Delivered,
    );
    assert_eq!(output.speech.outputs().len(), 1);
}
