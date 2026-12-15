//! 插件自带的自动化（ADR 067 第 2 期）：插件包里 `automations/<名字>.luau` 的样子、读法和校验，以及玩家库里记的**实例**。
//!
//! 一个文件 = 开头一段 `--[[kotone … ]]` 说明（TOML，一行一个键）+ 程序：
//!
//! ```lua
//! --[[kotone
//! id = "ripe-reminder"            # 和文件名同名
//! name = "地熟了提醒"
//! description = "有地可以收了，说一句。"
//! on = { event = ["farm.ripe"] }  # 或 schedule = "0 8 * * *"、hotkey = { press = "hold" }
//! default_enabled = true
//! [[params]]                      # 和插件 [[settings.fields]] 同一个样子（kotone_core::config::FieldSpec）
//! id = "how"
//! type = "enum"
//! label = "怎么提醒"
//! description = "说出来，还是只弹一行字"
//! options = ["say", "line"]
//! default = "say"
//! ]]
//! if args.how == "say" then say("地熟了") else line("地熟了") end
//! ```
//!
//! - 说明以单独一行的 `--[[kotone` 开头、单独一行的 `]]` 收尾。**说明不是程序**：TOML 的 `[[params]]` 里有 `]]`，当成 Luau 的长注释
//!   会提前收尾，所以运行的只有说明后面那段（[`Bundled::body`]），「自动化」页和 `automation.get` 另给整个文件（[`Bundled::file`]）。
//! - `on.when`（状态边沿触发，ADR 075）留了位置：说明里写了就报“要等 ADR 075”，不悄悄忽略。
//! - 参数的 `id` 在程序里是 `args.<id>`，只能是小写字母开头的小写字母、数字、下划线（不能有 `-`）；不能是 `secret`（值存在
//!   `automations.json` 里，不进凭据库）。
//!
//! 实例（照 Home Assistant 蓝图）：玩家装上插件，它带的每条自动化在库里记成 [`Instance`]
//! `{plugin, automation, pluginVersion, params, enabled}`——**源码不复制**，运行时从插件取（库里的 `AutomationLibrary` 拿宿主交来的
//! [`PluginBundle`] 现算）。参数只存玩家改过的，按名字迁移（[`Instance::migrate`]）。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use kotone_core::config::{Effect, FieldKind, FieldSpec, ShowIf};

use crate::library::{is_automation_tool, tools_called, ParamKind, ParamSpec, MAX_PARAMS};
use crate::schedule::{MAX_NAME_CHARS, MAX_SOURCE_CHARS};
use crate::triggers::{
    validate_state_trigger, EventTrigger, RunMode, StateTrigger, Trigger, MAX_TRIGGER_EVENTS,
};

/// 说明开头那一行。
pub const HEADER_OPEN: &str = "--[[kotone";
/// 一个插件最多带几条自动化（多的不读，记日志）。
pub const MAX_PER_PLUGIN: usize = 32;
/// 一个 `.luau` 文件最多多少字节（说明 + 程序）。
pub const MAX_FILE_BYTES: usize = 64 * 1024;
/// 自动化 id（文件名）最长几个字符。
pub const MAX_ID_CHARS: usize = 48;
const MAX_DESCRIPTION_CHARS: usize = 200;
const MAX_LABEL_CHARS: usize = 40;
/// 文字参数的值最多几个字（和自动化库的文字参数一样：运行时按 [`ParamKind::Text`] 查）。
pub const MAX_TEXT_CHARS: u32 = 200;
const MAX_OPTIONS: usize = 16;
const MAX_TAGS: usize = 16;
const MAX_TAG_CHARS: usize = 16;

/// 热键触发（ADR 063）：玩家在热键页给它绑键；`hold` = 按住 / 松开都报给程序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Press {
    #[default]
    Tap,
    Hold,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Hotkey {
    #[serde(default)]
    pub press: Press,
    /// 新装时给它绑的键（ADR 070：语音输入的“语音输入”绑 CapsLock）。只有 Kotone 自己带的插件的才绑（第三方插件写了也不绑，
    /// 玩家在热键页自己绑）；和别的热键冲突就不绑（ADR 063 的热键表统一查）。玩家删了不会再绑回来（只在第一次装上时绑）。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "default_key"
    )]
    pub default_key: Option<String>,
}

/// 一条插件自带自动化依赖的其他插件及其当前安装 / 启用状态（用于界面明确提示与一键联动开启）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDependency {
    pub plugin: String,
    pub name: String,
    pub installed: bool,
    pub enabled: bool,
}

/// 只给这一条自带自动化的改动说明。from 是可提示的副本来源版本，不能凭插件版本变化推断每条都变了。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationUpdate {
    pub from: Vec<String>,
    pub note: String,
}

/// 读好、查过的一条插件自带自动化（还没和事件目录对过：事件名由宿主按合并后的目录再查，[`crate::triggers::validate_trigger`]）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bundled {
    /// 文件名（不带 `.luau`），也是说明里的 `id`。
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<AutomationUpdate>,
    /// 事件触发或状态条件触发（ADR 075 第 3 期；`enabled` 一律 true；开不开看实例）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<Trigger>,
    /// 定时（五段 cron 或 `@daily` 这类）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<Hotkey>,
    pub default_enabled: bool,
    /// 显式声明依赖的其他插件 id（如 `requires = ["voice-input"]`）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// 宿主按当前环境算好的依赖插件状态（合并显式 `requires` 与程序里跨插件工具调用）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<PluginDependency>,
    /// 参数（键是 `automation.<插件>.<自动化>.<短名>`，ADR 073）。
    pub params: Vec<FieldSpec>,
    /// 旧枚举拆成多个开关时，按玩家存过的选择初始化，未改过的沿用新默认值。
    #[serde(skip)]
    flags_from_choice: BTreeMap<String, LegacyChoice>,
    /// 运行的程序（说明后面那段）。
    pub body: String,
    /// 整个文件（给玩家和伙伴看）。
    pub file: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    update: Option<AutomationUpdate>,
    #[serde(default)]
    on: Option<OnDecl>,
    #[serde(default)]
    schedule: Option<String>,
    #[serde(default)]
    hotkey: Option<Hotkey>,
    #[serde(default)]
    default_enabled: bool,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    params: Vec<ParamDecl>,
}

/// 一个或几个事件名。
#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OnDecl {
    #[serde(default)]
    event: Option<OneOrMany>,
    #[serde(default)]
    game: Option<String>,
    #[serde(rename = "match", default)]
    matches: Map<String, Value>,
    #[serde(rename = "for", default)]
    for_seconds: u32,
    #[serde(default)]
    mode: RunMode,
    #[serde(default)]
    once_per_match: bool,
    #[serde(default)]
    cooldown_seconds: u32,
    // ADR 075 第 3 期的状态边沿触发：`on = { state = "<命名空间>", when = "…", for_secs = n, reset_when = "…" }`
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    when: Option<String>,
    #[serde(default)]
    for_secs: Option<u32>,
    #[serde(default)]
    reset_when: Option<String>,
}

/// 标准里的字段写法（插件标准 3.9 `[[settings.fields]]`，和 `kotone_plugin::FieldSpec` 同形状）。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParamDecl {
    id: String,
    #[serde(rename = "type")]
    kind: FieldKind,
    label: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    options: Vec<String>,
    #[serde(default)]
    default: Option<Value>,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    show_if: Option<ShowIfDecl>,
    #[serde(default)]
    from_choice: Option<LegacyChoice>,
    #[serde(default)]
    group: Option<String>,
    #[serde(default = "yes")]
    common: bool,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyChoice {
    field: String,
    equals: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShowIfDecl {
    field: String,
    equals: Value,
}

fn yes() -> bool {
    true
}

fn blank(text: &str) -> bool {
    text.trim().is_empty()
}

fn chars(text: &str) -> usize {
    text.chars().count()
}

/// 自动化 id（文件名）的写法：和插件标准的键一样（小写字母开头，小写字母、数字、`-`、`_`）。
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && chars(id) <= MAX_ID_CHARS
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// 参数 id 的写法：程序里是 `args.<id>`，所以是标识符（小写字母开头，小写字母、数字、下划线，最长 32）。
pub fn valid_param_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// 实例的 id（在自动化库里、热键表里、`automation.get` 里用的）：`<插件 id>.<自动化 id>`（ADR 073 的键
/// `automation.<插件>.<自动化>.<参数>` 里间那两段）。普通自动化的 id 里没有 `.`。
pub fn instance_id(plugin: &str, automation: &str) -> String {
    format!("{plugin}.{automation}")
}

/// 配置目录里自动化的参数（ADR 073 第 3 期“三个命名空间”的 `automation.*`）：这些插件带的每条自动化的每个参数一项，键是参数
/// 本来就有的 `automation.<插件>.<自动化>.<短名>`（[`parse`] 拼好的），存在实例里（`automations.json`），位置是「自动化」页那一条。
/// 每条自动化另有一项开关（收尾小修 11c：`automation.<插件>.<自动化>.enabled`，[`kotone_core::config::registry::Entry::automation_switch`]），
/// 排在它的参数后面（参数里也有叫 `enabled` 的，开关那一项登记不上、跳过）。
pub fn config_entries(bundles: &[PluginBundle]) -> Vec<kotone_core::config::registry::Entry> {
    use kotone_core::config::registry::Entry;
    let mut out = Vec::new();
    for bundle in bundles {
        for bundled in &bundle.automations {
            let id = instance_id(&bundle.plugin, &bundled.id);
            let page = format!("自动化 → {} → {}", bundle.name, bundled.name);
            for field in &bundled.params {
                out.push(Entry::automation(&id, field.clone(), Some(page.clone())));
            }
            out.push(Entry::automation_switch(
                &id,
                &bundled.name,
                &bundled.description,
                bundled.default_enabled,
                Some(page),
            ));
        }
    }
    out
}

/// 把实例 id 拆回（插件，自动化）；不是实例 id 的是 None。
pub fn split_instance_id(id: &str) -> Option<(&str, &str)> {
    let (plugin, automation) = id.split_once('.')?;
    (!plugin.is_empty() && valid_id(automation)).then_some((plugin, automation))
}

/// 拆开说明和程序：（说明的 TOML，程序）。程序前面补上和说明（连同它前面的空行）一样多的空行：运行时报错的行号和文件里的对得上。
pub fn split(text: &str) -> Result<(String, String), String> {
    let text = text.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    let trimmed = text.trim_start();
    let mut used = text[..text.len() - trimmed.len()].matches('\n').count();
    let rest = trimmed
        .strip_prefix(HEADER_OPEN)
        .ok_or("开头要是 --[[kotone … ]] 说明")?;
    let rest = rest.strip_prefix('\n').ok_or("--[[kotone 要单独占一行")?;
    used += 1;
    let mut header = String::new();
    let mut lines = rest.split_inclusive('\n');
    let mut closed = false;
    for line in lines.by_ref() {
        used += 1;
        if line.trim() == "]]" {
            closed = true;
            break;
        }
        header.push_str(line);
    }
    if !closed {
        return Err("说明没有用单独一行的 ]] 收尾".into());
    }
    let body: String = lines.collect();
    let body = body.trim_end();
    if body.trim().is_empty() {
        return Ok((header, String::new()));
    }
    Ok((header, format!("{}{body}", "\n".repeat(used))))
}

/// 读一个 `automations/<stem>.luau`（`plugin` 是插件 id，参数的键照它拼）：说明读得进来、每样都对。不对的说为什么（一句话，
/// 给开发者和插件页看）。事件名等宿主按事件目录再查。`hotkey_declared`：插件清单 `[[resources]]` 里声明了 `kind = "hotkey"`
/// （用热键触发的自动化要它，和 `plugin validate` 一样）。
pub fn parse(
    plugin: &str,
    stem: &str,
    text: &str,
    hotkey_declared: bool,
) -> Result<Bundled, String> {
    if text.len() > MAX_FILE_BYTES {
        return Err(format!("文件超过 {} KB", MAX_FILE_BYTES / 1024));
    }
    let (header, body) = split(text)?;
    let header: Header =
        toml::from_str(&header).map_err(|e| format!("说明不是合法的 TOML 或有不认识的键：{e}"))?;
    if !valid_id(&header.id) {
        return Err(format!(
            "id “{}” 只能用小写字母开头的小写字母、数字、- 和 _（最长 {MAX_ID_CHARS}）",
            header.id
        ));
    }
    if header.id != stem {
        return Err(format!("id 要和文件名同名（写的是 “{}”）", header.id));
    }
    let name = header.name.trim().to_string();
    if name.is_empty() || chars(&name) > MAX_NAME_CHARS {
        return Err(format!("name 不能是空的，最多 {MAX_NAME_CHARS} 个字"));
    }
    let description = header.description.trim().to_string();
    if chars(&description) > MAX_DESCRIPTION_CHARS {
        return Err(format!("description 最多 {MAX_DESCRIPTION_CHARS} 个字"));
    }
    if let Some(update) = &header.update {
        if update.from.is_empty() || update.from.iter().any(|v| blank(v) || v.trim() != v) {
            return Err("update.from 要列出适用的旧插件版本".into());
        }
        if blank(&update.note) || chars(&update.note) > MAX_DESCRIPTION_CHARS {
            return Err(format!(
                "update.note 要写改动说明，最多 {MAX_DESCRIPTION_CHARS} 个字"
            ));
        }
    }
    if let Some(key) = header
        .hotkey
        .as_ref()
        .and_then(|h| h.default_key.as_deref())
    {
        if kotone_core::hotkey::parse_hotkey(key).is_none() {
            return Err(format!("hotkey.default_key “{key}” 不是一个键"));
        }
    }
    if header.hotkey.is_some() && !hotkey_declared {
        return Err(
            "用热键触发，清单 [[resources]] 里要声明 kind = \"hotkey\"（玩家在热键页给它绑键；没声明的拿不到）"
                .into(),
        );
    }
    let on = header.on.map(on_trigger).transpose()?;
    let schedule = match header.schedule {
        Some(cron) => {
            let cron = cron.trim().to_string();
            crate::schedule::cron::Cron::parse(&cron).map_err(|e| format!("schedule：{e}"))?;
            Some(cron)
        }
        None => None,
    };
    let mut flags_from_choice = BTreeMap::new();
    for param in &header.params {
        if let Some(old) = &param.from_choice {
            if param.kind != FieldKind::Boolean
                || !valid_param_id(&old.field)
                || header.params.iter().any(|p| p.id == old.field)
                || blank(&old.equals)
                || chars(&old.equals) > MAX_LABEL_CHARS
            {
                return Err(format!(
                    "参数 {}：from_choice 只用于把已移除的枚举选项转换成开关",
                    param.id
                ));
            }
            flags_from_choice.insert(param.id.clone(), old.clone());
        }
    }
    let params = params(&instance_id(plugin, &header.id), header.params)?;
    if body.trim().is_empty() || chars(body.trim()) > MAX_SOURCE_CHARS {
        return Err(format!(
            "说明后面的程序不能是空的，最多 {MAX_SOURCE_CHARS} 个字"
        ));
    }
    for tool in tools_called(&body)? {
        if is_automation_tool(&tool) {
            return Err(format!(
                "程序里不能调自动化自己的工具（{tool}）：会绕圈，也能绕过确认"
            ));
        }
    }
    let mut requires = Vec::new();
    for dep in header.requires {
        let dep = dep.trim().to_string();
        if !valid_id(&dep) {
            return Err(format!("requires 里的插件 id “{dep}” 不合法"));
        }
        if dep != plugin && !requires.contains(&dep) {
            requires.push(dep);
        }
    }
    if requires.len() > 8 {
        return Err("requires 最多声明 8 个依赖插件".into());
    }
    Ok(Bundled {
        id: header.id,
        name,
        description,
        update: header.update,
        on,
        schedule,
        hotkey: header.hotkey,
        default_enabled: header.default_enabled,
        requires,
        dependencies: Vec::new(),
        params,
        flags_from_choice,
        body,
        file: text.trim_start_matches('\u{FEFF}').replace("\r\n", "\n"),
    })
}

fn on_trigger(on: OnDecl) -> Result<Trigger, String> {
    if on.when.is_some() || on.state.is_some() || on.for_secs.is_some() || on.reset_when.is_some() {
        return state_trigger(on).map(Trigger::State);
    }
    let event: Vec<String> = match on.event {
        Some(OneOrMany::One(e)) => vec![e],
        Some(OneOrMany::Many(list)) => list,
        None => Vec::new(),
    }
    .into_iter()
    .map(|e| e.trim().to_string())
    .filter(|e| !e.is_empty())
    .collect();
    if event.is_empty() {
        return Err("on.event 至少要写一种事件".into());
    }
    if event.len() > MAX_TRIGGER_EVENTS {
        return Err(format!("on.event 最多 {MAX_TRIGGER_EVENTS} 种"));
    }
    Ok(Trigger::Event(EventTrigger {
        event,
        game: on.game,
        matches: on.matches,
        for_seconds: on.for_seconds,
        mode: on.mode,
        once_per_match: on.once_per_match,
        cooldown_seconds: on.cooldown_seconds,
        enabled: true,
    }))
}

/// `on.when`（ADR 075 第 3 期）：`state`、`when` 必写，`for_secs`、`reset_when` 可选；事件触发的字段不能混着写。条件用求值器
/// 先查（[`validate_state_trigger`]：是一个表达式、只调纯函数、拿空快照试跑不被中止）。
fn state_trigger(on: OnDecl) -> Result<StateTrigger, String> {
    let event_fields = on.event.is_some()
        || on.game.is_some()
        || !on.matches.is_empty()
        || on.for_seconds != 0
        || on.mode != RunMode::default();
    if event_fields {
        return Err(
            "on.when（按状态条件触发）只写 state、when、for_secs、reset_when、once_per_match、cooldown_seconds，不和 event、game、match、for、mode 混着写"
                .into(),
        );
    }
    let (Some(state), Some(when)) = (on.state, on.when) else {
        return Err("on.when 要同时写 state（状态表里的命名空间）和 when（条件）".into());
    };
    let trigger = StateTrigger {
        state,
        when,
        for_secs: on.for_secs.unwrap_or(0),
        reset_when: on.reset_when,
        once_per_match: on.once_per_match,
        cooldown_seconds: on.cooldown_seconds,
        enabled: true,
    };
    validate_state_trigger(&trigger, &crate::when::LuauConditions::default())
}

fn params(owner: &str, decls: Vec<ParamDecl>) -> Result<Vec<FieldSpec>, String> {
    if decls.len() > MAX_PARAMS {
        return Err(format!("最多 {MAX_PARAMS} 个参数"));
    }
    let ids: Vec<String> = decls.iter().map(|d| d.id.clone()).collect();
    let key = |id: &str| format!("automation.{owner}.{id}");
    let mut out: Vec<FieldSpec> = Vec::new();
    for decl in decls {
        let id = decl.id.clone();
        let at = format!("参数 {id}");
        if !valid_param_id(&id) {
            return Err(format!(
                "{at}：id 在程序里是 args.<id>，只能用小写字母开头的小写字母、数字、下划线（最长 32）"
            ));
        }
        if ids.iter().filter(|other| **other == id).count() > 1 {
            return Err(format!("{at}：写了两次"));
        }
        if blank(&decl.label) || chars(&decl.label) > MAX_LABEL_CHARS {
            return Err(format!(
                "{at}：label 不能是空的，最多 {MAX_LABEL_CHARS} 个字"
            ));
        }
        if blank(&decl.description) || chars(&decl.description) > MAX_DESCRIPTION_CHARS {
            return Err(format!(
                "{at}：要写 description（管什么、调大调小会怎样；玩家和伙伴都读它），最多 {MAX_DESCRIPTION_CHARS} 个字"
            ));
        }
        if decl.kind == FieldKind::Secret {
            return Err(format!(
                "{at}：自动化的参数不能是 secret（参数存在自动化库里，不进凭据库）"
            ));
        }
        // rect_list、json 只有地基自己的配置用（ADR 073），插件标准里没有
        if !decl.kind.in_standard() {
            return Err(format!(
                "{at}：自动化的参数不能是 {}（只有 string、number、boolean、enum、directory、file）",
                decl.kind.as_str()
            ));
        }
        if decl.group.is_some() {
            return Err(format!("{at}：自动化的参数不分组（不能写 group）"));
        }
        match decl.kind {
            FieldKind::Enum => {
                if decl.options.is_empty() || decl.options.len() > MAX_OPTIONS {
                    return Err(format!("{at}：enum 要有 1 到 {MAX_OPTIONS} 个 options"));
                }
                let mut seen = Vec::new();
                for option in &decl.options {
                    if blank(option) || chars(option) > MAX_LABEL_CHARS || seen.contains(option) {
                        return Err(format!(
                            "{at}：选项不能是空的、不能重复，每个最多 {MAX_LABEL_CHARS} 个字"
                        ));
                    }
                    seen.push(option.clone());
                }
            }
            _ if !decl.options.is_empty() => return Err(format!("{at}：options 只给 enum")),
            _ => {}
        }
        if decl.kind != FieldKind::Number && (decl.min.is_some() || decl.max.is_some()) {
            return Err(format!("{at}：min、max 只给 number"));
        }
        if let (Some(min), Some(max)) = (decl.min, decl.max) {
            if min > max {
                return Err(format!("{at}：min 比 max 大"));
            }
        }
        if decl.tags.len() > MAX_TAGS
            || decl
                .tags
                .iter()
                .any(|t| blank(t) || chars(t) > MAX_TAG_CHARS)
        {
            return Err(format!(
                "{at}：关键词最多 {MAX_TAGS} 个，每个不能是空的、不超过 {MAX_TAG_CHARS} 个字"
            ));
        }
        let show_if = match decl.show_if {
            Some(show) => {
                if show.field == id || !ids.contains(&show.field) {
                    return Err(format!("{at}：show_if.field 要是这条自动化的另一个参数"));
                }
                Some(ShowIf {
                    field: key(&show.field),
                    equals: show.equals,
                })
            }
            None => None,
        };
        let field = FieldSpec {
            key: key(&id),
            kind: decl.kind,
            label: decl.label.trim().to_string(),
            description: decl.description.trim().to_string(),
            options: decl.options,
            default: decl.default.filter(|v| !v.is_null()),
            required: decl.required,
            min: decl.min,
            max: decl.max,
            show_if,
            group: None,
            common: decl.common,
            tags: decl.tags,
            // 自动化参数改了马上生效（实例参数热更新）
            effect: Effect::Immediate,
        };
        match &field.default {
            Some(default) => {
                check_value(&field, default).map_err(|e| format!("{at} 的默认值：{e}"))?
            }
            // 实例只记玩家改过的参数，没改过的用默认值：每个参数都要有
            None => {
                return Err(format!(
                    "{at}：要写 default（玩家没调过时用它，插件升级重置时也回到它）"
                ))
            }
        }
        out.push(field);
    }
    // show_if 指向的值要放得进那个参数
    for field in &out {
        if let Some(show) = &field.show_if {
            let target = out.iter().find(|f| f.key == show.field).expect("上面查过");
            target
                .check(&show.equals)
                .map_err(|e| format!("参数 {} 的 show_if.equals：{e}", field.short()))?;
        }
    }
    Ok(out)
}

/// 一个参数值能不能放进参数（[`FieldSpec::check`]，文字再查长度和换行：运行时按 [`ParamKind::Text`] 查）。
pub fn check_value(field: &FieldSpec, value: &Value) -> Result<(), String> {
    field.check(value)?;
    if let Some(text) = value.as_str() {
        if chars(text) > MAX_TEXT_CHARS as usize || text.chars().any(char::is_control) {
            return Err(format!(
                "「{}」最多 {MAX_TEXT_CHARS} 个字，不能有换行",
                field.label
            ));
        }
    }
    Ok(())
}

/// 参数（配置目录的字段）→ 自动化库的入参声明（运行时按它校验、补缺省值）。`value` 是这条实例现在的值（玩家改过的，没改过的是
/// 默认值），当成缺省值：事件、定时、热键触发时程序拿到的就是它。
pub fn param_spec(field: &FieldSpec, value: Option<&Value>) -> ParamSpec {
    let kind = match field.kind {
        FieldKind::Number => ParamKind::Number {
            min: field.min,
            max: field.max,
            integer: false,
        },
        FieldKind::Boolean => ParamKind::Boolean,
        FieldKind::Enum => ParamKind::Choice {
            options: field.options.clone(),
        },
        FieldKind::String | FieldKind::Directory | FieldKind::File | FieldKind::Secret => {
            ParamKind::Text {
                max_length: MAX_TEXT_CHARS,
            }
        }
        // 参数里不收这两种（`params` 拦了）；万一来了按文字算
        FieldKind::RectList | FieldKind::Json => ParamKind::Text {
            max_length: MAX_TEXT_CHARS,
        },
    };
    ParamSpec {
        name: field.short().to_string(),
        label: field.label.clone(),
        description: field.description.clone(),
        kind,
        default: value.cloned(),
    }
}

// ---------------------------------------------------------------- 实例

/// 宿主交给自动化库的一个插件：它现在带的自动化（读得进来的），和现在能不能跑。
#[derive(Debug, Clone, PartialEq)]
pub struct PluginBundle {
    pub plugin: String,
    /// 插件给玩家看的名字。
    pub name: String,
    /// 插件的版本（清单的 `version`）。
    pub version: String,
    /// 它的实例现在为什么不跑（None = 照调度和触发跑）：插件关着、第三方插件要等授权……给玩家看的一句话。
    pub blocked: Option<String>,
    pub automations: Vec<Bundled>,
}

/// 玩家库里记的一个实例（`automations.json` 的 `instances`）。源码不复制。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    pub plugin: String,
    pub automation: String,
    /// 上一次对过参数时插件的版本。
    pub plugin_version: String,
    /// 玩家（或伙伴）改过的参数：短名 → 值。没改过的不在里面（用插件现在的默认值）。
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
    /// 改的时候那个参数是什么类型（插件升级后类型变了就重置，不猜）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub param_kinds: BTreeMap<String, FieldKind>,
    pub enabled: bool,
    /// 要告诉玩家的一行字：插件升级后哪些参数被重置了（界面照它写）；玩家再调参数时清掉。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<ResetNotice>,
}

/// 插件升级后重置了哪些参数（「自动化」页那一条上写一行字：“插件升级到 {version} 以后，「…」对不上新版本，已恢复默认”）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetNotice {
    /// 升到的版本。
    pub version: String,
    /// 重置了的参数（给玩家看的名字 `label`）。
    pub params: Vec<String>,
}

impl Instance {
    /// 新装上的：参数全是默认值，开不开照说明的 `default_enabled`。
    pub fn new(plugin: &str, version: &str, bundled: &Bundled) -> Self {
        Self {
            plugin: plugin.into(),
            automation: bundled.id.clone(),
            plugin_version: version.into(),
            params: Map::new(),
            param_kinds: BTreeMap::new(),
            enabled: bundled.default_enabled,
            notice: None,
        }
    }

    pub fn id(&self) -> String {
        instance_id(&self.plugin, &self.automation)
    }

    /// 对上插件现在的参数（插件升级以后，或者每次读到插件时）：按名字迁移——同名、同类型、值放得进的留着；参数没了的去掉；
    /// **类型变了的、值放不进了的（选项删了、范围变了）重置成默认值，并记一行字告诉玩家**；新加的参数本来就不在里面（用默认值）。
    /// 宁可重置也不猜。返回有没有改。
    pub fn migrate(&mut self, version: &str, bundled: &Bundled) -> bool {
        let mut changed = false;
        let mut reset: Vec<String> = Vec::new();
        // 旧参数接下来会删掉。已经设置过的新开关优先，下一次同步不会重新转换。
        for (name, old) in &bundled.flags_from_choice {
            if self.params.contains_key(name)
                || self.param_kinds.get(&old.field) != Some(&FieldKind::Enum)
            {
                continue;
            }
            if let Some(choice) = self.params.get(&old.field).and_then(Value::as_str) {
                let enabled = choice == old.equals;
                self.params.insert(name.clone(), Value::Bool(enabled));
                self.param_kinds.insert(name.clone(), FieldKind::Boolean);
                changed = true;
            }
        }
        let names: Vec<String> = self.params.keys().cloned().collect();
        for name in names {
            let field = bundled.params.iter().find(|f| f.short() == name);
            let keep = match field {
                None => false,
                Some(field) => {
                    let same_kind = self.param_kinds.get(&name) == Some(&field.kind);
                    let fits = check_value(field, &self.params[&name]).is_ok();
                    if !(same_kind && fits) {
                        reset.push(field.label.clone());
                    }
                    same_kind && fits
                }
            };
            if !keep {
                self.params.remove(&name);
                self.param_kinds.remove(&name);
                changed = true;
            }
        }
        if !reset.is_empty() {
            self.notice = Some(ResetNotice {
                version: version.into(),
                params: reset,
            });
        }
        if self.plugin_version != version {
            self.plugin_version = version.into();
            changed = true;
        }
        changed
    }

    /// 现在的值：改过的，没改过的用默认值（短名 → 值）。
    pub fn values(&self, bundled: &Bundled) -> Map<String, Value> {
        let mut out = Map::new();
        for field in &bundled.params {
            let value = self.params.get(field.short()).or(field.default.as_ref());
            if let Some(value) = value {
                out.insert(field.short().to_string(), value.clone());
            }
        }
        out
    }

    /// 改参数（`changes`：短名 → 值，null = 恢复默认）。不认识的参数、放不进的值整份不改，说为什么。改了就清掉那行字。
    pub fn set_params(
        &mut self,
        bundled: &Bundled,
        changes: &Map<String, Value>,
    ) -> Result<(), String> {
        let mut next = self.clone();
        for (name, value) in changes {
            let field = bundled
                .params
                .iter()
                .find(|f| f.short() == name)
                .ok_or_else(|| format!("「{}」没有名为 {name} 的参数", bundled.name))?;
            if value.is_null() {
                next.params.remove(name);
                next.param_kinds.remove(name);
                continue;
            }
            check_value(field, value)?;
            next.params.insert(name.clone(), value.clone());
            next.param_kinds.insert(name.clone(), field.kind);
        }
        next.notice = None;
        *self = next;
        Ok(())
    }
}

/// 自动化库交出去的实例（[`crate::library::Automation::instance`]）：给「自动化」页、插件页、`automation.get` / `list` 看。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceView {
    pub plugin: String,
    pub plugin_name: String,
    pub automation: String,
    pub plugin_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<AutomationUpdate>,
    pub enabled: bool,
    /// 现在为什么不跑（插件关着、要等授权）；None = 开着就会跑。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// 参数（配置目录的字段，表单照它画）。
    pub fields: Vec<FieldSpec>,
    /// 现在的值（短名 → 值）。
    pub values: Map<String, Value>,
    /// 玩家改过的那几个（短名）。
    pub changed: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<ResetNotice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<Hotkey>,
    pub default_enabled: bool,
    /// 依赖的其他插件及其安装 / 开启状态（界面联动提示与一键开启用）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<PluginDependency>,
    /// 整个文件（说明 + 程序）；列表里不给。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// 复制出来的普通自动化记着从哪条来的（界面写“不再跟着插件更新”）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkedFrom {
    pub plugin: String,
    pub automation: String,
    pub plugin_version: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const RIPE: &str = "--[[kotone\nid = \"ripe-reminder\"\nname = \"地熟了提醒\"\ndescription = \"有地可以收了，说一句。\"\non = { event = [\"farm.ripe\"] }\ndefault_enabled = true\n\n[[params]]\nid = \"how\"\ntype = \"enum\"\nlabel = \"怎么提醒\"\ndescription = \"说出来，还是只弹一行字\"\noptions = [\"say\", \"line\"]\ndefault = \"say\"\n]]\nif args.how == \"say\" then\n  say(\"地熟了\")\nelse\n  line(\"地熟了\")\nend\n";

    fn ripe() -> Bundled {
        parse("farm", "ripe-reminder", RIPE, true).unwrap()
    }

    fn with_header(header: &str) -> String {
        format!("--[[kotone\nid = \"a\"\nname = \"A\"\n{header}\n]]\nsay(\"x\")\n")
    }

    #[test]
    fn a_file_reads_into_header_and_body() {
        let bundled = ripe();
        assert_eq!(bundled.id, "ripe-reminder");
        assert!(bundled.default_enabled);
        assert_eq!(
            bundled.on.as_ref().unwrap().as_event().unwrap().event,
            ["farm.ripe"]
        );
        assert!(bundled.on.as_ref().unwrap().enabled());
        assert_eq!(bundled.params.len(), 1);
        let how = &bundled.params[0];
        assert_eq!(how.key, "automation.farm.ripe-reminder.how");
        assert_eq!(how.kind, FieldKind::Enum);
        assert_eq!(how.default, Some(json!("say")));
        // 运行的只有说明后面那段（说明里的 [[params]] 当 Luau 长注释会提前收尾）
        // （前面补了和说明一样多的空行，报错的行号对得上文件）
        assert!(
            bundled.body.trim_start().starts_with("if args.how"),
            "{}",
            bundled.body
        );
        assert!(!bundled.body.contains("kotone"));
        assert!(bundled.file.starts_with("--[[kotone"));
        // 一个事件也可以直接写字符串
        let one = parse(
            "farm",
            "a",
            &with_header("on = { event = \"farm.ripe\", once_per_match = true }"),
            true,
        )
        .unwrap();
        assert_eq!(
            one.on.as_ref().unwrap().as_event().unwrap().event,
            ["farm.ripe"]
        );
        assert!(one.on.unwrap().as_event().unwrap().once_per_match);
        // 没写 default_enabled：默认关
        assert!(!one.default_enabled);
    }

    /// ADR 075 的 `on.when`：认得出来，明确说要等 075，不悄悄忽略。
    /// ADR 075 第 3 期起 `on.when` 能用了（这条以前是“要等 ADR 075”：同样三种写法，现在第一种读成状态条件触发，后两种写错了
    /// 报清楚的错）；条件保存时就用求值器查。
    #[test]
    fn on_when_is_read_from_the_header() {
        let ok = parse(
            "farm",
            "a",
            &with_header("on = { state = \"farm\", when = \"me.gold >= 3000\" }"),
            true,
        )
        .unwrap();
        let on = ok.on.unwrap();
        let state = on.as_state().unwrap();
        assert_eq!(
            (
                state.state.as_str(),
                state.when.as_str(),
                state.for_secs,
                state.reset_when.as_deref()
            ),
            ("farm", "me.gold >= 3000", 0, None)
        );
        let full = parse(
            "farm",
            "a",
            &with_header("on = { state = \"farm\", when = \"me.gold >= 3000 and me.alive\", for_secs = 3, reset_when = \"me.gold < 2500\" }"),
            true,
        )
        .unwrap();
        let state = full.on.unwrap();
        let state = state.as_state().unwrap();
        assert_eq!(
            (state.for_secs, state.reset_when.as_deref()),
            (3, Some("me.gold < 2500"))
        );
        for (on, why) in [
            (
                "on = { when = \"me.gold >= 3000\", for_secs = 3 }",
                "同时写 state",
            ),
            (
                "on = { event = [\"farm.ripe\"], reset_when = \"x < 1\" }",
                "不和 event",
            ),
            (
                "on = { state = \"farm\", when = \"me.gold >=\" }",
                "on.when 写得不对",
            ),
            (
                "on = { state = \"farm\", when = \"say('钱够了')\" }",
                "不能调 say",
            ),
            (
                "on = { state = \"farm\", when = \"(function() while true do end end)()\" }",
                "on.when 写得不对",
            ),
            (
                "on = { state = \"farm\", when = \"x\", reset_when = \"x = 1\" }",
                "on.reset_when",
            ),
            ("on = { state = \"Farm Two\", when = \"x\" }", "命名空间"),
            (
                "on = { state = \"farm\", when = \"x\", for_secs = 7200 }",
                "for_secs",
            ),
        ] {
            let error = parse("farm", "a", &with_header(on), true).unwrap_err();
            assert!(error.contains(why), "{on}: {error}");
        }
    }

    #[test]
    fn bad_headers_say_why() {
        let cases = [
            (with_header("colour = 1"), "不认识的键"),
            (with_header("on = { event = [] }"), "至少要写一种事件"),
            (with_header("on = { evnt = [\"x\"] }"), "不认识的键"),
            (with_header("schedule = \"every day\""), "schedule"),
            (with_header("hotkey = { press = \"double\" }"), "TOML"),
            (
                with_header("[[params]]\nid = \"how-to\"\ntype = \"string\"\nlabel = \"怎么\"\ndescription = \"说明\""),
                "args.<id>",
            ),
            (
                with_header("[[params]]\nid = \"token\"\ntype = \"secret\"\nlabel = \"口令\"\ndescription = \"说明\""),
                "secret",
            ),
            (
                with_header("[[params]]\nid = \"how\"\ntype = \"enum\"\nlabel = \"怎么\"\noptions = [\"a\"]"),
                "description",
            ),
            (
                with_header("[[params]]\nid = \"zones\"\ntype = \"rect_list\"\nlabel = \"避让区\"\ndescription = \"说明\""),
                "rect_list",
            ),
            (
                with_header("[[params]]\nid = \"raw\"\ntype = \"json\"\nlabel = \"原样\"\ndescription = \"说明\""),
                "json",
            ),
            (
                with_header("[[params]]\nid = \"how\"\ntype = \"enum\"\nlabel = \"怎么\"\ndescription = \"说明\"\noptions = [\"a\"]\ndefault = \"b\""),
                "默认值",
            ),
            (
                with_header("[[params]]\nid = \"n\"\ntype = \"number\"\nlabel = \"几\"\ndescription = \"说明\"\nmin = 5\nmax = 1"),
                "min 比 max 大",
            ),
            (
                "--[[kotone\nid = \"b\"\nname = \"B\"\n]]\nsay(\"x\")\n".to_string(),
                "和文件名同名",
            ),
            ("say(\"x\")\n".to_string(), "--[[kotone"),
            ("--[[kotone\nid = \"a\"\nname = \"A\"\n".to_string(), "]] 收尾"),
            ("--[[kotone\nid = \"a\"\nname = \"A\"\n]]\n".to_string(), "程序不能是空的"),
            (
                "--[[kotone\nid = \"a\"\nname = \"A\"\n]]\ntool(\"automation.run\", {})\n".to_string(),
                "自动化自己的工具",
            ),
        ];
        for (text, want) in cases {
            let error = parse("farm", "a", &text, true).unwrap_err();
            assert!(error.contains(want), "{want}: {error}\n{text}");
        }
    }

    #[test]
    fn params_become_runtime_specs_with_the_current_value_as_default() {
        let bundled = ripe();
        let spec = param_spec(&bundled.params[0], Some(&json!("line")));
        assert_eq!(spec.name, "how");
        assert_eq!(
            spec.kind,
            ParamKind::Choice {
                options: vec!["say".into(), "line".into()]
            }
        );
        assert_eq!(spec.default, Some(json!("line")));
        let checked = crate::library::validate_args(&[spec], &Map::new()).unwrap();
        assert_eq!(checked["how"], "line");
    }

    #[test]
    fn from_choice_only_initializes_new_flags_from_saved_retired_options() {
        let header = r#"[[params]]
id = "speak"
type = "boolean"
label = "朗读"
description = "念出提醒"
default = true
from_choice = { field = "how", equals = "say" }"#;
        let parse_flag = |header: &str| parse("farm", "a", &with_header(header), true);
        let v2 = parse_flag(header).unwrap();
        for bad in [
            header.replace("boolean", "string"),
            header.replace("field = \"how\"", "field = \"speak\""),
            header.replace("equals = \"say\"", "equals = \"\""),
        ] {
            assert!(parse_flag(&bad).unwrap_err().contains("from_choice"));
        }
        let mut player = Instance::new("farm", "1", &v2);
        player.migrate("2", &v2);
        assert!(player.params.is_empty());
        player.params.insert("how".into(), json!("line"));
        player.param_kinds.insert("how".into(), FieldKind::Enum);
        assert!(player.migrate("2", &v2));
        assert_eq!(player.values(&v2)["speak"], false);
        assert!(!player.params.contains_key("how"));
        player
            .set_params(&v2, json!({"speak":true}).as_object().unwrap())
            .unwrap();
        assert!(!player.migrate("2", &v2));
        assert_eq!(player.values(&v2)["speak"], true);
    }

    #[test]
    fn instances_keep_what_the_player_set_and_migrate_by_name() {
        let v1 = ripe();
        let mut instance = Instance::new("farm", "0.1.0", &v1);
        assert!(instance.enabled);
        assert_eq!(instance.values(&v1)["how"], "say");
        instance
            .set_params(&v1, json!({"how": "line"}).as_object().unwrap())
            .unwrap();
        assert_eq!(instance.values(&v1)["how"], "line");
        // 放不进的、不认识的：整份不改
        assert!(instance
            .set_params(&v1, json!({"how": "shout"}).as_object().unwrap())
            .is_err());
        assert!(instance
            .set_params(&v1, json!({"loud": true}).as_object().unwrap())
            .is_err());
        assert_eq!(instance.values(&v1)["how"], "line");

        // 0.2.0：改了源码、加了一个参数——调过的留着，新的是默认值，不记字
        let v2_text = RIPE.replace(
            "]]\nif args.how",
            "\n[[params]]\nid = \"times\"\ntype = \"number\"\nlabel = \"说几遍\"\ndescription = \"说几遍\"\nmin = 1\nmax = 3\ndefault = 1\n]]\nfor i = 1, args.times do end\nif args.how",
        );
        let v2 = parse("farm", "ripe-reminder", &v2_text, true).unwrap();
        assert!(instance.migrate("0.2.0", &v2));
        assert_eq!(instance.plugin_version, "0.2.0");
        assert_eq!(instance.values(&v2)["how"], "line");
        assert_eq!(instance.values(&v2)["times"], 1);
        assert_eq!(instance.notice, None);

        // 0.3.0：how 从 enum 变成 string（值 "line" 放得进，但类型变了）——重置，记一行字
        let v3_text = v2_text.replace(
            "type = \"enum\"\nlabel = \"怎么提醒\"\ndescription = \"说出来，还是只弹一行字\"\noptions = [\"say\", \"line\"]",
            "type = \"string\"\nlabel = \"怎么提醒\"\ndescription = \"说出来，还是只弹一行字\"",
        );
        let v3 = parse("farm", "ripe-reminder", &v3_text, true).unwrap();
        assert!(instance.migrate("0.3.0", &v3));
        assert_eq!(instance.values(&v3)["how"], "say");
        let notice = instance.notice.clone().unwrap();
        assert_eq!(notice.version, "0.3.0");
        assert_eq!(notice.params, ["怎么提醒"]);
        // 再调一次参数：字清掉
        instance
            .set_params(&v3, json!({"how": "喊"}).as_object().unwrap())
            .unwrap();
        assert_eq!(instance.notice, None);
    }

    #[test]
    fn a_removed_option_resets_the_value_too() {
        let v1 = ripe();
        let mut instance = Instance::new("farm", "0.1.0", &v1);
        instance
            .set_params(&v1, json!({"how": "line"}).as_object().unwrap())
            .unwrap();
        let v2 = parse(
            "farm",
            "ripe-reminder",
            &RIPE.replace("[\"say\", \"line\"]", "[\"say\", \"card\"]"),
            true,
        )
        .unwrap();
        instance.migrate("0.2.0", &v2);
        assert_eq!(instance.values(&v2)["how"], "say");
        assert!(instance.notice.is_some());
    }

    /// 程序前面补了和说明一样多的空行：语法错误报的行号就是文件里的行号。
    #[test]
    fn error_lines_match_the_file() {
        let text = "\n--[[kotone\nid = \"a\"\nname = \"A\"\n]]\n\nsay(\"x\")\nif then\n";
        let bundled = parse("farm", "a", text, true).unwrap();
        assert_eq!(bundled.body.lines().count(), 8);
        assert_eq!(bundled.body.lines().nth(6), Some("say(\"x\")"));
        let error = crate::check_syntax(&bundled.body).unwrap_err();
        assert!(error.contains(":8:"), "文件第 8 行：{error}");
    }

    /// 用热键触发的要在清单里声明热键资源（和 `plugin validate` 一样）；说明里的 `press` 读出来（热键页绑键时当默认）。
    #[test]
    fn a_hotkey_needs_a_declared_hotkey_resource() {
        let text = with_header("hotkey = { press = \"hold\" }");
        let error = parse("farm", "a", &text, false).unwrap_err();
        assert!(error.contains("kind = \"hotkey\""), "{error}");
        let bundled = parse("farm", "a", &text, true).unwrap();
        assert_eq!(
            bundled.hotkey,
            Some(Hotkey {
                press: Press::Hold,
                default_key: None
            })
        );
    }

    /// 新装时绑的键（ADR 070 第 2 期）：读得出来；不是一个键的说清楚。
    #[test]
    fn a_hotkey_may_name_its_default_key() {
        let text = with_header("hotkey = { press = \"hold\", default_key = \"CapsLock\" }");
        let bundled = parse("farm", "a", &text, true).unwrap();
        assert_eq!(
            bundled.hotkey,
            Some(Hotkey {
                press: Press::Hold,
                default_key: Some("CapsLock".into())
            })
        );
        let text = with_header("hotkey = { press = \"tap\", default_key = \"NotAKey\" }");
        let error = parse("farm", "a", &text, true).unwrap_err();
        assert!(error.contains("default_key"), "{error}");
    }

    /// 每个参数都要有 default（实例只记改过的，没改过的用它）。
    #[test]
    fn every_param_needs_a_default() {
        let error = parse(
            "farm",
            "a",
            &with_header(
                "[[params]]\nid = \"n\"\ntype = \"number\"\nlabel = \"几\"\ndescription = \"几次\"",
            ),
            true,
        )
        .unwrap_err();
        assert!(error.contains("要写 default"), "{error}");
    }

    /// `set_params` 传 null：回到插件的默认值，不再算改过。
    #[test]
    fn null_puts_a_param_back_to_the_default() {
        let v1 = ripe();
        let mut instance = Instance::new("farm", "0.1.0", &v1);
        instance
            .set_params(&v1, json!({"how": "line"}).as_object().unwrap())
            .unwrap();
        assert_eq!(instance.values(&v1)["how"], "line");
        instance
            .set_params(&v1, json!({"how": null}).as_object().unwrap())
            .unwrap();
        assert_eq!(instance.values(&v1)["how"], "say");
        assert!(instance.params.is_empty() && instance.param_kinds.is_empty());
    }

    #[test]
    fn instance_ids_split_back() {
        assert_eq!(instance_id("hello", "greet-aloud"), "hello.greet-aloud");
        assert_eq!(
            split_instance_id("hello.greet-aloud"),
            Some(("hello", "greet-aloud"))
        );
        assert_eq!(split_instance_id("auto-3"), None);
        assert_eq!(split_instance_id("builtin-remind-later"), None);
    }
}
