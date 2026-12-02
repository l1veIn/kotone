//! 发到哪个游戏、怎么发的一行发法（注入器要的样子）：认出来的游戏（名字、进程名）加上插件给的按键数据（聊天键、时序、频道、
//! 控制台通道），由 [`crate::output::method::ChatKeys::wire`] 拼成。
//!
//! 以前这是“游戏配置”（存 `~/.kotone/profiles`）的一部分；ADR 069 把游戏配置拆散——认游戏、启动、图标进游戏库，
//! 聊天方法是插件给的数据（没有专门插件的游戏由游戏库给）——第 4 期删了游戏配置，这里只剩注入器发一行要的那几项（不存盘、
//! 不写任何游戏 id）。

/// 聊天频道（ADR-008）：一个游戏可有多个聊天频道，各有独立发送策略。
/// 频道切换按声明顺序循环；`default` 标记默认频道（缺省取第一个）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelSpec {
    /// 语义 id（如 "team" / "all"）：跨游戏复用，切换热键与悬浮窗都按 id 工作
    pub id: String,
    /// 悬浮窗展示名（如「队伍」「所有人」；措辞由按键数据定，不硬编码）
    pub display_name: String,
    /// 按键策略：该频道专属的开聊天框键（如 Shift+Enter）；None = 沿用默认的开聊天框键
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_chat_key: Option<String>,
    /// 前缀策略：发送文本前拼接的前缀（如 "/all "）；与 openChatKey 独立，
    /// 两者可同时设置（先按专属键开框、再发带前缀文本）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_prefix: Option<String>,
    /// 默认频道标记；多个标记时取第一个，全无标记时取列表首项
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    /// 走控制台通道时这个频道用的命令（ADR 032 决定 3）：只能是 `say_team`（队伍）或 `say`（所有人）。
    /// None = 这个频道只走键盘。没有控制台通道时不起作用。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_command: Option<String>,
}

/// 频道发送策略（解析结果）：开框键 + 文本前缀，全部落定无 Option
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelStrategy {
    pub id: String,
    pub display_name: String,
    pub open_chat_key: String,
    pub text_prefix: String,
    pub is_default: bool,
    /// 控制台通道的命令（`say_team` / `say`）；空 = 这个频道只走键盘。
    pub console_command: String,
}

/// Source 2 控制台通道（ADR 032 决定 3）：不开聊天框，把 `say_team "…"` 写进
/// `<cfgDir>/kotone_say.cfg`，再按一下触发键（玩家打开开关后，`autoexec.cfg` 里绑了
/// `exec kotone_say`）。只有实测通过的游戏，按键数据才带这一段（数据在插件里）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsoleChat {
    /// 游戏的 cfg 目录，相对 Steam 安装目录（例如 `game/<名字>/cfg`）。
    pub cfg_dir: String,
    /// 游戏里绑了 `exec kotone_say` 的键：F13–F23（F24 是 Kotone 探测钩子用的键）。
    #[serde(default = "default_console_trigger")]
    pub trigger_key: String,
}

fn default_console_trigger() -> String {
    "F23".into()
}

impl ConsoleChat {
    /// cfg 目录拆成路径段：只能是相对路径、只有普通段、最后一段是 `cfg`。
    pub fn cfg_dir_parts(&self) -> Result<Vec<&str>, String> {
        let parts: Vec<&str> = self
            .cfg_dir
            .split(['/', '\\'])
            .filter(|p| !p.is_empty())
            .collect();
        let normal = |p: &&str| {
            !matches!(*p, "." | "..")
                && !p.contains([':', '\r', '\n', '\0'])
                && p.trim() == *p
                && !p.ends_with('.')
        };
        if parts.is_empty()
            || parts.len() > 8
            || self.cfg_dir.starts_with(['/', '\\'])
            || !parts.iter().all(normal)
            || !parts.last().is_some_and(|p| p.eq_ignore_ascii_case("cfg"))
        {
            return Err(format!(
                "控制台通道的 cfg 目录无效：{}（要相对游戏安装目录、以 cfg 结尾，例如 game/<名字>/cfg）",
                self.cfg_dir
            ));
        }
        Ok(parts)
    }

    /// 触发键是不是 F13–F23。
    pub fn trigger_key_valid(&self) -> bool {
        let key = self.trigger_key.trim().to_ascii_lowercase();
        key.strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (13..=23).contains(&n))
            && !key.contains('+')
    }
}

/// 发一行游戏聊天的发法：哪个游戏（认出来的）、按什么键（插件给的）。空的开聊天框键或发送键表示跳过对应注入阶段。
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTarget {
    /// 游戏 id（游戏库认出来的；没对上游戏时是 [`crate::known_games::NO_GAME_ID`]）。
    pub id: String,
    pub display_name: String,
    /// 认这个游戏的进程名（控制台通道按它找游戏的安装目录）。
    #[serde(default)]
    pub process_names: Vec<String>,
    pub open_chat_key: String,
    pub send_key: String,
    pub pre_open_delay_ms: u32,
    pub pre_paste_delay_ms: u32,
    pub pre_send_delay_ms: u32,
    /// false = Unicode 逐字（不污染剪贴板）；true = 剪贴板粘贴
    pub prefer_clipboard_paste: bool,
    /// 聊天频道列表（ADR-008；空 = 单频道游戏，从 openChatKey 合成默认频道）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ChannelSpec>,
    /// Source 2 控制台通道（ADR 032 决定 3）；None = 只走键盘。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_chat: Option<ConsoleChat>,
}

impl ChatTarget {
    /// 有效频道列表（ADR-008）：channels 为空时从 openChatKey 合成单个
    /// 默认频道（单频道游戏行为零变化）；返回顺序 = 声明顺序（循环切换顺序）。
    pub fn channels_effective(&self) -> Vec<ChannelStrategy> {
        if self.channels.is_empty() {
            return vec![ChannelStrategy {
                id: "default".into(),
                display_name: self.display_name.clone(),
                open_chat_key: self.open_chat_key.clone(),
                text_prefix: String::new(),
                is_default: true,
                console_command: String::new(),
            }];
        }
        let default_idx = self.channels.iter().position(|c| c.default).unwrap_or(0);
        self.channels
            .iter()
            .enumerate()
            .map(|(i, c)| ChannelStrategy {
                id: c.id.clone(),
                display_name: c.display_name.clone(),
                open_chat_key: c
                    .open_chat_key
                    .clone()
                    .unwrap_or_else(|| self.open_chat_key.clone()),
                text_prefix: c.text_prefix.clone().unwrap_or_default(),
                is_default: i == default_idx,
                console_command: c.console_command.clone().unwrap_or_default(),
            })
            .collect()
    }

    /// 发送用的发法（ADR-008 / ADR 032）：开聊天框键换成这个频道的，并把这个频道标成默认频道，
    /// 注入器按 `channel_strategy(None)` 取到的就是这个频道（控制台通道据此选 `say` / `say_team`）。
    pub fn for_channel(&self, strategy: &ChannelStrategy) -> ChatTarget {
        let mut wire = self.clone();
        wire.open_chat_key = strategy.open_chat_key.clone();
        if wire.channels.iter().any(|c| c.id == strategy.id) {
            for channel in &mut wire.channels {
                channel.default = channel.id == strategy.id;
            }
        }
        wire
    }

    /// 按 id 解析频道策略；None / 未知 id → 默认频道（发送路径的兜底）
    pub fn channel_strategy(&self, id: Option<&str>) -> ChannelStrategy {
        let channels = self.channels_effective();
        if let Some(id) = id {
            if let Some(s) = channels.iter().find(|c| c.id == id) {
                return s.clone();
            }
        }
        channels
            .into_iter()
            .find(|c| c.is_default)
            .expect("channels_effective 至少含一个默认频道")
    }

    /// 循环切换的下一个频道 id（ADR-008：按声明顺序循环，从默认频道的下一个开始）。
    /// 当前 id 缺失/未知（如换了游戏后的残留）→ 默认频道的下一个。
    /// 单频道返回 None（调用方据此让切换键无操作）。
    pub fn next_channel_id(&self, current: Option<&str>) -> Option<String> {
        let channels = self.channels_effective();
        if channels.len() < 2 {
            return None;
        }
        let cur_idx = current.and_then(|id| channels.iter().position(|c| c.id == id));
        let base = match cur_idx {
            Some(i) => i,
            None => channels.iter().position(|c| c.is_default).unwrap_or(0),
        };
        Some(channels[(base + 1) % channels.len()].id.clone())
    }

    /// 测试用：一个“回车 → 打字 → 回车”、时序 20 / 20 / 100、逐字打的游戏（以前内置“通用”配置的值）。
    pub fn plain(id: &str, name: &str, processes: &[&str]) -> Self {
        Self {
            id: id.into(),
            display_name: name.into(),
            process_names: processes.iter().map(|p| p.to_string()).collect(),
            open_chat_key: "Enter".into(),
            send_key: "Enter".into(),
            pre_open_delay_ms: 20,
            pre_paste_delay_ms: 20,
            pre_send_delay_ms: 100,
            prefer_clipboard_paste: false,
            channels: Vec::new(),
            console_chat: None,
        }
    }

    /// 测试用：[`Self::plain`] 加上“队伍（回车，默认）/ 所有人（Shift+回车）”两个频道（以前内置英雄联盟配置的频道）。
    pub fn two_channels(id: &str, name: &str, processes: &[&str]) -> Self {
        Self {
            channels: vec![
                ChannelSpec {
                    id: "team".into(),
                    display_name: "队伍".into(),
                    open_chat_key: None,
                    text_prefix: None,
                    default: true,
                    console_command: None,
                },
                ChannelSpec {
                    id: "all".into(),
                    display_name: "所有人".into(),
                    open_chat_key: Some("Shift+Enter".into()),
                    text_prefix: None,
                    default: false,
                    console_command: None,
                },
            ],
            ..Self::plain(id, name, processes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_effective_empty_channels_synthesizes_default() {
        let g = ChatTarget::plain("any", "通用", &[]);
        let ch = g.channels_effective();
        assert_eq!(ch.len(), 1);
        assert!(ch[0].is_default);
        assert_eq!(ch[0].open_chat_key, g.open_chat_key);
        assert_eq!(ch[0].text_prefix, "");
        assert_eq!(g.next_channel_id(None), None, "单频道游戏不可切换");
    }

    #[test]
    fn channel_strategy_falls_back_to_default() {
        let game = ChatTarget::two_channels("game-a", "游戏 A", &["a.exe"]);
        assert_eq!(game.channel_strategy(None).id, "team");
        assert_eq!(
            game.channel_strategy(Some("ghost")).id,
            "team",
            "未知 id 回落默认"
        );
        assert_eq!(
            game.channel_strategy(Some("all")).open_chat_key,
            "Shift+Enter"
        );
        assert_eq!(
            game.channel_strategy(Some("team")).open_chat_key,
            "Enter",
            "默认频道沿用默认开框键"
        );
    }

    #[test]
    fn next_channel_cycles_in_declaration_order() {
        let game = ChatTarget::two_channels("game-a", "游戏 A", &["a.exe"]);
        // 无当前频道（= 位于默认）→ 默认的下一个
        assert_eq!(game.next_channel_id(None).as_deref(), Some("all"));
        assert_eq!(game.next_channel_id(Some("all")).as_deref(), Some("team"));
        assert_eq!(game.next_channel_id(Some("team")).as_deref(), Some("all"));
        // 未知 id（换了游戏后的残留）→ 默认的下一个
        assert_eq!(game.next_channel_id(Some("ghost")).as_deref(), Some("all"));
    }

    #[test]
    fn channel_prefix_strategy_uses_default_open_key() {
        // 前缀策略：未声明 openChatKey 的频道沿用默认开框键
        let mut p = ChatTarget::plain("any", "通用", &[]);
        p.channels = vec![
            ChannelSpec {
                id: "team".into(),
                display_name: "队伍".into(),
                open_chat_key: None,
                text_prefix: None,
                default: true,
                console_command: None,
            },
            ChannelSpec {
                id: "all".into(),
                display_name: "所有人".into(),
                open_chat_key: None,
                text_prefix: Some("/all ".into()),
                default: false,
                console_command: None,
            },
        ];
        let s = p.channel_strategy(Some("all"));
        assert_eq!(s.open_chat_key, p.open_chat_key);
        assert_eq!(s.text_prefix, "/all ");
        assert!(!s.is_default);
        assert_eq!(s.console_command, "");
    }

    #[test]
    fn console_chat_fields_round_trip_and_default_trigger() {
        let json = r#"{"id":"d","displayName":"游戏 D","processNames":["d.exe"],
            "openChatKey":"Enter","sendKey":"Enter","preOpenDelayMs":20,
            "prePasteDelayMs":20,"preSendDelayMs":100,"preferClipboardPaste":false,
            "channels":[{"id":"team","displayName":"队伍","default":true,"consoleCommand":"say_team"}],
            "consoleChat":{"cfgDir":"game/d/cfg"}}"#;
        let p: ChatTarget = serde_json::from_str(json).unwrap();
        let console = p.console_chat.clone().unwrap();
        assert_eq!(console.trigger_key, "F23");
        assert_eq!(console.cfg_dir_parts().unwrap(), vec!["game", "d", "cfg"]);
        assert!(console.trigger_key_valid());
        assert_eq!(p.channel_strategy(None).console_command, "say_team");
        let back = serde_json::to_value(&p).unwrap();
        assert_eq!(back["consoleChat"]["cfgDir"], "game/d/cfg");
        assert_eq!(back["channels"][0]["consoleCommand"], "say_team");
        // 没有这一段的序列化后也没有这些键
        let plain =
            serde_json::to_value(ChatTarget::two_channels("game-a", "游戏 A", &["a.exe"])).unwrap();
        assert!(plain.get("consoleChat").is_none());
        assert!(plain["channels"][0].get("consoleCommand").is_none());
    }

    #[test]
    fn console_chat_validation_rejects_unsafe_values() {
        let bad_dirs = [
            "",
            "/game/d/cfg",
            "C:/d/cfg",
            "game/../cfg",
            "game/d",
            "game/d/cfg\n",
            "a/b/c/d/e/f/g/h/cfg",
        ];
        for dir in bad_dirs {
            let console = ConsoleChat {
                cfg_dir: dir.into(),
                trigger_key: "F23".into(),
            };
            assert!(
                console.cfg_dir_parts().is_err(),
                "cfg dir {dir:?} must be rejected"
            );
        }
        for key in ["F24", "F12", "Enter", "Shift+F23", "F"] {
            let console = ConsoleChat {
                cfg_dir: "game/c/cfg".into(),
                trigger_key: key.into(),
            };
            assert!(
                !console.trigger_key_valid(),
                "trigger {key} must be rejected"
            );
        }
        let console = ConsoleChat {
            cfg_dir: "game\\c\\cfg".into(),
            trigger_key: "f13".into(),
        };
        assert!(console.cfg_dir_parts().is_ok());
        assert!(console.trigger_key_valid());
    }
}
