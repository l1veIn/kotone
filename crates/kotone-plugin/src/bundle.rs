//! 检查一个插件文件夹（`kotone-cli plugin validate` 的静态检查，ADR 065 第 1 期）：
//!
//! - `plugin.toml`：读得进来（[`Manifest::from_toml`]）、[`Manifest::validate`] 没有错；
//! - `skills/<名字>/SKILL.md`（有就查）：开头的 frontmatter 有 `name`（和文件夹同名）和 `description`；
//! - `automations/*.luau`（有就查）：开头的 `--[[kotone … ]]` 说明是 TOML，`id`（和文件名同名）、`name` 有，
//!   `[[params]]` 和设置共用同一种字段检查（[`check_fields`]），另加自动化参数自己的规矩（id 是 `args.<id>`：不能有 `-`；不能是
//!   `secret`、不分组，每个都要有 `default`）；触发 `on` / `schedule` / `hotkey` 的写法；`on.when`（ADR 075 第 3 期）只查写法；
//!   不认识的键报 ✗；程序读的 `args.<名字>` 既不是参数、也不是触发它的事件 `data` 里的字段时提醒（!）。
//!   Kotone 读这些文件的那一份在自动化那一块（`kotone_script::bundled`），两边的规矩由外壳的测试对拍。
//! - `messages/*.json`（有就查）：每个是“键 → 字”的 JSON 对象；写了 `[i18n] default` 就要有那个语言的文件。
//!
//! 也可以直接给一份 `kotone://manifest` 的 JSON 文件（`.json`），那就只查清单。
//! 不连插件的服务器、不跑代码：工具真有没有、页面读不读得到，第 2 期起由宿主和 SDK 管。
//!
//! 三级照 `plugin check`：✓ 没问题、! 提醒（Kotone 照样能用）、✗ 要先改。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::{FieldSpec, Manifest, ReadError};
use crate::validate::{check_fields, Problem, Rules, Severity};
use crate::MANIFEST_FILE;

/// 一行的结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    /// ✓
    Ok,
    /// !：Kotone 照样能用。
    Warn,
    /// ✗：要先改。
    Fail,
}

impl Level {
    pub fn mark(self) -> &'static str {
        match self {
            Level::Ok => "✓",
            Level::Warn => "!",
            Level::Fail => "✗",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    pub level: Level,
    pub text: String,
}

/// 一节（清单、技能、自动化、文字）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Section {
    pub title: String,
    pub lines: Vec<Line>,
}

impl Section {
    fn new(title: &str) -> Self {
        Self {
            title: title.to_string(),
            lines: Vec::new(),
        }
    }

    fn push(&mut self, level: Level, text: impl Into<String>) {
        self.lines.push(Line {
            level,
            text: text.into(),
        });
    }

    fn ok(&mut self, text: impl Into<String>) {
        self.push(Level::Ok, text);
    }

    fn fail(&mut self, text: impl Into<String>) {
        self.push(Level::Fail, text);
    }

    fn problem(&mut self, problem: &Problem) {
        let level = match problem.severity {
            Severity::Error => Level::Fail,
            Severity::Warning => Level::Warn,
        };
        let text = if problem.at.is_empty() {
            problem.text.clone()
        } else {
            format!("{}：{}", problem.at, problem.text)
        };
        self.push(level, text);
    }
}

/// 一次检查的结果。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// 插件 id（清单读不进来时是空字符串）。
    pub plugin: String,
    /// 查的是哪个文件夹 / 文件。
    pub target: String,
    pub sections: Vec<Section>,
    /// 读进来的清单。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<Manifest>,
}

impl Report {
    /// 某一级有几行。
    pub fn count(&self, level: Level) -> usize {
        self.sections
            .iter()
            .flat_map(|s| &s.lines)
            .filter(|l| l.level == level)
            .count()
    }

    /// 退出码：有 ✗ 是 1；`strict` 时有 ! 也是 1；否则 0。
    pub fn exit_code(&self, strict: bool) -> i32 {
        let bad = self.count(Level::Fail) > 0 || (strict && self.count(Level::Warn) > 0);
        i32::from(bad)
    }
}

/// 给的是什么。
enum Input {
    /// 插件文件夹（里面有 `plugin.toml`）。
    Folder { dir: PathBuf, manifest: PathBuf },
    /// 一份 JSON 清单（`kotone://manifest` 的内容）。
    Json(PathBuf),
}

fn input(path: &Path) -> Result<Input, String> {
    if path.is_dir() {
        let manifest = path.join(MANIFEST_FILE);
        if !manifest.is_file() {
            return Err(format!("{} 里没有 {MANIFEST_FILE}", path.display()));
        }
        return Ok(Input::Folder {
            dir: path.to_path_buf(),
            manifest,
        });
    }
    if !path.is_file() {
        return Err(format!("找不到 {}", path.display()));
    }
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "json" => Ok(Input::Json(path.to_path_buf())),
        "toml" => Ok(Input::Folder {
            dir: path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from(".")),
            manifest: path.to_path_buf(),
        }),
        _ => Err(format!(
            "{} 不是插件文件夹、plugin.toml 或 JSON 清单",
            path.display()
        )),
    }
}

fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("读不了 {}：{e}", path.display()))
}

/// 检查一个插件文件夹、`plugin.toml` 或 JSON 清单。`Err` = 给的路径不对、读不了（命令行退出码 2）。
pub fn validate_path(path: &Path, rules: &Rules) -> Result<Report, String> {
    let input = input(path)?;
    let (manifest_path, dir, json) = match &input {
        Input::Folder { dir, manifest } => (manifest.clone(), Some(dir.clone()), false),
        Input::Json(file) => (file.clone(), None, true),
    };
    let text = read_text(&manifest_path)?;
    let file_name = manifest_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let mut section = Section::new("清单");
    let read = if json {
        Manifest::from_json(&text)
    } else {
        Manifest::from_toml(&text)
    };
    let manifest = match read {
        Ok(manifest) => Some(manifest),
        Err(e) => {
            section.fail(match &e {
                ReadError::Format(_) => format!("{file_name}：{e}"),
                _ => e.to_string(),
            });
            None
        }
    };
    if let Some(manifest) = &manifest {
        section.ok(format!(
            "{file_name} 读得懂：{} {}（清单 {}，桥 {}）",
            manifest.id, manifest.version, manifest.manifest_version, manifest.bridge_api
        ));
        let problems = manifest.validate(rules);
        for problem in &problems {
            section.problem(problem);
        }
        if !problems.iter().any(Problem::is_error) {
            section.ok(format!("命名、引用和取值都没问题（{}）", summary(manifest)));
        }
    }
    let mut sections = vec![section];
    if let Some(dir) = &dir {
        sections.extend(skills(dir));
        sections.extend(automations(dir, manifest.as_ref()));
        sections.extend(messages(dir, manifest.as_ref()));
    }
    Ok(Report {
        plugin: manifest.as_ref().map(|m| m.id.clone()).unwrap_or_default(),
        target: path.display().to_string(),
        sections,
        manifest,
    })
}

fn summary(manifest: &Manifest) -> String {
    let names = [
        ("tools", "工具"),
        ("events", "事件"),
        ("methods", "方法"),
        ("resources", "资源"),
        ("pages", "整页"),
        ("cards", "卡片"),
        ("settings", "设置"),
        ("watches", "观察项"),
    ];
    let counts = manifest.counts();
    let mut parts: Vec<String> = names
        .iter()
        .filter_map(|(key, name)| {
            let n = counts.get(key).copied().unwrap_or(0);
            (n > 0).then(|| format!("{n} 个{name}"))
        })
        .collect();
    if manifest.state.is_some() {
        parts.push("有状态".into());
    }
    if parts.is_empty() {
        "清单里只有基本信息".into()
    } else {
        parts.join("、")
    }
}

/// 文件夹里的子文件夹 / 文件（按名字排好）。没有这个文件夹是 None。
fn entries(dir: &Path) -> Option<Vec<PathBuf>> {
    let read = std::fs::read_dir(dir).ok()?;
    let mut out: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    out.sort();
    Some(out)
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

// ---------------------------------------------------------------- 技能

/// 技能名的写法（照 Agent Skills：小写字母、数字、连字符，不超过 64 个字）。
pub fn valid_skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

/// 技能说明最多几个字（照 Agent Skills）。
pub const MAX_SKILL_DESCRIPTION: usize = 1024;

/// `SKILL.md` 开头的 frontmatter（只取 `name`、`description`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillHeader {
    pub name: String,
    pub description: String,
}

/// 读 `SKILL.md` 开头的 frontmatter（`---` 包着的几行 `键: 值`）。只认 YAML 里写技能常用的几种写法：
/// 一行的值（可以带引号）、缩进续行的值、`>` / `|` 块（含 `>-`、`|-` 这些变体）。块里一行都读不到就当没写。
pub fn parse_skill(text: &str) -> Result<SkillHeader, String> {
    let text = text.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    let rest = text
        .strip_prefix("---\n")
        .ok_or("开头要是 --- 包着的 frontmatter（name、description）")?;
    let end = rest.find("\n---").ok_or("frontmatter 没有用 --- 收尾")?;
    let lines: Vec<&str> = rest[..end].lines().collect();
    let indented = |line: &str| line.starts_with([' ', '\t']);
    let mut name = String::new();
    let mut description = String::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if indented(line) {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        // 后面缩进的行（块的内容或续行）
        let mut block: Vec<&str> = Vec::new();
        while i < lines.len() && (indented(lines[i]) || lines[i].trim().is_empty()) {
            block.push(lines[i].trim());
            i += 1;
        }
        while block.last().is_some_and(|l| l.is_empty()) {
            block.pop();
        }
        let block_indicator = |c: char| value.starts_with(c) && value.chars().count() <= 2;
        let full = if block_indicator('|') {
            block.join("\n")
        } else if block_indicator('>') {
            fold(&block)
        } else {
            let first = value.trim_matches('"').trim_matches('\'');
            let mut parts = vec![first];
            parts.extend(block.iter().copied());
            fold(&parts)
                .trim_matches('"')
                .trim_matches('\'')
                .to_string()
        };
        match key.trim() {
            "name" => name = full.trim().to_string(),
            "description" => description = full.trim().to_string(),
            _ => {}
        }
    }
    Ok(SkillHeader { name, description })
}

/// YAML 的折行：相邻的行用空格接上，空行变成换行。
fn fold(parts: &[&str]) -> String {
    let mut out = String::new();
    for part in parts {
        if part.is_empty() {
            out.push('\n');
        } else {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push(' ');
            }
            out.push_str(part);
        }
    }
    out
}

fn skills(dir: &Path) -> Option<Section> {
    let list = entries(&dir.join("skills"))?;
    let mut section = Section::new("技能");
    for path in list {
        let folder = name_of(&path);
        if !path.is_dir() {
            section.push(
                Level::Warn,
                format!("skills/{folder}：技能要放在 skills/<名字>/SKILL.md，这个文件不会被读"),
            );
            continue;
        }
        let file = path.join("SKILL.md");
        let at = format!("skills/{folder}/SKILL.md");
        let text = match read_text(&file) {
            Ok(text) => text,
            Err(_) => {
                section.fail(format!("{at}：没有这个文件"));
                continue;
            }
        };
        match parse_skill(&text) {
            Err(e) => section.fail(format!("{at}：{e}")),
            Ok(header) => {
                let mut bad = Vec::new();
                if !valid_skill_name(&folder) {
                    bad.push("文件夹名只能用小写字母、数字和连字符".to_string());
                }
                if header.name != folder {
                    bad.push(format!("name 要和文件夹同名（写的是 “{}”）", header.name));
                }
                if header.description.trim().is_empty() {
                    bad.push("要写 description：什么时候该读这个技能".into());
                } else if header.description.chars().count() > MAX_SKILL_DESCRIPTION {
                    bad.push(format!("description 最多 {MAX_SKILL_DESCRIPTION} 个字"));
                }
                if bad.is_empty() {
                    section.ok(format!("{at}：{}", header.name));
                } else {
                    for problem in bad {
                        section.fail(format!("{at}：{problem}"));
                    }
                }
            }
        }
    }
    if section.lines.is_empty() {
        section.ok("skills/ 是空的");
    }
    Some(section)
}

// ---------------------------------------------------------------- 自带的自动化

/// 自带自动化文件开头的说明（`--[[kotone` 到 `]]` 之间的 TOML，ADR 067）。这里只读基本的几样，触发（`on`、`schedule`、
/// `hotkey`）原样留着，由自动化那一块（ADR 067 / 075）解释。
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AutomationHeader {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub update: Option<AutomationUpdate>,
    #[serde(default)]
    pub default_enabled: bool,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default, deserialize_with = "automation_params")]
    pub params: Vec<FieldSpec>,
    /// 其余的键（`on`、`schedule`、`hotkey`……）。
    #[serde(flatten)]
    pub rest: BTreeMap<String, Value>,
}

/// 给明确来自这些旧插件版本的副本展示原版改动。与宿主 kotone_script::bundled 对应。
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationUpdate {
    pub from: Vec<String>,
    pub note: String,
}

/// `from_choice` 只属于自动化升级，不能让普通设置字段也接受这个键。校验后只保留
/// 现在的参数，实际迁移由 kotone_script::bundled 读取原文执行。
fn automation_params<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<FieldSpec>, D::Error> {
    use serde::de::Error as _;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct LegacyChoice {
        field: String,
        equals: String,
    }

    let mut params = Vec::new();
    let mut migrations = Vec::new();
    for mut table in Vec::<toml::Table>::deserialize(d)? {
        if let Some(value) = table.remove("from_choice") {
            let old: LegacyChoice = value.try_into().map_err(D::Error::custom)?;
            migrations.push((params.len(), old));
        }
        let field: FieldSpec = toml::Value::Table(table)
            .try_into()
            .map_err(D::Error::custom)?;
        params.push(field);
    }
    for (index, old) in migrations {
        let param = &params[index];
        if param.kind != crate::manifest::FieldKind::Boolean
            || !crate::naming::valid_key(&old.field)
            || old.field.contains('-')
            || params.iter().any(|p| p.id == old.field)
            || old.equals.trim().is_empty()
            || old.equals.chars().count() > 40
        {
            return Err(D::Error::custom(format!(
                "参数 {}：from_choice 只用于把已移除的枚举选项转换成开关",
                param.id
            )));
        }
    }
    Ok(params)
}

/// 说明开头那一行。
pub const AUTOMATION_HEADER_OPEN: &str = "--[[kotone";

/// 自动化说明里认识的触发键（其余的键报 ✗：和清单一样，写错的键不悄悄忽略）。
pub const AUTOMATION_TRIGGER_KEYS: [&str; 3] = ["on", "schedule", "hotkey"];

/// `on` 里属于事件触发专用的键（不能和 `on.when` 混写）。
const AUTOMATION_EVENT_ONLY_KEYS: [&str; 5] = ["event", "game", "match", "for", "mode"];

/// `on` 里属于 ADR 075 状态边沿触发（`on.when`）专用的键（用于判定是否是 `on.when`，不能和事件专用键混写）。
const AUTOMATION_WHEN_ONLY_KEYS: [&str; 4] = ["state", "when", "for_secs", "reset_when"];

/// `on` 里认识的键（事件触发，照 Kotone 自动化的 `on`）。
pub const AUTOMATION_ON_KEYS: [&str; 7] = [
    "event",
    "game",
    "match",
    "for",
    "mode",
    "once_per_match",
    "cooldown_seconds",
];

/// `on` 里属于 ADR 075 状态边沿触发（`on.when`，第 3 期起能用）允许的键：`state`、`when` 必写，`for_secs`、`reset_when`、
/// `once_per_match`、`cooldown_seconds` 可选，不和事件触发专用的键混着写。这里只查写法（条件是不是合法的只读表达式由 Kotone 装上时用求值器查）。
pub const AUTOMATION_WHEN_KEYS: [&str; 6] = [
    "state",
    "when",
    "for_secs",
    "reset_when",
    "once_per_match",
    "cooldown_seconds",
];

/// 自动化的触发写法有什么不对（`on`、`schedule`、`hotkey`），一条一句。
fn trigger_problems(rest: &BTreeMap<String, Value>) -> Vec<String> {
    let mut out = Vec::new();
    for key in rest.keys() {
        if !AUTOMATION_TRIGGER_KEYS.contains(&key.as_str()) {
            out.push(format!("不认识的键 {key}"));
        }
    }
    if let Some(on) = rest.get("on") {
        match on.as_object() {
            None => out.push("on 要是一张表，例如 on = { event = [\"farm.ripe\"] }".into()),
            Some(on) => {
                let has_when = on
                    .keys()
                    .any(|k| AUTOMATION_WHEN_ONLY_KEYS.contains(&k.as_str()));
                if has_when {
                    out.extend(when_problems(on));
                }
                for key in on.keys() {
                    if !AUTOMATION_ON_KEYS.contains(&key.as_str())
                        && !AUTOMATION_WHEN_KEYS.contains(&key.as_str())
                    {
                        out.push(format!("on 里不认识的键 {key}"));
                    }
                }
                let events = match on.get("event") {
                    Some(Value::String(e)) => vec![e.as_str()],
                    Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
                    _ => Vec::new(),
                };
                if events.iter().all(|e| e.trim().is_empty()) && !has_when {
                    out.push("on.event 至少要写一种事件".into());
                }
                if let Some(mode) = on.get("mode") {
                    if !matches!(mode.as_str(), Some("single" | "restart" | "queued")) {
                        out.push("on.mode 只能是 single、restart、queued".into());
                    }
                }
            }
        }
    }
    if let Some(schedule) = rest.get("schedule") {
        if schedule.as_str().is_none_or(|s| s.trim().is_empty()) {
            out.push("schedule 要是一段 cron，例如 \"0 8 * * *\" 或 \"@daily\"".into());
        }
    }
    if let Some(hotkey) = rest.get("hotkey") {
        // `default_key`（ADR 070 第 2 期）：新装时绑的键，只有 Kotone 自己带的插件写了才绑；键名对不对由自动化那一块再查
        let ok = hotkey.as_object().is_some_and(|h| {
            h.keys().all(|k| k == "press" || k == "default_key")
                && h.get("press")
                    .is_none_or(|p| matches!(p.as_str(), Some("tap" | "hold")))
                && h.get("default_key").is_none_or(|k| {
                    k.as_str()
                        .is_some_and(|k| !k.trim().is_empty() && k.chars().count() <= 32)
                })
        });
        if !ok {
            out.push(
                "hotkey 要写成 { press = \"tap\" } 或 { press = \"hold\" }（Kotone 自带的插件还能写 default_key = \"键\"）"
                    .into(),
            );
        }
    }
    out
}

/// 状态条件触发（`on.when`，ADR 075 第 3 期）的写法。
fn when_problems(on: &serde_json::Map<String, Value>) -> Vec<String> {
    let mut out = Vec::new();
    if on
        .keys()
        .any(|k| AUTOMATION_EVENT_ONLY_KEYS.contains(&k.as_str()))
    {
        out.push(
            "on.when（按状态条件触发）只写 state、when、for_secs、reset_when、once_per_match、cooldown_seconds，不和 event、game、match、for、mode 混着写"
                .into(),
        );
    }
    let namespace = on.get("state").and_then(Value::as_str).map(str::trim);
    // 命名空间就是 `kotone` 或插件 id：和插件 id 同一套写法（[`crate::naming::valid_id`]，Kotone 那边的
    // `kotone_core::state::valid_namespace` 也是这一套），两边对拍的测试在外壳（automation/bundled/tests.rs）
    let namespace_ok = namespace.is_some_and(crate::naming::valid_id);
    if !namespace_ok {
        out.push(format!(
            "on.state 要写状态表里的命名空间：kotone 或插件 id（小写字母、数字和连字符 -，1 到 {} 个字，不以 - 开头或结尾）",
            crate::naming::MAX_ID_LEN
        ));
    }
    for key in ["when", "reset_when"] {
        match on.get(key) {
            None if key == "reset_when" => {}
            Some(Value::String(c)) if !c.trim().is_empty() && c.len() <= 500 => {}
            _ => out.push(format!(
                "on.{key} 要写一条条件（Luau 表达式，例如 \"me.gold >= 3000\"，最多 500 字节）"
            )),
        }
    }
    if let Some(secs) = on.get("for_secs") {
        if !secs.as_u64().is_some_and(|s| s <= 3600) {
            out.push("on.for_secs 要写 0 到 3600 的整数（条件要连续成立几秒）".into());
        }
    }
    if let Some(once) = on.get("once_per_match") {
        if !once.is_boolean() {
            out.push("on.once_per_match 要写 true 或 false".into());
        }
    }
    if let Some(cd) = on.get("cooldown_seconds") {
        if !cd.as_u64().is_some_and(|s| s <= 86400) {
            out.push(
                "on.cooldown_seconds 要写 0 到 86400 的整数（两次触发之间至少间隔几秒）".into(),
            );
        }
    }
    out
}

/// 自动化参数在字段检查（[`check_fields`]）之外的规矩：程序里是 `args.<id>`（不能有 `-`），不能是 `secret`（参数存在自动化库里，
/// 不进凭据库）。
fn param_problems(params: &[FieldSpec]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, field) in params.iter().enumerate() {
        if field.id.contains('-') {
            out.push(format!(
                "params[{i}].id：程序里是 args.<id>，只能用小写字母、数字、下划线（{} 里有 -）",
                field.id
            ));
        }
        if field.kind == crate::manifest::FieldKind::Secret {
            out.push(format!(
                "params[{i}]：自动化的参数不能是 secret（参数存在自动化库里，不进凭据库）"
            ));
        } else if field.default.is_none() {
            out.push(format!(
                "params[{i}]：要写 default（玩家没调过时用它，插件升级重置时也回到它）"
            ));
        }
    }
    out
}

/// `--[[kotone … ]]` 说明后面的程序（读不出来的是空的）。
fn body_of(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let mut lines = text.lines();
    for line in lines.by_ref() {
        if line.trim() == "]]" {
            break;
        }
    }
    lines.collect::<Vec<_>>().join("\n")
}

/// 程序里读的 `args.<名字>`（粗看：不管注释和字符串）。
fn args_read(body: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = body;
    while let Some(at) = rest.find("args.") {
        let before = rest[..at].chars().next_back();
        let after = &rest[at + 5..];
        let name: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            && !name.is_empty()
            && !out.contains(&name)
        {
            out.push(name);
        }
        rest = after;
    }
    out
}

/// `elapsedSeconds` → `elapsed_seconds`（Kotone 把事件字段放进 `args` 时的写法）。
fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// 程序读了既不是参数、也不是触发它的事件 `data` 字段的 `args.<名字>`（提醒）。只在触发的事件都是这个插件自己登记的（清单里有
/// Schema）时查；别的事件 Kotone 这里不知道有哪些字段，不查。
fn unknown_args(header: &AutomationHeader, body: &str, manifest: Option<&Manifest>) -> Vec<String> {
    let Some(manifest) = manifest else {
        return Vec::new();
    };
    let events: Vec<&str> = match header.rest.get("on").and_then(|on| on.get("event")) {
        Some(Value::String(e)) => vec![e.as_str()],
        Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let mut fields: Vec<String> = Vec::new();
    for name in &events {
        let Some(event) = manifest.events.iter().find(|e| e.name == *name) else {
            return Vec::new();
        };
        if let Some(properties) = event.schema.get("properties").and_then(Value::as_object) {
            fields.extend(properties.keys().map(|k| snake(k)));
        }
    }
    args_read(body)
        .into_iter()
        .filter(|name| !header.params.iter().any(|p| p.id == *name) && !fields.contains(name))
        .collect()
}

/// 读 `.luau` 开头的说明。
pub fn parse_automation(text: &str) -> Result<AutomationHeader, String> {
    let text = text.trim_start_matches('\u{FEFF}').replace("\r\n", "\n");
    let rest = text
        .trim_start()
        .strip_prefix(AUTOMATION_HEADER_OPEN)
        .ok_or("开头要是 --[[kotone … ]] 说明")?;
    let rest = rest.strip_prefix('\n').ok_or("--[[kotone 要单独占一行")?;
    let mut header = String::new();
    let mut closed = false;
    for line in rest.lines() {
        if line.trim() == "]]" {
            closed = true;
            break;
        }
        header.push_str(line);
        header.push('\n');
    }
    if !closed {
        return Err("说明没有用单独一行的 ]] 收尾".into());
    }
    let parsed: AutomationHeader =
        toml::from_str(&header).map_err(|e| format!("说明不是合法的 TOML：{e}"))?;
    if let Some(update) = &parsed.update {
        if update.from.is_empty() || update.from.iter().any(|v| v.is_empty() || v.trim() != v) {
            return Err("update.from 要列出适用的旧插件版本".into());
        }
        if update.note.trim().is_empty() || update.note.chars().count() > 200 {
            return Err("update.note 要写改动说明，最多 200 个字".into());
        }
    }
    Ok(parsed)
}

fn automations(dir: &Path, manifest: Option<&Manifest>) -> Option<Section> {
    // 共享资源（ADR 065 类 3）：自带自动化用热键触发，清单里要声明热键，没声明的拿不到
    let hotkey_declared = manifest.is_none_or(|m| {
        m.resources
            .iter()
            .any(|r| r.kind == crate::manifest::ResourceKind::Hotkey)
    });
    let list = entries(&dir.join("automations"))?;
    let mut section = Section::new("自动化");
    for path in list {
        let file = name_of(&path);
        let at = format!("automations/{file}");
        if path.extension().is_none_or(|e| e != "luau") || !path.is_file() {
            section.push(Level::Warn, format!("{at}：不是 .luau 文件，不会被读"));
            continue;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = match read_text(&path) {
            Ok(text) => text,
            Err(e) => {
                section.fail(e);
                continue;
            }
        };
        let header = match parse_automation(&text) {
            Ok(header) => header,
            Err(e) => {
                section.fail(format!("{at}：{e}"));
                continue;
            }
        };
        let before = section.lines.len();
        if !crate::naming::valid_key(&header.id) {
            section.fail(format!(
                "{at}：id “{}” 只能用小写字母开头的小写字母、数字、- 和 _",
                header.id
            ));
        }
        if header.id != stem {
            section.fail(format!("{at}：id 要和文件名同名（写的是 “{}”）", header.id));
        }
        if header.name.trim().is_empty() {
            section.fail(format!("{at}：要有 name"));
        }
        if header.description.trim().is_empty() {
            section.push(
                Level::Warn,
                format!("{at}：写一句 description，装插件时和「自动化」页给玩家看"),
            );
        }
        for problem in trigger_problems(&header.rest)
            .into_iter()
            .chain(param_problems(&header.params))
        {
            section.fail(format!("{at}：{problem}"));
        }
        // 事件触发时，事件 data 的字段也在 args 里（camelCase 写成 snake_case，和参数同名的以参数为准）
        for name in unknown_args(&header, &body_of(&text), manifest) {
            section.push(
                Level::Warn,
                format!("{at}：程序读了 args.{name}，它不是参数，也不是触发它的事件 data 里的字段"),
            );
        }
        if header.rest.contains_key("hotkey") && !hotkey_declared {
            section.fail(format!(
                "{at}：用热键触发，清单 [[resources]] 里要声明 kind = \"hotkey\"（玩家在热键页给它绑键；没声明的拿不到）"
            ));
        }
        for problem in check_fields(&header.params, &[], "params") {
            section.problem(&Problem {
                at: format!("{at} {}", problem.at),
                ..problem
            });
        }
        let bad = section.lines[before..]
            .iter()
            .any(|l| l.level == Level::Fail);
        if !bad {
            section.ok(format!("{at}：{}", header.name));
        }
    }
    if section.lines.is_empty() {
        section.ok("automations/ 是空的");
    }
    Some(section)
}

// ---------------------------------------------------------------- 文字

fn messages(dir: &Path, manifest: Option<&Manifest>) -> Option<Section> {
    let default = manifest
        .and_then(|m| m.i18n.as_ref())
        .map(|i| i.default.clone());
    let list = entries(&dir.join("messages"));
    if list.is_none() && default.is_none() {
        return None;
    }
    let mut section = Section::new("文字");
    let mut languages = Vec::new();
    for path in list.unwrap_or_default() {
        let file = name_of(&path);
        let at = format!("messages/{file}");
        if path.extension().is_none_or(|e| e != "json") || !path.is_file() {
            section.push(Level::Warn, format!("{at}：不是 .json 文件，不会被读"));
            continue;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !crate::naming::valid_language_tag(&stem) {
            section.fail(format!("{at}：文件名要是语言标签（zh-CN.json 这样）"));
            continue;
        }
        let parsed = read_text(&path).and_then(|text| {
            serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}'))
                .map_err(|e| format!("不是合法的 JSON：{e}"))
        });
        match parsed {
            Err(e) => section.fail(format!("{at}：{e}")),
            Ok(Value::Object(map)) => {
                if let Some((key, _)) = map
                    .iter()
                    .find(|(k, v)| !v.is_string() && k.as_str() != "$schema")
                {
                    section.fail(format!("{at}：键 {key} 的值要是字符串"));
                } else {
                    section.ok(format!("{at}：{} 条", map.len()));
                    languages.push(stem);
                }
            }
            Ok(_) => section.fail(format!("{at}：要是“键 → 字”的 JSON 对象")),
        }
    }
    if let Some(default) = default {
        if !languages.contains(&default) {
            section.push(
                Level::Warn,
                format!("[i18n] default 是 {default}，但没有 messages/{default}.json（清单里写的字照样能用）"),
            );
        }
    }
    Some(section)
}
