//! 运行中的程序（只在内存里；执行记录在调度器）和“停下”要用的那几样（ADR 062）：
//!
//! - 停下期间关着“要操作游戏的程序启动”的门（[`Programs::close_launches`]，守卫开关、panic 也开）；
//! - 第 3 件只发起取消（[`Programs::cancel_all`]），七件都发起了再一起等（[`Programs::settle`]）：等被停的、绑了游戏窗口的
//!   程序结束、松开它按着的键，到时还没结束的由停下这边直接松开；
//! - 程序线程的收尾（[`RunEnd`]）：松开按着的键、记下松开了、从运行中拿掉——线程 panic 也做。

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use kotone_core::input_lock::ProgramPresence;
use kotone_script::Cancel;

use crate::foundation::computer::session::GameSession;

/// 停下时要操作游戏的程序没启动的说法。
pub(crate) const LAUNCH_WHILE_STOPPING: &str = "正在停下，要操作游戏的自动化没有启动";

/// 一段运行中的程序。
pub(crate) struct Live {
    pub(crate) cancel: Cancel,
    pub(crate) end_reason: Option<String>,
    /// 绑了游戏窗口的程序在输入锁上登记着“在跑”（ADR 060）：在等 `ask` 的、正在说一句的没有，不挡她操作游戏。从运行中
    /// 拿掉（键已松开、记录已写）时一起放掉。
    pub(crate) _presence: Option<Arc<ProgramPresence>>,
    /// 绑了游戏窗口的程序的窗口会话（按着的键记在这里）：停下等不到程序结束时直接松开。没绑窗口的什么都没按着。
    pub(crate) session: Option<Arc<GameSession>>,
    /// 程序已经结束、按着的键和鼠标键都松开了。
    pub(crate) released: Arc<AtomicBool>,
}

impl Live {
    /// 测试：一段刚开始跑的程序（没在输入锁上登记）。
    #[cfg(test)]
    pub(crate) fn for_test(session: Option<Arc<GameSession>>, released: &Arc<AtomicBool>) -> Self {
        Self {
            cancel: Cancel::default(),
            end_reason: None,
            _presence: None,
            session,
            released: released.clone(),
        }
    }

    /// 测试：这段程序 `chat()` 发到游戏聊天的那一次请求（取消是程序自己的，ADR 062 第 7 件）。
    #[cfg(test)]
    pub(crate) fn chat_request_for_test(
        &self,
        text: &str,
    ) -> kotone_core::output::game_chat::ChatRequest {
        super::program::chat_request(
            text,
            None,
            kotone_core::catalog::Caller::automation("喊话", kotone_core::catalog::Author::Player),
            &self.cancel,
        )
    }
}

#[derive(Default)]
struct Inner {
    live: HashMap<String, Live>,
    /// “停下”正在做：要操作游戏的程序不启动（[`Programs::close_launches`]）。
    launches_closed: usize,
}

/// 运行中的程序（全进程一份）。
#[derive(Default)]
pub struct Programs {
    inner: Mutex<Inner>,
}

impl Programs {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 登记一段开始跑的程序。停下正在做时，要操作游戏的（绑了窗口的）不登记、返回原因（不开始）；只说话的提醒照常。
    pub(crate) fn start(&self, id: String, live: Live) -> Result<(), String> {
        let mut inner = self.inner();
        if live.session.is_some() && inner.launches_closed > 0 {
            return Err(LAUNCH_WHILE_STOPPING.into());
        }
        inner.live.insert(id, live);
        Ok(())
    }

    /// 停一段（调度器取消它时）。
    pub(crate) fn stop_one(&self, id: &str, reason: &str) -> bool {
        match self.inner().live.get_mut(id) {
            Some(live) => {
                live.cancel.cancel();
                live.end_reason.get_or_insert_with(|| reason.to_string());
                true
            }
            None => false,
        }
    }

    /// 运行中的全部置位取消（停止原因记第一个）。返回几个。
    pub(crate) fn cancel_all(&self, reason: &str) -> usize {
        let mut inner = self.inner();
        for live in inner.live.values_mut() {
            live.cancel.cancel();
            live.end_reason.get_or_insert_with(|| reason.to_string());
        }
        inner.live.len()
    }

    /// 停止原因（结束时写进执行记录）。
    pub(crate) fn end_reason(&self, id: &str) -> Option<String> {
        self.inner()
            .live
            .get(id)
            .and_then(|live| live.end_reason.clone())
    }

    pub(crate) fn remove(&self, id: &str) {
        self.inner().live.remove(id);
    }

    pub(crate) fn len(&self) -> usize {
        self.inner().live.len()
    }

    /// “停下”期间关上要操作游戏的程序启动的门：丢掉守卫（panic 也算）就开。
    pub fn close_launches(self: &Arc<Self>) -> LaunchesClosed {
        self.inner().launches_closed += 1;
        LaunchesClosed(self.clone())
    }

    /// 停下的收尾：等被停的（取消已置位的）、绑了游戏窗口的程序都松开了按着的键，最多等到 `deadline`；到时还没结束的
    /// 由这边直接松开（程序结束时会再松一遍，松开两遍没关系）。返回直接松开的个数。
    pub(crate) fn settle(&self, deadline: Instant) -> usize {
        loop {
            let left: Vec<Arc<GameSession>> = self
                .inner()
                .live
                .values()
                .filter(|live| live.cancel.is_cancelled() && !live.released.load(Ordering::SeqCst))
                .filter_map(|live| live.session.clone())
                .collect();
            if left.is_empty() {
                return 0;
            }
            if Instant::now() >= deadline {
                for session in &left {
                    session.release_all();
                }
                return left.len();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// “停下”期间关着要操作游戏的程序启动的门（[`Programs::close_launches`]）：丢掉就开。
pub struct LaunchesClosed(Arc<Programs>);

impl Drop for LaunchesClosed {
    fn drop(&mut self) {
        let mut inner = self.0.inner();
        inner.launches_closed = inner.launches_closed.saturating_sub(1);
    }
}

/// 程序线程的收尾：[`RunEnd::release`] 松开按着的键、记下松开了；丢掉时（正常结束、panic 都算）再松一遍、从运行中拿掉，
/// panic 时先补一条执行记录（`on_panic`）。
pub(crate) struct RunEnd {
    pub(crate) programs: Arc<Programs>,
    pub(crate) id: String,
    pub(crate) session: Option<Arc<GameSession>>,
    pub(crate) released: Arc<AtomicBool>,
    /// 程序线程 panic 时补写执行记录（没 panic 时由线程自己写）。
    pub(crate) on_panic: Option<Box<dyn FnOnce() + Send>>,
}

impl RunEnd {
    /// 松开按着的键和鼠标键，记下松开了。
    pub(crate) fn release(&self) {
        if let Some(session) = &self.session {
            session.release_all();
        }
        self.released.store(true, Ordering::SeqCst);
    }
}

impl Drop for RunEnd {
    fn drop(&mut self) {
        if !self.released.load(Ordering::SeqCst) {
            self.release();
        }
        if std::thread::panicking() {
            kotone_core::log::log(&format!("automation {}: 程序线程出错（panic）", self.id));
            if let Some(record) = self.on_panic.take() {
                record();
            }
        }
        self.programs.remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::foundation::computer::fakes::{self, FakeInject, FakeWindow, Log};

    /// 一个按着 W 的窗口会话（假窗口、假 inject，记下每一下）。
    fn holding_w(log: &Arc<Log>) -> Arc<GameSession> {
        let session = GameSession::with(
            fakes::target(),
            Arc::new(FakeWindow::new(i32::MAX)),
            Arc::new(FakeInject::new(log)),
        );
        session.key_down("W").unwrap();
        Arc::new(session)
    }

    fn live(session: Option<Arc<GameSession>>, released: &Arc<AtomicBool>) -> Live {
        Live {
            cancel: Cancel::default(),
            end_reason: None,
            _presence: None,
            session,
            released: released.clone(),
        }
    }

    /// 程序线程 panic：收尾照样做——松开按着的键、记下松开了、补一条执行记录、从运行中拿掉（停下不再白等它）。
    #[test]
    fn a_program_thread_that_panics_still_lets_go() {
        let log = Arc::new(Log::default());
        let session = holding_w(&log);
        let programs = Arc::new(Programs::default());
        let released = Arc::new(AtomicBool::new(false));
        programs
            .start("run".into(), live(Some(session.clone()), &released))
            .unwrap();
        let recorded = Arc::new(AtomicUsize::new(0));
        let end = RunEnd {
            programs: programs.clone(),
            id: "run".into(),
            session: Some(session),
            released: released.clone(),
            on_panic: Some(Box::new({
                let recorded = recorded.clone();
                move || {
                    recorded.fetch_add(1, Ordering::SeqCst);
                }
            })),
        };
        let thread = std::thread::spawn(move || {
            let _end = end;
            panic!("程序线程出错");
        });
        assert!(thread.join().is_err());
        assert_eq!(log.take(), ["key_down W", "key_up W"]);
        assert!(released.load(Ordering::SeqCst));
        assert_eq!(recorded.load(Ordering::SeqCst), 1, "补了一条执行记录");
        assert_eq!(programs.len(), 0);
        programs.cancel_all("停下热键");
        assert_eq!(programs.settle(Instant::now() + Duration::from_secs(5)), 0);
    }

    /// 正常结束时不补记录（线程自己写），只松一遍、拿掉。
    #[test]
    fn a_program_that_ends_normally_is_not_recorded_twice() {
        let log = Arc::new(Log::default());
        let session = holding_w(&log);
        let programs = Arc::new(Programs::default());
        let released = Arc::new(AtomicBool::new(false));
        programs
            .start("run".into(), live(Some(session.clone()), &released))
            .unwrap();
        let recorded = Arc::new(AtomicUsize::new(0));
        let end = RunEnd {
            programs: programs.clone(),
            id: "run".into(),
            session: Some(session),
            released,
            on_panic: Some(Box::new({
                let recorded = recorded.clone();
                move || {
                    recorded.fetch_add(1, Ordering::SeqCst);
                }
            })),
        };
        end.release();
        drop(end);
        assert_eq!(log.take(), ["key_down W", "key_up W"]);
        assert_eq!(recorded.load(Ordering::SeqCst), 0);
        assert_eq!(programs.len(), 0);
    }

    /// 被停下的程序到时还没结束（卡在别处）：收尾时由停下这边直接松开它按着的键；没绑窗口的、没被停的不等。
    #[test]
    fn a_stuck_program_is_let_go_by_the_stop_itself() {
        let log = Arc::new(Log::default());
        let programs = Programs::default();
        let released = Arc::new(AtomicBool::new(false));
        programs
            .start("stuck".into(), live(Some(holding_w(&log)), &released))
            .unwrap();
        programs
            .start("reminder".into(), live(None, &Arc::default()))
            .unwrap();
        assert_eq!(
            programs.settle(Instant::now() + Duration::from_secs(5)),
            0,
            "没被停的不等"
        );
        assert_eq!(programs.cancel_all("停下热键"), 2);
        let started = Instant::now();
        assert_eq!(
            programs.settle(Instant::now() + Duration::from_millis(100)),
            1
        );
        assert!(started.elapsed() < Duration::from_secs(2), "只等到截止时间");
        assert_eq!(log.take(), ["key_down W", "key_up W"]);
    }

    /// 停下期间关着门：要操作游戏的（绑了窗口的）程序不开始，只说话的提醒照常；门开了照常（panic 也开）。
    #[test]
    fn programs_that_use_the_game_do_not_start_while_stopping() {
        let log = Arc::new(Log::default());
        let programs = Arc::new(Programs::default());
        let closed = programs.close_launches();
        assert_eq!(
            programs
                .start("keys".into(), live(Some(holding_w(&log)), &Arc::default()))
                .unwrap_err(),
            LAUNCH_WHILE_STOPPING
        );
        assert!(programs
            .start("reminder".into(), live(None, &Arc::default()))
            .is_ok());
        drop(closed);
        assert!(programs
            .start("keys".into(), live(Some(holding_w(&log)), &Arc::default()))
            .is_ok());
        let inside = programs.clone();
        assert!(std::thread::spawn(move || {
            let _closed = inside.close_launches();
            panic!("停下时出错");
        })
        .join()
        .is_err());
        assert!(programs
            .start("after".into(), live(Some(holding_w(&log)), &Arc::default()))
            .is_ok());
    }
}
