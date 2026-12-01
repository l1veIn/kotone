//! 第三方插件的清单从哪来、算哪一种（ADR 065 第 5 期“三种第三方”）：
//!
//! 1. **0.2 清单**（`manifest_version = 2`）：完整走桥（事件、状态、方法、观察项……）。来源按先后：装进来的包
//!    （`<KOTONE_HOME>/plugins/<id>/package/plugin.toml`，[`crate::host::package`]）→ 服务器的 `kotone://manifest`。
//!    清单里的 `id` 要和玩家给它起的名字（`mcp.json` 的键）一样、过得了检查、Kotone 版本够，不然按“只给工具”接、写明为什么。
//! 2. **0.1 清单**（没有 `manifest_version`，插件标准 0.1）：**工具照常能用**，事件和观察项不加载，插件页写“这个插件要升级到
//!    新标准”。0.1 清单里的游戏、风险说明照旧显示（[`Legacy`]）。
//! 3. **没有清单**的普通 MCP：只给工具（原则 5）。
//!
//! Kotone 带的**适配清单**（[`preset_for`]，例如绝区零一条龙）：别人的服务器没有清单时，Kotone 替它写的 0.2 清单，只用它的
//! 事件、观察项和说明；工具照旧是服务器自己列的（只给工具的那一种）。

use std::path::Path;

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{Manifest, ReadError, Rules, Start};

use super::tools::short_text;

/// 0.1 清单里还看得出来的东西（插件页照旧显示；事件、观察项不加载）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Legacy {
    /// 清单写的标准（0.1 清单的 `standard`，没写是 `0.1`）。
    pub standard: String,
    /// 挂在哪些游戏上。
    pub games: Vec<String>,
    /// 登记了的事件：升级以后才收得到（事件目录里照样列着、标着为什么不会发生，已存的自动化编辑时不报“没有这种事件”）。
    pub events: Vec<LegacyEvent>,
    /// 观察项有几个（不加载）。
    pub watches: usize,
    /// 风险说明。
    pub risk: Option<String>,
}

/// 0.1 清单里登记的一种事件。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LegacyEvent {
    /// 短名（`<插件 id>.` 后面那段）。
    pub name: String,
    pub label: String,
    /// 数据字段 → 说明。
    pub data: std::collections::BTreeMap<String, String>,
}

/// 读不进来的清单（插件页给作者看的小字）。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Broken {
    pub text: String,
    /// 清单格式比这一版新（`manifest_version` 是几）。
    pub newer: Option<String>,
    /// Kotone 不认识的字段（0.2 不认识的字段一律报错，读到第一个就停）。
    pub unknown: Vec<String>,
}

/// 服务器给的清单读出来是哪一种。
#[derive(Debug, Clone, PartialEq)]
pub enum Given {
    /// 没给。
    None,
    /// 0.2 的清单。
    Current(Box<Manifest>),
    /// 0.1 的清单。
    Legacy(Legacy),
    /// 给了但读不进来（格式不对、版本不认识、太大）。
    Broken(Broken),
}

impl Given {
    /// 读不进来（只有一句原因）。
    pub fn broken(text: impl Into<String>) -> Self {
        Given::Broken(Broken {
            text: text.into(),
            ..Broken::default()
        })
    }
}

/// 读服务器给的清单原文（`kotone://manifest`）或者包里的 `plugin.toml`（`toml = true`）。
pub fn read(text: &str, toml: bool) -> Given {
    let parsed = if toml {
        Manifest::from_toml(text)
    } else {
        Manifest::from_json(text)
    };
    match parsed {
        // 别人写的字（说明、风险、标签……）剥掉看不见的字符（原则 9：别人写的东西是数据）
        Ok(manifest) => Given::Current(Box::new(clean_manifest(manifest))),
        Err(ReadError::Legacy) if !toml => legacy(text),
        Err(ReadError::Legacy) => Given::broken(ReadError::Legacy.to_string()),
        Err(ReadError::Version(found)) => Given::Broken(Broken {
            text: ReadError::Version(found.clone()).to_string(),
            newer: found
                .trim_matches('"')
                .parse::<u64>()
                .ok()
                .filter(|v| *v > u64::from(crate::MANIFEST_VERSION))
                .map(|v| v.to_string()),
            unknown: Vec::new(),
        }),
        Err(other) => {
            let text = other.to_string();
            let unknown = text
                .split_once("unknown field `")
                .and_then(|(_, rest)| rest.split_once('`'))
                .map(|(field, _)| vec![short_text(field, 64)])
                .unwrap_or_default();
            Given::Broken(Broken {
                text,
                newer: None,
                unknown,
            })
        }
    }
}

/// 清单里的字符串（不含对象的键）都剥掉看不见的字符。名字、地址里本来就不该有这些字，剥掉以后对不上的照样过不了检查。
pub fn clean_manifest(manifest: Manifest) -> Manifest {
    let value = serde_json::to_value(&manifest).unwrap_or(Value::Null);
    let cleaned = super::sanitize::clean_json(&value);
    serde_json::from_value(cleaned).unwrap_or(manifest)
}

/// 0.1 的清单（JSON 对象，没有 `manifest_version`）：读出插件页还要显示的那几样。
fn legacy(text: &str) -> Given {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text.trim_start_matches('\u{FEFF}'))
    else {
        return Given::broken("清单不是一个 JSON 对象");
    };
    let strings = |key: &str| -> Vec<String> {
        match map.get(key) {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            _ => Vec::new(),
        }
    };
    let events = map
        .get("events")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|e| {
                    let name = e.get("name")?.as_str()?;
                    let label = e.get("label").and_then(Value::as_str).unwrap_or(name);
                    let data = e
                        .get("data")
                        .and_then(Value::as_object)
                        .map(|d| {
                            d.iter()
                                .map(|(k, v)| {
                                    (short_text(k, 64), short_text(v.as_str().unwrap_or(k), 200))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    Some(LegacyEvent {
                        name: short_text(name, 64),
                        label: short_text(label, 64),
                        data,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Given::Legacy(Legacy {
        standard: map
            .get("standard")
            .and_then(Value::as_str)
            .map(|s| short_text(s, 16))
            .unwrap_or_else(|| "0.1".into()),
        games: strings("games")
            .into_iter()
            .filter(|g| crate::naming::valid_game_id(g))
            .collect(),
        events,
        watches: map
            .get("watches")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
        risk: map
            .get("risk")
            .and_then(Value::as_str)
            .map(|r| short_text(r, 2000))
            .filter(|r| !r.is_empty()),
    })
}

/// 包里的清单（装进来的插件，[`crate::host::package`]）：`<插件目录>/package/plugin.toml`。
pub fn package_manifest(dir: &Path) -> Option<String> {
    std::fs::read_to_string(
        dir.join(crate::host::package::PACKAGE_DIR)
            .join(crate::MANIFEST_FILE),
    )
    .ok()
}

/// 这份 0.2 清单能不能给 `id` 这个第三方插件完整走桥：不能的回原因（插件页上说，按只给工具接）。
pub fn bridge_problem(manifest: &Manifest, id: &str, kotone_version: &str) -> Option<String> {
    if manifest.id != id {
        return Some(format!(
            "清单里的 id 是“{}”，和你给它起的名字“{id}”不一样：插件的工具、事件都以 id 开头，要把名字改成“{}”才能完整接上",
            manifest.id, manifest.id
        ));
    }
    if let Ok(false) = crate::kotone_satisfies(&manifest.kotone, kotone_version) {
        return Some(format!(
            "清单要 Kotone {}，这一版是 {kotone_version}",
            manifest.kotone
        ));
    }
    let errors: Vec<String> = manifest
        .validate(&Rules { builtin: false })
        .into_iter()
        .filter(|p| p.is_error())
        .map(|p| format!("{}：{}", p.at, p.text))
        .collect();
    (!errors.is_empty()).then(|| format!("清单有要先改的地方：{}", errors.join("；")))
}

/// 只给工具的插件，宿主替它合成的清单：按需启动，没有事件、观察项（名字就是 id）。
pub fn stub_manifest(id: &str) -> Manifest {
    serde_json::from_value(json!({
        "manifest_version": crate::MANIFEST_VERSION,
        "kotone": ">=0.2",
        "bridge_api": crate::BRIDGE_API,
        "id": id,
        "name": id,
        "version": "0.0.0",
        "activation": "on_demand",
    }))
    .expect("合成的清单字段都对")
}

/// 清单里挂的游戏（`activation = { on_game = [...] }`）。
pub fn games_of(manifest: &Manifest) -> Vec<String> {
    match manifest.start() {
        Some(Start::OnGame(games)) => games,
        _ => Vec::new(),
    }
}

// ---------- Kotone 带的适配清单 ----------

#[derive(Debug, Clone, Deserialize)]
struct PresetFile {
    #[serde(default)]
    id: Option<String>,
    #[serde(rename = "match", default)]
    matcher: Matcher,
    /// 观察项挂在哪些游戏上（这些游戏开着、或者关了不到 3 分钟才查；插件本身按需启动，工具随时能用）。
    #[serde(default)]
    games: Vec<String>,
    manifest: Value,
}

/// Kotone 带的一份适配清单（换成玩家起的名字以后）。
#[derive(Debug, Clone, PartialEq)]
pub struct Preset {
    /// 预设 id（`zzz-onedragon`）。
    pub id: String,
    pub manifest: Manifest,
    /// 观察项挂的游戏。
    pub games: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Matcher {
    #[serde(default, deserialize_with = "one_or_many")]
    url: Vec<String>,
    #[serde(default, deserialize_with = "one_or_many")]
    name: Vec<String>,
}

fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match OneOrMany::deserialize(d)? {
        OneOrMany::One(s) => vec![s],
        OneOrMany::Many(v) => v,
    })
}

/// Kotone 带的适配清单（文件名、内容，编进程序）。
const PRESETS: &[(&str, &str)] = &[(
    "zzz-onedragon.json",
    include_str!("../../../presets/zzz-onedragon.json"),
)];

fn matching(url: Option<&str>, name: Option<&str>) -> Option<(&'static str, PresetFile)> {
    let url = url.map(normalize_url);
    PRESETS.iter().find_map(|(file, text)| {
        let preset: PresetFile = serde_json::from_str(text).ok()?;
        let by_url = url
            .as_deref()
            .is_some_and(|u| preset.matcher.url.iter().any(|m| normalize_url(m) == u));
        let by_name = name
            .filter(|n| !n.is_empty())
            .is_some_and(|n| preset.matcher.name.iter().any(|m| m == n));
        (by_url || by_name).then_some((*file, preset))
    })
}

/// 认得出这个服务器的适配清单建议的插件 id（导入时用它；没写 `id` 时用文件名去掉 `.json`）。`url`：HTTP 服务器的网址；
/// `name`：它自报的名字。
pub fn preset_id(url: Option<&str>, name: Option<&str>) -> Option<String> {
    let (file, preset) = matching(url, name)?;
    Some(
        preset
            .id
            .unwrap_or_else(|| file.trim_end_matches(".json").to_string()),
    )
}

/// 认得出这个服务器的适配清单（全名的前缀换成玩家起的名字 `id`）。
pub fn preset_for(url: Option<&str>, name: Option<&str>, id: &str) -> Option<Preset> {
    let (file, preset) = matching(url, name)?;
    let preset_id = preset
        .id
        .clone()
        .unwrap_or_else(|| file.trim_end_matches(".json").to_string());
    let mut value = preset.manifest;
    rename(&mut value, &preset_id, id);
    let manifest: Manifest = serde_json::from_value(value).ok()?;
    Some(Preset {
        id: preset_id,
        manifest,
        games: preset.games,
    })
}

/// 适配清单里的 id 和全名（`<预设 id>.…`）换成玩家起的名字。
fn rename(value: &mut Value, from: &str, to: &str) {
    match value {
        Value::String(s) => {
            if s == from {
                *s = to.to_string();
            } else if let Some(rest) = s.strip_prefix(&format!("{from}.")) {
                *s = format!("{to}.{rest}");
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| rename(v, from, to)),
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().cloned().collect();
            for key in keys {
                // Schema 里的字段说明不动，只换值
                if key == "schema" || key == "description" || key == "label" || key == "body" {
                    continue;
                }
                if let Some(v) = map.get_mut(&key) {
                    rename(v, from, to);
                }
            }
        }
        _ => {}
    }
}

/// 网址规范成能比较的样子：协议、主机小写，去掉默认端口和末尾的 `/`，`localhost` 当 `127.0.0.1`。
pub fn normalize_url(url: &str) -> String {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let scheme = scheme.to_ascii_lowercase();
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(cut);
    let mut authority = authority.to_ascii_lowercase();
    if let Some(port) = match scheme.as_str() {
        "http" => Some(":80"),
        "https" => Some(":443"),
        _ => None,
    } {
        if let Some(stripped) = authority.strip_suffix(port) {
            authority = stripped.to_string();
        }
    }
    let (host, port) = super::split_host(&authority);
    let host = if host == "localhost" {
        "127.0.0.1"
    } else {
        host
    };
    let (path, query) = match tail.find(['?', '#']) {
        Some(i) => tail.split_at(i),
        None => (tail, ""),
    };
    let path = path.trim_end_matches('/');
    format!("{scheme}://{host}{port}{path}{query}")
}

/// 0.2 清单里事件的字段说明（插件页、事件目录用：字段 → 说明）。
pub fn event_fields(schema: &Value) -> Map<String, Value> {
    schema
        .get("properties")
        .and_then(Value::as_object)
        .map(|props| {
            props
                .iter()
                .map(|(k, v)| {
                    let about = v
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or(k)
                        .to_string();
                    (k.clone(), Value::String(about))
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 三种：0.2 的读成清单；0.1 的读出游戏、事件、风险；坏的说原因。
    #[test]
    fn manifests_are_classified() {
        let current = stub_manifest("demo").to_json();
        assert!(matches!(read(&current, false), Given::Current(m) if m.id == "demo"));
        let old = json!({"standard": "0.1", "games": ["zzz", "Bad Game"], "risk": "会改文件",
            "events": [{"name": "done", "label": "跑完了", "data": {"status": "状态"}}], "watches": [{}]})
        .to_string();
        let Given::Legacy(legacy) = read(&old, false) else {
            panic!("0.1")
        };
        assert_eq!(legacy.standard, "0.1");
        assert_eq!(legacy.games, ["zzz"]);
        assert_eq!(legacy.events.len(), 1);
        assert_eq!(
            (
                legacy.events[0].name.as_str(),
                legacy.events[0].label.as_str()
            ),
            ("done", "跑完了")
        );
        assert_eq!(legacy.events[0].data["status"], "状态");
        assert_eq!(legacy.watches, 1);
        assert_eq!(legacy.risk.as_deref(), Some("会改文件"));
        // 清单格式比这一版新：newer 是几；不认识的字段：列出来（插件页给作者看）
        let Given::Broken(newer) = read("{\"manifest_version\": 3}", false) else {
            panic!("新格式读不进来")
        };
        assert_eq!(newer.newer.as_deref(), Some("3"));
        let mut value = serde_json::to_value(stub_manifest("demo")).unwrap();
        value["colour"] = json!("red");
        let Given::Broken(unknown) = read(&value.to_string(), false) else {
            panic!("不认识的字段一律报错")
        };
        assert_eq!(unknown.unknown, ["colour"]);
        assert_eq!(unknown.newer, None);
        assert!(matches!(read("[1]", false), Given::Broken(_)));
    }

    /// 0.2 清单里别人写的字（标签、说明、风险说明）剥掉看不见的字符。
    #[test]
    fn third_party_text_loses_invisible_characters() {
        let mut value = serde_json::to_value(stub_manifest("demo")).unwrap();
        value["description"] = json!("能\u{200b}做\u{202e}什么");
        value["sources"] =
            json!([{"id": "activity", "name": "开\u{200b}关", "risk": "有\u{E0041}风险"}]);
        value["notices"] = json!([{"id": "risk", "title": "风\u{200d}险", "body": "正\u{2066}文"}]);
        let Given::Current(m) = read(&value.to_string(), false) else {
            panic!("0.2")
        };
        assert_eq!(m.description, "能做什么");
        assert_eq!(m.sources[0].name, "开关");
        assert_eq!(m.sources[0].risk, "有风险");
        assert_eq!(m.notices[0].title, "风险");
        assert_eq!(m.notices[0].body, "正文");
    }

    /// 完整走桥要 id 对得上、过得了检查。
    #[test]
    fn bridging_needs_the_same_id() {
        let m = stub_manifest("steam");
        assert_eq!(bridge_problem(&m, "steam", "0.2.0"), None);
        assert!(bridge_problem(&m, "my-steam", "0.2.0")
            .unwrap()
            .contains("steam"));
        let mut old = m.clone();
        old.kotone = ">=0.3".into();
        assert!(bridge_problem(&old, "steam", "0.2.0-rc.1").is_some());
    }

    /// 适配清单：按网址或自报的名字认；全名换成玩家起的名字；是一份合规的 0.2 清单。
    #[test]
    fn the_onedragon_preset_is_renamed_and_valid() {
        assert_eq!(
            preset_id(Some("http://localhost:23001/mcp/"), None).as_deref(),
            Some("zzz-onedragon")
        );
        assert_eq!(
            preset_id(None, Some("zzz_od")).as_deref(),
            Some("zzz-onedragon")
        );
        assert_eq!(preset_id(Some("http://127.0.0.1:23002/mcp"), None), None);
        let preset = preset_for(None, Some("zzz_od"), "zzz-od").unwrap();
        assert_eq!(preset.id, "zzz-onedragon");
        let m = &preset.manifest;
        assert_eq!(m.id, "zzz-od");
        assert_eq!(m.events[0].name, "zzz-od.run_finished");
        assert_eq!(m.watches[0].tool, "zzz-od.get_run_status");
        // 插件按需启动（游戏没开工具也能用）；观察项挂在绝区零上
        assert_eq!(m.start(), Some(Start::OnDemand));
        assert_eq!(preset.games, ["zzz"]);
        let errors: Vec<_> = m
            .validate(&Rules { builtin: false })
            .into_iter()
            .filter(|p| p.is_error())
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
        let same = preset_for(None, Some("zzz_od"), "zzz-onedragon").unwrap();
        assert_eq!(same.manifest.id, "zzz-onedragon");
    }
}
