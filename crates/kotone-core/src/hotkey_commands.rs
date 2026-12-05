//! 命令（ADR 040 D1）：能绑热键的一件事。只剩本体自己的两个（ADR 063：呼叫键、停下热键，[`core_commands`]）；插件清单里的
//! `[[commands]]` ADR 068 收尾（第 9c 期）删了（英雄联盟的四条一键喊话第 4 步 8b-3 成了它自带的自动化，绑在上面的键升级时搬过去）。
//!
//! 完整名是 `<来源>.<命令 id>`，来源只有 `kotone`（`kotone.call`）。热键表里绑的就是完整名（`hotkeys.bindings[].command`，见
//! [`crate::hotkey_bindings`]）；以前插件的命令名（`lol.shout-enemy-flash`）这个版本认不得，热键表里列成“找不到”、不登记。
//!
//! 新装时的两个默认键写在本体的默认设置里（[`crate::hotkey_bindings::DEFAULT_BINDINGS`]）。

use serde::{Deserialize, Serialize};

/// 本体命令的来源。
pub const CORE_SOURCE: &str = "kotone";

/// 按一下还是按住。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CommandKind {
    /// 按一下：只在按下时调一次。
    #[default]
    Press,
    /// 按住：按下、松开各调一次（按物理顺序）。
    Hold,
}

/// 按下还是松开（hold 命令两个都有，press 命令只有按下）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Press,
    Release,
}

/// 一个可以绑热键的命令。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all(serialize = "camelCase"))]
pub struct CommandSpec {
    /// 来源里唯一（小写字母、数字、连字符）：`call`、`stop`。
    pub id: String,
    /// 名字（热键表里那一行叫什么；中文，给她和外部 Agent，界面用 messages）。
    pub name: String,
    /// 一句话：按了做什么。
    pub description: String,
    #[serde(default)]
    pub kind: CommandKind,
}

impl CommandSpec {
    fn new(id: &str, name: &str, description: &str) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            kind: CommandKind::Press,
        }
    }
}

/// 本体自己的命令（来源 `kotone`）：只剩呼叫键和停下（ADR 063 第 2 期删了“启动 / 停止本地语音识别”，加载 / 卸下本地识别在
/// 托盘和模型页上点）。叫她带一句话（快捷指令）是呼叫键带 `say`（[`crate::hotkey_custom`]）；停下热键和 Esc 是固定的系统键。
pub fn core_commands() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new(
            "call",
            "呼叫键",
            "按一下她就在气泡里听你说；通话中再按一次挂断",
        ),
        CommandSpec::new(
            "stop",
            "停下热键",
            "立刻停下她正在做的事和所有自动化，按住的键一起松开",
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey_bindings::{CMD_CALL, CMD_STOP};
    use crate::hotkey_options::is_voice_command;

    /// ADR 063：命令只剩呼叫键和停下热键（启停本地识别删了；插件的 `[[commands]]` ADR 068 收尾删了）。要听一句的只有呼叫键
    /// （第 9c 期以前是命令自己的 `listens`，现在照 [`is_voice_command`]），停下在识别没跑时也要能用。
    #[test]
    fn core_commands_are_the_kotone_ones_in_the_legacy_table() {
        let names: Vec<String> = core_commands()
            .iter()
            .map(|c| format!("{CORE_SOURCE}.{}", c.id))
            .collect();
        assert_eq!(names, vec![CMD_CALL, CMD_STOP], "ADR 063：启停本地识别删了");
        let listens: Vec<bool> = names.iter().map(|n| is_voice_command(n)).collect();
        assert_eq!(listens, vec![true, false]);
        assert!(core_commands().iter().all(|c| c.kind == CommandKind::Press));
    }
}
