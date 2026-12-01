use super::*;

impl Orchestrator {
    /// 结束前就出错了（录音线程异常、句柄缺失）：她的会话报错；自动化的“听一句”回空闲、原因交回给它。
    async fn fail_session(&self, gen: u64, listen: bool, message: &str) {
        if listen {
            self.finish_listen(gen, Err(message.to_string())).await;
        } else {
            self.fail(gen, message);
        }
    }

    /// 结束会话：finalize → 交给她（§6 时序上半段）
    pub async fn end(&self) -> Result<(), String> {
        self.end_inner(None, None).await
    }

    /// 自动结束的代际校验与 Listening -> Transcribing 必须在同一 op 临界区。
    pub(super) async fn end_inner(
        &self,
        expected_gen: Option<u64>,
        input_ticket: Option<u64>,
    ) -> Result<(), String> {
        let (gen, mut active, listen) = {
            let _op = self.op.lock().await;
            if !self.input_ticket_is_current(input_ticket) {
                return Ok(());
            }
            let mut inner = self.inner.lock().unwrap();
            if expected_gen.is_some_and(|gen| inner.gen != gen) {
                return Ok(());
            }
            if inner.state != OrchestratorState::Listening {
                return Err(format!("当前状态 {:?} 不能结束会话", inner.state));
            }
            inner.gen += 1;
            let active = inner
                .active
                .take()
                .ok_or_else(|| "会话句柄缺失（内部错误）".to_string())?;
            inner.state = OrchestratorState::Transcribing;
            // 自动化的“听一句”：听到的一句交回给它（不交给她），这一刻记下听了多久
            let listen = inner
                .listen
                .as_mut()
                .map(|slot| slot.stop_listening())
                .is_some();
            let gen = inner.gen;
            drop(inner);
            self.emit_state(OrchestratorState::Transcribing, None);
            (gen, active, listen)
        };
        self.emit_process("capture_stopped", json!({}));

        // 停 pump 并取回 session（不持锁，允许 cancel 插队，gen 校验兜底）。
        // 顺序关键（松手丢字 P0）：先 drop guard 停采集——采集线程 join 后 pcm
        // 通道不再有新数据，pump 收到停止信号才能一次性排空通道里已缓冲的 PCM
        drop(active.guard.take());
        if let Some(tx) = active.stop_tx.take() {
            let _ = tx.send(());
        }
        let session = match active.session_rx.take() {
            Some(rx) => match rx.await {
                Ok(s) => s,
                Err(_) => {
                    self.fail_session(gen, listen, "录音线程异常结束").await;
                    return Err("录音线程异常结束".into());
                }
            },
            None => {
                self.fail_session(gen, listen, "会话句柄缺失（内部错误）")
                    .await;
                return Err("会话句柄缺失".into());
            }
        };
        // 停止辅助任务
        active.pump.abort();
        active.level_task.abort();

        // finalize（同步引擎可能耗时，spawn_blocking + 10s 超时）
        self.emit_process("finalize_started", json!({}));
        let finalize = tokio::task::spawn_blocking(move || session.finalize());
        let result = match tokio::time::timeout(self.finalize_timeout, finalize).await {
            Ok(Ok(Ok(t))) => Ok(t),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err("转写线程异常".to_string()),
            Err(_) => Err(format!("转写超时（{}s）", self.finalize_timeout.as_secs())),
        };

        // 期间被取消 → 丢弃过期结果
        if self.inner.lock().unwrap().gen != gen {
            return Ok(());
        }

        // 自动化的“听一句”：识别结果（空的也是）交回给它，回空闲；不交给她、不在她的气泡上报错
        if listen {
            if result.is_err() {
                self.emit_process(
                    "recognize_failed",
                    json!({ "outcome": "error", "errorCode": "STT_FINALIZE_FAILED" }),
                );
            }
            let failed = result.as_ref().err().cloned();
            self.finish_listen(gen, result.map(|t| t.text)).await;
            return match failed {
                Some(error) => Err(error),
                None => Ok(()),
            };
        }

        match result {
            Ok(t) => {
                // 空转录不交给她，并保留足够的脱敏指标供诊断；进入 Error 告知用户。
                if t.text.trim().is_empty() {
                    self.emit_process(
                        "transcript_empty",
                        json!({
                            "outcome": "empty",
                            "durationMs": t.latency_ms as u64,
                            "textChars": 0
                        }),
                    );
                    // 块作用域收窄 MutexGuard（绝不跨 await 持锁）
                    {
                        let _op = self.op.lock().await;
                        let mut inner = self.inner.lock().unwrap();
                        if inner.gen != gen {
                            return Ok(());
                        }
                        inner.state = OrchestratorState::Error;
                    }
                    self.emit_state(
                        OrchestratorState::Error,
                        Some(json!({ "message": "未识别到语音，请按住热键后再说一遍" })),
                    );
                    return Ok(());
                }
                let received_at_ms = kotone_core::reminders::now_ms();
                let request = {
                    let _op = self.op.lock().await;
                    let inner = self.inner.lock().unwrap();
                    if inner.gen != gen || inner.state != OrchestratorState::Transcribing {
                        return Ok(());
                    }
                    AssistantRequest {
                        session_id: inner.process_case_id.clone().unwrap_or_default(),
                        text: t.text,
                        received_at_ms,
                    }
                };
                self.run_assistant(gen, request).await
            }
            Err(e) => {
                self.emit_process(
                    "recognize_failed",
                    json!({ "outcome": "error", "errorCode": "STT_FINALIZE_FAILED" }),
                );
                self.fail(gen, &e);
                Err(e)
            }
        }
    }
}
