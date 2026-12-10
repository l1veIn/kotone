//! 游戏输入方案与热词（阶段 3B，ADR 070）：内置通用方案 `*` 和主流游戏预设（`data/profiles.json`、
//! `data/hotwords/*.txt`），玩家可增删改、管理热词与恢复预设默认，持久化在插件数据目录的 `profiles.json`。
//!
//! 同时提供 [`import_old_profiles`]，在 0.2.0 升级（ADR 072）时把 0.1.x 旧 `profiles/*.json` 的聊天键、
//! 频道与自定义热词迁入 `voice-input` 的 `profiles.json`。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use kotone_plugin::bridge::key_known;
use kotone_plugin::upgrade_note::Said;
use kotone_plugin::validate::{MAX_KEY_DELAY_MS, MAX_KEY_TOTAL_MS};
use serde::{Deserialize, Serialize};

/// 通用方案的 id（前台未匹配到任何已知游戏进程时回落到此方案）。
pub const GENERIC_ID: &str = "*";
/// 通用方案默认展示名。
pub const GENERIC_NAME: &str = "通用";
/// 持久化文件名（位于插件数据目录 `<KOTONE_HOME>/plugins/voice-input/data/profiles.json`）。
pub const FILE: &str = "profiles.json";

/// 热词上限（条数、单条字数）。
pub const MAX_HOTWORDS: usize = 4096;
pub const MAX_HOTWORD_CHARS: usize = 128;
/// 方案名、进程名、频道数量与长度上限。
pub const MAX_NAME_CHARS: usize = 64;
pub const MAX_PROCESS_NAMES: usize = 16;
pub const MAX_PROCESS_CHARS: usize = 64;
pub const MAX_CHANNELS: usize = 16;
pub const MAX_CHANNEL_ID_CHARS: usize = 32;
pub const MAX_CHANNEL_LABEL_CHARS: usize = 32;
pub const MAX_TEXT_PREFIX_CHARS: usize = 32;

/// 跨游戏通用的语义频道 id。
pub const CHANNEL_TEAM: &str = "team";
pub const CHANNEL_ALL: &str = "all";

/// 0.1.x 旧配置里的通用方案 id。
const OLD_GENERIC: &str = "generic";

/// 方案里的一个聊天频道配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Channel {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
}

/// 解析落定后的频道策略（无 Option）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveChannel {
    pub id: String,
    pub label: String,
    pub open_key: String,
    pub text_prefix: String,
    pub is_default: bool,
}

/// 一个完整的游戏输入方案（内置预设 + 玩家覆盖合并后的视图）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InputProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub process_names: Vec<String>,
    #[serde(default)]
    pub open_key: String,
    #[serde(default)]
    pub send_key: String,
    #[serde(default)]
    pub pre_open_ms: u32,
    #[serde(default)]
    pub pre_paste_ms: u32,
    #[serde(default)]
    pub pre_send_ms: u32,
    #[serde(default)]
    pub prefer_clipboard_paste: bool,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub hotwords: Vec<String>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub customized: bool,
}

/// 保存/修改方案的入参（`voice-input.profiles.save`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub process_names: Vec<String>,
    #[serde(default)]
    pub open_key: String,
    #[serde(default)]
    pub send_key: String,
    #[serde(default)]
    pub pre_open_ms: u32,
    #[serde(default)]
    pub pre_paste_ms: u32,
    #[serde(default)]
    pub pre_send_ms: u32,
    #[serde(default)]
    pub prefer_clipboard_paste: bool,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub hotwords: Vec<String>,
}

/// `data/profiles.json` 里的一条内置预置。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BuiltinRaw {
    id: String,
    name: String,
    #[serde(default)]
    process_names: Vec<String>,
    #[serde(default)]
    open_key: String,
    #[serde(default)]
    send_key: String,
    #[serde(default)]
    pre_open_ms: u32,
    #[serde(default)]
    pre_paste_ms: u32,
    #[serde(default)]
    pre_send_ms: u32,
    #[serde(default)]
    prefer_clipboard_paste: bool,
    #[serde(default)]
    channels: Vec<Channel>,
}

/// 磁盘上持久化的一条覆盖/自定义方案。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredOverride {
    name: String,
    #[serde(default)]
    process_names: Vec<String>,
    #[serde(default)]
    open_key: String,
    #[serde(default)]
    send_key: String,
    #[serde(default)]
    pre_open_ms: u32,
    #[serde(default)]
    pre_paste_ms: u32,
    #[serde(default)]
    pre_send_ms: u32,
    #[serde(default)]
    prefer_clipboard_paste: bool,
    #[serde(default)]
    channels: Vec<Channel>,
    /// 玩家新增的热词（非内置方案时就是全部热词）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hotwords_added: Vec<String>,
    /// 玩家删除的内置热词（只对内置方案有意义）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hotwords_removed: Vec<String>,
}

/// `profiles.json` 磁盘根结构。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredProfiles {
    #[serde(default)]
    imported_old: bool,
    #[serde(default)]
    overrides: BTreeMap<String, StoredOverride>,
    #[serde(default)]
    deleted: BTreeSet<String>,
}

impl InputProfile {
    /// 进程名是否命中此方案（大小写不敏感，自动剥离路径只比文件名）。
    pub fn matches_process(&self, process: &str) -> bool {
        let target = process_basename(process);
        if target.is_empty() {
            return false;
        }
        self.process_names
            .iter()
            .any(|p| process_basename(p).eq_ignore_ascii_case(target))
    }

    /// 有效频道列表：未配置频道时合成单个默认频道。
    pub fn effective_channels(&self) -> Vec<EffectiveChannel> {
        if self.channels.is_empty() {
            return vec![EffectiveChannel {
                id: "default".into(),
                label: "默认".into(),
                open_key: self.open_key.clone(),
                text_prefix: String::new(),
                is_default: true,
            }];
        }
        let default_idx = self.channels.iter().position(|c| c.default).unwrap_or(0);
        self.channels
            .iter()
            .enumerate()
            .map(|(i, c)| EffectiveChannel {
                id: c.id.clone(),
                label: c.label.clone(),
                open_key: c.open_key.clone().unwrap_or_else(|| self.open_key.clone()),
                text_prefix: c.text_prefix.clone().unwrap_or_default(),
                is_default: i == default_idx,
            })
            .collect()
    }

    /// 本方案的默认频道。
    pub fn default_channel(&self) -> EffectiveChannel {
        self.effective_channels()
            .into_iter()
            .find(|c| c.is_default)
            .expect("effective_channels 至少含一个默认频道")
    }

    /// 循环切换到下一个频道；频道数 `< 2` 时返回 None。
    pub fn next_channel(&self, current: Option<&str>) -> Option<EffectiveChannel> {
        let channels = self.effective_channels();
        if channels.len() < 2 {
            return None;
        }
        let cur_idx = current.and_then(|id| channels.iter().position(|c| c.id == id));
        let base = match cur_idx {
            Some(i) => i,
            None => channels.iter().position(|c| c.is_default).unwrap_or(0),
        };
        Some(channels[(base + 1) % channels.len()].clone())
    }

    /// 解析本次发送使用的频道：
    /// - `None`：用本方案默认频道（绝不误用玩家临时切过的频道）；
    /// - `Some(id)`：命中则用该频道；未命中时遵循“发给更少人可退默认、发给更多人（如 `all`）没有则拒绝”。
    pub fn resolve_channel(&self, requested: Option<&str>) -> Result<EffectiveChannel, String> {
        let default = self.default_channel();
        let Some(id) = requested.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(default);
        };
        if let Some(found) = self.effective_channels().into_iter().find(|c| c.id == id) {
            return Ok(found);
        }
        if id == "default" || (id == CHANNEL_TEAM && default.id != CHANNEL_ALL) {
            return Ok(default);
        }
        Err(format!(
            "「{}」的聊天设置里没有「{}」频道，这次没发：可以在「语音输入法 → 游戏方案」里给它加一个",
            self.name,
            channel_label(id)
        ))
    }
}

fn channel_label(id: &str) -> &str {
    match id {
        CHANNEL_TEAM => "队伍",
        CHANNEL_ALL => "所有人",
        other => other,
    }
}

fn process_basename(raw: &str) -> &str {
    raw.trim().rsplit(['/', '\\']).next().unwrap_or("").trim()
}

/// 内置热词表（`data/hotwords/<id>.txt`）。
pub fn builtin_hotwords(id: &str) -> Vec<String> {
    let text = match id {
        "lol" => include_str!("../data/hotwords/lol.txt"),
        "dota2" => include_str!("../data/hotwords/dota2.txt"),
        "cs2" => include_str!("../data/hotwords/cs2.txt"),
        "genshin" => include_str!("../data/hotwords/genshin.txt"),
        "zzz" => include_str!("../data/hotwords/zzz.txt"),
        "delta-force" => include_str!("../data/hotwords/delta-force.txt"),
        _ => "",
    };
    text.lines()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// 全部内置预设方案（顺序与 `data/profiles.json` 一致，带内置热词）。
pub fn builtin_profiles() -> Vec<InputProfile> {
    let raws: Vec<BuiltinRaw> =
        serde_json::from_str(include_str!("../data/profiles.json")).expect("data/profiles.json");
    raws.into_iter()
        .map(|raw| {
            let hotwords = builtin_hotwords(&raw.id);
            InputProfile {
                id: raw.id,
                name: raw.name,
                process_names: raw.process_names,
                open_key: raw.open_key,
                send_key: raw.send_key,
                pre_open_ms: raw.pre_open_ms,
                pre_paste_ms: raw.pre_paste_ms,
                pre_send_ms: raw.pre_send_ms,
                prefer_clipboard_paste: raw.prefer_clipboard_paste,
                channels: raw.channels,
                hotwords,
                builtin: true,
                customized: false,
            }
        })
        .collect()
}

/// 内置某一个预设方案。
pub fn builtin_profile(id: &str) -> Option<InputProfile> {
    builtin_profiles().into_iter().find(|p| p.id == id)
}

/// 生效热词：内置热词去掉玩家删除的，加上玩家新增的（内置在前）。
pub fn effective_hotwords(builtin: &[String], added: &[String], removed: &[String]) -> Vec<String> {
    let mut out: Vec<String> = builtin
        .iter()
        .filter(|w| !removed.contains(w))
        .cloned()
        .collect();
    for word in added {
        if !out.contains(word) {
            out.push(word.clone());
        }
    }
    out
}

/// 生效热词表反推出 `(玩家新增, 删除的内置)`。
pub fn hotword_changes(builtin: &[String], words: &[String]) -> (Vec<String>, Vec<String>) {
    let added = words
        .iter()
        .filter(|w| !builtin.contains(w))
        .cloned()
        .collect();
    let removed = builtin
        .iter()
        .filter(|w| !words.contains(w))
        .cloned()
        .collect();
    (added, removed)
}

/// 清洗并校验热词列表：去首尾空白、去空、去重，校验长度与条数上限。
pub fn tidy_hotwords(words: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for word in words {
        let word = word.trim();
        if word.is_empty() {
            continue;
        }
        if word.chars().count() > MAX_HOTWORD_CHARS || word.chars().any(char::is_control) {
            return Err(format!(
                "热词不能超过 {MAX_HOTWORD_CHARS} 个字、不能换行或含控制字符：{word}"
            ));
        }
        if !out.iter().any(|w| w == word) {
            out.push(word.to_string());
        }
    }
    if out.len() > MAX_HOTWORDS {
        return Err(format!("热词不能超过 {MAX_HOTWORDS} 个"));
    }
    Ok(out)
}

/// 校验方案 id（`"*"` 或 1..=64 位小写字母/数字/`-`/`_`，不能是保留字 `"generic"`）。
pub fn valid_profile_id(id: &str) -> bool {
    if id == GENERIC_ID {
        return true;
    }
    if id.is_empty() || id.len() > 64 || id == OLD_GENERIC {
        return false;
    }
    let mut chars = id.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    first_ok && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn valid_channel_id(id: &str) -> bool {
    if id.is_empty() || id.len() > MAX_CHANNEL_ID_CHARS {
        return false;
    }
    let mut chars = id.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    first_ok && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn path_in(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

fn load_stored(data_dir: &Path) -> StoredProfiles {
    let path = path_in(data_dir);
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<StoredProfiles>(&text).ok())
        .unwrap_or_default()
}

fn save_stored(data_dir: &Path, stored: &StoredProfiles) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("创建插件数据目录失败：{e}"))?;
    let path = path_in(data_dir);
    let body = serde_json::to_string_pretty(stored).map_err(|e| format!("序列化方案失败：{e}"))?;
    let tmp = data_dir.join(format!("{FILE}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, &body).map_err(|e| format!("写入方案临时文件失败：{e}"))?;
    if let Err(err) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&path, &body).map_err(|e| format!("保存方案失败：{e}（rename: {err}）"))?;
    }
    Ok(())
}

/// 读取合并后的全部方案（内置预设 + 玩家覆盖/自定义增删）。
pub fn list_in(data_dir: &Path) -> Vec<InputProfile> {
    let stored = load_stored(data_dir);
    let builtins = builtin_profiles();
    let mut out = Vec::new();
    let mut builtin_ids = BTreeSet::new();

    for base in builtins {
        builtin_ids.insert(base.id.clone());
        if base.id != GENERIC_ID && stored.deleted.contains(&base.id) {
            continue;
        }
        if let Some(ov) = stored.overrides.get(&base.id) {
            let base_words = builtin_hotwords(&base.id);
            let hotwords =
                effective_hotwords(&base_words, &ov.hotwords_added, &ov.hotwords_removed);
            out.push(InputProfile {
                id: base.id.clone(),
                name: ov.name.clone(),
                process_names: if base.id == GENERIC_ID {
                    Vec::new()
                } else {
                    ov.process_names.clone()
                },
                open_key: ov.open_key.clone(),
                send_key: ov.send_key.clone(),
                pre_open_ms: ov.pre_open_ms,
                pre_paste_ms: ov.pre_paste_ms,
                pre_send_ms: ov.pre_send_ms,
                prefer_clipboard_paste: ov.prefer_clipboard_paste,
                channels: ov.channels.clone(),
                hotwords,
                builtin: true,
                customized: true,
            });
        } else {
            out.push(base);
        }
    }

    for (id, ov) in &stored.overrides {
        if builtin_ids.contains(id) {
            continue;
        }
        out.push(InputProfile {
            id: id.clone(),
            name: ov.name.clone(),
            process_names: ov.process_names.clone(),
            open_key: ov.open_key.clone(),
            send_key: ov.send_key.clone(),
            pre_open_ms: ov.pre_open_ms,
            pre_paste_ms: ov.pre_paste_ms,
            pre_send_ms: ov.pre_send_ms,
            prefer_clipboard_paste: ov.prefer_clipboard_paste,
            channels: ov.channels.clone(),
            hotwords: ov.hotwords_added.clone(),
            builtin: false,
            customized: true,
        });
    }

    out
}

/// 按 id 获取单个合并后的方案。
pub fn get_in(data_dir: &Path, id: &str) -> Option<InputProfile> {
    list_in(data_dir).into_iter().find(|p| p.id == id)
}

/// 按前台进程名匹配方案：返回 `(匹配到的方案, 是否命中已知游戏方案)`。
/// 未命中任何带进程名的方案时回落到 `*` 通用方案（第二个返回值为 `false`）。
pub fn match_process(profiles: &[InputProfile], process: Option<&str>) -> (InputProfile, bool) {
    if let Some(proc_name) = process.map(process_basename).filter(|p| !p.is_empty()) {
        if let Some(found) = profiles
            .iter()
            .find(|p| p.id != GENERIC_ID && p.matches_process(proc_name))
        {
            return (found.clone(), true);
        }
    }
    let generic = profiles
        .iter()
        .find(|p| p.id == GENERIC_ID)
        .cloned()
        .or_else(|| builtin_profile(GENERIC_ID))
        .expect("内置数据中一定存在 * 通用方案");
    (generic, false)
}

/// 校验并整理一份待保存的方案（不落盘）。
fn validate_and_normalize(
    input: SaveProfile,
    existing: &[InputProfile],
) -> Result<InputProfile, String> {
    let id = input.id.trim().to_string();
    if !valid_profile_id(&id) {
        return Err(format!(
            "方案 id 不合法（应为 * 或小写字母/数字/-/_，1 到 64 字，且不能为 generic）：{id:?}"
        ));
    }
    let name = input.name.trim().to_string();
    if name.is_empty()
        || name.chars().count() > MAX_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(format!(
            "方案名称不能为空，且不能超过 {MAX_NAME_CHARS} 个字"
        ));
    }

    let mut process_names = Vec::new();
    if id != GENERIC_ID {
        for raw in &input.process_names {
            let p = raw.trim();
            if p.is_empty() {
                continue;
            }
            if p.chars().count() > MAX_PROCESS_CHARS
                || p.contains(['/', '\\', ':'])
                || p.chars().any(char::is_control)
            {
                return Err(format!(
                    "进程名应为不带路径的文件名（如 game.exe，最多 {MAX_PROCESS_CHARS} 字）：{p:?}"
                ));
            }
            if !process_names
                .iter()
                .any(|x: &String| x.eq_ignore_ascii_case(p))
            {
                process_names.push(p.to_string());
            }
        }
        if process_names.len() > MAX_PROCESS_NAMES {
            return Err(format!("进程名最多填 {MAX_PROCESS_NAMES} 个"));
        }
        for p in &process_names {
            if let Some(other) = existing
                .iter()
                .find(|e| e.id != id && e.id != GENERIC_ID && e.matches_process(p))
            {
                return Err(format!(
                    "进程名 {p} 已被「{}」（{}）占用，同一个进程不能属于两个方案",
                    other.name, other.id
                ));
            }
        }
    }

    let open_key = input.open_key.trim().to_string();
    if !open_key.is_empty() && !key_known(&open_key) {
        return Err(format!("不认识的开框键 “{open_key}”"));
    }
    let send_key = input.send_key.trim().to_string();
    if !send_key.is_empty() && !key_known(&send_key) {
        return Err(format!("不认识的发送键 “{send_key}”"));
    }

    if input.pre_open_ms > MAX_KEY_DELAY_MS
        || input.pre_paste_ms > MAX_KEY_DELAY_MS
        || input.pre_send_ms > MAX_KEY_DELAY_MS
    {
        return Err(format!("单阶段延时不能超过 {MAX_KEY_DELAY_MS} 毫秒"));
    }
    let total_delay = input
        .pre_open_ms
        .saturating_add(input.pre_paste_ms)
        .saturating_add(input.pre_send_ms);
    if total_delay >= MAX_KEY_TOTAL_MS {
        return Err(format!(
            "三段延时之和必须小于 {MAX_KEY_TOTAL_MS} 毫秒（当前 {total_delay} 毫秒）"
        ));
    }

    if input.channels.len() > MAX_CHANNELS {
        return Err(format!("频道最多配置 {MAX_CHANNELS} 个"));
    }
    let mut channels: Vec<Channel> = Vec::new();
    for ch in input.channels {
        let cid = ch.id.trim().to_string();
        if !valid_channel_id(&cid) {
            return Err(format!(
                "频道 id 不合法（应为小写字母/数字/-/_，最多 {MAX_CHANNEL_ID_CHARS} 字）：{cid:?}"
            ));
        }
        if channels.iter().any(|x| x.id == cid) {
            return Err(format!("频道 id 重复：{cid}"));
        }
        let label = ch.label.trim().to_string();
        if label.is_empty()
            || label.chars().count() > MAX_CHANNEL_LABEL_CHARS
            || label.chars().any(char::is_control)
        {
            return Err(format!(
                "频道「{cid}」的名称不能为空，且不能超过 {MAX_CHANNEL_LABEL_CHARS} 字"
            ));
        }
        let ch_open = ch
            .open_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        if let Some(ref k) = ch_open {
            if !key_known(k) {
                return Err(format!("频道「{label}」的开框键 “{k}” 不认识"));
            }
        }
        let text_prefix = ch.text_prefix.filter(|p| !p.is_empty());
        if let Some(ref prefix) = text_prefix {
            if prefix.chars().count() > MAX_TEXT_PREFIX_CHARS || prefix.contains(['\r', '\n', '\0'])
            {
                return Err(format!(
                    "频道「{label}」的文本前缀不能换行且不能超过 {MAX_TEXT_PREFIX_CHARS} 字"
                ));
            }
        }
        let default = ch.default && !channels.iter().any(|x| x.default);
        channels.push(Channel {
            id: cid,
            label,
            open_key: ch_open,
            text_prefix,
            default,
        });
    }
    if !channels.is_empty() && !channels.iter().any(|c| c.default) {
        channels[0].default = true;
    }

    let hotwords = tidy_hotwords(&input.hotwords)?;
    let builtin = builtin_profile(&id).is_some();

    Ok(InputProfile {
        id,
        name,
        process_names,
        open_key,
        send_key,
        pre_open_ms: input.pre_open_ms,
        pre_paste_ms: input.pre_paste_ms,
        pre_send_ms: input.pre_send_ms,
        prefer_clipboard_paste: input.prefer_clipboard_paste,
        channels,
        hotwords,
        builtin,
        customized: true,
    })
}

/// 新增或保存一个游戏方案（校验格式与延时上限，持久化到 `profiles.json`）。
pub fn save_in(data_dir: &Path, input: SaveProfile) -> Result<InputProfile, String> {
    let existing = list_in(data_dir);
    let mut normalized = validate_and_normalize(input, &existing)?;
    let mut stored = load_stored(data_dir);
    stored.deleted.remove(&normalized.id);

    if let Some(base) = builtin_profile(&normalized.id) {
        let base_words = builtin_hotwords(&normalized.id);
        let (added, removed) = hotword_changes(&base_words, &normalized.hotwords);
        let same_as_builtin = normalized.name == base.name
            && normalized.process_names == base.process_names
            && normalized.open_key == base.open_key
            && normalized.send_key == base.send_key
            && normalized.pre_open_ms == base.pre_open_ms
            && normalized.pre_paste_ms == base.pre_paste_ms
            && normalized.pre_send_ms == base.pre_send_ms
            && normalized.prefer_clipboard_paste == base.prefer_clipboard_paste
            && normalized.channels == base.channels
            && added.is_empty()
            && removed.is_empty();
        if same_as_builtin {
            stored.overrides.remove(&normalized.id);
            normalized.customized = false;
        } else {
            stored.overrides.insert(
                normalized.id.clone(),
                StoredOverride {
                    name: normalized.name.clone(),
                    process_names: normalized.process_names.clone(),
                    open_key: normalized.open_key.clone(),
                    send_key: normalized.send_key.clone(),
                    pre_open_ms: normalized.pre_open_ms,
                    pre_paste_ms: normalized.pre_paste_ms,
                    pre_send_ms: normalized.pre_send_ms,
                    prefer_clipboard_paste: normalized.prefer_clipboard_paste,
                    channels: normalized.channels.clone(),
                    hotwords_added: added,
                    hotwords_removed: removed,
                },
            );
            normalized.customized = true;
        }
    } else {
        stored.overrides.insert(
            normalized.id.clone(),
            StoredOverride {
                name: normalized.name.clone(),
                process_names: normalized.process_names.clone(),
                open_key: normalized.open_key.clone(),
                send_key: normalized.send_key.clone(),
                pre_open_ms: normalized.pre_open_ms,
                pre_paste_ms: normalized.pre_paste_ms,
                pre_send_ms: normalized.pre_send_ms,
                prefer_clipboard_paste: normalized.prefer_clipboard_paste,
                channels: normalized.channels.clone(),
                hotwords_added: normalized.hotwords.clone(),
                hotwords_removed: Vec::new(),
            },
        );
        normalized.customized = true;
    }

    save_stored(data_dir, &stored)?;
    Ok(normalized)
}

/// 删除一个方案（`*` 通用方案禁止删除；内置预设标为已删；自定义方案直接移除）。
pub fn delete_in(data_dir: &Path, id: &str) -> Result<(), String> {
    let id = id.trim();
    if id == GENERIC_ID {
        return Err("通用方案（*）不能删除，可以重置为默认".into());
    }
    let mut stored = load_stored(data_dir);
    let is_builtin = builtin_profile(id).is_some();
    if is_builtin {
        if stored.deleted.contains(id) {
            return Err(format!("方案 {id} 已经删除了"));
        }
        stored.overrides.remove(id);
        stored.deleted.insert(id.to_string());
    } else if stored.overrides.remove(id).is_none() {
        return Err(format!("找不到方案 {id}"));
    }
    save_stored(data_dir, &stored)
}

/// 恢复某个内置预设方案为默认（包括 `*` 或已删除的内置预设）。
pub fn reset_in(data_dir: &Path, id: &str) -> Result<InputProfile, String> {
    let id = id.trim();
    let base = builtin_profile(id).ok_or_else(|| format!("{id} 不是内置预设方案，不能恢复默认"))?;
    let mut stored = load_stored(data_dir);
    stored.overrides.remove(id);
    stored.deleted.remove(id);
    save_stored(data_dir, &stored)?;
    Ok(base)
}

// ---------------------------------------------------------------- ADR 072 旧配置迁移

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldChannel {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    open_chat_key: Option<String>,
    #[serde(default)]
    text_prefix: Option<String>,
    #[serde(default)]
    default: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OldProfileFile {
    #[serde(default)]
    id: String,
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    process_names: Option<Vec<String>>,
    #[serde(default)]
    open_chat_key: Option<String>,
    #[serde(default)]
    send_key: Option<String>,
    #[serde(default)]
    pre_open_delay_ms: Option<u64>,
    #[serde(default)]
    pre_paste_delay_ms: Option<u64>,
    #[serde(default)]
    pre_send_delay_ms: Option<u64>,
    #[serde(default)]
    prefer_clipboard_paste: Option<bool>,
    #[serde(default)]
    channels: Option<Vec<OldChannel>>,
    #[serde(default)]
    hotwords: Option<Vec<String>>,
    #[serde(default)]
    removed_builtin_hotwords: Option<Vec<String>>,
}

fn clamp_delays(open: Option<u64>, paste: Option<u64>, send: Option<u64>) -> ([u32; 3], bool) {
    let given = [open.unwrap_or(0), paste.unwrap_or(0), send.unwrap_or(0)];
    let mut delays = [
        given[0].min(MAX_KEY_DELAY_MS as u64) as u32,
        given[1].min(MAX_KEY_DELAY_MS as u64) as u32,
        given[2].min(MAX_KEY_DELAY_MS as u64) as u32,
    ];
    for i in (0..3).rev() {
        let total: u32 = delays.iter().sum();
        if total < MAX_KEY_TOTAL_MS {
            break;
        }
        let over = total - (MAX_KEY_TOTAL_MS - 1);
        delays[i] -= over.min(delays[i]);
    }
    let clamped = delays.iter().zip(given).any(|(d, g)| u64::from(*d) != g);
    (delays, clamped)
}

fn tidy_old_processes(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let name = process_basename(&item);
        if name.is_empty()
            || name.chars().count() > MAX_PROCESS_CHARS
            || name.contains(':')
            || name.chars().any(char::is_control)
            || out.iter().any(|x: &String| x.eq_ignore_ascii_case(name))
        {
            continue;
        }
        out.push(name.to_string());
        if out.len() >= MAX_PROCESS_NAMES {
            break;
        }
    }
    out
}

fn channels_from_old(old: Vec<OldChannel>) -> Vec<Channel> {
    let mut out: Vec<Channel> = Vec::new();
    for ch in old {
        let cid = ch.id.trim().to_string();
        let label = ch.label_clean();
        if !valid_channel_id(&cid) || label.is_empty() || out.iter().any(|x| x.id == cid) {
            continue;
        }
        let open_key = ch
            .open_chat_key
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty() && key_known(k));
        let text_prefix = ch.text_prefix.filter(|p| {
            !p.is_empty()
                && p.chars().count() <= MAX_TEXT_PREFIX_CHARS
                && !p.contains(['\r', '\n', '\0'])
        });
        let default = ch.default && !out.iter().any(|x| x.default);
        out.push(Channel {
            id: cid,
            label,
            open_key,
            text_prefix,
            default,
        });
        if out.len() >= MAX_CHANNELS {
            break;
        }
    }
    if !out.is_empty() && !out.iter().any(|c| c.default) {
        out[0].default = true;
    }
    out
}

impl OldChannel {
    fn label_clean(&self) -> String {
        self.display_name
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_CHANNEL_LABEL_CHARS)
            .collect()
    }
}

/// 兼容 ADR 072 升级：把 0.1.x 旧 `profiles/*.json` 里的聊天键、频道、自定义热词迁移进
/// `voice-input` 的 `profiles.json`（只迁一次，通过 `importedOld` 标记；旧文件不动）。
/// 已迁移过返回 `Ok(None)`，本次执行完返回 `Ok(Some(notes))`。
pub fn import_old_profiles(
    old_profiles_dir: &Path,
    data_dir: &Path,
) -> Result<Option<Vec<Said>>, String> {
    let stored = load_stored(data_dir);
    if stored.imported_old {
        return Ok(None);
    }

    let mut files: Vec<PathBuf> = std::fs::read_dir(old_profiles_dir)
        .map(|dir| {
            dir.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();

    let mut notes = Vec::new();
    for file in files {
        let Some(old) = std::fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str::<OldProfileFile>(&text).ok())
        else {
            continue;
        };
        let mapped_id = if old.id == OLD_GENERIC {
            GENERIC_ID.to_string()
        } else {
            old.id.trim().to_string()
        };
        if !valid_profile_id(&mapped_id) {
            continue;
        }
        let base = builtin_profile(&mapped_id);
        let fallback_generic = builtin_profile(GENERIC_ID).expect("通用方案存在");
        let name = if mapped_id == GENERIC_ID {
            GENERIC_NAME.to_string()
        } else {
            let trimmed: String = old
                .display_name
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(MAX_NAME_CHARS)
                .collect();
            if !trimmed.is_empty() {
                trimmed
            } else if let Some(ref b) = base {
                b.name.clone()
            } else {
                mapped_id.clone()
            }
        };

        let has_chat_keys = old.open_chat_key.is_some()
            || old.send_key.is_some()
            || old.pre_open_delay_ms.is_some()
            || old.pre_paste_delay_ms.is_some()
            || old.pre_send_delay_ms.is_some()
            || old.prefer_clipboard_paste.is_some()
            || old.channels.is_some();

        let (open_key, send_key, delays, prefer_paste, channels, clamped) = if has_chat_keys {
            let open = old
                .open_chat_key
                .as_deref()
                .map(str::trim)
                .unwrap_or_else(|| {
                    base.as_ref()
                        .map_or(fallback_generic.open_key.as_str(), |b| b.open_key.as_str())
                })
                .to_string();
            let send = old
                .send_key
                .as_deref()
                .map(str::trim)
                .unwrap_or_else(|| {
                    base.as_ref()
                        .map_or(fallback_generic.send_key.as_str(), |b| b.send_key.as_str())
                })
                .to_string();
            let (delays, clamped) = clamp_delays(
                old.pre_open_delay_ms.or_else(|| {
                    Some(u64::from(
                        base.as_ref()
                            .map_or(fallback_generic.pre_open_ms, |b| b.pre_open_ms),
                    ))
                }),
                old.pre_paste_delay_ms.or_else(|| {
                    Some(u64::from(
                        base.as_ref()
                            .map_or(fallback_generic.pre_paste_ms, |b| b.pre_paste_ms),
                    ))
                }),
                old.pre_send_delay_ms.or_else(|| {
                    Some(u64::from(
                        base.as_ref()
                            .map_or(fallback_generic.pre_send_ms, |b| b.pre_send_ms),
                    ))
                }),
            );
            let prefer_paste = old.prefer_clipboard_paste.unwrap_or_else(|| {
                base.as_ref()
                    .map_or(fallback_generic.prefer_clipboard_paste, |b| {
                        b.prefer_clipboard_paste
                    })
            });
            let channels = match old.channels {
                Some(chs) => channels_from_old(chs),
                None => base
                    .as_ref()
                    .map(|b| b.channels.clone())
                    .unwrap_or_default(),
            };
            (open, send, delays, prefer_paste, channels, clamped)
        } else if let Some(ref b) = base {
            (
                b.open_key.clone(),
                b.send_key.clone(),
                [b.pre_open_ms, b.pre_paste_ms, b.pre_send_ms],
                b.prefer_clipboard_paste,
                b.channels.clone(),
                false,
            )
        } else {
            (
                fallback_generic.open_key.clone(),
                fallback_generic.send_key.clone(),
                [
                    fallback_generic.pre_open_ms,
                    fallback_generic.pre_paste_ms,
                    fallback_generic.pre_send_ms,
                ],
                fallback_generic.prefer_clipboard_paste,
                Vec::new(),
                false,
            )
        };

        let hotwords = match &old.hotwords {
            Some(words) => {
                let cleaned = tidy_hotwords(words).unwrap_or_else(|_| {
                    words
                        .iter()
                        .map(|w| w.trim().to_string())
                        .filter(|w| {
                            !w.is_empty()
                                && w.chars().count() <= MAX_HOTWORD_CHARS
                                && !w.chars().any(char::is_control)
                        })
                        .take(MAX_HOTWORDS)
                        .collect()
                });
                if base.is_some() && mapped_id != GENERIC_ID {
                    let base_words = builtin_hotwords(&mapped_id);
                    let added: Vec<String> = cleaned
                        .iter()
                        .filter(|w| !base_words.contains(w))
                        .cloned()
                        .collect();
                    let removed: Vec<String> = old
                        .removed_builtin_hotwords
                        .clone()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|w| base_words.contains(w))
                        .collect();
                    effective_hotwords(&base_words, &added, &removed)
                } else {
                    cleaned
                }
            }
            None => base
                .as_ref()
                .map(|b| b.hotwords.clone())
                .unwrap_or_default(),
        };

        let process_names = if mapped_id == GENERIC_ID {
            Vec::new()
        } else if let Some(raw) = old.process_names {
            let tidied = tidy_old_processes(raw);
            if tidied.is_empty() {
                base.as_ref()
                    .map(|b| b.process_names.clone())
                    .unwrap_or_default()
            } else {
                tidied
            }
        } else {
            base.as_ref()
                .map(|b| b.process_names.clone())
                .unwrap_or_default()
        };

        let mut what = Vec::new();
        if let Some(ref b) = base {
            let keys_changed = open_key != b.open_key
                || send_key != b.send_key
                || delays[0] != b.pre_open_ms
                || delays[1] != b.pre_paste_ms
                || delays[2] != b.pre_send_ms
                || prefer_paste != b.prefer_clipboard_paste
                || channels != b.channels;
            let words_changed = hotwords != b.hotwords;
            if keys_changed {
                what.push("聊天键和频道");
            }
            if words_changed {
                what.push("热词");
            }
            if what.is_empty() {
                continue;
            }
        } else {
            what.push("游戏方案");
        }

        let save_req = SaveProfile {
            id: mapped_id.clone(),
            name: name.clone(),
            process_names,
            open_key,
            send_key,
            pre_open_ms: delays[0],
            pre_paste_ms: delays[1],
            pre_send_ms: delays[2],
            prefer_clipboard_paste: prefer_paste,
            channels,
            hotwords,
        };
        match save_in(data_dir, save_req) {
            Ok(_) => {
                let mut note = if base.is_some() {
                    format!(
                        "「{name}」你改过的{}已迁入「语音输入法 → 游戏方案」",
                        what.join("、")
                    )
                } else {
                    format!("你自己加的「{name}」已迁入「语音输入法 → 游戏方案」")
                };
                if clamped {
                    note.push_str(&format!(
                        "（延时超出了新的上限，已调整到单阶段最多 {MAX_KEY_DELAY_MS} 毫秒、总计小于 {MAX_KEY_TOTAL_MS} 毫秒）"
                    ));
                }
                notes.push(if clamped {
                    Said::changed(note)
                } else {
                    Said::carried(note)
                });
            }
            Err(error) => {
                notes.push(Said::error(format!(
                    "「{name}」的{}没迁入语音输入法方案（{error}），照默认方案",
                    what.join("、")
                )));
            }
        }
    }

    let mut stored = load_stored(data_dir);
    stored.imported_old = true;
    save_stored(data_dir, &stored)?;
    Ok(Some(notes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builtin_profiles_and_hotwords_are_valid() {
        let builtins = builtin_profiles();
        let ids: Vec<&str> = builtins.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            ["*", "lol", "dota2", "cs2", "genshin", "zzz", "delta-force"]
        );
        for p in &builtins {
            assert!(p.builtin && !p.customized);
            if p.id != GENERIC_ID {
                assert!(!p.process_names.is_empty(), "{}", p.id);
                assert!(!p.hotwords.is_empty(), "{}", p.id);
                assert_eq!(tidy_hotwords(&p.hotwords).unwrap(), p.hotwords);
            }
            if !p.open_key.is_empty() {
                assert!(key_known(&p.open_key), "{}", p.id);
            }
            if !p.send_key.is_empty() {
                assert!(key_known(&p.send_key), "{}", p.id);
            }
            for ch in &p.channels {
                if let Some(ref k) = ch.open_key {
                    assert!(key_known(k), "{} {}", p.id, ch.id);
                }
            }
        }
    }

    #[test]
    fn match_process_finds_game_or_falls_back_to_generic() {
        let profiles = builtin_profiles();
        let (p, matched) = match_process(&profiles, Some("league of legends.exe"));
        assert!(matched);
        assert_eq!(p.id, "lol");

        let (p, matched) = match_process(&profiles, Some("C:\\Game\\YuanShen.exe"));
        assert!(matched);
        assert_eq!(p.id, "genshin");

        let (p, matched) = match_process(&profiles, Some("notepad.exe"));
        assert!(!matched);
        assert_eq!(p.id, GENERIC_ID);

        let (p, matched) = match_process(&profiles, None);
        assert!(!matched);
        assert_eq!(p.id, GENERIC_ID);
    }

    #[test]
    fn save_delete_and_reset_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        // 自定义一个方案
        let custom = save_in(
            dir.path(),
            SaveProfile {
                id: "valorant".into(),
                name: "无畏契约".into(),
                process_names: vec!["VALORANT-Win64-Shipping.exe".into()],
                open_key: "Enter".into(),
                send_key: "Enter".into(),
                pre_open_ms: 20,
                pre_paste_ms: 20,
                pre_send_ms: 80,
                prefer_clipboard_paste: true,
                channels: vec![
                    Channel {
                        id: "team".into(),
                        label: "队伍".into(),
                        open_key: None,
                        text_prefix: None,
                        default: true,
                    },
                    Channel {
                        id: "all".into(),
                        label: "所有人".into(),
                        open_key: Some("Shift+Enter".into()),
                        text_prefix: None,
                        default: false,
                    },
                ],
                hotwords: vec!["包点".into(), "A大".into()],
            },
        )
        .unwrap();
        assert!(!custom.builtin && custom.customized);
        let fetched = get_in(dir.path(), "valorant").unwrap();
        assert_eq!(fetched.hotwords, ["包点", "A大"]);

        // 覆盖内置 lol 方案并增删热词
        let mut lol_words = builtin_hotwords("lol");
        let removed_one = lol_words.remove(0);
        lol_words.push("自定义词".into());
        let saved_lol = save_in(
            dir.path(),
            SaveProfile {
                id: "lol".into(),
                name: "英雄联盟".into(),
                process_names: vec!["League of Legends.exe".into()],
                open_key: "Enter".into(),
                send_key: "Enter".into(),
                pre_open_ms: 30,
                pre_paste_ms: 20,
                pre_send_ms: 100,
                prefer_clipboard_paste: false,
                channels: builtin_profile("lol").unwrap().channels,
                hotwords: lol_words,
            },
        )
        .unwrap();
        assert!(saved_lol.builtin && saved_lol.customized);
        assert!(saved_lol.hotwords.contains(&"自定义词".into()));
        assert!(!saved_lol.hotwords.contains(&removed_one));

        // 恢复 lol 默认
        let reset_lol = reset_in(dir.path(), "lol").unwrap();
        assert!(!reset_lol.customized);
        assert!(reset_lol.hotwords.contains(&removed_one));
        assert!(!reset_lol.hotwords.contains(&"自定义词".into()));

        // 删除自定义方案和内置方案，通用方案不能删
        assert!(delete_in(dir.path(), GENERIC_ID).is_err());
        delete_in(dir.path(), "valorant").unwrap();
        assert!(get_in(dir.path(), "valorant").is_none());
        delete_in(dir.path(), "zzz").unwrap();
        assert!(get_in(dir.path(), "zzz").is_none());
        // 恢复已删的内置方案
        let restored = reset_in(dir.path(), "zzz").unwrap();
        assert_eq!(restored.id, "zzz");
        assert!(get_in(dir.path(), "zzz").is_some());
    }

    #[test]
    fn validation_rejects_bad_keys_delays_and_duplicate_processes() {
        let dir = tempfile::tempdir().unwrap();
        let bad_key = save_in(
            dir.path(),
            SaveProfile {
                id: "test-a".into(),
                name: "测试A".into(),
                process_names: vec!["a.exe".into()],
                open_key: "NotAKey".into(),
                send_key: "Enter".into(),
                pre_open_ms: 20,
                pre_paste_ms: 20,
                pre_send_ms: 100,
                prefer_clipboard_paste: false,
                channels: vec![],
                hotwords: vec![],
            },
        );
        assert!(bad_key.is_err());

        let bad_delay = save_in(
            dir.path(),
            SaveProfile {
                id: "test-a".into(),
                name: "测试A".into(),
                process_names: vec!["a.exe".into()],
                open_key: "Enter".into(),
                send_key: "Enter".into(),
                pre_open_ms: 1500,
                pre_paste_ms: 1000,
                pre_send_ms: 600,
                prefer_clipboard_paste: false,
                channels: vec![],
                hotwords: vec![],
            },
        );
        assert!(bad_delay.is_err());

        let dup_proc = save_in(
            dir.path(),
            SaveProfile {
                id: "test-lol-dup".into(),
                name: "冲突".into(),
                process_names: vec!["league of legends.exe".into()],
                open_key: "Enter".into(),
                send_key: "Enter".into(),
                pre_open_ms: 20,
                pre_paste_ms: 20,
                pre_send_ms: 100,
                prefer_clipboard_paste: false,
                channels: vec![],
                hotwords: vec![],
            },
        );
        assert!(dup_proc.is_err());
    }

    #[test]
    fn channel_resolution_follows_safety_rule() {
        let lol = builtin_profile("lol").unwrap();
        assert_eq!(lol.resolve_channel(None).unwrap().id, "team");
        assert_eq!(
            lol.resolve_channel(Some("all")).unwrap().open_key,
            "Shift+Enter"
        );
        assert!(lol.resolve_channel(Some("guild")).is_err());

        // 单频道方案：要 team（发给更少人）可退默认，要 all（发给更多人）拒绝
        let genshin = builtin_profile("genshin").unwrap();
        assert_eq!(genshin.resolve_channel(None).unwrap().id, "default");
        assert_eq!(genshin.resolve_channel(Some("team")).unwrap().id, "default");
        assert!(genshin.resolve_channel(Some("all")).is_err());
    }

    #[test]
    fn import_old_profiles_migrates_once_and_clamps_delays() {
        let old = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        std::fs::write(
            old.path().join("lol.json"),
            json!({
                "id": "lol",
                "displayName": "英雄联盟",
                "openChatKey": "Enter",
                "sendKey": "Enter",
                "preOpenDelayMs": 2500,
                "prePasteDelayMs": 20,
                "preSendDelayMs": 1500,
                "preferClipboardPaste": true,
                "channels": [
                    {"id": "team", "displayName": "队伍", "default": true},
                    {"id": "all", "displayName": "所有人", "openChatKey": "Shift+Enter"}
                ],
                "hotwords": ["大龙", "我的自定义热词"]
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            old.path().join("generic.json"),
            json!({
                "id": "generic",
                "displayName": "通用",
                "openChatKey": "T",
                "sendKey": "Enter",
                "preOpenDelayMs": 30,
                "prePasteDelayMs": 20,
                "preSendDelayMs": 100,
                "hotwords": ["通用热词"]
            })
            .to_string(),
        )
        .unwrap();

        let notes = import_old_profiles(old.path(), data.path())
            .unwrap()
            .expect("首次迁移");
        assert_eq!(notes.len(), 2, "{notes:?}");

        let lol = get_in(data.path(), "lol").unwrap();
        assert!(lol.prefer_clipboard_paste);
        assert!(lol.pre_open_ms <= MAX_KEY_DELAY_MS);
        assert!(lol.pre_open_ms + lol.pre_paste_ms + lol.pre_send_ms < MAX_KEY_TOTAL_MS);
        assert!(lol.hotwords.contains(&"我的自定义热词".into()));

        let generic = get_in(data.path(), GENERIC_ID).unwrap();
        assert_eq!(generic.open_key, "T");
        assert_eq!(generic.hotwords, ["通用热词"]);

        // 第二次不再迁移
        assert_eq!(import_old_profiles(old.path(), data.path()).unwrap(), None);
    }
}
