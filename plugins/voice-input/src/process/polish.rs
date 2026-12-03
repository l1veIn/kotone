//! 润色：去口癖、修口误、少改、保住游戏术语（以前是 `kotone-postprocess` 的通用 OpenAI 兼容润色 `openai_compat.rs`；提示词和
//! 十一种风格原样搬来）。以前自己选「API 连接」里的一条；现在问伙伴的模型（[`super::Model`]，插件桥的 `kotone/model.chat`），
//! 通义要关思考那类按服务商加的参数在本体（`kotone_ai::once`，那条测试 `extra_body_is_qwen_only` 跟着挪过去了）。

use std::sync::Arc;

use crate::pipeline::{
    NetworkAccess, ProcessFuture, ProcessingCancelToken, ProcessingContext, ProcessorCategory,
    ProcessorConfigField, ProcessorConfigFieldKind, ProcessorDescriptor, ProcessorFactory,
    ProcessorFieldPreset, TextDocument, TextProcessor,
};
use serde_json::Value;

use super::client::{chat_completion, validate_output, ChatMessage, ChatRequest, Model};

pub const PROCESSOR_ID: &str = "writing.openai-compat";

pub const DEFAULT_SYSTEM_PROMPT: &str = "\
只输出清理后的短句。
删除口癖（那个/就是/嗯/啊），修正明显识别错误。
不要改变意思，不要添词，不要变正式，不要解释。
原文里已有的专有名词保持原样。";

pub struct PolishFactory {
    pub model: Arc<dyn Model>,
}

impl ProcessorFactory for PolishFactory {
    fn descriptor(&self) -> ProcessorDescriptor {
        ProcessorDescriptor {
            id: PROCESSOR_ID.into(),
            display_name: "AI 润色".into(),
            description: "用她的模型去掉口癖、修正口误，并尽量保持原意和游戏术语。".into(),
            category: ProcessorCategory::Writing,
            developer_only: false,
            network_access: NetworkAccess::Internet,
            config_fields: vec![ProcessorConfigField {
                key: "systemPrompt".into(),
                display_name: "系统提示".into(),
                description: "留空则使用默认的少改、去口癖提示。点下方模板可一键填入。".into(),
                kind: ProcessorConfigFieldKind::Text,
                required: false,
                file_extensions: Vec::new(),
                placeholder: DEFAULT_SYSTEM_PROMPT.into(),
                presets: writing_prompt_presets(),
                compatible_providers: Vec::new(),
            }],
        }
    }

    /// 配置：`systemPrompt`（写了就用它）、`style`（风格的 id 或名字，[`style_prompt`]）、`maxTokens`（16 到 256，默认 96）。
    fn create(&self, config: &Value) -> Result<Arc<dyn TextProcessor>, String> {
        let custom = config
            .get("systemPrompt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|prompt| !prompt.is_empty());
        let system_prompt = match custom {
            Some(prompt) => prompt.to_string(),
            None => match config
                .get("style")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(style) => {
                    style_prompt(style).ok_or_else(|| format!("没有「{style}」这种润色风格"))?
                }
                None => DEFAULT_SYSTEM_PROMPT.to_string(),
            },
        };
        let max_tokens = config
            .get("maxTokens")
            .and_then(Value::as_u64)
            .unwrap_or(96)
            .clamp(16, 256) as u32;
        Ok(Arc::new(PolishProcessor {
            model: self.model.clone(),
            system_prompt,
            max_tokens,
        }))
    }
}

/// 一种风格（id 如 `teammate`，或名字如「队友短讯」）的提示词。不认识是 None。
pub fn style_prompt(style: &str) -> Option<String> {
    writing_prompt_presets()
        .into_iter()
        .find(|p| p.id == style || p.display_name == style)
        .map(|p| p.value)
}

/// 风格的名字（设置里的选项、页面上显示的），按顺序。
pub fn style_names() -> Vec<String> {
    writing_prompt_presets()
        .into_iter()
        .map(|p| p.display_name)
        .collect()
}

struct PolishProcessor {
    model: Arc<dyn Model>,
    system_prompt: String,
    max_tokens: u32,
}

impl TextProcessor for PolishProcessor {
    fn process<'a>(
        &'a self,
        input: TextDocument,
        _context: &'a ProcessingContext,
        cancel: ProcessingCancelToken,
    ) -> ProcessFuture<'a> {
        Box::pin(async move {
            let raw = chat_completion(
                self.model.as_ref(),
                ChatRequest {
                    messages: vec![
                        ChatMessage {
                            role: "system".into(),
                            content: self.system_prompt.clone(),
                        },
                        ChatMessage {
                            role: "user".into(),
                            content: input.text.clone(),
                        },
                    ],
                    temperature: 0.2,
                    max_tokens: self.max_tokens,
                },
                &cancel,
            )
            .await?;
            let text = validate_output(&input.text, &raw, 2)?;
            if cancel.is_cancelled() {
                return Err(super::client::cancelled());
            }
            Ok(TextDocument {
                source_text: input.source_text,
                text,
            })
        })
    }
}

fn writing_prompt_presets() -> Vec<ProcessorFieldPreset> {
    let keep_terms = "不要添加原文没有的词。专有名词保持原样。不要解释。";
    vec![
        ProcessorFieldPreset {
            id: "default".into(),
            display_name: "少改去口癖".into(),
            value: DEFAULT_SYSTEM_PROMPT.into(),
        },
        ProcessorFieldPreset {
            id: "teammate".into(),
            display_name: "队友短讯".into(),
            value: format!("把口语收成能直接发进游戏聊天的一句短话。删口癖，不扩写。{keep_terms}"),
        },
        ProcessorFieldPreset {
            id: "cute".into(),
            display_name: "猫娘可爱".into(),
            value: format!("改写成可爱、带一点猫娘口吻的短句，但意思不变。{keep_terms}"),
        },
        ProcessorFieldPreset {
            id: "poet".into(),
            display_name: "诗人".into(),
            value: format!("把用户的意思改写为一首短小精炼的五言或七言绝句小诗，准确表达原意，朗朗上口，不附带多余解释或无关文字。{keep_terms}"),
        },
        ProcessorFieldPreset {
            id: "academic".into(),
            display_name: "严谨学术".into(),
            value: format!("改写成简洁、克制的书面短句。{keep_terms}"),
        },
        ProcessorFieldPreset {
            id: "business".into(),
            display_name: "商务正式".into(),
            value: format!("改写成礼貌、正式的短句。{keep_terms}"),
        },
        ProcessorFieldPreset {
            id: "humor".into(),
            display_name: "幽默段子".into(),
            value: format!("改写成俏皮短句，不要变成段子长文。{keep_terms}"),
        },
        ProcessorFieldPreset {
            id: "english".into(),
            display_name: "改写成英文".into(),
            value: rewrite_chat_prompt("英文"),
        },
        ProcessorFieldPreset {
            id: "japanese".into(),
            display_name: "改写成日文".into(),
            value: rewrite_chat_prompt("日语"),
        },
        ProcessorFieldPreset {
            id: "korean".into(),
            display_name: "改写成韩文".into(),
            value: rewrite_chat_prompt("韩语"),
        },
        ProcessorFieldPreset {
            id: "fix-only".into(),
            display_name: "只纠错".into(),
            value: format!("只修正明显识别错误，不改语气、不删口癖、不润色。{keep_terms}"),
        },
    ]
}

fn rewrite_chat_prompt(language: &str) -> String {
    format!(
        "改写成一句简短{language}游戏聊天。专有名词保持原文。这是润色，不是机器翻译。不要添加原文没有的词。专有名词保持原样。不要解释。要地道一点。"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::ProcessingCancelToken;
    use crate::process::client::tests::FakeModel;
    use serde_json::json;

    fn factory(model: Arc<FakeModel>) -> PolishFactory {
        PolishFactory { model }
    }

    /// 以前是 `create_requires_connection_and_key`（自己选连接、查 Key）：现在没连接、没 Key 由宿主回（插件桥的测试和
    /// `tests/tools.rs` 的 `polish_and_translate_without_a_key_fail_clearly` 管），这里查风格认 id 和名字、不认识的拒绝。
    #[test]
    fn create_picks_a_style_by_id_or_name_and_rejects_unknown_ones() {
        let model = Arc::new(FakeModel::answering("x"));
        assert!(factory(model.clone()).create(&json!({})).is_ok());
        assert!(factory(model.clone())
            .create(&json!({"style": "teammate"}))
            .is_ok());
        assert!(factory(model.clone())
            .create(&json!({"style": "队友短讯"}))
            .is_ok());
        match factory(model).create(&json!({"style": "火星文"})) {
            Err(error) => assert!(error.contains("火星文")),
            Ok(_) => panic!("unknown style should fail"),
        }
    }

    #[tokio::test]
    async fn process_returns_model_content() {
        let model = Arc::new(FakeModel::answering("闪现交了"));
        let processor = factory(model.clone())
            .create(&json!({"style": "队友短讯"}))
            .unwrap();
        let output = processor
            .process(
                TextDocument::recognized("那个闪了"),
                &ProcessingContext::default(),
                ProcessingCancelToken::default(),
            )
            .await
            .unwrap();
        assert_eq!(output.text, "闪现交了");
        let asked = model.asked.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].messages[0].role, "system");
        assert_eq!(
            asked[0].messages[0].content,
            style_prompt("teammate").unwrap()
        );
        assert_eq!(asked[0].messages[1].content, "那个闪了");
        assert_eq!((asked[0].temperature, asked[0].max_tokens), (0.2, 96));
    }

    #[test]
    fn writing_prompt_exposes_default_and_templates() {
        let field = factory(Arc::new(FakeModel::answering("x")))
            .descriptor()
            .config_fields
            .into_iter()
            .find(|field| field.key == "systemPrompt")
            .unwrap();
        assert!(field.placeholder.contains("删除口癖"));
        assert_eq!(field.presets.len(), 11);
        assert_eq!(field.presets[0].id, "default");
        assert_eq!(field.presets[0].value, DEFAULT_SYSTEM_PROMPT);
        assert!(field.presets.iter().any(|preset| preset.id == "cute"));
        assert_eq!(
            field
                .presets
                .iter()
                .find(|preset| preset.id == "korean")
                .unwrap()
                .value,
            "改写成一句简短韩语游戏聊天。专有名词保持原文。这是润色，不是机器翻译。不要添加原文没有的词。专有名词保持原样。不要解释。要地道一点。"
        );
    }

    /// 设置里的风格选项（清单 `polish_style` 的 `options`）和这里的十一种一一对上。
    #[test]
    fn the_settings_style_options_are_the_presets() {
        let manifest = kotone_plugin::Manifest::from_toml(crate::MANIFEST).unwrap();
        let field = manifest
            .settings
            .unwrap()
            .fields
            .into_iter()
            .find(|f| f.id == "polish_style")
            .unwrap();
        assert_eq!(field.options, style_names());
        assert_eq!(field.default, Some(json!(style_names()[0])));
    }
}
