//! 插件的设置（ADR 066 第 2 期，“设置由清单声明”）：宿主这一半。
//!
//! - **一个字段定义**：Kotone 这边只有 `kotone_core::config::FieldSpec`。清单里的是标准侧的镜像（[`crate::FieldSpec`]），这里
//!   一对一换过去（[`to_core`]）：短名 → 键 `plugin.<插件 id>.<短名>`，`type` → `kind`，其余原样；`show_if.field` 也换成完整键。
//!   `tests` 里把两边每个字段都点一遍（加了字段不跟着改就编不过），再来回换一遍比对。
//! - **存在哪**：非 `secret` 的值按短名存进 `plugins.<id>.settings`（外壳的 [`super::Services::plugin_settings`] /
//!   [`super::Services::save_plugin_settings`]，带清单 `[settings] version`）；`secret` 存进凭据库，条目名就是插件经桥存凭据的那一种
//!   `plugin:<插件 id>:<短名>`（[`super::secret_entry`]），插件用 `kotone/secret.get` 按短名读——同一个插件、同一个名字就是同一条。
//!   **`secret` 的值从不进设置、日志、诊断、表单**（表单只知道“存了没有”）。
//! - **保存**（[`super::PluginHost::save_settings`]）：格式旧了先迁（插件起得来时）→ 逐个查 → 必填（显示着的才算）→
//!   `[settings.test]`（插件起得来就把还没存的那份放进 `_meta.kotone/settingsTest` 调它的工具，不行就不存；起不来不试、直接存，
//!   标 `untested`）→ 先写值（重新读最新的、只合进改的；没迁成的版本号不动），再存凭据（失败就恢复原样）→ 插件在跑就发
//!   `settings_changed`。
//! - **迁格式**（[`pending_migrate`]）：存着的版本比清单旧，宿主启动插件时握手以后先发 `kotone/settings.migrate`，迁完才算
//!   起来了；没迁成照旧存着，不丢。
//! - **凭据失效**：插件经 `kotone/settings.invalid` 报某个 `secret` 字段失效了，插件页显示“重新登录”；玩家重新填了、或者插件自己
//!   存了新的，就不显示了（只记在内存里，插件每次启动都清掉，要插件再报）。

use std::collections::BTreeMap;

use kotone_core::config as core;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::manifest::{FieldGroup, FieldKind, FieldSpec, Settings as Declared, ShowIf};

/// 插件设置在配置目录里的键：`plugin.<插件 id>.<短名>`（ADR 073）。
pub fn key(plugin: &str, short: &str) -> String {
    format!("plugin.{plugin}.{short}")
}

/// 标准侧的种类 → Kotone 的。
pub fn kind_to_core(kind: FieldKind) -> core::FieldKind {
    match kind {
        FieldKind::String => core::FieldKind::String,
        FieldKind::Number => core::FieldKind::Number,
        FieldKind::Boolean => core::FieldKind::Boolean,
        FieldKind::Enum => core::FieldKind::Enum,
        FieldKind::Secret => core::FieldKind::Secret,
        FieldKind::Directory => core::FieldKind::Directory,
        FieldKind::File => core::FieldKind::File,
    }
}

/// Kotone 的种类 → 标准侧的。`rect_list`、`json` 只有地基自己的配置用（ADR 073），标准里没有：None。
pub fn kind_from_core(kind: core::FieldKind) -> Option<FieldKind> {
    Some(match kind {
        core::FieldKind::String => FieldKind::String,
        core::FieldKind::Number => FieldKind::Number,
        core::FieldKind::Boolean => FieldKind::Boolean,
        core::FieldKind::Enum => FieldKind::Enum,
        core::FieldKind::Secret => FieldKind::Secret,
        core::FieldKind::Directory => FieldKind::Directory,
        core::FieldKind::File => FieldKind::File,
        core::FieldKind::RectList | core::FieldKind::Json => return None,
    })
}

/// 清单里的一个字段 → Kotone 的（`plugin` 是插件 id）。
pub fn to_core(plugin: &str, field: &FieldSpec) -> core::FieldSpec {
    // 解构到每个字段（不用 `..`）：标准侧加了字段，这里不跟着改就编不过
    let FieldSpec {
        id,
        kind,
        label,
        description,
        options,
        default,
        required,
        min,
        max,
        show_if,
        group,
        common,
        tags,
    } = field;
    core::FieldSpec {
        key: key(plugin, id),
        kind: kind_to_core(*kind),
        label: label.clone(),
        description: description.clone(),
        options: options.clone(),
        default: default.clone(),
        required: *required,
        min: *min,
        max: *max,
        show_if: show_if.as_ref().map(|s| core::ShowIf {
            field: key(plugin, &s.field),
            equals: s.equals.clone(),
        }),
        group: group.clone(),
        common: *common,
        tags: tags.clone(),
        // 插件设置改了一律经 `settings_changed` 马上通知插件：标准侧不写生效方式
        effect: core::Effect::Immediate,
    }
}

/// Kotone 的一个字段 → 标准侧的（键只留最后一段短名）。插件设置只往 Kotone 那边换；这一半给测试来回比对，以后自动化参数
/// （ADR 067）写回清单样子时也用。标准里没有的种类（`rect_list`、`json`，只有地基用）换不过去：None。`effect` 标准侧没有
/// （插件设置、自动化参数都马上生效），不带过去。
pub fn from_core(field: &core::FieldSpec) -> Option<FieldSpec> {
    let core::FieldSpec {
        key,
        kind,
        label,
        description,
        options,
        default,
        required,
        min,
        max,
        show_if,
        group,
        common,
        tags,
        effect: _,
    } = field;
    let short = |k: &str| k.rsplit('.').next().unwrap_or(k).to_string();
    Some(FieldSpec {
        id: short(key),
        kind: kind_from_core(*kind)?,
        label: label.clone(),
        description: description.clone(),
        options: options.clone(),
        default: default.clone(),
        required: *required,
        min: *min,
        max: *max,
        show_if: show_if.as_ref().map(|s| ShowIf {
            field: short(&s.field),
            equals: s.equals.clone(),
        }),
        group: group.clone(),
        common: *common,
        tags: tags.clone(),
    })
}

/// 清单里的分组 → Kotone 的。
pub fn group_to_core(group: &FieldGroup) -> core::FieldGroup {
    let FieldGroup {
        id,
        label,
        description,
    } = group;
    core::FieldGroup {
        id: id.clone(),
        label: label.clone(),
        description: description.clone(),
    }
}

/// 一个插件清单里的全部字段（Kotone 的样子）。
pub fn fields(plugin: &str, declared: &Declared) -> Vec<core::FieldSpec> {
    declared.fields.iter().map(|f| to_core(plugin, f)).collect()
}

/// 配置目录里一个插件的设置（ADR 073 第 3 期“三个命名空间”的 `plugin.*`）：清单 `[[settings.fields]]` 每个字段一项，键
/// `plugin.<插件 id>.<短名>`（[`to_core`]），存在 `plugins.<id>.settings`（`secret` 在凭据库），位置是插件页的「设置」。
/// `name` 是插件给玩家看的名字。
pub fn config_entries(plugin: &str, name: &str, declared: &Declared) -> Vec<core::registry::Entry> {
    fields(plugin, declared)
        .into_iter()
        .map(|spec| {
            core::registry::Entry::plugin(plugin, spec, Some(format!("插件 → {name} → 设置")))
        })
        .collect()
}

/// 外壳存着的一个插件的设置（`plugins.<id>.settings` 和 `settingsVersion`）。`values` 里除了字段的值，可能还有 Kotone 自己
/// 记的东西（[`crate::naming::RESERVED_SETTING_IDS`]，例如第三方插件的信任），宿主原样留着。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredSettings {
    /// 照清单第几版存的（0 = 还没照清单存过）。
    pub version: u32,
    pub values: Map<String, Value>,
}

/// 设置格式要不要迁：清单有设置、存过（版本不是 0）、存着的版本比清单旧。
pub fn pending_migrate(
    declared: Option<&Declared>,
    stored: &StoredSettings,
) -> Option<crate::bridge::MigrateRange> {
    let declared = declared?;
    (stored.version != 0 && stored.version < declared.version).then_some(
        crate::bridge::MigrateRange {
            from: stored.version,
            to: declared.version,
        },
    )
}

/// 一个 `secret` 字段的样子（表单只知道这些，不知道值）。
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretState {
    /// 凭据库里存着。
    pub set: bool,
    /// 插件报了失效（`kotone/settings.invalid`）：给玩家看的原因（插件没写时是空的）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invalid: Option<String>,
}

/// 插件页的表单要的全部东西（[`super::PluginHost::settings_form`]）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsForm {
    pub plugin: String,
    /// 清单 `[settings] version`。
    pub version: u32,
    pub fields: Vec<core::FieldSpec>,
    pub groups: Vec<core::FieldGroup>,
    /// 现在的值（短名 → 值，没存的是默认值；`secret` 不在里面）。
    pub values: Map<String, Value>,
    /// 每个 `secret` 字段（短名）存了没有、失效了没有。
    pub secrets: BTreeMap<String, SecretState>,
    /// 保存前要调的工具（`[settings.test]`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
    /// 插件自己的登录流程（`[settings.login]`，第 4 步 ADR 068）：“重新登录”调这个工具（有页面的再打开那一页）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login: Option<crate::manifest::SettingsLogin>,
    /// 登录了没有（`[settings.login] state` 指的那一项，从状态表里读；没写那一项、状态表里还没有时 None）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_in: Option<bool>,
    /// 去插件某一页的入口（`[[settings.pages]]`，第 4 步 8e）：插件页「设置」里每个一行“打开”。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pages: Vec<crate::manifest::SettingsPage>,
    /// 只在保存回来的表单上：清单写了保存前测试，但插件这时起不来（等游戏但游戏没开、已停止、出错），没试就存下了。
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub untested: bool,
}

/// 玩家这次要存的（只写改了的）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsChange {
    /// 短名 → 新值；null = 恢复默认（不再存）。不能有 `secret`。
    #[serde(default)]
    pub values: Map<String, Value>,
    /// `secret` 的短名 → 新值；null = 清掉。
    #[serde(default)]
    pub secrets: BTreeMap<String, Option<String>>,
}

/// 存不了的原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SaveError {
    /// 没有这个插件，或者它的清单里没有设置。
    NoSettings { message: String },
    /// 某个字段的值不对（`field` 是短名）。
    Invalid { field: String, message: String },
    /// 必填的没填。
    Required { field: String, message: String },
    /// `[settings.test]` 没过（插件说的话，或者插件没在运行）。什么都没存。
    Test { message: String },
    /// 凭据库、设置文件写不进去。
    Store { message: String },
}

impl SaveError {
    pub fn message(&self) -> &str {
        match self {
            SaveError::NoSettings { message }
            | SaveError::Invalid { message, .. }
            | SaveError::Required { message, .. }
            | SaveError::Test { message }
            | SaveError::Store { message } => message,
        }
    }
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for SaveError {}

/// 查这次要存的、算出存了以后的值（不碰任何存储）。返回：存了以后 `plugins.<id>.settings` 里的样子（含 Kotone 自己记的）。
pub(crate) fn apply(
    fields: &[core::FieldSpec],
    stored: &Map<String, Value>,
    change: &SettingsChange,
) -> Result<Map<String, Value>, SaveError> {
    let find = |short: &str| fields.iter().find(|f| f.short() == short);
    let mut next = stored.clone();
    // 万一以前存进来过同名的 secret（手改的 config.json）：不留，凭据只在凭据库
    for field in fields.iter().filter(|f| f.is_secret()) {
        next.remove(field.short());
    }
    for (short, value) in &change.values {
        let Some(field) = find(short) else {
            return Err(SaveError::Invalid {
                field: short.clone(),
                message: format!("没有设置 {short}"),
            });
        };
        if field.is_secret() {
            return Err(SaveError::Invalid {
                field: short.clone(),
                message: format!("「{}」要存进凭据库，不能当普通设置存", field.label),
            });
        }
        if value.is_null() {
            next.remove(short);
            continue;
        }
        field.check(value).map_err(|message| SaveError::Invalid {
            field: short.clone(),
            message,
        })?;
        next.insert(short.clone(), value.clone());
    }
    for (short, value) in &change.secrets {
        match find(short) {
            Some(field) if field.is_secret() => {
                if value.as_deref().is_some_and(|v| v.trim().is_empty()) {
                    return Err(SaveError::Invalid {
                        field: short.clone(),
                        message: format!("「{}」是空的", field.label),
                    });
                }
            }
            _ => {
                return Err(SaveError::Invalid {
                    field: short.clone(),
                    message: format!("没有要存进凭据库的设置 {short}"),
                })
            }
        }
    }
    Ok(next)
}

/// 必填的（显示着的）都填了没有。`secret_set(短名)`：存了以后凭据库里有没有。
pub(crate) fn check_required(
    fields: &[core::FieldSpec],
    values: &Map<String, Value>,
    secret_set: impl Fn(&str) -> bool,
) -> Result<(), SaveError> {
    for field in fields
        .iter()
        .filter(|f| f.required && core::visible(fields, f, values))
    {
        let filled = if field.is_secret() {
            secret_set(field.short())
        } else {
            core::FieldSpec::filled(values.get(field.short()))
        };
        if !filled {
            return Err(SaveError::Required {
                field: field.short().to_string(),
                message: format!("「{}」要填", field.label),
            });
        }
    }
    Ok(())
}

/// 迁完的值：按新清单逐个查，放不进的丢掉；Kotone 自己记的照旧留着。
pub(crate) fn migrated(
    fields: &[core::FieldSpec],
    old: &Map<String, Value>,
    new: Map<String, Value>,
) -> Map<String, Value> {
    let mut out: Map<String, Value> = old
        .iter()
        .filter(|(k, _)| crate::naming::RESERVED_SETTING_IDS.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (short, value) in new {
        if fields
            .iter()
            .any(|f| !f.is_secret() && f.short() == short && f.check(&value).is_ok())
        {
            out.insert(short, value);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn every_field() -> FieldSpec {
        FieldSpec {
            id: "remind_minutes".into(),
            kind: FieldKind::Number,
            label: "提前几分钟".into(),
            description: "调大了提醒得早".into(),
            options: Vec::new(),
            default: Some(json!(5)),
            required: true,
            min: Some(0.0),
            max: Some(60.0),
            show_if: Some(ShowIf {
                field: "region".into(),
                equals: json!("east"),
            }),
            group: Some("account".into()),
            common: false,
            tags: vec!["提醒".into()],
        }
    }

    /// 两边的字段一一对应：每个字段换过去、换回来都一样，键是 `plugin.<id>.<短名>`。
    #[test]
    fn the_two_field_specs_map_one_to_one() {
        let field = every_field();
        let core = to_core("farm", &field);
        assert_eq!(core.key, "plugin.farm.remind_minutes");
        assert_eq!(core.kind, core::FieldKind::Number);
        assert_eq!(core.show_if.as_ref().unwrap().field, "plugin.farm.region");
        assert_eq!(from_core(&core), Some(field.clone()));
        assert_eq!(core.effect, core::Effect::Immediate, "插件设置一律马上生效");
        // 每一种类型都来回换得回来
        for kind in [
            FieldKind::String,
            FieldKind::Number,
            FieldKind::Boolean,
            FieldKind::Enum,
            FieldKind::Secret,
            FieldKind::Directory,
            FieldKind::File,
        ] {
            assert_eq!(kind_from_core(kind_to_core(kind)), Some(kind));
            assert_eq!(kind_to_core(kind).as_str(), kind.as_str());
        }
        // 地基专用的两种（ADR 073）标准里没有，换不过去
        for kind in [core::FieldKind::RectList, core::FieldKind::Json] {
            assert_eq!(kind_from_core(kind), None);
            let mut only_ours = core.clone();
            only_ours.kind = kind;
            assert_eq!(from_core(&only_ours), None);
        }
        // JSON 里除了 id/type ↔ key/kind 以外，同名的字段写法一样（show_if ↔ showIf 是两边各自的写法）
        let standard = serde_json::to_value(&field).unwrap();
        let ours = serde_json::to_value(&core).unwrap();
        for (name, value) in standard.as_object().unwrap() {
            let mapped = match name.as_str() {
                "id" | "type" | "show_if" => continue,
                other => other,
            };
            assert_eq!(ours.get(mapped), Some(value), "{name}");
        }
    }

    /// 标准侧和 Kotone 那边“现在的值”是同一条规矩（假宿主用标准侧那份）。
    #[test]
    fn effective_values_agree_on_both_sides() {
        let declared: Declared = toml::from_str(
            r#"
            version = 1
            [[fields]]
            id = "region"
            type = "enum"
            label = "服务器"
            description = "哪个服务器"
            options = ["east", "west"]
            default = "east"
            [[fields]]
            id = "token"
            type = "secret"
            label = "登录信息"
            description = "登录令牌"
            [[fields]]
            id = "minutes"
            type = "number"
            label = "分钟"
            description = "几分钟"
            min = 0
            max = 60
            "#,
        )
        .unwrap();
        let ours = fields("farm", &declared);
        for stored in [
            json!({}),
            json!({"region": "west", "minutes": 3, "token": "x", "trusted": "abc"}),
            json!({"region": "north", "minutes": 99}),
        ] {
            let stored = stored.as_object().unwrap();
            assert_eq!(
                core::effective_values(&ours, stored),
                crate::validate::effective_values(&declared.fields, stored),
                "{stored:?}"
            );
        }
    }

    #[test]
    fn a_change_is_checked_field_by_field() {
        let declared: Declared = toml::from_str(
            r#"
            [[fields]]
            id = "region"
            type = "enum"
            label = "服务器"
            description = "哪个服务器"
            options = ["east", "west"]
            [[fields]]
            id = "token"
            type = "secret"
            label = "登录信息"
            description = "登录令牌"
            "#,
        )
        .unwrap();
        let ours = fields("farm", &declared);
        let stored = json!({"trusted": "abc", "token": "以前手写进来的"})
            .as_object()
            .cloned()
            .unwrap();
        let change = |values: Value, secrets: &[(&str, Option<&str>)]| SettingsChange {
            values: values.as_object().cloned().unwrap(),
            secrets: secrets
                .iter()
                .map(|(k, v)| (k.to_string(), v.map(str::to_string)))
                .collect(),
        };
        let next = apply(&ours, &stored, &change(json!({"region": "west"}), &[])).unwrap();
        assert_eq!(
            next,
            json!({"trusted": "abc", "region": "west"})
                .as_object()
                .cloned()
                .unwrap()
        );
        assert!(matches!(
            apply(&ours, &stored, &change(json!({"region": "north"}), &[])),
            Err(SaveError::Invalid { .. })
        ));
        assert!(matches!(
            apply(&ours, &stored, &change(json!({"token": "x"}), &[])),
            Err(SaveError::Invalid { .. })
        ));
        assert!(matches!(
            apply(&ours, &stored, &change(json!({"nope": 1}), &[])),
            Err(SaveError::Invalid { .. })
        ));
        assert!(matches!(
            apply(&ours, &stored, &change(json!({}), &[("region", Some("x"))])),
            Err(SaveError::Invalid { .. })
        ));
        assert!(apply(&ours, &stored, &change(json!({}), &[("token", Some("x"))])).is_ok());
        // null = 恢复默认
        let next = apply(&ours, &next, &change(json!({"region": null}), &[])).unwrap();
        assert!(!next.contains_key("region"));
    }

    #[test]
    fn required_only_counts_when_shown() {
        let declared: Declared = toml::from_str(
            r#"
            [[fields]]
            id = "mode"
            type = "enum"
            label = "方式"
            description = "怎么登录"
            options = ["guest", "account"]
            default = "guest"
            [[fields]]
            id = "token"
            type = "secret"
            label = "登录信息"
            description = "登录令牌"
            required = true
            show_if = { field = "mode", equals = "account" }
            "#,
        )
        .unwrap();
        let ours = fields("farm", &declared);
        let guest = json!({"mode": "guest"}).as_object().cloned().unwrap();
        let account = json!({"mode": "account"}).as_object().cloned().unwrap();
        assert!(check_required(&ours, &guest, |_| false).is_ok());
        assert!(matches!(
            check_required(&ours, &account, |_| false),
            Err(SaveError::Required { .. })
        ));
        assert!(check_required(&ours, &account, |_| true).is_ok());
    }

    #[test]
    fn migration_keeps_what_fits_and_what_kotone_keeps() {
        let declared: Declared = toml::from_str(
            r#"
            version = 2
            [[fields]]
            id = "tone"
            type = "enum"
            label = "语气"
            description = "怎么打招呼"
            options = ["随意", "正式"]
            "#,
        )
        .unwrap();
        let ours = fields("hello", &declared);
        let old = json!({"formal": true, "trusted": "abc"})
            .as_object()
            .cloned()
            .unwrap();
        let new = json!({"tone": "正式", "junk": 1})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(
            migrated(&ours, &old, new),
            json!({"tone": "正式", "trusted": "abc"})
                .as_object()
                .cloned()
                .unwrap()
        );
        let bad = json!({"tone": "大声"}).as_object().cloned().unwrap();
        assert_eq!(migrated(&ours, &old, bad).get("tone"), None);
        // 版本：没存过、一样新、更新的都不迁
        let stored = |version| StoredSettings {
            version,
            values: Map::new(),
        };
        assert_eq!(pending_migrate(Some(&declared), &stored(0)), None);
        assert_eq!(pending_migrate(Some(&declared), &stored(2)), None);
        assert_eq!(pending_migrate(Some(&declared), &stored(3)), None);
        assert_eq!(
            pending_migrate(Some(&declared), &stored(1)),
            Some(crate::bridge::MigrateRange { from: 1, to: 2 })
        );
        assert_eq!(pending_migrate(None, &stored(1)), None);
    }

    /// 第三方插件的信任记在 `plugins.<id>.settings.trusted`：这个名字是保留的，插件的字段不能叫它。
    #[test]
    fn the_trust_key_is_a_reserved_setting_id() {
        assert!(crate::naming::RESERVED_SETTING_IDS.contains(&super::super::third_party::TRUST_KEY));
    }
}
