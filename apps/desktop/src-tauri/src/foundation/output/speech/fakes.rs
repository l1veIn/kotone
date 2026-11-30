//! 测试用的假扬声器（以前在 `companion/assistant.rs` 的测试里）。

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kotone_core::speech::{SpeechOutput, SpeechRequest, SpeechVoice};

/// 说一句马上说完；`cancel` 让领过的票据失效。
#[derive(Default)]
pub(crate) struct TestSpeaker {
    pub generation: AtomicU64,
    pub spoken: AtomicUsize,
}

impl SpeechOutput for TestSpeaker {
    fn voices(&self) -> Result<Vec<SpeechVoice>, String> {
        Ok(Vec::new())
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    fn speak_if_current(&self, _: SpeechRequest, ticket: u64) -> Result<(), String> {
        if ticket != self.generation() {
            return Err("播报已取消".into());
        }
        self.spoken.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn cancel(&self) -> Result<(), String> {
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// 假扬声器：开始说一句就记一笔（记下念的字），然后一直“放着”，等测试放行；被停下（`cancel`）就返回“已取消”。
/// `full` 是前几次说的时候回“队列已满”（本地语音的工作线程队列只有 2 格）。
#[derive(Default)]
pub(crate) struct PlayingSpeaker {
    pub generation: AtomicU64,
    pub full: AtomicUsize,
    pub started: AtomicUsize,
    pub finished: AtomicUsize,
    pub texts: Mutex<Vec<String>>,
    /// 停一次要多久（毫秒；模拟语音服务停得慢）。
    pub cancel_delay_ms: AtomicU64,
    released: Mutex<bool>,
    wake: std::sync::Condvar,
}

impl PlayingSpeaker {
    pub fn queue_full_for(times: usize) -> Arc<Self> {
        let speaker = Self::default();
        speaker.full.store(times, Ordering::SeqCst);
        Arc::new(speaker)
    }

    /// 放行：正在放的和以后的都马上放完。
    pub fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.wake.notify_all();
    }

    pub fn started(&self) -> usize {
        self.started.load(Ordering::SeqCst)
    }

    pub fn finished(&self) -> usize {
        self.finished.load(Ordering::SeqCst)
    }

    /// 开始念过的字（按先后）。
    pub fn texts(&self) -> Vec<String> {
        self.texts.lock().unwrap().clone()
    }
}

impl SpeechOutput for PlayingSpeaker {
    fn voices(&self) -> Result<Vec<SpeechVoice>, String> {
        Ok(Vec::new())
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    fn speak_if_current(&self, request: SpeechRequest, ticket: u64) -> Result<(), String> {
        if ticket != self.generation() {
            return Err("播报已取消".into());
        }
        // 大于 0 才减 1；不用 fetch_update（新工具链弃用）/ try_update（旧工具链没有）
        let mut left = self.full.load(Ordering::SeqCst);
        while left > 0 {
            match self
                .full
                .compare_exchange(left, left - 1, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return Err("本地语音队列已满或服务已停止".into()),
                Err(now) => left = now,
            }
        }
        self.texts.lock().unwrap().push(request.text.clone());
        self.started.fetch_add(1, Ordering::SeqCst);
        let playing = std::time::Instant::now();
        let mut released = self.released.lock().unwrap();
        while !*released {
            if ticket != self.generation() {
                return Err("播报已取消".into());
            }
            // 测试断言失败、没人放行时也要结束（tokio 退出时会等这条线程）
            if playing.elapsed() > Duration::from_secs(5) {
                return Err("测试里一直没放行".into());
            }
            released = self
                .wake
                .wait_timeout(released, Duration::from_millis(10))
                .unwrap()
                .0;
        }
        self.finished.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn cancel(&self) -> Result<(), String> {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.wake.notify_all();
        let delay = self.cancel_delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
        Ok(())
    }
}
