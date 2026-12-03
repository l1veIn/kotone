//! 翻译：把一句游戏聊天翻成目标语言，尽量保住游戏术语（以前是 `kotone-postprocess` 的 Qwen-MT 在线翻译 `qwen_mt.rs`，只能用
//! 通义的翻译模型、经 `translation_options` 带术语表）。现在问伙伴的模型（[`super::Model`]，插件桥的 `kotone/model.chat`，
//! 玩家给她选的哪家都行），目标语言和术语表写进提示词；中→英的起步术语表和“玩家的术语盖过自带的”照旧。

use std::sync::Arc;

use crate::pipeline::{
    NetworkAccess, ProcessFuture, ProcessingCancelToken, ProcessingContext, ProcessorCategory,
    ProcessorConfigField, ProcessorConfigFieldKind, ProcessorDescriptor, ProcessorFactory,
    ProcessorFieldPreset, TextDocument, TextProcessor,
};
use serde_json::{json, Value};

use super::client::{chat_completion, validate_output, ChatMessage, ChatRequest, Model};

pub const PROCESSOR_ID: &str = "translation.qwen-mt";

fn preset(id: &str, display_name: &str, value: &str) -> ProcessorFieldPreset {
    ProcessorFieldPreset {
        id: id.into(),
        display_name: display_name.into(),
        value: value.into(),
    }
}

/// 设置里的语言（清单 `translate_to` 的选项）、常见写法 → 提示词里的语言名。别的原样用（玩家、她写的别的语言）。
pub fn language(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "英文" | "英语" | "en" | "english" => "English".into(),
        "日文" | "日语" | "ja" | "japanese" => "Japanese".into(),
        "韩文" | "韩语" | "ko" | "korean" => "Korean".into(),
        "中文" | "zh" | "chinese" => "Chinese".into(),
        _ => name.trim().to_string(),
    }
}

pub struct TranslateFactory {
    pub model: Arc<dyn Model>,
}

impl ProcessorFactory for TranslateFactory {
    fn descriptor(&self) -> ProcessorDescriptor {
        ProcessorDescriptor {
            id: PROCESSOR_ID.into(),
            display_name: "翻译".into(),
            description: "用她的模型把识别文本译成目标语言，并尽量保住游戏术语。".into(),
            category: ProcessorCategory::Translation,
            developer_only: false,
            network_access: NetworkAccess::Internet,
            config_fields: vec![
                ProcessorConfigField {
                    key: "targetLang".into(),
                    display_name: "目标语言".into(),
                    description: "例如 English、Japanese、Korean。".into(),
                    kind: ProcessorConfigFieldKind::Text,
                    required: true,
                    file_extensions: Vec::new(),
                    placeholder: "English".into(),
                    presets: vec![
                        preset("en", "英语", "English"),
                        preset("ja", "日语", "Japanese"),
                        preset("ko", "韩语", "Korean"),
                    ],
                    compatible_providers: Vec::new(),
                },
                ProcessorConfigField {
                    key: "sourceLang".into(),
                    display_name: "源语言（可选）".into(),
                    description: "留空则 auto。指定中文可写 Chinese。".into(),
                    kind: ProcessorConfigFieldKind::Text,
                    required: false,
                    file_extensions: Vec::new(),
                    placeholder: "auto".into(),
                    presets: Vec::new(),
                    compatible_providers: Vec::new(),
                },
            ],
        }
    }

    fn create(&self, config: &Value) -> Result<Arc<dyn TextProcessor>, String> {
        let target_lang = config
            .get("targetLang")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|lang| !lang.is_empty())
            .map(language)
            .ok_or_else(|| "请填写目标语言".to_string())?;
        let source_lang = config
            .get("sourceLang")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|lang| !lang.is_empty())
            .unwrap_or("auto")
            .to_string();
        let terms = merge_terms(
            &target_lang,
            config.get("terms").cloned().unwrap_or(Value::Array(vec![])),
        );
        Ok(Arc::new(TranslateProcessor {
            model: self.model.clone(),
            source_lang,
            target_lang,
            terms,
        }))
    }
}

struct TranslateProcessor {
    model: Arc<dyn Model>,
    source_lang: String,
    target_lang: String,
    terms: Value,
}

impl TranslateProcessor {
    /// 提示词：翻成什么、从什么翻（auto 不写）、术语照表翻。
    fn system_prompt(&self) -> String {
        let mut prompt = format!(
            "把用户的话翻译成{}。这是一句游戏聊天：简短、口语、地道。只输出译文，不要解释，不要加原文没有的内容。",
            self.target_lang
        );
        if self.source_lang != "auto" {
            prompt.push_str(&format!("原文是{}。", self.source_lang));
        }
        let terms: Vec<String> = self
            .terms
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                Some(format!(
                    "{} → {}",
                    t["source"].as_str()?,
                    t["target"].as_str()?
                ))
            })
            .collect();
        if !terms.is_empty() {
            prompt.push_str("游戏术语照这张表翻：");
            prompt.push_str(&terms.join("；"));
            prompt.push('。');
        }
        prompt
    }
}

/// 中→英起步术语。用户 config.terms 同 source 时覆盖。
const ZH_EN_TERMS: &[(&str, &str)] = &[
    ("闪现", "Flash"),
    ("传送", "Teleport"),
    ("点燃", "Ignite"),
    ("惩戒", "Smite"),
    ("治疗", "Heal"),
    ("屏障", "Barrier"),
    ("净化", "Cleanse"),
    ("虚弱", "Exhaust"),
    ("上单", "top"),
    ("中单", "mid"),
    ("打野", "jungle"),
    ("辅助", "support"),
    ("下路", "bot"),
    ("上路", "top"),
    ("中路", "mid"),
    ("大龙", "Baron"),
    ("小龙", "dragon"),
    ("先锋", "Herald"),
    ("一血", "first blood"),
    ("团战", "teamfight"),
    ("野区", "jungle"),
    ("gank", "gank"),
];

fn is_english_target(lang: &str) -> bool {
    let lang = lang.trim().to_ascii_lowercase();
    lang == "en" || lang == "english" || lang.starts_with("en-")
}

fn merge_terms(target_lang: &str, user: Value) -> Value {
    let mut map = std::collections::BTreeMap::<String, String>::new();
    if is_english_target(target_lang) {
        for (source, target) in ZH_EN_TERMS {
            map.insert((*source).into(), (*target).into());
        }
    }
    if let Value::Array(items) = user {
        for item in items {
            let Some(source) = item.get("source").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            let Some(target) = item.get("target").and_then(Value::as_str).map(str::trim) else {
                continue;
            };
            if source.is_empty() || target.is_empty() {
                continue;
            }
            map.insert(source.into(), target.into());
        }
    }
    Value::Array(
        map.into_iter()
            .map(|(source, target)| json!({ "source": source, "target": target }))
            .collect(),
    )
}

impl TextProcessor for TranslateProcessor {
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
                            content: self.system_prompt(),
                        },
                        ChatMessage {
                            role: "user".into(),
                            content: input.text.clone(),
                        },
                    ],
                    temperature: 0.1,
                    max_tokens: 128,
                },
                &cancel,
            )
            .await?;
            let text = validate_output(&input.text, &raw, 6)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::client::tests::FakeModel;
    use serde_json::json;

    #[test]
    fn english_target_gets_builtin_terms_and_user_overrides() {
        let merged = merge_terms("English", json!([{ "source": "闪现", "target": "FLASH" }]));
        let terms = merged.as_array().unwrap();
        let flash = terms.iter().find(|item| item["source"] == "闪现").unwrap();
        assert_eq!(flash["target"], "FLASH");
        assert!(terms.iter().any(|item| item["source"] == "上单"));
        assert!(merge_terms("Japanese", json!([]))
            .as_array()
            .unwrap()
            .is_empty());
    }

    /// 以前是 `process_sends_translation_options`（发给通义翻译模型的 `translation_options`）：现在目标语言、源语言和术语表
    /// 写进发给她的模型的提示词。
    #[tokio::test]
    async fn process_sends_target_language_and_terms() {
        let model = Arc::new(FakeModel::answering("Flash is down"));
        let factory = TranslateFactory {
            model: model.clone(),
        };
        let processor = factory.create(&json!({"targetLang": "英文"})).unwrap();
        let output = processor
            .process(
                TextDocument::recognized("闪现交了"),
                &ProcessingContext::default(),
                ProcessingCancelToken::default(),
            )
            .await
            .unwrap();
        assert_eq!(output.text, "Flash is down");
        {
            let asked = model.asked.lock().unwrap();
            let system = &asked[0].messages[0].content;
            assert!(system.contains("翻译成English"), "{system}");
            assert!(system.contains("闪现 → Flash"), "{system}");
            assert!(!system.contains("原文是"), "{system}");
            assert_eq!(asked[0].messages[1].content, "闪现交了");
            assert_eq!((asked[0].temperature, asked[0].max_tokens), (0.1, 128));
        }
        // 日文没有自带的术语表
        let processor = factory
            .create(&json!({"targetLang": "Japanese", "sourceLang": "Chinese"}))
            .unwrap();
        processor
            .process(
                TextDocument::recognized("闪现交了"),
                &ProcessingContext::default(),
                ProcessingCancelToken::default(),
            )
            .await
            .unwrap();
        let asked = model.asked.lock().unwrap();
        let system = &asked[1].messages[0].content;
        assert!(
            system.contains("翻译成Japanese") && system.contains("原文是Chinese"),
            "{system}"
        );
        assert!(!system.contains("术语"), "{system}");
    }

    #[test]
    fn language_names_map_to_what_the_prompt_says() {
        assert_eq!(language("英文"), "English");
        assert_eq!(language("ja"), "Japanese");
        assert_eq!(language("韩文"), "Korean");
        assert_eq!(language("Français"), "Français");
    }
}
