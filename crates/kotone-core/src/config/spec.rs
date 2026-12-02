//! 配置目录的字段定义（ADR 073“共用同一套 `FieldSpec`”；ADR 066 第 2 期先建，ADR 073 第 1 期补齐）。
//!
//! Kotone 这边**只有这一个**字段定义类型：插件的设置（清单 `[[settings.fields]]`，ADR 066）、插件自带自动化的参数
//! （`[[params]]`，ADR 067）、地基自己的配置（`kotone.*`，[`super::registry`]）都用它，表单也只照它画。
//!
//! 插件标准那一侧有一份同形状的镜像（`kotone_plugin::FieldSpec`，插件只依赖 `kotone-plugin`，不能依赖本体；`kotone-core`
//! 也不能反过来依赖 `kotone-plugin`，会成环）。宿主一对一转换（`kotone_plugin::host::settings`），测试锁住两边字段一致。
//!
//! ADR 073 第 1 期补的几样都可选、有默认，清单和自动化说明块不写照常读：
//! - `effect`（改了以后什么时候生效，[`Effect`]，缺省马上生效）：插件设置改了一律经 `settings_changed` 马上通知插件，
//!   自动化参数热更新，所以标准侧的镜像不带它；
//! - `kind` 多了 `rect_list`（避让区那种一组矩形）和 `json`（地基里数组、对象这种结构化的值，例如热键表，由所属模块自己
//!   校验）：只有地基自己用，插件清单和自动化参数不收。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// 字段的种类（照 MCPB 的几种，加 `enum` 和 `secret`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    String,
    Number,
    Boolean,
    /// 从 `options` 里选一个。
    Enum,
    /// 存进凭据库，表单里遮住，不能有默认值；读值的接口一律不给明文。
    Secret,
    /// 一个文件夹的路径。
    Directory,
    /// 一个文件的路径。
    File,
    /// 一组矩形区域（覆盖层的避让区那种结构：每块 `{rect: [左, 上, 右, 下], ...}`，ADR 074）。只有地基用。
    #[serde(rename = "rect_list")]
    RectList,
    /// 结构化的值（数组、对象，例如热键表、回答方式）：由它所属的模块自己校验，表单不画。只有地基用。
    Json,
}

impl FieldKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FieldKind::String => "string",
            FieldKind::Number => "number",
            FieldKind::Boolean => "boolean",
            FieldKind::Enum => "enum",
            FieldKind::Secret => "secret",
            FieldKind::Directory => "directory",
            FieldKind::File => "file",
            FieldKind::RectList => "rect_list",
            FieldKind::Json => "json",
        }
    }

    /// 插件清单和自动化参数能不能用这一种（`rect_list`、`json` 只有地基自己用）。
    pub fn in_standard(self) -> bool {
        !matches!(self, FieldKind::RectList | FieldKind::Json)
    }
}

/// 改了以后怎么生效（以前在 `settings_guide.rs`，ADR 073 并进 [`FieldSpec`]）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Effect {
    /// 保存后立即生效。
    #[default]
    Immediate,
    /// 本地识别加载着时，要重新加载才生效（`hearing.load`；没加载则下次加载时生效；在线识别下一句就生效）。
    RestartVoice,
    /// 要重启 Kotone 才生效（`app.restart`）。
    RestartApp,
    /// 下次启动 Kotone 时生效，不必现在重启。
    NextLaunch,
}

impl Effect {
    pub fn label(self) -> &'static str {
        match self {
            Effect::Immediate => "立即生效",
            Effect::RestartVoice => "要重启语音识别",
            Effect::RestartApp => "要重启 Kotone",
            Effect::NextLaunch => "下次启动生效",
        }
    }

    pub fn is_immediate(&self) -> bool {
        *self == Effect::Immediate
    }
}

/// 按条件显示：另一个字段等于某个值时才显示。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShowIf {
    /// 另一个字段的**完整键**（同一组里的）。
    pub field: String,
    /// 那个字段等于这个值时显示。
    pub equals: Value,
}

/// 一个分组（表单排版用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldGroup {
    /// 短名（字段的 `group` 指向它）。
    pub id: String,
    /// 给玩家看的标题。
    pub label: String,
    /// 一句说明。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// 一个配置项。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldSpec {
    /// 完整键（地基 `kotone.<点分路径，snake_case>`，插件设置 `plugin.<插件 id>.<短名>`，自动化参数
    /// `automation.<自动化 id>.<短名>`）。
    pub key: String,
    pub kind: FieldKind,
    /// 给玩家看的短名。
    pub label: String,
    /// 给玩家和伙伴读的语义说明（管什么、调大调小会怎样）。必填。
    pub description: String,
    /// `enum` 的选项。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// 默认值（`secret` 没有）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    /// 必须填（只在显示着的时候算）。
    #[serde(default)]
    pub required: bool,
    /// `number` 的下限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    /// `number` 的上限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// 按条件显示。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show_if: Option<ShowIf>,
    /// 属于哪个分组（[`FieldGroup::id`]）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// 常用：true（缺省）直接画在表单里 / 出现在常用设置页；false 的收进“更多”，不挤占主设置页（搜索和伙伴照样找得到，
    /// ADR 073）。
    #[serde(default = "yes")]
    pub common: bool,
    /// 关键词（帮伙伴和搜索按口语找到这一项）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// 改了以后什么时候生效（缺省马上生效；马上生效的不写出来）。
    #[serde(default, skip_serializing_if = "Effect::is_immediate")]
    pub effect: Effect,
}

fn yes() -> bool {
    true
}

impl FieldSpec {
    /// 键的最后一段（插件设置存进 `plugins.<id>.settings` 时用的短名）。
    pub fn short(&self) -> &str {
        self.key.rsplit('.').next().unwrap_or(&self.key)
    }

    pub fn is_secret(&self) -> bool {
        self.kind == FieldKind::Secret
    }

    /// 一个值能不能放进这个字段（类型、选项、范围）。不能的说为什么（给玩家看的一句话）。
    pub fn check(&self, value: &Value) -> Result<(), String> {
        let ok = match self.kind {
            FieldKind::String | FieldKind::Directory | FieldKind::File | FieldKind::Secret => {
                value.is_string()
            }
            FieldKind::Boolean => value.is_boolean(),
            FieldKind::Number => value.as_f64().is_some_and(|n| {
                self.min.map_or(true, |min| n >= min) && self.max.map_or(true, |max| n <= max)
            }),
            FieldKind::Enum => value
                .as_str()
                .is_some_and(|v| self.options.iter().any(|o| o == v)),
            FieldKind::RectList => is_rect_list(value),
            FieldKind::Json => true,
        };
        if ok {
            return Ok(());
        }
        let shown = if self.is_secret() {
            "***".to_string()
        } else {
            value.to_string()
        };
        let range = match self.kind {
            FieldKind::Enum => format!("，可选：{}", self.options.join(" / ")),
            FieldKind::Number => match (self.min, self.max) {
                (None, None) => String::new(),
                (min, max) => format!(
                    "，范围 {} 到 {}",
                    min.map_or("-∞".into(), |m| m.to_string()),
                    max.map_or("+∞".into(), |m| m.to_string())
                ),
            },
            _ => String::new(),
        };
        Err(format!(
            "「{}」放不进 {shown}（要{}{range}）",
            self.label,
            kind_text(self.kind)
        ))
    }

    /// 这个值算不算“填了”（必填看这个）：空字符串不算。
    pub fn filled(value: Option<&Value>) -> bool {
        match value {
            None | Some(Value::Null) => false,
            Some(Value::String(s)) => !s.trim().is_empty(),
            Some(_) => true,
        }
    }
}

fn kind_text(kind: FieldKind) -> &'static str {
    match kind {
        FieldKind::String | FieldKind::Secret => "一段文字",
        FieldKind::Number => "一个数",
        FieldKind::Boolean => "开或关",
        FieldKind::Enum => "选一项",
        FieldKind::Directory => "一个文件夹",
        FieldKind::File => "一个文件",
        FieldKind::RectList => "一组矩形区域",
        FieldKind::Json => "一段结构化的值",
    }
}

/// `[{rect: [左, 上, 右, 下], ...}, ...]`：每块都有四个数的 `rect`（其余字段由所属模块查）。
fn is_rect_list(value: &Value) -> bool {
    value.as_array().is_some_and(|zones| {
        zones.iter().all(|zone| {
            zone.get("rect")
                .and_then(Value::as_array)
                .is_some_and(|rect| rect.len() == 4 && rect.iter().all(|n| n.as_f64().is_some()))
        })
    })
}

/// 一组字段现在的值：存着的（短名 → 值），没存的用默认值。`secret` 不在里面（值在凭据库）。存着的值放不进字段（类型、
/// 选项、范围不对）的按没存算。
pub fn effective_values(fields: &[FieldSpec], stored: &Map<String, Value>) -> Map<String, Value> {
    let mut out = Map::new();
    for field in fields.iter().filter(|f| !f.is_secret()) {
        let stored = stored.get(field.short()).filter(|v| field.check(v).is_ok());
        if let Some(value) = stored.or(field.default.as_ref()) {
            out.insert(field.short().to_string(), value.clone());
        }
    }
    out
}

/// 这个字段现在显示不显示（按 `show_if`：另一个字段现在的值等于它要的值）。`values` 是短名 → 值（[`effective_values`]）；
/// 看的那个字段自己不显示时，它也不显示。
pub fn visible(fields: &[FieldSpec], field: &FieldSpec, values: &Map<String, Value>) -> bool {
    visible_depth(fields, field, values, 0)
}

fn visible_depth(
    fields: &[FieldSpec],
    field: &FieldSpec,
    values: &Map<String, Value>,
    depth: usize,
) -> bool {
    let Some(show) = &field.show_if else {
        return true;
    };
    // 互相看的环（清单检查拦了“看自己”，环在这里截断）
    if depth > fields.len() {
        return false;
    }
    let Some(target) = fields.iter().find(|f| f.key == show.field) else {
        return false;
    };
    values.get(target.short()) == Some(&show.equals)
        && visible_depth(fields, target, values, depth + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn field(key: &str, kind: FieldKind) -> FieldSpec {
        FieldSpec {
            key: key.into(),
            kind,
            label: "测试".into(),
            description: "测试用".into(),
            options: Vec::new(),
            default: None,
            required: false,
            min: None,
            max: None,
            show_if: None,
            group: None,
            common: true,
            tags: Vec::new(),
            effect: Effect::Immediate,
        }
    }

    #[test]
    fn values_must_fit_the_kind() {
        let mut region = field("plugin.farm.region", FieldKind::Enum);
        region.options = vec!["east".into(), "west".into()];
        assert!(region.check(&json!("east")).is_ok());
        assert!(region.check(&json!("north")).is_err());
        let mut minutes = field("plugin.farm.minutes", FieldKind::Number);
        minutes.min = Some(0.0);
        minutes.max = Some(60.0);
        assert!(minutes.check(&json!(5)).is_ok());
        assert!(minutes.check(&json!(61)).is_err());
        assert!(minutes.check(&json!("5")).is_err());
        assert!(field("a.b.c", FieldKind::Boolean)
            .check(&json!(true))
            .is_ok());
        assert!(field("a.b.c", FieldKind::Directory)
            .check(&json!(1))
            .is_err());
    }

    /// 放不进的 secret 值不出现在原因里。
    #[test]
    fn a_secret_never_shows_up_in_the_reason() {
        let token = field("plugin.farm.token", FieldKind::Secret);
        let why = token.check(&json!(12345)).unwrap_err();
        assert!(!why.contains("12345"), "{why}");
    }

    #[test]
    fn effective_values_fall_back_to_defaults_and_skip_secrets() {
        let mut region = field("plugin.farm.region", FieldKind::Enum);
        region.options = vec!["east".into(), "west".into()];
        region.default = Some(json!("east"));
        let token = field("plugin.farm.token", FieldKind::Secret);
        let fields = [region, token];
        let mut stored = Map::new();
        assert_eq!(
            effective_values(&fields, &stored),
            json!({"region": "east"}).as_object().cloned().unwrap()
        );
        stored.insert("region".into(), json!("west"));
        stored.insert("token".into(), json!("不该在这里"));
        stored.insert("trusted".into(), json!("别的东西"));
        assert_eq!(
            effective_values(&fields, &stored),
            json!({"region": "west"}).as_object().cloned().unwrap()
        );
        // 存坏了的按没存算
        stored.insert("region".into(), json!("north"));
        assert_eq!(effective_values(&fields, &stored)["region"], "east");
    }

    #[test]
    fn show_if_follows_the_other_field_and_chains() {
        let mut region = field("plugin.farm.region", FieldKind::Enum);
        region.options = vec!["east".into(), "west".into()];
        let mut token = field("plugin.farm.token", FieldKind::Secret);
        token.show_if = Some(ShowIf {
            field: "plugin.farm.region".into(),
            equals: json!("east"),
        });
        let mut note = field("plugin.farm.note", FieldKind::String);
        note.show_if = Some(ShowIf {
            field: "plugin.farm.token".into(),
            equals: json!("x"),
        });
        let fields = [region.clone(), token.clone(), note.clone()];
        let east = json!({"region": "east"}).as_object().cloned().unwrap();
        let west = json!({"region": "west"}).as_object().cloned().unwrap();
        assert!(visible(&fields, &region, &west));
        assert!(visible(&fields, &token, &east));
        assert!(!visible(&fields, &token, &west));
        // 看的字段是 secret（值不在 values 里）：不显示
        assert!(!visible(&fields, &note, &east));
    }

    #[test]
    fn short_name_is_the_last_segment() {
        assert_eq!(
            field("plugin.farm.region", FieldKind::String).short(),
            "region"
        );
    }

    #[test]
    fn filled_ignores_blank_text() {
        assert!(!FieldSpec::filled(None));
        assert!(!FieldSpec::filled(Some(&json!("  "))));
        assert!(FieldSpec::filled(Some(&json!(false))));
        assert!(FieldSpec::filled(Some(&json!(0))));
    }

    /// ADR 073 补的字段都可选：清单、自动化说明块不写 `common`、`tags`、`effect` 照常读（`common` 缺省 true，`effect` 缺省马上
    /// 生效，马上生效的不写出来）。
    #[test]
    fn new_fields_are_optional_with_defaults() {
        let field: FieldSpec = serde_json::from_value(json!({
            "key": "plugin.farm.region",
            "kind": "string",
            "label": "服务器",
            "description": "哪个服务器"
        }))
        .unwrap();
        assert!(field.common);
        assert!(field.tags.is_empty());
        assert_eq!(field.effect, Effect::Immediate);
        let written = serde_json::to_value(&field).unwrap();
        assert!(written.get("effect").is_none(), "{written}");
        let mut restart = field.clone();
        restart.effect = Effect::RestartApp;
        assert_eq!(
            serde_json::to_value(&restart).unwrap()["effect"],
            "restart-app"
        );
    }

    #[test]
    fn rect_lists_and_structured_values() {
        let zones = field("kotone.output.overlay.avoid_zones", FieldKind::RectList);
        assert_eq!(
            serde_json::to_value(FieldKind::RectList).unwrap(),
            "rect_list"
        );
        assert_eq!(FieldKind::RectList.as_str(), "rect_list");
        assert!(zones.check(&json!([])).is_ok());
        assert!(zones
            .check(&json!([{"id": "map", "rect": [0.8, 0.7, 1.0, 1.0]}]))
            .is_ok());
        assert!(zones.check(&json!([{"rect": [0.8, 0.7]}])).is_err());
        assert!(zones.check(&json!("x")).is_err());
        assert!(field("kotone.hotkeys.bindings", FieldKind::Json)
            .check(&json!([{"key": "F8"}]))
            .is_ok());
        assert!(!FieldKind::RectList.in_standard() && !FieldKind::Json.in_standard());
        assert!(FieldKind::Secret.in_standard());
    }
}
