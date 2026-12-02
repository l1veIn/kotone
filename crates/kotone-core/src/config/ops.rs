//! 配置目录的四个能力（ADR 073 第 2 期）：`config.search` / `config.set` / `config.diff` / `config.revert` 的纯逻辑。
//! 第五个能力 `output.recent` 读地基的最近输出（`crate::output::recent::report`）。
//!
//! 桌面端（`foundation/config_cmd.rs`）只管三件事：把参数交进来、把存设置交给和设置页**同一个**保存事务（[`Store`]）、
//! 改成了就在当前会话落一张带「撤销」的回执卡片。这里管：查、校验、算出要改什么、记变更历史、写回执的那句摘要。
//!
//! 规矩（ADR 073“设计”“风险”和“玩家定的”第一条）：
//! - **`secret` 永远不出去**：查到的值、默认值、历史、回执里都只有 `***`（[`super::registry::redact`]）；
//! - `config.set` 一次最多 [`SET_MAX`] 项、`reason` 必填，**整批先全部校验**（键在不在、能不能经这里改、类型 / 范围），一项不行
//!   整批不写；写成了记一条变更历史（一个 `change_id`，带调用方、改前改后、原因）；
//! - **能直接改的是一张白名单**（[`super::foundation::AGENT_SETTABLE`]：外观、音量、语速、提醒合并这类低风险的几项，审查后定的，
//!   待玩家定）；别的一律拒绝、指她用 `settings.update`（会先问玩家）。拒绝时说清楚为什么（[`refusal`]）：`secret`、权限表和
//!   “只有玩家能改”的（`PLAYER_ONLY`）、提权开关和对外工具服务的开关（[`super::foundation::NOT_VIA_CONFIG_SET`]）、结构化的值、
//!   不在白名单里的；
//! - **先记历史再存设置**，整个“读 → 校验 → 记 → 存”在一把进程锁里（[`lock`]），存的时候在保存事务里再比一次改之前的值
//!   （[`Store::apply`] 的 `expect`，设置页同时改了就整批不存），所以历史里的“改之前”是真的、改成了就一定有 `change_id` 和回执；
//! - 玩家自己做的那一次（例如回执上点的「撤销」），别人不能经 `config.revert` 推翻；
//! - `plugin.*`、`automation.*` 第 3 期才登记进目录：现在改它们明说“还不能改”；
//! - `config.revert` 按某次改动（`change_id`）恢复到改之前，或者按键恢复默认；它自己也记一条历史，所以撤销以后还能再撤销回来。
//!   按改动撤销时，那几项之后又被改过的整批不撤（说明为什么），免得盖掉后来的改动。

use serde::Serialize;
use serde_json::{json, Map, Value};

use super::history::{Change, History};
use super::registry::{redact, Entry, Namespace, Registry, Store as Kept, SECRET_MASK};
use super::spec::FieldKind;
use crate::catalog::Caller;

/// `config.search` 一次最多给几条。
pub const SEARCH_LIMIT: usize = 20;
/// `config.set` / `config.revert{keys}` 一次最多改几项。
pub const SET_MAX: usize = 10;
/// `reason` 最多多少字。
pub const REASON_MAX_CHARS: usize = 200;

/// 配置存在哪、怎么存：桌面端是和设置页同一个保存事务（热更新、生效方式、只存非默认）；测试是一份设置仓库。
pub trait Store {
    /// 现在的整份设置（`Settings` 序列化出来的样子）。
    fn settings(&self) -> Value;
    /// 试一下这个补丁，不存：返回会存成的整份设置（按设置的类型往返过：`f32` 之类的数照真会存成的样子比）。不合法的说为什么。
    fn preview(&self, patch: &Value) -> Result<Value, String>;
    /// 存一个补丁（`config.json` 的点分路径拼成的嵌套对象，和 `settings.update` 一样深合并）：整个成或整个不成。`expect` 是
    /// 每个路径存之前应该是的值（和 [`Store::settings`] 里的样子一样），在同一个保存事务里再比一次（[`check_expected`]），
    /// 有一项被别处（设置页）改过就整个不存。返回存好以后的整份设置。
    fn apply(&self, patch: &Value, expect: &[(String, Value)]) -> Result<Value, String>;
}

/// 补丁合进一份设置以后的样子（深合并、反序列化、照设置自己的规矩查：助手、输出的校验）。
pub fn merged(
    settings: &crate::settings::Settings,
    patch: &Value,
) -> Result<crate::settings::Settings, String> {
    let mut merged = serde_json::to_value(settings).map_err(|e| format!("序列化配置失败: {e}"))?;
    crate::settings::merge_json(&mut merged, patch);
    let next: crate::settings::Settings =
        serde_json::from_value(merged).map_err(|e| format!("配置项不合法: {e}"))?;
    next.assistant.validate()?;
    next.output.validate()?;
    Ok(next)
}

/// 存之前的那一份（保存事务里拿到的）和改之前看到的不一样：设置页或者别处刚改过，这次整个不存。
pub fn check_expected(previous: &Value, expect: &[(String, Value)]) -> Result<(), String> {
    for (path, wanted) in expect {
        let now = path
            .split('.')
            .try_fold(previous, |node, part| node.get(part))
            .cloned()
            .unwrap_or(Value::Null);
        if &now != wanted {
            return Err(format!(
                "{path} 刚被别处改过（现在是 {}，改之前看到的是 {}）：没改，重新查一下再改",
                value_text(&now),
                value_text(wanted)
            ));
        }
    }
    Ok(())
}

/// 直接存进一份设置仓库（没有桌面端的热更新：命令行、测试用）：和 `settings.update` 一样深合并，再照设置自己的规矩查一遍
/// （类型、输出和助手的校验），不合法整个不存。
impl Store for crate::settings::SettingsRepository {
    fn settings(&self) -> Value {
        serde_json::to_value(self.snapshot()).unwrap_or(Value::Null)
    }

    fn preview(&self, patch: &Value) -> Result<Value, String> {
        let next = merged(&self.snapshot(), patch)?;
        serde_json::to_value(next).map_err(|e| format!("序列化配置失败: {e}"))
    }

    fn apply(&self, patch: &Value, expect: &[(String, Value)]) -> Result<Value, String> {
        let saved = self.update(|next| {
            let previous =
                serde_json::to_value(&*next).map_err(|e| format!("序列化配置失败: {e}"))?;
            check_expected(&previous, expect)?;
            *next = merged(next, patch)?;
            Ok(())
        })?;
        serde_json::to_value(saved).map_err(|e| format!("序列化配置失败: {e}"))
    }
}

/// 进程里一次只做一个 `config.set` / `config.revert`（读 → 校验 → 记历史 → 存）：并发的两次不会拿同一个“改之前”。
fn lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// 改一项。
#[derive(Debug, Clone, PartialEq)]
pub struct SetChange {
    pub key: String,
    pub value: Value,
}

/// 改成了的一项（回执、结果里都是它）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub key: String,
    pub label: String,
    /// 改之前（`secret` 是 `***`）。
    pub before: Value,
    /// 改之后（存好以后读回来的）。
    pub after: Value,
}

/// 一次修改（`config.set` / `config.revert`）的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    /// 这次修改的编号（变更历史里的；什么都没改时 None）。撤销用它。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change_id: Option<String>,
    pub changed: Vec<Item>,
    /// 本来就是这个值、没动的键。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unchanged: Vec<String>,
    /// 给人看的一句话（回执卡片的摘要）：“把低紧急度提醒合并等待 300 → 800 毫秒”。
    pub summary: String,
    /// 撤销的是哪一次（`config.revert{change_id}`）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverts: Option<String>,
    /// 改了的 `config.json` 路径（算生效方式用，桌面端拿去算 `effects`）。
    #[serde(skip)]
    pub paths: Vec<String>,
}

/// 撤销什么。
#[derive(Debug, Clone, PartialEq)]
pub enum RevertTarget {
    /// 某一次修改：那几项恢复到改之前。
    Change(String),
    /// 这几项恢复默认。
    Keys(Vec<String>),
}

// ---------- 能不能经 config.set 改 ----------

/// 这一项为什么不能经 `config.set` / `config.revert` 改（能改是 None）。不看调用方：玩家自己在设置页上改不走这里。能改的只有
/// 白名单（[`super::foundation::AGENT_SETTABLE`]）；先说具体的原因（秘密、插件 / 自动化的还没接、权限、提权……），都不是就说
/// 不在能直接改的范围里。
pub fn refusal(entry: &Entry) -> Option<String> {
    let key = entry.key();
    if entry.spec.is_secret() {
        return Some(format!(
            "{key} 是 Key 这类秘密（secret），不能经 config.set 改：只能由玩家自己填"
        ));
    }
    match entry.namespace() {
        Namespace::Kotone => {}
        _ => return Some(not_yet(key)),
    }
    let path = entry.settings_path().unwrap_or_default();
    if let Some(protected) = super::foundation::PLAYER_ONLY
        .iter()
        .find(|p| super::foundation::path_matches(p, path))
    {
        return Some(format!(
            "{key}（{protected}）是权限，只能由玩家自己在 Kotone 的页面上改"
        ));
    }
    if let Some((_, why)) = super::foundation::NOT_VIA_CONFIG_SET
        .iter()
        .find(|(p, _)| super::foundation::path_matches(p, path))
    {
        return Some(format!("{key}：{why}"));
    }
    if entry.spec.kind == FieldKind::Json {
        return Some(format!(
            "{key} 是结构化的值（{}），不能经 config.set 改：要改用 settings.update（会先问玩家）",
            entry.spec.label
        ));
    }
    if !super::foundation::AGENT_SETTABLE.contains(&key) {
        return Some(format!(
            "{key}（{}）不在能直接改的范围里（经 config.set 只能改外观、音量、语速、提醒合并这类低风险的几项，config.search 里 \
             settable 是 true 的那些）：要改用 settings.update，会先问玩家",
            entry.spec.label
        ));
    }
    None
}

fn not_yet(key: &str) -> String {
    format!(
        "{key} 还不能改：插件的设置（plugin.*）和自动化的参数（automation.*）要等配置目录接上插件和自动化（ADR 073 第 3 期）；\
         现在插件的设置在插件页里改，自动化的参数用 automation.set_params"
    )
}

/// 找键：目录里没有的说为什么（插件 / 自动化的还没登记、没有这一项）。
fn entry<'a>(registry: &'a Registry, key: &str) -> Result<&'a Entry, String> {
    if let Some(entry) = registry.get(key) {
        return Ok(entry);
    }
    match Namespace::of(key) {
        Some(Namespace::Plugin | Namespace::Automation) => Err(not_yet(key)),
        _ => Err(format!(
            "配置目录里没有 {key}：先用 config.search 查到完整的键"
        )),
    }
}

// ---------- config.search ----------

/// `config.search` 的结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub fields: Vec<Value>,
    /// 一共命中几项（多于 [`SEARCH_LIMIT`] 时只给前面的）。
    pub total: usize,
    pub truncated: bool,
    /// 给伙伴的提醒（查的范围里还没有东西时说为什么）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// 按关键词、命名空间或标签查：`query` 按空白分成几个词，一项里命中的词越多越靠前（名字、标签命中算两次）；口语说法里
/// 带着某个标签（“推送太吵了”带着“太吵”）也算命中。`scope` 是命名空间（`kotone` / `plugin` / `automation`）或键的前缀
/// （`kotone.output.speech`，结尾的 `.*` 可写可不写）。`only_modified` 只要改过（不是默认值）的。空关键词列出范围里的全部。
pub fn search(
    registry: &Registry,
    settings: &Value,
    query: &str,
    scope: Option<&str>,
    only_modified: bool,
) -> SearchResult {
    let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut hits: Vec<(usize, usize, &Entry)> = Vec::new();
    for (order, entry) in registry.entries().iter().enumerate() {
        if !in_scope(entry.key(), scope) {
            continue;
        }
        if only_modified && !modified(registry, entry, settings) {
            continue;
        }
        let score = if terms.is_empty() {
            1
        } else {
            score(entry, &terms)
        };
        if score > 0 {
            hits.push((score, order, entry));
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let total = hits.len();
    let fields = hits
        .iter()
        .take(SEARCH_LIMIT)
        .map(|(_, _, entry)| describe(registry, entry, settings))
        .collect();
    let note = match scope.and_then(Namespace::of) {
        Some(Namespace::Plugin | Namespace::Automation) if total == 0 => Some(
            "插件的设置（plugin.*）和自动化的参数（automation.*）还没接进配置目录（ADR 073 第 3 期）"
                .to_string(),
        ),
        _ => None,
    };
    SearchResult {
        fields,
        total,
        truncated: total > SEARCH_LIMIT,
        note,
    }
}

fn in_scope(key: &str, scope: Option<&str>) -> bool {
    let Some(scope) = scope.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let prefix = scope.trim_end_matches(".*").trim_end_matches('.');
    key == prefix || key.starts_with(&format!("{prefix}."))
}

fn score(entry: &Entry, terms: &[String]) -> usize {
    let spec = &entry.spec;
    let strong = format!("{} {}", spec.label, spec.tags.join(" ")).to_lowercase();
    let weak = format!(
        "{} {} {} {}",
        spec.key,
        spec.description,
        spec.options.join(" "),
        entry.page.as_deref().unwrap_or("")
    )
    .to_lowercase();
    terms
        .iter()
        .map(|term| {
            let tagged = spec
                .tags
                .iter()
                .any(|tag| tag.chars().count() >= 2 && term.contains(&tag.to_lowercase()));
            if strong.contains(term.as_str()) || tagged {
                2
            } else if weak.contains(term.as_str()) {
                1
            } else {
                0
            }
        })
        .sum()
}

/// 一项给伙伴看的样子：字段定义（说明、类型、范围……）、现在的值、默认值、改没改过、能不能经 `config.set` 改。`secret` 的值
/// 只有 `***`。
pub fn describe(registry: &Registry, entry: &Entry, settings: &Value) -> Value {
    let mut out = serde_json::to_value(&entry.spec).unwrap_or(Value::Null);
    if let Some(default) = &entry.spec.default {
        out["default"] = redact(&entry.spec, default.clone());
    }
    out["value"] = registry
        .current(entry.key(), settings)
        .unwrap_or(Value::Null);
    out["modified"] = json!(modified(registry, entry, settings));
    if let Some(page) = &entry.page {
        out["page"] = json!(page);
    }
    match refusal(entry) {
        None => out["settable"] = json!(true),
        Some(why) => {
            out["settable"] = json!(false);
            out["whyNot"] = json!(why);
        }
    }
    out
}

/// 现在的值是不是不等于默认值（没有默认值的：存了就算改过）。
pub fn modified(registry: &Registry, entry: &Entry, settings: &Value) -> bool {
    let current = registry.current(entry.key(), settings);
    let default = entry.spec.default.clone().map(|d| redact(&entry.spec, d));
    current != default
}

// ---------- config.diff ----------

/// 偏离默认值的每一项：键、名字、现在的值、默认值、上一次谁改的、为什么（变更历史里有的话）。
pub fn diff(
    registry: &Registry,
    settings: &Value,
    history: &History,
    scope: Option<&str>,
) -> Value {
    let log = history.read();
    let mut fields = Vec::new();
    for entry in registry.entries() {
        if !in_scope(entry.key(), scope) || !modified(registry, entry, settings) {
            continue;
        }
        let mut item = json!({
            "key": entry.key(),
            "label": entry.spec.label,
            "value": registry.current(entry.key(), settings).unwrap_or(Value::Null),
            "default": entry.spec.default.clone().map(|d| redact(&entry.spec, d)).unwrap_or(Value::Null),
        });
        if let Some(last) = log.iter().rev().find(|c| c.key == entry.key()) {
            // 上次经配置目录改成的就是现在的值，才算“上次谁改的”；不是的话后来在别处（设置页、settings.update）改过，那些不记
            // 变更历史，不能把上次的改动安到现在的值上
            let then = last
                .after
                .clone()
                .or_else(|| entry.spec.default.clone())
                .map(|v| redact(&entry.spec, v));
            if last.secret || then == registry.current(entry.key(), settings) {
                item["lastChange"] = json!({
                    "changeId": last.change_id,
                    "caller": last.caller,
                    "reason": last.reason,
                    "atMs": last.at_ms,
                });
            } else {
                item["changedElsewhere"] = json!(format!(
                    "后来在别处改过（设置页、settings.update 这些不记变更历史）；变更历史里最近一次是 {}，那次改成的不是现在的值",
                    last.change_id
                ));
            }
        }
        fields.push(item);
    }
    let note = match scope.and_then(Namespace::of) {
        Some(Namespace::Plugin | Namespace::Automation) => Some(
            "插件的设置（plugin.*）和自动化的参数（automation.*）还没接进配置目录（ADR 073 第 3 期）",
        ),
        _ => None,
    };
    let mut out = json!({"fields": fields});
    if let Some(note) = note {
        out["note"] = json!(note);
    }
    out
}

// ---------- config.set ----------

/// 一项要改成什么（校验过的）。
#[derive(Debug, Clone)]
struct Planned<'a> {
    entry: &'a Entry,
    before: Value,
    after: Value,
}

/// `config.set`：整批先校验，全部能改才交给 `store` 一次存好，再记一条变更历史。
pub fn set(
    registry: &Registry,
    store: &dyn Store,
    history: &History,
    caller: &Caller,
    changes: &[SetChange],
    reason: &str,
) -> Result<Outcome, String> {
    let reason = check_reason(reason)?;
    if changes.is_empty() {
        return Err("changes 是空的：至少改一项".into());
    }
    if changes.len() > SET_MAX {
        return Err(format!(
            "一次最多改 {SET_MAX} 项（这次 {} 项）：分几次改，每次都会留一张回执",
            changes.len()
        ));
    }
    let _one = lock();
    let settings = store.settings();
    let mut planned = Vec::new();
    let mut errors = Vec::new();
    for (i, change) in changes.iter().enumerate() {
        if changes[..i].iter().any(|c| c.key == change.key) {
            errors.push(format!("{} 写了两次", change.key));
            continue;
        }
        match plan_one(registry, &settings, &change.key, &change.value) {
            Ok(p) => planned.push(p),
            Err(e) => errors.push(e),
        }
    }
    if !errors.is_empty() {
        return Err(format!("一项都没改：{}", errors.join("；")));
    }
    commit(
        registry, store, history, caller, &settings, planned, &reason, None,
    )
}

fn check_reason(reason: &str) -> Result<String, String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("reason 必填：写一句为什么改（玩家说了什么）".into());
    }
    Ok(reason.chars().take(REASON_MAX_CHARS).collect())
}

fn plan_one<'a>(
    registry: &'a Registry,
    settings: &Value,
    key: &str,
    value: &Value,
) -> Result<Planned<'a>, String> {
    let entry = entry(registry, key)?;
    if let Some(why) = refusal(entry) {
        return Err(why);
    }
    entry.spec.check(value).map_err(|e| format!("{key}：{e}"))?;
    Ok(Planned {
        entry,
        before: registry.current(key, settings).unwrap_or(Value::Null),
        after: value.clone(),
    })
}

/// 记历史、存好、写摘要。先试存（[`Store::preview`]）：按设置的类型往返以后和现在一样的算没改，不存不记；全都没变就什么都
/// 不做（没有 `change_id`）。要改的**先记变更历史**（记不上就一项都不改：改了却撤销不了不行），再交给 `store` 存（带改之前的
/// 值再比一次）；存不成就把刚记的那一次从历史里拿掉。
#[allow(clippy::too_many_arguments)]
fn commit(
    registry: &Registry,
    store: &dyn Store,
    history: &History,
    caller: &Caller,
    settings: &Value,
    planned: Vec<Planned<'_>>,
    reason: &str,
    reverts: Option<String>,
) -> Result<Outcome, String> {
    let mut patch = Value::Object(Map::new());
    for p in &planned {
        let Kept::Settings { path } = &p.entry.store else {
            return Err(not_yet(p.entry.key()));
        };
        set_path(&mut patch, path, p.after.clone());
    }
    let preview = store
        .preview(&patch)
        .map_err(|e| format!("一项都没改：{e}"))?;
    let mut moving = Vec::new();
    let mut unchanged = Vec::new();
    for mut p in planned {
        if let Some(after) = registry.current(p.entry.key(), &preview) {
            p.after = after;
        }
        if p.after == p.before {
            unchanged.push(p.entry.key().to_string());
        } else {
            moving.push(p);
        }
    }
    if moving.is_empty() {
        return Ok(Outcome {
            change_id: None,
            changed: Vec::new(),
            summary: "没有改动：都已经是这个值了".into(),
            unchanged,
            reverts,
            paths: Vec::new(),
        });
    }
    let mut patch = Value::Object(Map::new());
    let mut paths = Vec::new();
    let mut expect = Vec::new();
    for p in &moving {
        let Kept::Settings { path } = &p.entry.store else {
            return Err(not_yet(p.entry.key()));
        };
        set_path(&mut patch, path, p.after.clone());
        let before = path
            .split('.')
            .try_fold(settings, |node, part| node.get(part))
            .cloned()
            .unwrap_or(Value::Null);
        expect.push((path.clone(), before));
        paths.push(path.clone());
    }
    let changed: Vec<Item> = moving
        .iter()
        .map(|p| Item {
            key: p.entry.key().to_string(),
            label: p.entry.spec.label.clone(),
            before: redact(&p.entry.spec, p.before.clone()),
            after: redact(&p.entry.spec, p.after.clone()),
        })
        .collect();
    let lines = changed
        .iter()
        .map(|item| {
            Change::new(
                caller.clone(),
                item.key.clone(),
                Some(item.before.clone()),
                Some(item.after.clone()),
                false,
                reason,
            )
        })
        .collect();
    let change_id = history
        .record(lines)
        .map_err(|e| format!("变更历史记不上，一项都没改（改了却撤销不了）：{e}"))?;
    if let Err(e) = store.apply(&patch, &expect) {
        if let Err(undo) = history.remove(&change_id) {
            crate::log::log(&format!(
                "config: {change_id} 没存成，从变更历史里拿掉也失败了：{undo}"
            ));
        }
        return Err(format!("一项都没改：{e}"));
    }
    Ok(Outcome {
        change_id: Some(change_id),
        summary: summary(&changed),
        changed,
        unchanged,
        reverts,
        paths,
    })
}

/// 点分路径（camelCase）→ 嵌套对象里的一个值。
fn set_path(patch: &mut Value, path: &str, value: Value) {
    let parts: Vec<&str> = path.split('.').collect();
    let mut node = patch;
    for part in &parts[..parts.len() - 1] {
        if !node.get(*part).is_some_and(Value::is_object) {
            node[*part] = Value::Object(Map::new());
        }
        node = node.get_mut(*part).expect("刚放进去");
    }
    node[parts[parts.len() - 1]] = value;
}

// ---------- config.revert ----------

/// `config.revert`：按某次修改恢复到改之前，或者按键恢复默认。撤销本身也记一条历史（`reverts` 是撤销的那一次），所以还能再
/// 撤销回来。`reason` 不写就写“撤销 <change_id>”“恢复默认”。
pub fn revert(
    registry: &Registry,
    store: &dyn Store,
    history: &History,
    caller: &Caller,
    target: &RevertTarget,
    reason: Option<&str>,
) -> Result<Outcome, String> {
    let _one = lock();
    let settings = store.settings();
    match target {
        RevertTarget::Change(id) => {
            let lines = history.find(id);
            if lines.is_empty() {
                return Err(format!(
                    "变更历史里找不到 {id}（可能太早、已经轮转掉了）：用 config.diff 看现在改过哪些"
                ));
            }
            // 玩家自己做的那一次（回执上点的「撤销」……）别人不能推翻
            if *caller != Caller::Player && lines.iter().any(|l| l.caller == Caller::Player) {
                return Err(format!(
                    "{id} 是玩家自己做的，不能替玩家推翻：真要改回去先问玩家，或者用 settings.update（会先问玩家）"
                ));
            }
            let mut planned = Vec::new();
            let mut errors = Vec::new();
            for line in &lines {
                match plan_back(registry, &settings, line) {
                    Ok(p) => planned.push(p),
                    Err(e) => errors.push(e),
                }
            }
            if !errors.is_empty() {
                return Err(format!("没有撤销：{}", errors.join("；")));
            }
            let reason = reason
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map_or_else(|| format!("撤销 {id}"), str::to_string);
            commit(
                registry,
                store,
                history,
                caller,
                &settings,
                planned,
                &check_reason(&reason)?,
                Some(id.clone()),
            )
        }
        RevertTarget::Keys(keys) => {
            if keys.is_empty() {
                return Err("keys 是空的：写要恢复默认的键，或者给 change_id".into());
            }
            if keys.len() > SET_MAX {
                return Err(format!(
                    "一次最多恢复 {SET_MAX} 项（这次 {} 项）",
                    keys.len()
                ));
            }
            let mut planned = Vec::new();
            let mut errors = Vec::new();
            for (i, key) in keys.iter().enumerate() {
                if keys[..i].contains(key) {
                    continue;
                }
                let default = registry.get(key).and_then(|e| e.spec.default.clone());
                let result = match default {
                    Some(default) => plan_one(registry, &settings, key, &default),
                    None => entry(registry, key).and_then(|e| {
                        Err(refusal(e).unwrap_or_else(|| format!("{key} 没有默认值")))
                    }),
                };
                match result {
                    Ok(p) => planned.push(p),
                    Err(e) => errors.push(e),
                }
            }
            if !errors.is_empty() {
                return Err(format!("一项都没恢复：{}", errors.join("；")));
            }
            let reason = reason
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .unwrap_or("恢复默认");
            commit(
                registry,
                store,
                history,
                caller,
                &settings,
                planned,
                &check_reason(reason)?,
                None,
            )
        }
    }
}

/// 历史里的一行 → 恢复到改之前。那一项之后又被改过（现在的值不是那次改成的）就不撤，说为什么。
fn plan_back<'a>(
    registry: &'a Registry,
    settings: &Value,
    line: &Change,
) -> Result<Planned<'a>, String> {
    let key = &line.key;
    let entry = entry(registry, key)?;
    if line.secret || entry.spec.is_secret() {
        return Err(format!(
            "{key} 是 Key 这类秘密（secret），不能经这里撤销：只能由玩家自己填"
        ));
    }
    if let Some(why) = refusal(entry) {
        return Err(why);
    }
    let default = || entry.spec.default.clone().unwrap_or(Value::Null);
    let now = registry.current(key, settings).unwrap_or(Value::Null);
    let then = line.after.clone().unwrap_or_else(default);
    if now != then {
        return Err(format!(
            "{key} 那次改成 {} 以后又改过（现在是 {}），不撤，免得盖掉后来的改动",
            shown(entry, &then),
            shown(entry, &now)
        ));
    }
    let back = line.before.clone().unwrap_or_else(default);
    entry.spec.check(&back).map_err(|e| format!("{key}：{e}"))?;
    Ok(Planned {
        entry,
        before: now,
        after: back,
    })
}

// ---------- 回执 ----------

/// 变更历史里的一次修改，照回执的样子（撤销以后原地更新那张回执用）。
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    pub caller: Caller,
    pub items: Vec<Item>,
    pub summary: String,
    pub reason: String,
}

/// 从变更历史里找回某一次修改（找不到、或者轮转掉了是 None）。`secret` 那几行只说“已修改”，不出值。
pub fn recorded(registry: &Registry, history: &History, change_id: &str) -> Option<Recorded> {
    let lines = history.find(change_id);
    let first = lines.first()?;
    let items: Vec<Item> = lines
        .iter()
        .map(|line| {
            let entry = registry.get(&line.key);
            let label = entry.map_or_else(|| line.key.clone(), |e| e.spec.label.clone());
            let (before, after) = if line.secret {
                (Value::from(SECRET_MASK), Value::from(SECRET_MASK))
            } else {
                let default = || {
                    entry
                        .and_then(|e| e.spec.default.clone())
                        .unwrap_or(Value::Null)
                };
                (
                    line.before.clone().unwrap_or_else(default),
                    line.after.clone().unwrap_or_else(default),
                )
            };
            Item {
                key: line.key.clone(),
                label,
                before,
                after,
            }
        })
        .collect();
    Some(Recorded {
        caller: first.caller.clone(),
        summary: summary(&items),
        reason: first.reason.clone(),
        items,
    })
}

// ---------- 摘要 ----------

/// 回执的一句话：“把低紧急度提醒合并等待 300 → 800 毫秒”，几项用“；”连起来。
/// 名字以字母、数字开头的（“DeepSeek 内容审核”）和“把”之间空一格。选项写名字（“上扬”），不写 id（`rise`）。
pub fn summary(items: &[Item]) -> String {
    items
        .iter()
        .map(|item| {
            let unit = unit_of(&item.key);
            let gap = if item.label.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                " "
            } else {
                ""
            };
            format!(
                "把{gap}{} {} → {}{unit}",
                item.label,
                option_text(&item.key, &item.before),
                option_text(&item.key, &item.after)
            )
        })
        .collect::<Vec<_>>()
        .join("；")
}

fn shown(entry: &Entry, value: &Value) -> String {
    format!(
        "{}{}",
        option_text(entry.key(), &redact(&entry.spec, value.clone())),
        unit_of(entry.key())
    )
}

/// 有可选值的项写可选值的名字（地基说明表里的，[`super::foundation::Field::values`]；名字后面带说明的只取括号、冒号前的
/// 那几个字：“自动（新装的缺省）：……”写“自动”），没有的照 [`value_text`]。
fn option_text(key: &str, value: &Value) -> String {
    let named = value.as_str().and_then(|v| {
        super::foundation::FIELDS
            .iter()
            .find(|f| super::registry::settings_key(f.path) == key)
            .and_then(|f| f.values.iter().find(|(id, _)| *id == v))
            .map(|(_, name)| {
                let short = name.split(['（', '：']).next().unwrap_or_default().trim();
                if short.is_empty() {
                    name.trim()
                } else {
                    short
                }
            })
            .filter(|name| !name.is_empty())
    });
    match named {
        Some(name) => format!("「{name}」"),
        None => value_text(value),
    }
}

/// 给人看的值：开 / 关、数照写（小数最多 6 位、去掉尾巴上的 0：`f32` 存的 0.6 不写成 0.6000000238）、文字加「」。
pub fn value_text(value: &Value) -> String {
    match value {
        Value::Bool(true) => "开".into(),
        Value::Bool(false) => "关".into(),
        Value::Null => "空".into(),
        Value::String(s) if s.is_empty() => "空".into(),
        Value::String(s) => format!("「{s}」"),
        Value::Number(n) if n.is_f64() => {
            let text = format!("{:.6}", n.as_f64().unwrap_or_default());
            let text = text.trim_end_matches('0').trim_end_matches('.');
            if text == "-0" {
                "0".into()
            } else {
                text.to_string()
            }
        }
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// 键名里看得出单位的（`_ms` 毫秒、`_seconds` / `_secs` 秒）：数后面带上。
fn unit_of(key: &str) -> &'static str {
    if key.ends_with("_ms") {
        " 毫秒"
    } else if key.ends_with("_seconds") || key.ends_with("_secs") {
        " 秒"
    } else {
        ""
    }
}

#[cfg(test)]
#[path = "ops_tests.rs"]
mod tests;
