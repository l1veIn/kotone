//! 问一次大模型（不带工具、不进伙伴的对话）：内置插件经桥的 `kotone/model.chat`（ADR 070 第 1 期，语音输入的润色、翻译）用
//! 玩家给伙伴选的那条连接。以前语音输入的文字处理（本体里单独的文字处理 crate 的 `client.rs`、`openai_compat.rs`）自己拼请求、
//! 自己按服务商加参数；插件只依赖插件桥（ADR 068），服务商的事留在本体这一侧，挪到了这里。

use kotone_core::cancel::CancellationToken;
use kotone_core::connection::ResolvedConnection;
use serde_json::{json, Value};

use crate::transport::{chat_json, AiError};

/// 问一次用的 HTTP 客户端（一个进程一个，连接复用）。
pub fn client() -> reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(reqwest::Client::new).clone()
}

/// 单次模型调用返回：文本与可选的用量估算。
#[derive(Debug, Clone, PartialEq)]
pub struct OnceReply {
    pub text: String,
    pub usage: Option<crate::agent::TokenUsage>,
}

/// 一条消息（`system` / `user` / `assistant`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub role: String,
    pub content: String,
}

/// 推理模型（先想再答）的回答上限至少这么多：短句的上限（润色 96）会被思考用光，回空文本（[`chat_once`] 当失败）。
pub const REASONER_MIN_TOKENS: u32 = 2048;

/// 看名字像关不掉思考的推理模型（`deepseek-reasoner`、`*-r1`、`*thinking*`、OpenAI 的 `o1` / `o3` / `o4`……）。
pub fn looks_like_reasoner(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    m.contains("reasoner")
        || m.contains("thinking")
        || m.ends_with("-r1")
        || m.contains("-r1-")
        || ["o1", "o3", "o4"]
            .iter()
            .any(|p| m == *p || m.starts_with(&format!("{p}-")))
}

/// 请求体：模型用连接的；`temperature`、`max_tokens` 不给就不写（服务商的默认）；服务商专有的参数照 [`extra_body_for`]
/// （能关思考的关掉）；看名字关不掉思考的推理模型（[`looks_like_reasoner`]）`max_tokens` 至少 [`REASONER_MIN_TOKENS`]。
pub fn request_body(
    connection: &ResolvedConnection,
    messages: &[Message],
    temperature: Option<f64>,
    max_tokens: Option<u32>,
) -> Value {
    request_body_with_options(connection, messages, temperature, max_tokens, false)
}

/// 同 [`request_body`]，可额外开启 `json_mode`（插入 `"response_format": {"type": "json_object"}`）。
pub fn request_body_with_options(
    connection: &ResolvedConnection,
    messages: &[Message],
    temperature: Option<f64>,
    max_tokens: Option<u32>,
    json_mode: bool,
) -> Value {
    let mut body = json!({
        "model": connection.model,
        "messages": messages
            .iter()
            .map(|m| json!({"role": m.role, "content": m.content}))
            .collect::<Vec<_>>(),
        "stream": false,
    });
    let map = body.as_object_mut().expect("对象");
    if let Some(t) = temperature {
        map.insert("temperature".into(), json!(t));
    }
    if let Some(n) = max_tokens {
        let n = if looks_like_reasoner(&connection.model) {
            n.max(REASONER_MIN_TOKENS)
        } else {
            n
        };
        map.insert("max_tokens".into(), json!(n));
    }
    if json_mode {
        map.insert("response_format".into(), json!({ "type": "json_object" }));
    }
    // DeepSeek 官方接口（服务商写成“自定义”、地址是 api.deepseek.com 的也算，和她的对话一样认）
    let provider = if crate::agent::deepseek::is_deepseek(connection) {
        "deepseek"
    } else {
        connection.provider.as_str()
    };
    if let Value::Object(extra) = extra_body_for(provider) {
        for (key, value) in extra {
            map.insert(key, value);
        }
    }
    body
}

/// 服务商专有的参数：关掉思考，短句马上回（思考会把短句的 `max_tokens` 用光、回空文本）。`enable_thinking` 是通义 Qwen3 的
/// 字段；`thinking: {type: disabled}` 是 DeepSeek 的（和她的对话里“思考强度：不思考”一样，`agent::deepseek`）。发给
/// Gemini / OpenAI / Groq 会被 400，别的不加。
pub fn extra_body_for(provider: &str) -> Value {
    match provider {
        "dashscope" | "dashscope-intl" => json!({ "enable_thinking": false }),
        "deepseek" => json!({ "thinking": { "type": "disabled" } }),
        _ => json!({}),
    }
}

fn parse_usage(u: &Value, connection: &ResolvedConnection) -> crate::agent::TokenUsage {
    let n = |p: &str| u.pointer(p).and_then(Value::as_u64);
    let input = n("/prompt_tokens");
    let cached = n("/prompt_cache_hit_tokens").or(n("/prompt_tokens_details/cached_tokens"));
    let output = n("/completion_tokens");
    let price = kotone_core::usage::price_for(
        &connection.provider,
        &connection.model,
        crate::agent::now_ms(),
    );
    crate::agent::TokenUsage {
        input_tokens: input,
        output_tokens: output,
        cached_input_tokens: cached,
        reasoning_tokens: n("/completion_tokens_details/reasoning_tokens"),
        cost_usd: None,
        cost: price
            .as_ref()
            .and_then(|p| kotone_core::usage::estimate(p, input, cached, output)),
        currency: price.map(|p| p.currency.to_string()),
    }
}

/// 发一次，回第一条候选的 `content` 与可选的 `usage`。错误不带服务商的响应、不带 Key（[`chat_json`]）。
pub async fn chat_once_with_usage(
    client: &reqwest::Client,
    connection: &ResolvedConnection,
    body: Value,
    cancel: &CancellationToken,
) -> Result<OnceReply, AiError> {
    let parsed = chat_json(
        client,
        &connection.base_url,
        connection.api_key.as_deref(),
        body,
        cancel,
    )
    .await?;
    let text = parsed
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if !text.is_empty() {
        let usage = parsed
            .get("usage")
            .filter(|v| v.is_object())
            .map(|u| parse_usage(u, connection));
        return Ok(OnceReply { text, usage });
    }
    let thought = parsed
        .pointer("/choices/0/message/reasoning_content")
        .and_then(Value::as_str)
        .is_some_and(|t| !t.trim().is_empty());
    let cut = parsed
        .pointer("/choices/0/finish_reason")
        .and_then(Value::as_str)
        == Some("length");
    Err(AiError::Failed(if thought || cut {
        format!(
            "模型 {} 只想了、没给出回答（字数上限用在了思考上）：给她换一个不带思考的模型再试",
            connection.model
        )
    } else {
        "模型返回了空文本".into()
    }))
}

/// 发一次，回第一条候选的 `content`。错误不带服务商的响应、不带 Key（[`chat_json`]）。回的是空的（推理模型把上限用在了
/// 思考上、或者服务商什么都没给）当失败，不当“改成了空”：调的那边（语音输入）照“失败时怎么办”处理，玩家看得到原因。
pub async fn chat_once(
    client: &reqwest::Client,
    connection: &ResolvedConnection,
    body: Value,
    cancel: &CancellationToken,
) -> Result<String, AiError> {
    chat_once_with_usage(client, connection, body, cancel)
        .await
        .map(|r| r.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::connection::ConnectionKind;
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn resolved(base_url: String) -> ResolvedConnection {
        ResolvedConnection {
            id: "ds".into(),
            display_name: "通义".into(),
            kind: ConnectionKind::Remote,
            provider: "dashscope".into(),
            base_url,
            model: "qwen-turbo".into(),
            api_key: Some("sk-test".into()),
        }
    }

    /// 以前在文字处理 crate 的 `client.rs` 里（同名测试）。
    #[test]
    fn completions_url_strips_trailing_slash() {
        assert_eq!(
            crate::transport::completions_url("https://api.example/v1/"),
            "https://api.example/v1/chat/completions"
        );
    }

    /// 以前 `openai_compat.rs::extra_body_is_qwen_only`。
    #[test]
    fn extra_body_is_qwen_only() {
        assert_eq!(
            extra_body_for("dashscope"),
            json!({ "enable_thinking": false })
        );
        assert_eq!(extra_body_for("gemini"), json!({}));
        assert_eq!(extra_body_for("openai"), json!({}));
        // 请求体里也只有通义带
        let messages = [Message {
            role: "user".into(),
            content: "那个闪了".into(),
        }];
        let body = request_body(&resolved("x".into()), &messages, Some(0.2), Some(96));
        assert_eq!(body["enable_thinking"], false);
        assert_eq!(body["temperature"], 0.2);
        assert_eq!(body["max_tokens"], 96);
        assert_eq!(body["model"], "qwen-turbo");
        let deepseek = ResolvedConnection {
            provider: "deepseek".into(),
            ..resolved("x".into())
        };
        let body = request_body(&deepseek, &messages, None, None);
        assert!(body.get("enable_thinking").is_none());
        assert!(body.get("temperature").is_none());
        assert!(body.get("max_tokens").is_none());
    }

    /// 推理模型：DeepSeek 关掉思考（和她的对话里“不思考”同一个字段）；看名字关不掉思考的，短句的上限放到够思考用。
    #[test]
    fn thinking_is_turned_off_or_given_room() {
        let messages = [Message {
            role: "user".into(),
            content: "那个闪了".into(),
        }];
        let deepseek = ResolvedConnection {
            provider: "deepseek".into(),
            model: "deepseek-chat".into(),
            ..resolved("x".into())
        };
        let body = request_body(&deepseek, &messages, Some(0.2), Some(96));
        assert_eq!(body["thinking"], json!({"type": "disabled"}));
        assert_eq!(body["max_tokens"], 96);
        let reasoner = ResolvedConnection {
            model: "deepseek-reasoner".into(),
            ..deepseek.clone()
        };
        let body = request_body(&reasoner, &messages, Some(0.2), Some(96));
        assert_eq!(body["max_tokens"], REASONER_MIN_TOKENS);
        for model in [
            "deepseek-reasoner",
            "DeepSeek-R1",
            "deepseek-r1-distill-qwen",
            "o3-mini",
            "o1",
            "qwen3-thinking",
        ] {
            assert!(looks_like_reasoner(model), "{model}");
        }
        for model in [
            "deepseek-chat",
            "deepseek-flash",
            "qwen-turbo",
            "gpt-4o-mini",
            "o",
            "glm-4-air",
        ] {
            assert!(!looks_like_reasoner(model), "{model}");
        }
        let openai = ResolvedConnection {
            provider: "openai".into(),
            model: "gpt-4o-mini".into(),
            ..resolved("x".into())
        };
        let body = request_body(&openai, &messages, None, Some(96));
        assert!(body.get("thinking").is_none() && body.get("enable_thinking").is_none());
        assert_eq!(body["max_tokens"], 96);
        // 服务商写成自定义、地址是 DeepSeek 官方的：照样关思考
        let custom = ResolvedConnection {
            provider: "custom".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-flash".into(),
            ..resolved("x".into())
        };
        let body = request_body(&custom, &messages, None, Some(96));
        assert_eq!(body["thinking"], json!({"type": "disabled"}));
    }

    /// 真接口：`KOTONE_REAL_DEEPSEEK_KEY` 只从环境变量读，不打印、不读凭据库。照语音输入润色、翻译的样子（短句、上限 96 /
    /// 128）问 DeepSeek 的默认模型和推理模型各一次：都要回非空的字。
    #[tokio::test]
    #[ignore = "needs KOTONE_REAL_DEEPSEEK_KEY and network; costs a fraction of a cent"]
    async fn real_deepseek_short_answers_are_not_eaten_by_thinking() {
        let key = std::env::var("KOTONE_REAL_DEEPSEEK_KEY").expect("KOTONE_REAL_DEEPSEEK_KEY");
        for model in ["deepseek-flash", "deepseek-chat", "deepseek-reasoner"] {
            let connection = ResolvedConnection {
                id: "real".into(),
                display_name: "DeepSeek".into(),
                kind: ConnectionKind::Remote,
                provider: "deepseek".into(),
                base_url: "https://api.deepseek.com/v1".into(),
                model: model.into(),
                api_key: Some(key.clone()),
            };
            for (system, user, max) in [
                (
                    "把玩家在游戏里说的一句话去掉口癖、改正明显的识别错误，只回改好的那句话。",
                    "那个，呃，我闪现交了",
                    96,
                ),
                (
                    "把这句游戏聊天翻译成英文，只回译文。术语：闪现 → Flash，打野 → jungle。",
                    "打野来下路，我闪现交了",
                    128,
                ),
            ] {
                let messages = [
                    Message {
                        role: "system".into(),
                        content: system.into(),
                    },
                    Message {
                        role: "user".into(),
                        content: user.into(),
                    },
                ];
                let body = request_body(&connection, &messages, Some(0.2), Some(max));
                let started = std::time::Instant::now();
                let text = chat_once(&client(), &connection, body, &CancellationToken::default())
                    .await
                    .unwrap_or_else(|e| panic!("{model}: {e}"));
                assert!(!text.is_empty(), "{model}");
                eprintln!(
                    "{model}: {user} → {text}（{} ms）",
                    started.elapsed().as_millis()
                );
            }
        }
    }

    /// 回空文本当失败（推理模型把上限用在思考上时说清楚），不当“改成了空”。
    #[tokio::test]
    async fn an_empty_answer_is_a_failure() {
        for (reply, expect) in [
            (
                json!({"choices": [{"message": {"content": "", "reasoning_content": "先想想……"}, "finish_reason": "length"}]}),
                "只想了",
            ),
            (
                json!({"choices": [{"message": {"content": "  "}, "finish_reason": "stop"}]}),
                "空文本",
            ),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/chat/completions"))
                .respond_with(ResponseTemplate::new(200).set_body_json(reply))
                .mount(&server)
                .await;
            let connection = resolved(server.uri());
            let body = request_body(&connection, &[], None, Some(96));
            let error = chat_once(
                &reqwest::Client::new(),
                &connection,
                body,
                &CancellationToken::default(),
            )
            .await
            .unwrap_err();
            assert!(error.to_string().contains(expect), "{error}");
        }
    }

    /// 以前 `openai_compat.rs::process_returns_model_content`：回模型说的字。
    #[tokio::test]
    async fn chat_once_returns_model_content() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(body_partial_json(
                json!({"model": "qwen-turbo", "enable_thinking": false}),
            ))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{ "message": { "content": "闪现交了" } }]
            })))
            .mount(&server)
            .await;
        let connection = resolved(server.uri());
        let body = request_body(
            &connection,
            &[Message {
                role: "user".into(),
                content: "那个闪了".into(),
            }],
            Some(0.2),
            Some(96),
        );
        let text = chat_once(
            &reqwest::Client::new(),
            &connection,
            body,
            &CancellationToken::default(),
        )
        .await
        .unwrap();
        assert_eq!(text, "闪现交了");
    }

    #[test]
    fn request_body_with_options_sets_json_mode() {
        let messages = [Message {
            role: "user".into(),
            content: "return json".into(),
        }];
        let conn = resolved("x".into());
        let plain = request_body_with_options(&conn, &messages, None, None, false);
        assert!(plain.get("response_format").is_none());
        let json_mode = request_body_with_options(&conn, &messages, Some(0.1), Some(256), true);
        assert_eq!(
            json_mode["response_format"],
            json!({"type": "json_object"})
        );
        assert_eq!(json_mode["temperature"], 0.1);
        assert_eq!(json_mode["max_tokens"], 256);
    }

    #[tokio::test]
    async fn chat_once_with_usage_parses_tokens_cache_hits_and_cost() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{ "message": { "content": "{\"ok\":true}" } }],
                "usage": {
                    "prompt_tokens": 120,
                    "completion_tokens": 40,
                    "prompt_cache_hit_tokens": 80,
                    "completion_tokens_details": { "reasoning_tokens": 12 }
                }
            })))
            .mount(&server)
            .await;
        let connection = ResolvedConnection {
            provider: "deepseek".into(),
            model: "deepseek-chat".into(),
            ..resolved(server.uri())
        };
        let body = request_body_with_options(&connection, &[], None, Some(128), true);
        let reply = chat_once_with_usage(
            &reqwest::Client::new(),
            &connection,
            body,
            &CancellationToken::default(),
        )
        .await
        .unwrap();
        assert_eq!(reply.text, "{\"ok\":true}");
        let usage = reply.usage.expect("usage should be parsed");
        assert_eq!(usage.input_tokens, Some(120));
        assert_eq!(usage.output_tokens, Some(40));
        assert_eq!(usage.cached_input_tokens, Some(80));
        assert_eq!(usage.reasoning_tokens, Some(12));
        assert!(usage.cost.is_some());
        assert_eq!(usage.currency.as_deref(), Some("CNY"));

        // OpenAI-style prompt_tokens_details.cached_tokens fallback + no usage
        let server2 = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "choices": [{ "message": { "content": "hi" } }],
                "usage": {
                    "prompt_tokens": 50,
                    "completion_tokens": 10,
                    "prompt_tokens_details": { "cached_tokens": 25 }
                }
            })))
            .mount(&server2)
            .await;
        let openai = ResolvedConnection {
            provider: "openai".into(),
            model: "gpt-4o-mini".into(),
            ..resolved(server2.uri())
        };
        let reply2 = chat_once_with_usage(
            &reqwest::Client::new(),
            &openai,
            request_body(&openai, &[], None, None),
            &CancellationToken::default(),
        )
        .await
        .unwrap();
        let usage2 = reply2.usage.unwrap();
        assert_eq!(usage2.cached_input_tokens, Some(25));
        assert_eq!(usage2.input_tokens, Some(50));
        assert_eq!(usage2.output_tokens, Some(10));
    }
}
