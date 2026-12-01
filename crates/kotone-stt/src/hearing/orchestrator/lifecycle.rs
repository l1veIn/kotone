use super::*;

impl Orchestrator {
    /// 录音设备故障等会话中止：与 cancel 相同清理，但以 Error toast 告知原因
    /// （P1-⑤：拔麦克风/驱动错误不再永久卡 Listening）。
    /// Error 保持到用户关闭/重试。
    pub async fn abort_with_message(&self, message: &str) {
        self.abort_with_code(message, "AUDIO_DEVICE_ERROR", None)
            .await;
    }

    /// 会话泵的致命错误统一中止入口：清理录音/STT 句柄并转入可见 Error。
    pub(super) async fn abort_with_code(
        &self,
        message: &str,
        error_code: &str,
        expected_gen: Option<u64>,
    ) {
        let _op = self.op.lock().await;
        let gen;
        {
            let mut inner = self.inner.lock().unwrap();
            if inner.state == OrchestratorState::Idle
                || expected_gen.is_some_and(|expected| inner.gen != expected)
            {
                return;
            }
            inner.gen += 1;
            gen = inner.gen;
            let mut active = inner.active.take();
            if let Some(token) = inner.processing_cancel.take() {
                token.cancel();
            }
            // 自动化的“听一句”：不在她的气泡上报错，回空闲，把原因交回给它（ADR 056 第 4 期）
            if let Some(slot) = inner.listen.take() {
                self.key_held.store(false, Ordering::SeqCst);
                inner.state = OrchestratorState::Idle;
                drop(inner);
                if let Some(a) = active.as_mut() {
                    a.stop();
                }
                self.emit_state(OrchestratorState::Idle, None);
                self.emit_process(
                    "session_aborted",
                    json!({ "outcome": "error", "errorCode": error_code }),
                );
                slot.fail(message);
                return;
            }
            inner.state = OrchestratorState::Error;
            drop(inner);
            if let Some(a) = active.as_mut() {
                a.stop();
            }
        }
        self.emit_state(
            OrchestratorState::Error,
            Some(json!({ "message": message })),
        );
        self.emit_process(
            "session_aborted",
            json!({ "outcome": "error", "errorCode": error_code }),
        );
        self.schedule_idle(gen);
    }

    /// 任意状态取消：回到 Idle（session cancel；她处理中置取消令牌）
    pub async fn cancel(&self) {
        self.cancel_inner(None, None).await;
    }

    pub(super) async fn cancel_inner(&self, input_ticket: Option<u64>, expected_gen: Option<u64>) {
        let _op = self.op.lock().await;
        if !self.input_ticket_is_current(input_ticket) {
            return;
        }
        if expected_gen.is_some_and(|gen| self.inner.lock().unwrap().gen != gen) {
            return;
        }
        self.cancel_locked();
    }

    /// 调用方持有 op。
    pub(super) fn cancel_locked(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.gen += 1;
        if inner.state == OrchestratorState::Idle {
            return;
        }
        let mut active = inner.active.take();
        if let Some(token) = inner.processing_cancel.take() {
            token.cancel();
        }
        // 自动化的“听一句”被取消（Esc、卸下、停下、她要用麦克风……）：丢掉交回的那一头，等着的拿到“取消了”
        if inner.listen.take().is_some() {
            // “听一句”的自动按着时让静音判停不算数的那个开关，跟着它收掉（下一个会话不带着它）
            self.key_held.store(false, Ordering::SeqCst);
        }
        inner.state = OrchestratorState::Idle;
        drop(inner);

        if let Some(a) = active.as_mut() {
            // session_rx 随 ActiveSession drop：pump 收尾时 session.cancel() 后发送失败即释放
            a.stop();
        }
        self.emit_state(OrchestratorState::Idle, None);
        self.emit_process("session_cancelled", json!({ "outcome": "cancelled" }));
    }
}
