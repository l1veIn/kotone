//! 发到游戏聊天的方法和热词（ADR 069 第 2 期下半）：没有专门插件的游戏怎么发聊天（开框键、发送键、几个等待、粘贴还是逐字打、
//! 频道、Source 2 控制台通道）、识别时用哪些热词、读聊天时只识别哪一块。
//!
//! - **自带的**：`data/chat.json`（每个自带游戏一份，`"*"` 是“没对上游戏时”的那一份：地基不写死“回车 → 打字 → 回车”，它也只是
//!   这里的一份数据，原则 6）、`data/hotwords/<游戏 id>.txt`（一行一个词）；
//! - **玩家的**：和认游戏的几项存在同一个 `games.json`（[`crate::library`]）：改了的按键整份记、热词只记加了哪些删了哪些。
//!
//! 按键数据的样子就是插件标准里的 `KeySequence`（清单 `[[methods]]` 的 `keys`）：游戏库把每个游戏的一份写进状态表 `chat`，
//! 清单里一条 `keys_in_state = "chat"` 的方法让宿主照着登记（插件标准 §3.5），地基照着按，游戏库不参与按键。

use std::collections::BTreeMap;

use kotone_plugin::manifest::{ChatChannel, ConsoleKeys, KeySequence};
use serde::{Deserialize, Serialize};

/// “没对上游戏时”的那一份（前台不是认得的游戏；状态表 `chat` 里的键，插件标准的“哪个游戏都行”）。
pub const ANY: &str = "*";

/// 热词最多几个、每个最多几个字（和旧的游戏配置一样）。
pub const MAX_HOTWORDS: usize = 4096;
pub const MAX_HOTWORD_CHARS: usize = 128;
/// 每个等待最多多少毫秒、几个等待加起来要少于多少（插件标准 `keys` 的规矩：入口持锁最多 3 秒）。
pub const MAX_DELAY_MS: u32 = kotone_plugin::validate::MAX_KEY_DELAY_MS;
pub const MAX_TOTAL_MS: u32 = kotone_plugin::validate::MAX_KEY_TOTAL_MS;

/// 窗口客户区里的一块（左上原点，0..=1 的比例）：读游戏聊天时只识别这一块。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Region {
    pub fn check(&self) -> Result<(), String> {
        let ok = |v: f64| v.is_finite() && (0.0..=1.0).contains(&v);
        if !(ok(self.x) && ok(self.y) && ok(self.width) && ok(self.height))
            || self.width < 0.02
            || self.height < 0.02
            || self.x + self.width > 1.0001
            || self.y + self.height > 1.0001
        {
            return Err("聊天框区域必须在窗口范围内（0 到 1 的比例）".into());
        }
        Ok(())
    }
}

/// 一个游戏（或 [`ANY`]）现在的聊天方法和热词。
#[derive(Debug, Clone, PartialEq)]
pub struct GameChat {
    pub keys: KeySequence,
    /// 生效的热词：自带的去掉玩家删的，加上玩家加的。
    pub hotwords: Vec<String>,
    /// 玩家删掉的自带热词。
    pub removed_builtin_hotwords: Vec<String>,
    pub chat_region: Option<Region>,
}

/// 自带的按键数据（`data/chat.json`；`"*"` 是没对上游戏时那一份）。
pub fn builtin_chat() -> BTreeMap<String, KeySequence> {
    serde_json::from_str(include_str!("../data/chat.json")).expect("data/chat.json")
}

/// 自带游戏的一份按键数据。
pub fn builtin_keys(id: &str) -> Option<KeySequence> {
    builtin_chat().remove(id)
}

/// 自带的热词（`data/hotwords/<id>.txt`，一行一个；没有的是空的）。
pub fn builtin_hotwords(id: &str) -> Vec<String> {
    let text = match id {
        "lol" => include_str!("../data/hotwords/lol.txt"),
        "dota2" => include_str!("../data/hotwords/dota2.txt"),
        "cs2" => include_str!("../data/hotwords/cs2.txt"),
        "genshin" => include_str!("../data/hotwords/genshin.txt"),
        "zzz" => include_str!("../data/hotwords/zzz.txt"),
        _ => "",
    };
    text.lines()
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// 查一份按键数据（和清单 `keys` 一样的规矩，[`kotone_plugin::validate::key_sequence_problems`]）。
pub fn check_keys(keys: &KeySequence) -> Result<(), String> {
    let problems = kotone_plugin::validate::key_sequence_problems(keys);
    if problems.is_empty() {
        return Ok(());
    }
    Err(problems
        .iter()
        .map(|p| {
            if p.at.is_empty() {
                p.text.clone()
            } else {
                format!("{}：{}", p.at, p.text)
            }
        })
        .collect::<Vec<_>>()
        .join("；"))
}

/// 整理一张热词表：去掉两头空白和空的，重复的只留一个；太多、太长的报错。
pub fn tidy_hotwords(words: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for word in words {
        let word = word.trim();
        if word.is_empty() {
            continue;
        }
        if word.chars().count() > MAX_HOTWORD_CHARS || word.contains(['\r', '\n']) {
            return Err(format!(
                "热词不能超过 {MAX_HOTWORD_CHARS} 个字、不能换行：{word}"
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

/// 生效的热词：自带的去掉玩家删的，加上玩家加的（自带的在前）。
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

/// 一张生效的热词表 → 玩家加了哪些、删了哪些自带的。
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

// ---------------------------------------------------------------- 旧的游戏配置

/// 旧的游戏配置（`profiles/*.json`、`.kprofile` 里的 `profile.json`）里的一个频道。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OldChannel {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub open_chat_key: Option<String>,
    #[serde(default)]
    pub text_prefix: Option<String>,
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub console_command: Option<String>,
}

/// 旧的控制台通道。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OldConsole {
    #[serde(default)]
    pub cfg_dir: String,
    #[serde(default)]
    pub trigger_key: Option<String>,
}

/// 旧的游戏配置里的聊天键那几项（都没写的 = 这个文件没有聊天键）。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OldChat {
    #[serde(default)]
    pub open_chat_key: Option<String>,
    #[serde(default)]
    pub send_key: Option<String>,
    #[serde(default)]
    pub pre_open_delay_ms: Option<u64>,
    #[serde(default)]
    pub pre_paste_delay_ms: Option<u64>,
    #[serde(default)]
    pub pre_send_delay_ms: Option<u64>,
    #[serde(default)]
    pub prefer_clipboard_paste: Option<bool>,
    #[serde(default)]
    pub channels: Option<Vec<OldChannel>>,
    #[serde(default)]
    pub console_chat: Option<OldConsole>,
    #[serde(default)]
    pub hotwords: Option<Vec<String>>,
    #[serde(default)]
    pub removed_builtin_hotwords: Option<Vec<String>>,
    #[serde(default)]
    pub chat_region: Option<Region>,
}

/// 旧的聊天键换成游戏库的按键数据。旧的收得比插件标准宽（每个等待最多 5 秒），超出的压到规矩里，`clamped` 是压过的（给
/// 升级说明）；频道 id、名字不合规的那个频道去掉。换完还不合规是 Err。没有聊天键是 Ok(None)。
pub(crate) fn keys_from_old(old: &OldChat) -> Result<Option<(KeySequence, bool)>, String> {
    if old.open_chat_key.is_none() && old.send_key.is_none() {
        return Ok(None);
    }
    let delay = |v: Option<u64>| v.unwrap_or(0).min(MAX_DELAY_MS as u64) as u32;
    let mut delays = [
        delay(old.pre_open_delay_ms),
        delay(old.pre_paste_delay_ms),
        delay(old.pre_send_delay_ms),
    ];
    let given = [
        old.pre_open_delay_ms.unwrap_or(0),
        old.pre_paste_delay_ms.unwrap_or(0),
        old.pre_send_delay_ms.unwrap_or(0),
    ];
    // 加起来超了：从发送前的等待开始往下压
    for i in (0..3).rev() {
        let total: u32 = delays.iter().sum();
        if total < MAX_TOTAL_MS {
            break;
        }
        let over = total - (MAX_TOTAL_MS - 1);
        delays[i] -= over.min(delays[i]);
    }
    let clamped = delays.iter().zip(given).any(|(d, g)| *d as u64 != g);
    let mut channels: Vec<ChatChannel> = Vec::new();
    for c in old.channels.clone().unwrap_or_default() {
        let label = c.display_name.trim().to_string();
        if label.is_empty() || channels.iter().any(|x| x.id == c.id) {
            continue;
        }
        channels.push(ChatChannel {
            id: c.id.clone(),
            label,
            open: c.open_chat_key.clone().filter(|k| !k.is_empty()),
            prefix: c.text_prefix.clone().filter(|p| !p.is_empty()),
            default: c.default && !channels.iter().any(|x| x.default),
            console: c.console_command.clone().filter(|c| !c.is_empty()),
        });
    }
    let keys = KeySequence {
        open: old.open_chat_key.clone().unwrap_or_default(),
        send: old.send_key.clone().unwrap_or_default(),
        pre_open_ms: delays[0],
        pre_paste_ms: delays[1],
        pre_send_ms: delays[2],
        paste: old.prefer_clipboard_paste.unwrap_or(false),
        channels,
        console: old.console_chat.as_ref().map(|c| ConsoleKeys {
            cfg_dir: c.cfg_dir.clone(),
            trigger_key: c.trigger_key.clone().unwrap_or_else(|| "F23".into()),
        }),
    };
    // 频道 id 不合规的去掉再查一次（旧的游戏配置不查频道 id 的写法）
    let mut keys = keys;
    if check_keys(&keys).is_err() {
        let bare = KeySequence {
            channels: Vec::new(),
            ..keys.clone()
        };
        keys.channels.retain(|c| {
            let one = KeySequence {
                channels: vec![c.clone()],
                ..bare.clone()
            };
            check_keys(&one).is_ok()
        });
        if !keys.channels.is_empty() && !keys.channels.iter().any(|c| c.default) {
            keys.channels[0].default = true;
        }
    }
    check_keys(&keys)?;
    Ok(Some((keys, clamped)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自带的数据都合插件标准的规矩；每个自带游戏都有一份，加上没对上游戏时那一份。
    #[test]
    fn builtin_data_is_valid() {
        let chat = builtin_chat();
        for (id, keys) in &chat {
            check_keys(keys).unwrap_or_else(|e| panic!("{id}: {e}"));
        }
        let mut ids: Vec<&str> = chat.keys().map(String::as_str).collect();
        ids.sort();
        assert_eq!(ids, ["*", "cs2", "dota2", "genshin", "lol", "zzz"]);
        for id in ["lol", "dota2", "cs2", "genshin", "zzz"] {
            let words = builtin_hotwords(id);
            assert!(!words.is_empty(), "{id}");
            assert_eq!(
                tidy_hotwords(&words).unwrap(),
                words,
                "{id}：没有重复、空的"
            );
        }
        assert!(builtin_hotwords(ANY).is_empty());
    }

    /// 旧的聊天键：等待压进规矩，坏的频道去掉，没有聊天键的是 None。
    #[test]
    fn old_chat_keys_are_brought_into_the_rules() {
        let old: OldChat = serde_json::from_value(serde_json::json!({
            "openChatKey": "Enter", "sendKey": "Enter",
            "preOpenDelayMs": 5000, "prePasteDelayMs": 20, "preSendDelayMs": 4000,
            "channels": [
                {"id": "team", "displayName": "队伍", "default": true},
                {"id": "Bad Id", "displayName": "坏的"},
                {"id": "all", "displayName": "所有人", "openChatKey": "Shift+Enter", "default": true}
            ]
        }))
        .unwrap();
        let (keys, clamped) = keys_from_old(&old).unwrap().unwrap();
        assert!(clamped);
        assert!(keys.pre_open_ms <= MAX_DELAY_MS && keys.pre_send_ms <= MAX_DELAY_MS);
        assert!(keys.pre_open_ms + keys.pre_paste_ms + keys.pre_send_ms < MAX_TOTAL_MS);
        let ids: Vec<&str> = keys.channels.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["team", "all"]);
        assert_eq!(keys.channels.iter().filter(|c| c.default).count(), 1);
        assert!(keys_from_old(&OldChat::default()).unwrap().is_none());
    }
}
