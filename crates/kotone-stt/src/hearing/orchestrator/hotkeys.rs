use super::*;
use kotone_core::hotkey_options::auto_release_ends;

impl Orchestrator {
    /// 这一下按下开始了新会话（代际变了、正在听）：记下来，按着的时候静音判停不算数。
    pub(super) fn remember_press(&self, before_gen: u64, at: std::time::Instant) {
        let (state, gen) = self.hotkey_session_snapshot();
        // 只认她的那一句（自动化的“听一句”不是这一下按下开始的，ADR 056 第 4 期）
        if gen != before_gen && state == OrchestratorState::Listening && self.listener().is_none() {
            self.key_held.store(true, Ordering::SeqCst);
            *self.key_press.lock().unwrap() = Some((gen, at));
        }
    }

    /// 松开：不再“按着”。这一下按下开始的会话还在听，并且（自动时）按了 `hold_ms` 以上，返回它的代际，由调用方结束。
    /// `hold_ms` 为 None 是按住说话（松开就结束）。
    pub(super) fn take_long_press(&self, ticket: u64, hold_ms: Option<u32>) -> Option<u64> {
        self.key_held.store(false, Ordering::SeqCst);
        let (gen, at) = self.key_press.lock().unwrap().take()?;
        if !self.input_ticket_is_current(Some(ticket)) {
            return None;
        }
        if hold_ms.is_some_and(|ms| !auto_release_ends(at.elapsed(), ms)) {
            return None;
        }
        let (state, current) = self.hotkey_session_snapshot();
        (current == gen && state == OrchestratorState::Listening && self.listener().is_none())
            .then_some(gen)
    }

    pub(super) fn hotkey_session_snapshot(&self) -> (OrchestratorState, u64) {
        let inner = self.inner.lock().unwrap();
        (inner.state, inner.gen)
    }
}
