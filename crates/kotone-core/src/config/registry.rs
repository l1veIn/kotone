//! 配置目录（ADR 073“一份目录，三个命名空间”）：每个配置项一份 [`FieldSpec`]，键分三类——
//!
//! | 命名空间 | 来源 | 存在哪 |
//! |---|---|---|
//! | `kotone.*` | 地基和伙伴（[`super::foundation`] 的说明表 + 各模块自己登记的，例如 `kotone.output.speech.*`） | `config.json`（只存非默认，[`super::overrides`]） |
//! | `plugin.<id>.*` | 插件清单 `[settings.fields]`（ADR 066） | `plugins.<id>.settings`（`secret` 在凭据库） |
//! | `automation.<id>.*` | 自动化的 `[[params]]`（ADR 067） | 自动化实例参数（`automations.json`） |
//!
//! 地基的那一份进程里只建一次（[`kotone`]）。插件的设置和自动化的参数（ADR 073 第 3 期）跟着插件装上 / 卸载 / 升级、实例增删
//! 变，不在这里存一份：外壳每次用的时候照这一刻的插件宿主和自动化库现拼（[`with_foundation`]：地基的 + [`Entry::plugin`] +
//! [`Entry::automation`]），所以目录永远是现在的样子。
//!
//! **一项现在的值**从一份“快照”读（[`Registry::current`] 的 `settings`）：整份设置（`Settings` 序列化出来的样子，地基和插件
//! 设置都在里面），另加两块不在设置里的（[`snapshot`]）——[`PARAMS`]：自动化实例改过的参数（`automations.json`）；
//! [`SECRETS_SET`]：凭据库里存着的插件 `secret`（只有键，没有值）。
//!
//! `kotone.*` 的键 = `kotone.` + `config.json` 里的点分路径，每段 camelCase 换成 snake_case（`output.speech.mergeWindowMs` →
//! `kotone.output.speech.merge_window_ms`，`engineOptions.*` → `kotone.engine_options.*`）。路径以 `.*` 结尾的是一组同类的键
//! （映射），整组一项；整组里归别处管的字段不算这一项（[`Entry::except`]：`kotone.plugins.*` 不含各插件的 `settings`，插件自己
//! 的设置可能有秘密，只归 `plugin.<id>.*`）。
//!
//! **`secret` 的值从目录里读一律是 `***`**（[`Registry::current`]、[`redact`]），不管存在哪。

use std::sync::OnceLock;

use serde_json::{Map, Value};

use super::spec::{FieldKind, FieldSpec};

/// 三个命名空间。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Namespace {
    /// `kotone.*`：地基和伙伴。
    Kotone,
    /// `plugin.<id>.*`：插件的设置。
    Plugin,
    /// `automation.<id>.*`：自动化的参数。
    Automation,
}

impl Namespace {
    /// 键的第一段。
    pub fn prefix(self) -> &'static str {
        match self {
            Namespace::Kotone => "kotone",
            Namespace::Plugin => "plugin",
            Namespace::Automation => "automation",
        }
    }

    /// 键属于哪个命名空间（第一段不认识的是 None）。
    pub fn of(key: &str) -> Option<Self> {
        match key.split('.').next()? {
            "kotone" => Some(Namespace::Kotone),
            "plugin" => Some(Namespace::Plugin),
            "automation" => Some(Namespace::Automation),
            _ => None,
        }
    }
}

/// 一项的值存在哪。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Store {
    /// `config.json` 里的点分路径（camelCase，和 `settings.update` 的补丁一样）；以 `.*` 结尾的是整组映射。
    Settings { path: String },
    /// 插件设置 `plugins.<插件 id>.settings.<短名>`（`secret` 在凭据库）。
    PluginSettings { plugin: String },
    /// 自动化实例的参数（`automations.json`）。
    AutomationParams { automation: String },
    /// 插件带的自动化那一条开不开（实例的开关，`automations.json`；收尾小修 11c）：和「自动化」页、插件页那条的开关是同一个。
    AutomationSwitch { automation: String },
}

impl Store {
    fn namespace(&self) -> Namespace {
        match self {
            Store::Settings { .. } => Namespace::Kotone,
            Store::PluginSettings { .. } => Namespace::Plugin,
            Store::AutomationParams { .. } | Store::AutomationSwitch { .. } => {
                Namespace::Automation
            }
        }
    }
}

/// 插件带的自动化的开关在目录里的短名：键是 `automation.<插件>.<自动化>.enabled`（[`switch_key`]）。
pub const SWITCH: &str = "enabled";

/// 插件带的自动化（实例 id `<插件>.<自动化>`）的开关的键。
pub fn switch_key(automation: &str) -> String {
    format!("automation.{automation}.{SWITCH}")
}

/// 目录里的一项。
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub spec: FieldSpec,
    pub store: Store,
    /// 在设置页上的位置（“设置 → 声音”；不在设置页上的是 None）。
    pub page: Option<String>,
    /// 整组映射（路径以 `.*` 结尾）里每个成员下面不归这一项管的字段：按路径找不到它、读值时去掉。`kotone.plugins.*` 去掉
    /// `settings`（插件自己的设置归 `plugin.<id>.*`，那里有 `secret` 脱敏；这里读出去就漏了）。
    pub except: Vec<String>,
}

impl Entry {
    /// 插件设置的一项（键 `plugin.<插件 id>.<短名>`，ADR 066 的 `[settings.fields]`）。`page` 是插件页的位置（“插件 → 你好”）。
    pub fn plugin(plugin: &str, spec: FieldSpec, page: Option<String>) -> Self {
        Self {
            spec,
            store: Store::PluginSettings {
                plugin: plugin.into(),
            },
            page,
            except: Vec::new(),
        }
    }

    /// 自动化实例参数的一项（键 `automation.<插件>.<自动化>.<短名>`，ADR 067 的 `[[params]]`；`automation` 是实例 id
    /// `<插件>.<自动化>`）。`page` 是「自动化」页的位置。
    pub fn automation(automation: &str, spec: FieldSpec, page: Option<String>) -> Self {
        Self {
            spec,
            store: Store::AutomationParams {
                automation: automation.into(),
            },
            page,
            except: Vec::new(),
        }
    }

    /// 插件带的自动化那一条的开关（收尾小修 11c，玩家 2026-12-05 定的 #4）：键 [`switch_key`]，布尔，默认值是说明块的
    /// `default_enabled`，名字就是那条自动化的名字（回执写“关掉了「出装提醒」”，英文界面照插件自己的文字换名字）。`page` 是
    /// 「自动化」页的位置。参数里如果也有一个叫 `enabled` 的，参数先登记、这一项登记不上（跳过、写日志）。
    pub fn automation_switch(
        automation: &str,
        name: &str,
        about: &str,
        default_enabled: bool,
        page: Option<String>,
    ) -> Self {
        let about = about.trim();
        let mut description = format!(
            "「{name}」这一条开不开：关掉就整条不跑（参数留着，随时能再打开），和「自动化」页、插件页上那条的开关是同一个。"
        );
        if !about.is_empty() {
            description.push_str(&format!("它管：{about}"));
        }
        Self {
            spec: FieldSpec {
                key: switch_key(automation),
                kind: FieldKind::Boolean,
                label: name.to_string(),
                description,
                options: Vec::new(),
                default: Some(Value::Bool(default_enabled)),
                required: false,
                min: None,
                max: None,
                show_if: None,
                group: None,
                common: false,
                tags: ["开关", "关掉", "打开", "停用", "不要了"]
                    .iter()
                    .map(|t| (*t).to_string())
                    .collect(),
                effect: Default::default(),
            },
            store: Store::AutomationSwitch {
                automation: automation.into(),
            },
            page,
            except: Vec::new(),
        }
    }

    /// 是不是插件带的自动化那一条的开关（[`Entry::automation_switch`]）。
    pub fn is_switch(&self) -> bool {
        matches!(self.store, Store::AutomationSwitch { .. })
    }

    /// 地基的一项：键由路径拼（[`settings_key`]）。
    pub fn settings(path: &str, spec: FieldSpec, page: Option<&str>) -> Self {
        Self {
            spec,
            store: Store::Settings { path: path.into() },
            page: page.map(str::to_string),
            except: Vec::new(),
        }
    }

    /// 整组映射里每个成员下面这几个字段不归这一项管（[`Entry::except`]）。
    pub fn except(mut self, fields: &[&str]) -> Self {
        self.except = fields.iter().map(|f| (*f).to_string()).collect();
        self
    }

    /// `config.json` 的这个路径归不归这一项（映射类按前缀，往下的字段也算；[`Entry::except`] 里的不算）。
    pub fn covers(&self, path: &str) -> bool {
        let Some(pattern) = self.settings_path() else {
            return false;
        };
        if !super::foundation::path_matches(pattern, path) {
            return false;
        }
        let Some(group) = pattern.strip_suffix(".*") else {
            return true;
        };
        // `<组>.<成员>.<字段>…`：字段在 except 里的不算
        let rest = path
            .strip_prefix(group)
            .and_then(|r| r.strip_prefix('.'))
            .unwrap_or("");
        let field = rest.split('.').nth(1);
        !field.is_some_and(|f| self.except.iter().any(|e| e == f))
    }

    /// 读出去的值去掉 [`Entry::except`] 里的字段（整组映射的每个成员）；去掉以后什么都不剩的成员也去掉（只存了插件的设置的插件，
    /// 在 `kotone.plugins.*` 里不算改过：那些只经 `plugin.<id>.*` 出现）。
    fn without_excepted(&self, mut value: Value) -> Value {
        if self.except.is_empty() {
            return value;
        }
        if let Value::Object(members) = &mut value {
            for member in members.values_mut() {
                if let Value::Object(fields) = member {
                    for field in &self.except {
                        fields.remove(field);
                    }
                }
            }
            members.retain(|_, member| !member.as_object().is_some_and(Map::is_empty));
        }
        value
    }

    pub fn key(&self) -> &str {
        &self.spec.key
    }

    pub fn namespace(&self) -> Namespace {
        self.store.namespace()
    }

    /// `config.json` 里的路径（只有 `kotone.*` 有）。
    pub fn settings_path(&self) -> Option<&str> {
        match &self.store {
            Store::Settings { path } => Some(path),
            _ => None,
        }
    }
}

/// 配置目录。
#[derive(Debug, Clone, Default)]
pub struct Registry {
    entries: Vec<Entry>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 登记一项：键要在它的存放处对应的命名空间里（`kotone.` / `plugin.<id>.` / `automation.<id>.`）、不重复，`label`、
    /// `description` 不能空，默认值要放得进字段（`secret` 不能有默认值）。
    pub fn register(&mut self, entry: Entry) -> Result<(), String> {
        let key = entry.key();
        let prefix = match &entry.store {
            Store::Settings { path } => {
                let wanted = settings_key(path);
                if key != wanted {
                    return Err(format!("{path} 的键应是 {wanted}，不是 {key}"));
                }
                "kotone.".to_string()
            }
            Store::PluginSettings { plugin } => format!("plugin.{plugin}."),
            Store::AutomationParams { automation } => format!("automation.{automation}."),
            Store::AutomationSwitch { automation } => {
                if *key != switch_key(automation) {
                    return Err(format!(
                        "{automation} 的开关的键应是 {}，不是 {key}",
                        switch_key(automation)
                    ));
                }
                format!("automation.{automation}.")
            }
        };
        if !key.starts_with(&prefix) || key.len() == prefix.len() {
            return Err(format!("{key} 不在 {prefix}* 里"));
        }
        if self.get(key).is_some() {
            return Err(format!("{key} 登记过了"));
        }
        if entry.spec.label.trim().is_empty() || entry.spec.description.trim().is_empty() {
            return Err(format!("{key} 要有名字和说明（description 必填）"));
        }
        match (&entry.spec.default, entry.spec.is_secret()) {
            (Some(_), true) => return Err(format!("{key} 是 secret，不能有默认值")),
            (Some(default), false) => entry
                .spec
                .check(default)
                .map_err(|e| format!("{key} 的默认值：{e}"))?,
            (None, _) => {}
        }
        self.entries.push(entry);
        Ok(())
    }

    /// 全部（登记的先后）。
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// 某个命名空间里的。
    pub fn in_namespace(&self, namespace: Namespace) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(move |e| e.namespace() == namespace)
    }

    /// 按完整键找。
    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.key() == key)
    }

    /// 按 `config.json` 的路径找（`kotone.*`；映射类的一组按前缀，往下的字段也算）。
    pub fn by_path(&self, path: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.covers(path))
    }

    /// 一项现在的值（`settings` 是一份快照，[`snapshot`]）：`kotone.*` 读 `config.json` 的路径（去掉 [`Entry::except`] 里的
    /// 字段），`plugin.*` 读 `plugins.<id>.settings.<短名>`，`automation.*` 读快照里 [`PARAMS`] 那一块；没存（或存的放不进这个
    /// 字段了）用默认值。
    /// **`secret` 一律是 `***`**：存了的（凭据库里有，快照的 [`SECRETS_SET`] 里有这个键；或者手改进设置文件里的）给 `***`，没存的给
    /// None。
    pub fn current(&self, key: &str, settings: &Value) -> Option<Value> {
        let entry = self.get(key)?;
        let stored = match &entry.store {
            Store::Settings { path } => {
                let base = path.trim_end_matches(".*");
                base.split('.')
                    .try_fold(settings, |node, part| node.get(part))
                    .cloned()
            }
            Store::PluginSettings { plugin } => {
                let in_keyring = entry.spec.is_secret()
                    && settings
                        .get(SECRETS_SET)
                        .and_then(Value::as_array)
                        .is_some_and(|set| set.iter().any(|k| k.as_str() == Some(key)));
                if in_keyring {
                    Some(Value::String(SECRET_MASK.into()))
                } else {
                    settings
                        .get("plugins")
                        .and_then(|p| p.get(plugin))
                        .and_then(|p| p.get("settings"))
                        .and_then(|s| s.get(entry.spec.short()))
                        .filter(|v| entry.spec.is_secret() || entry.spec.check(v).is_ok())
                        .cloned()
                }
            }
            Store::AutomationParams { automation } => settings
                .get(PARAMS)
                .and_then(|p| p.get(automation))
                .and_then(|p| p.get(entry.spec.short()))
                .filter(|v| !v.is_null() && entry.spec.check(v).is_ok())
                .cloned(),
            Store::AutomationSwitch { automation } => settings
                .get(SWITCHES)
                .and_then(|s| s.get(automation))
                .filter(|v| v.is_boolean())
                .cloned(),
        };
        let value = stored.or_else(|| entry.spec.default.clone())?;
        let mut value = redact(&entry.spec, entry.without_excepted(value));
        mask_key_fields(&mut value);
        Some(value)
    }
}

/// 快照里自动化实例改过的参数那一块：`{<实例 id>: {<短名>: 值}}`（只有改过的，没改过的用默认值）。不在设置里，键不会撞。
pub const PARAMS: &str = "automationParams";
/// 快照里凭据库存着的插件 `secret` 那一块：`["plugin.<id>.<短名>", …]`（只有键）。
pub const SECRETS_SET: &str = "secretsSet";
/// 快照里插件带的自动化现在开不开那一块：`{<实例 id>: true/false}`（收尾小修 11c；[`with_switches`] 放进去）。没有的用说明块的
/// `default_enabled`。
pub const SWITCHES: &str = "automationSwitches";

/// 快照里放上插件带的每条自动化现在开不开（[`SWITCHES`]）。
pub fn with_switches(mut snapshot: Value, switches: Map<String, Value>) -> Value {
    if let Value::Object(map) = &mut snapshot {
        map.insert(SWITCHES.into(), Value::Object(switches));
    }
    snapshot
}

/// 拼一份快照（[`Registry::current`] 读它）：整份设置，加上自动化实例改过的参数（[`PARAMS`]）、凭据库里存着的插件 `secret`
/// 的键（[`SECRETS_SET`]）。
pub fn snapshot(
    mut settings: Value,
    params: Map<String, Value>,
    secrets_set: Vec<String>,
) -> Value {
    if let Value::Object(map) = &mut settings {
        map.insert(PARAMS.into(), Value::Object(params));
        map.insert(
            SECRETS_SET.into(),
            Value::Array(secrets_set.into_iter().map(Value::String).collect()),
        );
    }
    settings
}

/// 地基的目录（[`kotone`]）加上这些（插件的设置、自动化的参数，[`Entry::plugin`]、[`Entry::automation`]）：外壳照这一刻的插件
/// 宿主和自动化库现拼。登记不上的（键重了、没写说明、默认值放不进去……）跳过、写日志，不让一个插件的清单拖垮整份目录。目录每用
/// 一次拼一次：同一个键的日志只写一次（[`register_noting`]）。
pub fn with_foundation(more: Vec<Entry>) -> Registry {
    static LOGGED: std::sync::Mutex<std::collections::BTreeSet<String>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    let mut registry = kotone().clone();
    // `kotone.plugins.*` 的说明带上外壳交来的“现有插件”那一段（第 4 步 9e-2，`foundation::set_plugins`）：地基的目录进程里
    // 只建一次，可能建在外壳交来以前，所以每次拼的时候照现在的换上
    let plugins = super::foundation::PLUGINS;
    if let (Some(field), Some(entry)) = (
        super::foundation::FIELDS.iter().find(|f| f.path == plugins),
        registry
            .entries
            .iter_mut()
            .find(|e| e.settings_path() == Some(plugins)),
    ) {
        entry.spec.description = field.text().to_string();
    }
    for entry in more {
        if let Some(line) = register_noting(&mut registry, entry, &LOGGED) {
            crate::log::log(&line);
        }
    }
    registry
}

/// 登记一项；登记不上的回要写的那行日志，但同一个键在 `logged` 里记过的不再回（按键去重）。
fn register_noting(
    registry: &mut Registry,
    entry: Entry,
    logged: &std::sync::Mutex<std::collections::BTreeSet<String>>,
) -> Option<String> {
    let key = entry.key().to_string();
    let e = registry.register(entry).err()?;
    let first = logged
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key.clone());
    first.then(|| format!("config: {key} 没登记进配置目录：{e}"))
}

/// 结构化的值里夹着的 Key（`engineOptions.online-asr.accessToken` 这种：凭据库写不进去时明文留在配置里，ADR 048）：
/// 字段名是 [`crate::model_secrets::FIELDS`] 里的，不管在第几层，值换成 `***`（空的不动）。
pub fn mask_key_fields(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (name, inner) in map.iter_mut() {
                let is_key = crate::model_secrets::FIELDS.iter().any(|f| f.field == name);
                let filled = match inner {
                    Value::Null => false,
                    Value::String(s) => !s.is_empty(),
                    _ => true,
                };
                if is_key && filled {
                    *inner = Value::String(SECRET_MASK.into());
                } else {
                    mask_key_fields(inner);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(mask_key_fields),
        _ => {}
    }
}

/// 从目录读出去的值：`secret` 一律换成 `***`。
pub fn redact(spec: &FieldSpec, value: Value) -> Value {
    if spec.kind == FieldKind::Secret {
        Value::String(SECRET_MASK.into())
    } else {
        value
    }
}

/// `secret` 读出去的样子。
pub const SECRET_MASK: &str = "***";

/// `config.json` 的点分路径 → `kotone.*` 的键（每段 camelCase 换成 snake_case，`*` 不动）。
pub fn settings_key(path: &str) -> String {
    let parts: Vec<String> = path.split('.').map(snake).collect();
    format!("kotone.{}", parts.join("."))
}

fn snake(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len() + 4);
    for (i, c) in segment.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// 地基的配置目录（`kotone.*`）：说明表（[`super::foundation::FIELDS`]）每一行一项，加上各模块自己登记的（说话队列
/// `kotone.output.speech.*`）。进程里只建一次。
pub fn kotone() -> &'static Registry {
    static KOTONE: OnceLock<Registry> = OnceLock::new();
    KOTONE.get_or_init(|| {
        let mut registry = Registry::new();
        for entry in super::foundation::entries()
            .into_iter()
            .chain(crate::output::settings::speech_entries())
        {
            let key = entry.key().to_string();
            registry
                .register(entry)
                .unwrap_or_else(|e| panic!("地基的配置项 {key} 登记不上：{e}"));
        }
        registry
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(key: &str, kind: FieldKind) -> FieldSpec {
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
            effect: Default::default(),
        }
    }

    #[test]
    fn keys_are_snake_case_paths_under_kotone() {
        assert_eq!(
            settings_key("output.speech.mergeWindowMs"),
            "kotone.output.speech.merge_window_ms"
        );
        assert_eq!(settings_key("vadSilenceMs"), "kotone.vad_silence_ms");
        assert_eq!(settings_key("engineOptions.*"), "kotone.engine_options.*");
        assert_eq!(
            Namespace::of("kotone.vad_silence_ms"),
            Some(Namespace::Kotone)
        );
        assert_eq!(Namespace::of("plugin.lol.region"), Some(Namespace::Plugin));
        assert_eq!(
            Namespace::of("automation.lol.enemy-item.scope"),
            Some(Namespace::Automation)
        );
        assert_eq!(Namespace::of("settings.x"), None);
    }

    /// 三个命名空间都能装：键要在存放处对应的命名空间里，不重复，说明必填，默认值放得进去，secret 没有默认值。
    #[test]
    fn register_checks_namespace_uniqueness_and_description() {
        let mut registry = Registry::new();
        let mut volume = spec("plugin.music.volume", FieldKind::Number);
        volume.default = Some(json!(70));
        volume.max = Some(100.0);
        let plugin = Store::PluginSettings {
            plugin: "music".into(),
        };
        let entry = |spec: FieldSpec, store: &Store| Entry {
            except: Vec::new(),
            spec,
            store: store.clone(),
            page: None,
        };
        registry.register(entry(volume.clone(), &plugin)).unwrap();
        assert!(registry.register(entry(volume.clone(), &plugin)).is_err());
        let scope = Store::AutomationParams {
            automation: "lol.enemy-item".into(),
        };
        registry
            .register(entry(
                spec("automation.lol.enemy-item.scope", FieldKind::String),
                &scope,
            ))
            .unwrap();
        // 键和存放处对不上
        assert!(registry
            .register(entry(spec("plugin.lol.scope", FieldKind::String), &scope))
            .is_err());
        assert!(registry
            .register(Entry::settings(
                "output.speech.mergeWindowMs",
                spec("kotone.output.speech.mergeWindowMs", FieldKind::Number),
                None
            ))
            .is_err());
        registry
            .register(Entry::settings(
                "output.speech.mergeWindowMs",
                spec("kotone.output.speech.merge_window_ms", FieldKind::Number),
                None,
            ))
            .unwrap();
        // 说明必填
        let mut blank = spec("plugin.music.quality", FieldKind::String);
        blank.description = " ".into();
        assert!(registry.register(entry(blank, &plugin)).is_err());
        // 默认值要放得进去；secret 不能有默认值
        let mut bad = spec("plugin.music.max", FieldKind::Number);
        bad.default = Some(json!(101));
        bad.max = Some(100.0);
        assert!(registry.register(entry(bad, &plugin)).is_err());
        let mut token = spec("plugin.music.token", FieldKind::Secret);
        token.default = Some(json!("x"));
        assert!(registry.register(entry(token, &plugin)).is_err());
        assert_eq!(registry.in_namespace(Namespace::Plugin).count(), 1);
        assert_eq!(registry.in_namespace(Namespace::Automation).count(), 1);
        assert_eq!(registry.in_namespace(Namespace::Kotone).count(), 1);
    }

    /// `secret` 字段从目录读值一律脱敏：存了什么都只给 `***`。
    #[test]
    fn secrets_read_from_the_registry_are_always_masked() {
        let mut registry = Registry::new();
        let plugin = Store::PluginSettings {
            plugin: "farm".into(),
        };
        let mut region = spec("plugin.farm.region", FieldKind::Enum);
        region.options = vec!["east".into(), "west".into()];
        region.default = Some(json!("east"));
        for spec in [region, spec("plugin.farm.token", FieldKind::Secret)] {
            registry
                .register(Entry {
                    except: Vec::new(),
                    spec,
                    store: plugin.clone(),
                    page: None,
                })
                .unwrap();
        }
        let settings =
            json!({"plugins": {"farm": {"settings": {"token": "sk-明文", "region": "west"}}}});
        assert_eq!(
            registry.current("plugin.farm.token", &settings),
            Some(json!(SECRET_MASK))
        );
        assert_eq!(
            registry.current("plugin.farm.region", &settings),
            Some(json!("west"))
        );
        assert_eq!(registry.current("plugin.farm.token", &json!({})), None);
        assert_eq!(
            registry.current("plugin.farm.region", &json!({})),
            Some(json!("east"))
        );
        assert_eq!(
            redact(&spec("x.y", FieldKind::Secret), json!({"deep": "明文"})),
            json!("***")
        );
        for entry in registry.entries() {
            let value = registry.current(entry.key(), &settings);
            assert!(!value.unwrap_or_default().to_string().contains("明文"));
        }
    }

    /// 第 1 期只登记 `kotone.*`；每一项都有说明、键和路径对得上，说话队列四项在里面、不在常用设置页。
    #[test]
    fn the_foundation_registry_is_kotone_only() {
        let registry = kotone();
        assert!(registry.entries().len() > 80);
        assert!(registry
            .entries()
            .iter()
            .all(|e| e.namespace() == Namespace::Kotone && !e.spec.description.trim().is_empty()));
        for (key, default, min, max) in [
            ("kotone.output.speech.interrupt_min_urgency", 2, 1.0, 3.0),
            ("kotone.output.speech.merge_window_ms", 300, 0.0, 3000.0),
            ("kotone.output.speech.merge_max_items", 3, 1.0, 6.0),
            ("kotone.output.speech.queue_max_len", 8, 2.0, 20.0),
        ] {
            let entry = registry.get(key).unwrap_or_else(|| panic!("{key}"));
            assert_eq!(entry.spec.default, Some(json!(default)), "{key}");
            assert_eq!(
                (entry.spec.min, entry.spec.max),
                (Some(min), Some(max)),
                "{key}"
            );
            assert_eq!(entry.spec.kind, FieldKind::Number);
            assert!(!entry.spec.common, "{key} 不进常用设置页");
            assert!(entry.page.is_none());
            assert!(!entry.spec.tags.is_empty());
            let settings = serde_json::to_value(crate::settings::Settings::default()).unwrap();
            assert_eq!(
                registry.current(key, &settings),
                Some(json!(default)),
                "{key}"
            );
        }
        assert_eq!(
            registry.by_path("plugins.lol.enabled").map(Entry::key),
            Some("kotone.plugins.*")
        );
        assert_eq!(
            registry.by_path("assistant.callMode").map(Entry::key),
            Some("kotone.assistant.call_mode")
        );
    }

    /// 手写进 `plugins.<id>.settings` 的值（可能是令牌、密钥）从 `kotone.*` 读不到：`kotone.plugins.*` 只有插件开关、数据开关、
    /// 推送这些；按路径也找不到它（插件自己的设置第 3 期归 `plugin.<id>.*`，那里有脱敏）。
    #[test]
    fn plugin_settings_cannot_be_read_through_kotone() {
        let registry = kotone();
        let settings = json!({"plugins": {"farm": {
            "enabled": true,
            "sources": {"client": false},
            "pushes": {"opening": false},
            "settings": {"token": "sk-手写明文", "region": "west"}
        }}});
        assert_eq!(
            registry.current("kotone.plugins.*", &settings),
            Some(json!({"farm": {
                "enabled": true,
                "sources": {"client": false},
                "pushes": {"opening": false}
            }}))
        );
        for entry in registry.entries() {
            let value = registry.current(entry.key(), &settings).unwrap_or_default();
            assert!(!value.to_string().contains("手写明文"), "{}", entry.key());
            assert!(!value.to_string().contains("west"), "{}", entry.key());
        }
        assert!(registry.by_path("plugins.farm.settings").is_none());
        assert!(registry.by_path("plugins.farm.settings.token").is_none());
        for path in [
            "plugins",
            "plugins.farm",
            "plugins.farm.enabled",
            "plugins.farm.sources.client",
        ] {
            assert_eq!(
                registry.by_path(path).map(Entry::key),
                Some("kotone.plugins.*"),
                "{path}"
            );
        }
        let entry = registry.get("kotone.plugins.*").unwrap();
        assert_eq!(entry.spec.kind, FieldKind::Json);
        // 插件的设置和它的格式版本只经 plugin.<id>.* 出现（ADR 073 第 3 期收拢）
        assert_eq!(entry.except, ["settings", "settingsVersion"]);
    }

    /// 拼目录登记不上的日志按键去重：目录每用一次拼一次，同一个键只写一次；别的键照写。
    #[test]
    fn registration_failures_are_logged_once_per_key() {
        let logged = std::sync::Mutex::new(std::collections::BTreeSet::new());
        let plugin = |key: &str| {
            let mut blank = spec(key, FieldKind::String);
            blank.description = " ".into();
            Entry::plugin("music", blank, None)
        };
        for round in 0..3 {
            let mut registry = kotone().clone();
            let first = register_noting(&mut registry, plugin("plugin.music.quality"), &logged);
            assert_eq!(first.is_some(), round == 0, "第 {round} 次");
            if let Some(line) = first {
                assert!(line.contains("plugin.music.quality"), "{line}");
            }
            let ok = register_noting(
                &mut registry,
                Entry::plugin(
                    "music",
                    spec("plugin.music.volume", FieldKind::String),
                    None,
                ),
                &logged,
            );
            assert_eq!(ok, None);
            assert!(registry.get("plugin.music.volume").is_some());
        }
        let other = register_noting(&mut kotone().clone(), plugin("plugin.music.other"), &logged);
        assert!(other.is_some());
    }
}
