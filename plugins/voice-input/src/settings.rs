//! 插件设置（清单 `[settings]`，玩家在插件页「设置」里改，也在配置目录里 `plugin.voice-input.*`）→ 文字处理流水线和识别记录
//! 的配置。流程固定是 屏蔽词 → 润色 → 翻译（[`Step`]），每一步一个开关；以前 0.1 设置页里“多条可切换的流程、总开关、每步
//! 自己的超时”没有了（ADR 072 升级时恢复默认，[`crate::upgrade`]）。

use serde_json::{json, Map, Value};

use crate::pipeline::{
    PipelineConfig, PipelineStepConfig, PostProcessingConfig, StepFailurePolicy,
    DEFAULT_STEP_TIMEOUT_MS,
};
use crate::process::{blocklist, polish, translate};
use crate::records::{RecordsConfig, RecordsMode};

/// 失败时继续（best-effort）的那个选项。
pub const ON_ERROR_CONTINUE: &str = "继续使用上一步结果";
/// 失败时停下（required）的那个选项。
pub const ON_ERROR_STOP: &str = "停止，不发送";
/// 识别记录的三个选项。
pub const RECORDS_CAPPED: &str = "保留最近几条";
pub const RECORDS_ALL: &str = "全部保留";
pub const RECORDS_OFF: &str = "不记录";

/// 文字处理的一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Step {
    Filter,
    Polish,
    Translate,
}

impl Step {
    pub const ALL: [Step; 3] = [Step::Filter, Step::Polish, Step::Translate];

    /// 工具参数里的名字（`steps`）、流水线里的步骤 id。
    pub fn id(self) -> &'static str {
        match self {
            Step::Filter => "filter",
            Step::Polish => "polish",
            Step::Translate => "translate",
        }
    }

    /// 给玩家看的名字。
    pub fn name(self) -> &'static str {
        match self {
            Step::Filter => "屏蔽词",
            Step::Polish => "润色",
            Step::Translate => "翻译",
        }
    }

    pub fn from_id(id: &str) -> Option<Step> {
        Step::ALL.into_iter().find(|s| s.id() == id)
    }

    /// 要问模型（要 Key）。
    pub fn needs_model(self) -> bool {
        !matches!(self, Step::Filter)
    }
}

/// 插件设置拆开（没存过的是清单的默认值，宿主给的就是带默认值的，这里再兜一层底）。
#[derive(Debug, Clone, PartialEq)]
pub struct Prefs {
    pub filter: bool,
    /// 自己的屏蔽词表（CSV 路径）；None = 自带的。
    pub blocklist: Option<String>,
    pub polish: bool,
    /// 润色风格的名字（[`polish::style_names`] 里的一个）。
    pub polish_style: String,
    pub polish_required: bool,
    pub translate: bool,
    /// 翻译成的语言（设置里的「英文」「日文」「韩文」）。
    pub translate_to: String,
    pub translate_required: bool,
    pub records: RecordsConfig,
}

impl Default for Prefs {
    fn default() -> Self {
        Self::from_values(&Map::new())
    }
}

impl Prefs {
    pub fn from_values(values: &Map<String, Value>) -> Self {
        let flag =
            |key: &str, default: bool| values.get(key).and_then(Value::as_bool).unwrap_or(default);
        let text = |key: &str| {
            values
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let required = |key: &str| text(key).as_deref() == Some(ON_ERROR_STOP);
        let mode = match text("records").as_deref() {
            Some(RECORDS_ALL) => RecordsMode::KeepAll,
            Some(RECORDS_OFF) => RecordsMode::Off,
            _ => RecordsMode::Capped,
        };
        let max = values
            .get("records_max")
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && *n >= 1.0)
            .map(|n| n.min(100_000.0) as u32)
            .unwrap_or(1000);
        Self {
            filter: flag("filter", true),
            blocklist: text("blocklist"),
            polish: flag("polish", false),
            polish_style: text("polish_style")
                .filter(|s| polish::style_prompt(s).is_some())
                .unwrap_or_else(|| polish::style_names()[0].clone()),
            polish_required: required("polish_on_error"),
            translate: flag("translate", false),
            translate_to: text("translate_to").unwrap_or_else(|| "英文".into()),
            translate_required: required("translate_on_error"),
            records: RecordsConfig {
                mode,
                max_records: max,
                include_audio: flag("records_audio", false),
            },
        }
    }

    /// 设置里开着的步骤，按 屏蔽词 → 润色 → 翻译。
    pub fn steps_on(&self) -> Vec<Step> {
        Step::ALL.into_iter().filter(|s| self.is_on(*s)).collect()
    }

    pub fn is_on(&self, step: Step) -> bool {
        match step {
            Step::Filter => self.filter,
            Step::Polish => self.polish,
            Step::Translate => self.translate,
        }
    }

    /// 这一步失败了整次失败（屏蔽词总是：词表读不了这一句不能发出去）。
    pub fn required(&self, step: Step) -> bool {
        match step {
            Step::Filter => true,
            Step::Polish => self.polish_required,
            Step::Translate => self.translate_required,
        }
    }

    /// 一步在流水线里的配置。
    pub fn step_config(&self, step: Step) -> PipelineStepConfig {
        // 每一步都是以前的默认 5 秒（以前玩家能改，现在不给改；润色、翻译也照旧，不另放长）
        let (processor_id, config, timeout_ms) = match step {
            Step::Filter => (
                blocklist::PROCESSOR_ID,
                match &self.blocklist {
                    Some(path) => json!({ "csvPath": path }),
                    None => json!({}),
                },
                DEFAULT_STEP_TIMEOUT_MS,
            ),
            Step::Polish => (
                polish::PROCESSOR_ID,
                json!({ "style": self.polish_style }),
                DEFAULT_STEP_TIMEOUT_MS,
            ),
            Step::Translate => (
                translate::PROCESSOR_ID,
                json!({ "targetLang": self.translate_to }),
                DEFAULT_STEP_TIMEOUT_MS,
            ),
        };
        PipelineStepConfig {
            id: step.id().into(),
            processor_id: processor_id.into(),
            enabled: true,
            config,
            timeout_ms,
            on_error: if self.required(step) {
                StepFailurePolicy::Required
            } else {
                StepFailurePolicy::BestEffort
            },
        }
    }

    /// 这几步拼成的流水线配置（照给的顺序）。
    pub fn pipeline(&self, steps: &[Step]) -> PostProcessingConfig {
        PostProcessingConfig::with_pipeline(
            true,
            PipelineConfig {
                id: "voice-input".into(),
                display_name: "语音输入法".into(),
                steps: steps.iter().map(|s| self.step_config(*s)).collect(),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 清单里的默认值和这里兜的底一样：只开屏蔽词（和以前默认的“屏蔽词”流程一样），识别记录保留最近 1000 条。
    #[test]
    fn manifest_defaults_match_the_fallbacks() {
        let manifest = kotone_plugin::Manifest::from_toml(crate::MANIFEST).unwrap();
        let declared = manifest.settings.unwrap();
        let mut values = Map::new();
        for field in &declared.fields {
            if let Some(default) = &field.default {
                values.insert(field.id.clone(), default.clone());
            }
        }
        assert_eq!(Prefs::from_values(&values), Prefs::default());
        let prefs = Prefs::default();
        assert_eq!(prefs.steps_on(), vec![Step::Filter]);
        assert_eq!(prefs.records, RecordsConfig::default());
        assert!(!prefs.polish_required && !prefs.translate_required);
        // 设置里的选项就是这里认的那几个
        let options = |id: &str| {
            declared
                .fields
                .iter()
                .find(|f| f.id == id)
                .unwrap()
                .options
                .clone()
        };
        assert_eq!(
            options("polish_on_error"),
            [ON_ERROR_CONTINUE, ON_ERROR_STOP]
        );
        assert_eq!(
            options("translate_on_error"),
            [ON_ERROR_CONTINUE, ON_ERROR_STOP]
        );
        assert_eq!(
            options("records"),
            [RECORDS_CAPPED, RECORDS_ALL, RECORDS_OFF]
        );
        for to in options("translate_to") {
            assert_ne!(translate::language(&to), to, "{to} 要认得");
        }
    }

    #[test]
    fn values_become_a_pipeline_in_fixed_order() {
        let values = json!({
            "filter": true, "blocklist": "C:/words.csv",
            "polish": true, "polish_style": "队友短讯", "polish_on_error": ON_ERROR_STOP,
            "translate": true, "translate_to": "日文",
            "records": RECORDS_ALL, "records_max": 5
        });
        let prefs = Prefs::from_values(values.as_object().unwrap());
        assert_eq!(prefs.steps_on(), Step::ALL);
        let config = prefs.pipeline(&prefs.steps_on());
        let steps = &config.active_pipeline().unwrap().steps;
        assert_eq!(
            steps.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["filter", "polish", "translate"]
        );
        assert_eq!(steps[0].config, json!({"csvPath": "C:/words.csv"}));
        assert_eq!(steps[0].on_error, StepFailurePolicy::Required);
        assert_eq!(steps[1].config, json!({"style": "队友短讯"}));
        assert_eq!(steps[1].on_error, StepFailurePolicy::Required);
        assert_eq!(steps[2].config, json!({"targetLang": "日文"}));
        assert_eq!(steps[2].on_error, StepFailurePolicy::BestEffort);
        assert_eq!(prefs.records.mode, RecordsMode::KeepAll);
        // 认不得的风格回到默认
        let prefs = Prefs::from_values(
            json!({"polish_style": "火星文", "records": RECORDS_OFF})
                .as_object()
                .unwrap(),
        );
        assert_eq!(prefs.polish_style, "少改去口癖");
        assert_eq!(prefs.records.mode, RecordsMode::Off);
    }
}
