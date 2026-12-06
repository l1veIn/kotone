//! 地基·看：本地文字识别排一个队（收尾小修 11g，锚点第二层“听和看”的“OCR 统一调度”）。
//!
//! 本地识别（PP-OCR，ONNX Runtime）每次都占几个核：插件截字（英雄联盟海斗三选一每 1–2 秒一次）、自动化的 `ocr()`、
//! `game.look`、读游戏聊天、开口那一刻的预识别、外部 Agent 的 `ocr.recognize` 以前各识别各的，碰到一起就同时跑几份，
//! 和游戏抢 CPU。现在：
//!
//! - **串行**：同一时间只跑一次本地识别（[`MAX_RUNNING`] = 1）。一次识别里 ONNX Runtime 已经用 4 个线程
//!   （`kotone-ocr` 的 `INTRA_THREADS`）把一张图做完，两份同时跑只会多占核、各自变慢，加起来不比排队快；
//!   一张裁出来的小图几十毫秒，排队等的时间很短。
//! - **低优先级**：轮到的那一次在调用线程上临时改成“低于正常”（[`BelowNormalThread`]，照 aramhex：不用最低，低配机器上会饿死），
//!   做完改回来。ONNX Runtime 自己线程池里的线程不归这里管（见报告里的建议）。
//! - **排太长**：等着的最多 [`MAX_WAITING`] 个，再来一个就**丢掉等得最久的那个**（它拿到 `OcrError::Busy`，错误里写清楚）。
//!   排在后面的都是刚截的画面，等得最久的那张图最旧、最可能已经过时；会一直查的（三选一每秒查一次）下一轮自然再来。
//! - **调用方不等了就出队**：取消或者过了截止时间，排着的当场从队里拿掉，不占后面的位置；已经在跑的照引擎原来的取消
//!   （ONNX 中断）。能取消的几路（第三批审查后接齐）：插件截字（那一次调用被丢下）、外部 Agent 的 `ocr.recognize`、
//!   `game.look` 和读游戏聊天（她的这一轮被停、这次调用被丢下）、开口那一刻的预识别（那次读被丢下）、自动化的 `ocr()`
//!   （程序被停：[`OcrCancel::linked`]，排着时每 [`LINKED_POLL`] 查一次）。**例外**：`game.act` 做完后再看的那一眼不单独取消——
//!   操作已经做完了，最多排一次识别；这一次操作的停止标记在看之前已经由收尾置位，接上它这一眼就一上来是取消的（第三批复审）。
//! - **没人识别时什么都不做**：没有常驻线程、没有循环，只是一把锁和一个条件变量。
//! - 在线识别（DeepSeek）不排这个队：不占本机的 CPU，等网络的时间排进来反而挡住本地的。

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use kotone_core::ocr::{
    OcrBackend, OcrBackendInfo, OcrBackendKind, OcrCancel, OcrError, OcrInput, OcrOutput, OcrParams,
};

/// 同时跑的本地识别（见模块说明：串行）。
pub const MAX_RUNNING: usize = 1;
/// 等着的最多几个；再来就丢掉等得最久的。4 个：三选一（1 个）、自动化（1–2 个）、她或外部 Agent（1 个）同时来也放得下，
/// 再多就是有谁在狂刷。
pub const MAX_WAITING: usize = 4;

/// 放下时取消（等结果的那一方不等了：插件那一次调用、她的 `game.look` / 读游戏聊天被丢下）；做完了再取消没有影响。
pub(crate) struct CancelOnDrop(pub(crate) OcrCancel);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// 跟着别的停止标记的（[`OcrCancel::linked`]，自动化程序的停止）排着时多久查一次：50 毫秒，停下以后很快出队，
/// 排着的时候才查（没在排就什么都不做）。
pub const LINKED_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// 在这个线程上临时用“低于正常”的优先级，离开作用域时改回来（以前在插件桥那边，11g 挪到这里大家共用）。
pub(crate) struct BelowNormalThread(#[cfg(windows)] i32);

impl BelowNormalThread {
    pub(crate) fn enter() -> Self {
        #[cfg(windows)]
        {
            use windows::Win32::System::Threading::{
                GetCurrentThread, GetThreadPriority, SetThreadPriority,
                THREAD_PRIORITY_BELOW_NORMAL,
            };
            // SAFETY: 只改当前线程的优先级。
            unsafe {
                let old = GetThreadPriority(GetCurrentThread());
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                Self(old)
            }
        }
        #[cfg(not(windows))]
        Self()
    }
}

impl Drop for BelowNormalThread {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: 改回进来时的优先级。
        unsafe {
            use windows::Win32::System::Threading::{
                GetCurrentThread, SetThreadPriority, THREAD_PRIORITY,
            };
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(self.0));
        }
    }
}

#[derive(Default)]
struct State {
    running: usize,
    next: u64,
    /// 排着的（先来的在前）。
    waiting: VecDeque<u64>,
    /// 被挤掉的（排太长时丢掉的那个，醒来时看到自己在这里就走）。
    dropped: Vec<u64>,
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    turn: Condvar,
}

/// 本地识别的队（见模块说明）。克隆的是同一个队。
#[derive(Clone, Default)]
pub struct OcrQueue {
    inner: Arc<Inner>,
}

/// 轮到的那一次：放下时让出位置、叫醒排着的。
struct Turn<'a>(&'a Inner);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().running -= 1;
        self.0.turn.notify_all();
    }
}

impl OcrQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// 排队、轮到了用低优先级做 `work`。取消、过了截止时间、被挤掉的不做（排着的当场出队）。
    pub fn run<T>(
        &self,
        cancel: &OcrCancel,
        deadline: Instant,
        work: impl FnOnce() -> Result<T, OcrError>,
    ) -> Result<T, OcrError> {
        let inner = &*self.inner;
        let ticket = {
            let mut state = inner.state.lock().unwrap();
            let ticket = state.next;
            state.next += 1;
            if state.waiting.len() >= MAX_WAITING {
                if let Some(oldest) = state.waiting.pop_front() {
                    state.dropped.push(oldest);
                    // 叫醒它：看到自己被挤掉了就走
                    inner.turn.notify_all();
                }
            }
            state.waiting.push_back(ticket);
            ticket
        };
        // 取消时叫醒排着的（自己看到取消了就走）
        let waker = self.inner.clone();
        let _hook = cancel.on_cancel(move || {
            let _held = waker.state.lock().unwrap();
            waker.turn.notify_all();
        });
        let mut state = inner.state.lock().unwrap();
        loop {
            if let Some(i) = state.dropped.iter().position(|t| *t == ticket) {
                state.dropped.swap_remove(i);
                inner.turn.notify_all();
                return Err(OcrError::Busy(format!(
                    "排着的文字识别太多（超过 {MAX_WAITING} 个），这一次等得最久，让给了后来的"
                )));
            }
            let leave = if cancel.is_cancelled() {
                Some(OcrError::Cancelled)
            } else if Instant::now() >= deadline {
                Some(OcrError::DeadlineExceeded)
            } else {
                None
            };
            if let Some(error) = leave {
                state.waiting.retain(|t| *t != ticket);
                inner.turn.notify_all();
                return Err(error);
            }
            if state.running < MAX_RUNNING && state.waiting.front() == Some(&ticket) {
                state.waiting.pop_front();
                state.running += 1;
                break;
            }
            let mut left = deadline.saturating_duration_since(Instant::now());
            if cancel.is_linked() {
                // 跟着别的停止标记（自动化程序的停止）：那边停了不会叫醒这里，隔一会儿自己查一次
                left = left.min(LINKED_POLL);
            }
            state = inner.turn.wait_timeout(state, left).unwrap().0;
        }
        drop(state);
        let _turn = Turn(inner);
        let _priority = BelowNormalThread::enter();
        work()
    }

    /// 队列当前是否空闲（没有正在跑也没有排队的识别）。
    pub fn is_idle(&self) -> bool {
        let state = self.inner.state.lock().unwrap();
        state.running == 0 && state.waiting.is_empty()
    }

    /// 现在排着几个、在跑几个（测试用）。
    #[cfg(test)]
    pub fn load(&self) -> (usize, usize) {
        let state = self.inner.state.lock().unwrap();
        (state.waiting.len(), state.running)
    }
}

/// 套在本地识别后端外面：识别经 [`OcrQueue`] 排队，别的照原样。
pub struct Queued {
    inner: Arc<dyn OcrBackend>,
    queue: OcrQueue,
}

impl Queued {
    pub fn new(inner: Arc<dyn OcrBackend>, queue: OcrQueue) -> Self {
        Self { inner, queue }
    }
}

impl OcrBackend for Queued {
    fn id(&self) -> &str {
        self.inner.id()
    }

    fn kind(&self) -> OcrBackendKind {
        self.inner.kind()
    }

    fn info(&self) -> OcrBackendInfo {
        self.inner.info()
    }

    fn recognize(
        &self,
        input: &OcrInput<'_>,
        params: &OcrParams,
        cancel: &OcrCancel,
        deadline: Instant,
    ) -> Result<OcrOutput, OcrError> {
        self.queue.run(cancel, deadline, || {
            self.inner.recognize(input, params, cancel, deadline)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    /// 等到队里排着 `n` 个（别的线程进队是异步的）。
    fn wait_for_waiting(queue: &OcrQueue, n: usize) {
        let until = Instant::now() + LONG;
        while queue.load().0 != n {
            assert!(
                Instant::now() < until,
                "排着的一直不是 {n} 个：{:?}",
                queue.load()
            );
            std::thread::yield_now();
        }
    }

    /// 占着队的那一次：`release` 发了才做完。
    fn occupy(queue: &OcrQueue) -> (mpsc::Sender<()>, std::thread::JoinHandle<()>) {
        let (release, wait) = mpsc::channel::<()>();
        let (started, running) = mpsc::channel::<()>();
        let q = queue.clone();
        let handle = std::thread::spawn(move || {
            q.run(&OcrCancel::new(), Instant::now() + LONG, || {
                started.send(()).unwrap();
                wait.recv().unwrap();
                Ok(())
            })
            .unwrap();
        });
        running.recv().unwrap();
        (release, handle)
    }

    /// 两个同时来：第二个等第一个做完才开始，任何时候最多一个在跑。
    #[test]
    fn local_recognition_runs_one_at_a_time() {
        let queue = OcrQueue::new();
        let now = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let order = Arc::new(Mutex::new(Vec::new()));
        let (release, first) = occupy(&queue);
        let second = {
            let (q, now, peak, order) = (queue.clone(), now.clone(), peak.clone(), order.clone());
            std::thread::spawn(move || {
                q.run(&OcrCancel::new(), Instant::now() + LONG, || {
                    let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(n, Ordering::SeqCst);
                    order.lock().unwrap().push("second");
                    now.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
            })
        };
        wait_for_waiting(&queue, 1);
        assert_eq!(queue.load(), (1, 1), "第二个排着、第一个在跑");
        order.lock().unwrap().push("first done");
        release.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap().unwrap();
        assert_eq!(*order.lock().unwrap(), ["first done", "second"]);
        assert_eq!(peak.load(Ordering::SeqCst), 1);
        assert_eq!(queue.load(), (0, 0));
    }

    /// 自动化被停（第三批审查）：程序里 `ocr()` 排着的那一次跟着程序的停止标记（`program.rs` 接的是程序的
    /// `Cancel::token()`，就是这个 `CancelToken`；地基不引用脚本引擎，这里直接用它），停下以后很快出队、不做，不挡后面的；
    /// 没人叫醒它也走得了。
    #[test]
    fn a_stopped_automation_leaves_the_queue() {
        let queue = OcrQueue::new();
        let (release, first) = occupy(&queue);
        let ran = Arc::new(AtomicUsize::new(0));
        let program = kotone_core::inject::CancelToken::default();
        let waiting = {
            let (q, ran) = (queue.clone(), ran.clone());
            let token = program.clone();
            std::thread::spawn(move || {
                let cancel = OcrCancel::linked(move || token.is_cancelled());
                q.run(&cancel, Instant::now() + LONG, || {
                    ran.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
            })
        };
        wait_for_waiting(&queue, 1);
        let stopped = Instant::now();
        program.cancel();
        assert!(matches!(waiting.join().unwrap(), Err(OcrError::Cancelled)));
        assert!(
            stopped.elapsed() < LONG / 2,
            "停下以后没等到截止时间就出队了：{:?}",
            stopped.elapsed()
        );
        assert_eq!(queue.load(), (0, 1), "停下的那个出队了");
        assert_eq!(ran.load(Ordering::SeqCst), 0, "出队的没做");
        release.send(()).unwrap();
        first.join().unwrap();
        assert_eq!(queue.load(), (0, 0));
    }

    /// 去掉注释行（`//` 开头的，含文档注释）：注释掉的代码不算数。
    fn code_only(source: &str) -> String {
        source
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// 降优先级只在识别那一下（第三批复审；二次复审后连系统调用 `SetThreadPriority` / `SetPriorityClass` 也认）：整个外壳里只有 `OcrQueue::run` 轮到以后、做 `work()` 之前降一次；截屏、裁图
    /// （插件截字的 `screen_text_task`、地基的帧缓存）都照正常优先级，不然低优先级的线程拿着截屏锁会挡住 Kotone 自己的截屏。
    #[test]
    fn only_the_recognition_itself_runs_below_normal() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut stack = vec![root.clone()];
        let mut lowered = Vec::new();
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let mut code = code_only(&std::fs::read_to_string(&path).unwrap());
                // 这个文件自己的测试（检查优先级的那条）不算
                if path.ends_with("foundation/ocr_queue.rs") {
                    code = code[..code.find("#[cfg(test)]\nmod tests").unwrap()].to_string();
                }
                for word in [
                    "BelowNormalThread::enter",
                    "THREAD_PRIORITY_BELOW_NORMAL",
                    "SetThreadPriority",
                    "SetPriorityClass",
                ] {
                    if code.contains(word) {
                        let rel = path.strip_prefix(&root).unwrap().display().to_string();
                        lowered.push((rel.replace('\\', "/"), word, code.matches(word).count()));
                    }
                }
            }
        }
        lowered.sort();
        assert_eq!(
            lowered,
            [
                (
                    "foundation/ocr_queue.rs".to_string(),
                    "BelowNormalThread::enter",
                    1
                ),
                // 降、改回各一次（导入算一次、调用算一次）
                (
                    "foundation/ocr_queue.rs".to_string(),
                    "SetThreadPriority",
                    4
                ),
                (
                    "foundation/ocr_queue.rs".to_string(),
                    "THREAD_PRIORITY_BELOW_NORMAL",
                    2
                ),
            ],
            "降优先级的地方变了"
        );
        let run = code_only(include_str!("ocr_queue.rs"));
        let run = &run[run.find("    pub fn run<T>(").unwrap()..];
        let run = &run[..run.find("\n    }\n").unwrap()];
        let turn = run.find("let _turn = Turn(inner);").expect("轮到");
        let lower = run.find("BelowNormalThread::enter()").expect("降优先级");
        let work = run.rfind("work()").expect("识别");
        assert!(turn < lower && lower < work, "轮到以后、识别之前才降");
        let task = code_only(include_str!("../plugins/plugins.rs"));
        let task = &task[task.find("pub(crate) fn screen_text_task(").unwrap()..];
        let task = &task[..task.find("\n}\n").unwrap()];
        assert!(task.contains("computer::screen_text("));
        assert!(
            !task.contains("Priority") && !task.contains("BelowNormal"),
            "插件截字的线程又降优先级了"
        );
    }

    /// 排着的被取消、过了截止时间：当场出队，不做，也不挡后面的。
    #[test]
    fn cancelled_or_late_waiters_leave_the_queue() {
        let queue = OcrQueue::new();
        let (release, first) = occupy(&queue);
        let ran = Arc::new(AtomicUsize::new(0));
        // 取消
        let cancel = OcrCancel::new();
        let cancelled = {
            let (q, c, ran) = (queue.clone(), cancel.clone(), ran.clone());
            std::thread::spawn(move || {
                q.run(&c, Instant::now() + LONG, || {
                    ran.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
            })
        };
        wait_for_waiting(&queue, 1);
        cancel.cancel();
        assert!(matches!(
            cancelled.join().unwrap(),
            Err(OcrError::Cancelled)
        ));
        assert_eq!(queue.load(), (0, 1), "取消的那个出队了");
        // 过了截止时间（第一个还占着）
        let late = queue.run(
            &OcrCancel::new(),
            Instant::now() + Duration::from_millis(30),
            || {
                ran.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        );
        assert!(matches!(late, Err(OcrError::DeadlineExceeded)));
        assert_eq!(queue.load(), (0, 1), "超时的那个出队了");
        assert_eq!(ran.load(Ordering::SeqCst), 0, "出队的都没做");
        release.send(()).unwrap();
        first.join().unwrap();
        // 后面来的照常
        queue
            .run(&OcrCancel::new(), Instant::now() + LONG, || {
                ran.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .unwrap();
        assert_eq!(ran.load(Ordering::SeqCst), 1);
    }

    /// 排太长：丢掉等得最久的那个（它拿到 Busy），后来的照排。
    #[test]
    fn an_overlong_queue_drops_the_oldest_waiter() {
        let queue = OcrQueue::new();
        let (release, first) = occupy(&queue);
        let done = Arc::new(Mutex::new(Vec::new()));
        let mut waiters = Vec::new();
        for i in 0..=MAX_WAITING {
            let (q, done) = (queue.clone(), done.clone());
            waiters.push(std::thread::spawn(move || {
                q.run(&OcrCancel::new(), Instant::now() + LONG, || {
                    done.lock().unwrap().push(i);
                    Ok(())
                })
            }));
            // 一个一个进队，先后分明；第 MAX_WAITING + 1 个进来时最早那个被挤掉
            wait_for_waiting(&queue, (i + 1).min(MAX_WAITING));
        }
        let oldest = waiters.remove(0).join().unwrap();
        match oldest {
            Err(OcrError::Busy(message)) => assert!(message.contains("让给了后来的"), "{message}"),
            other => panic!("{other:?}"),
        }
        release.send(()).unwrap();
        first.join().unwrap();
        for w in waiters {
            w.join().unwrap().unwrap();
        }
        assert_eq!(*done.lock().unwrap(), (1..=MAX_WAITING).collect::<Vec<_>>());
    }

    /// 轮到的那一次在“低于正常”的优先级上跑，做完改回来。
    #[cfg(windows)]
    #[test]
    fn the_turn_runs_below_normal_and_restores() {
        use windows::Win32::System::Threading::{
            GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: 只读当前线程的优先级。
        let priority = || unsafe { GetThreadPriority(GetCurrentThread()) };
        let before = priority();
        let during = OcrQueue::new()
            .run(&OcrCancel::new(), Instant::now() + LONG, || Ok(priority()))
            .unwrap();
        assert_eq!(during, THREAD_PRIORITY_BELOW_NORMAL.0);
        assert_eq!(priority(), before);
    }

    /// 套在后端外面：识别经队，别的照原样；队里没人时什么都不留。
    #[test]
    fn queued_backend_passes_through() {
        struct Echo(AtomicUsize);
        impl OcrBackend for Echo {
            fn id(&self) -> &str {
                "echo"
            }
            fn kind(&self) -> OcrBackendKind {
                OcrBackendKind::Local
            }
            fn info(&self) -> OcrBackendInfo {
                unimplemented!()
            }
            fn recognize(
                &self,
                _: &OcrInput<'_>,
                _: &OcrParams,
                _: &OcrCancel,
                _: Instant,
            ) -> Result<OcrOutput, OcrError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Err(OcrError::InvalidInput("echo".into()))
            }
        }
        let echo = Arc::new(Echo(AtomicUsize::new(0)));
        let queue = OcrQueue::new();
        let backend = Queued::new(echo.clone(), queue.clone());
        assert_eq!(backend.id(), "echo");
        assert_eq!(backend.kind(), OcrBackendKind::Local);
        let result = backend.recognize(
            &OcrInput {
                width: 1,
                height: 1,
                rgba: &[0, 0, 0, 255],
                png: &[],
            },
            &OcrParams {
                language: "zh".into(),
                options: serde_json::Value::Null,
            },
            &OcrCancel::new(),
            Instant::now() + LONG,
        );
        assert!(matches!(result, Err(OcrError::InvalidInput(_))));
        assert_eq!(echo.0.load(Ordering::SeqCst), 1);
        assert_eq!(queue.load(), (0, 0));
    }
}
