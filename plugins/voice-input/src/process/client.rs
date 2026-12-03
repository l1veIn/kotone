//! 问模型（以前是 `kotone-postprocess` 的 OpenAI 兼容薄客户端 `client.rs`）：润色、翻译经 [`Model`] 问一次，宿主那边是插件桥的
//! `kotone/model.chat`（玩家给她选的那条连接，[`crate::BridgeModel`]），测试里换成假的。请求怎么拼、按服务商加什么参数在本体
//! （`kotone_ai::once`；以前这里的 `completions_url` 测试跟着挪过去了）。模型说的话照旧先查一遍（[`validate_output`]）。

use crate::pipeline::{ProcessError, ProcessErrorKind, ProcessingCancelToken};

/// 一条消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// 一次请求。
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub messages: Vec<ChatMessage>,
    pub temperature: f32,
    pub max_tokens: u32,
}

/// 能问一次的模型。没选连接、没 Key、请求失败回给玩家看的原因。
pub trait Model: Send + Sync {
    fn chat(
        &self,
        request: ChatRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + '_>>;
}

/// 模型的回答：空的、比原文长太多的（说明它在解释、扩写）都不要。
pub fn validate_output(
    source: &str,
    output: &str,
    max_ratio: usize,
) -> Result<String, ProcessError> {
    let text = output.trim();
    if text.is_empty() {
        return Err(ProcessError {
            kind: ProcessErrorKind::InvalidOutput,
            message: "模型返回了空文本".into(),
        });
    }
    let limit = source.chars().count().saturating_mul(max_ratio).max(64);
    if text.chars().count() > limit {
        return Err(ProcessError {
            kind: ProcessErrorKind::InvalidOutput,
            message: format!("模型输出过长（超过 {limit} 字），已拒绝"),
        });
    }
    Ok(text.to_string())
}

/// 问一次；取消了就不等。
pub async fn chat_completion(
    model: &dyn Model,
    request: ChatRequest,
    cancel: &ProcessingCancelToken,
) -> Result<String, ProcessError> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(cancelled()),
        result = model.chat(request) => result.map_err(ProcessError::failed),
    }
}

pub(crate) fn cancelled() -> ProcessError {
    ProcessError {
        kind: ProcessErrorKind::Cancelled,
        message: "后处理已取消".into(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// 假模型：回 `answer`（里面的 `{input}` 换成最后一条 user 消息），记下问过什么。
    pub(crate) struct FakeModel {
        pub answer: Result<String, String>,
        pub asked: Mutex<Vec<ChatRequest>>,
    }

    impl FakeModel {
        pub(crate) fn answering(answer: &str) -> Self {
            Self {
                answer: Ok(answer.into()),
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    impl Model for FakeModel {
        fn chat(
            &self,
            request: ChatRequest,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + '_>>
        {
            let input = request
                .messages
                .iter()
                .rev()
                .find(|m| m.role == "user")
                .map(|m| m.content.clone())
                .unwrap_or_default();
            self.asked.lock().unwrap().push(request);
            let answer = self.answer.clone().map(|a| a.replace("{input}", &input));
            Box::pin(async move { answer })
        }
    }

    #[test]
    fn validate_output_rejects_empty_and_runaway() {
        assert!(validate_output("闪了", "   ", 2).is_err());
        assert!(validate_output("闪了", &"扩写说明书".repeat(40), 2).is_err());
        assert_eq!(validate_output("闪了", "闪现交了", 2).unwrap(), "闪现交了");
    }

    #[tokio::test]
    async fn cancelled_request_does_not_wait_for_the_model() {
        struct Never;
        impl Model for Never {
            fn chat(
                &self,
                _: ChatRequest,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<String, String>> + Send + '_>,
            > {
                Box::pin(std::future::pending())
            }
        }
        let cancel = ProcessingCancelToken::default();
        cancel.cancel();
        let error = chat_completion(
            &Never,
            ChatRequest {
                messages: Vec::new(),
                temperature: 0.2,
                max_tokens: 16,
            },
            &cancel,
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind, ProcessErrorKind::Cancelled);
    }
}
