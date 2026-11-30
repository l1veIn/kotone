//! 方法登记（ADR 061“入口和方法”）在桌面端：三个入口共用的那一份。规则（入口 + 游戏 + 场景、先后、玩家按游戏改）在
//! `kotone_core::output::method`；这里照**现在的来源**登记（第 2 步，插件桥做好以后改由插件经桥的 `[[methods]]` 登记，
//! ADR 065）：
//!
//! - 本体内置的：按键发法 `keys`、控制台通道 `console`（`game_chat.send`），截屏识别 `screen`（`game_chat.read`）；
//! - 内置插件清单里的 `[[send_to_game]]`：那个游戏客户端的聊天接口（英雄联盟，选人阶段；`lol/client`）；
//! - 游戏语音插件的工具 `voice_chat.say`：`game_voice.say` 的方法（[`PLUGIN_TOOL_METHODS`]）。入口回调期间（调这个工具的
//!   那一次）宿主借给它合成她的声音（`plugins/gate.rs`，ADR 061 第 3 期）。
//!
//! “玩家按游戏改方法”这一期只有数据（设置 `gameMethods`）和判断，没有界面（位置 ADR 069 定）。

use std::sync::{Arc, OnceLock};

use kotone_core::output::method::{Method, MethodTable, GAME_VOICE_SAY};
use kotone_plugin_api::Plugin;

/// 插件的工具当方法（入口，插件 id，工具名）：照现在的来源接上，第 2 步只有游戏语音这一个。
pub const PLUGIN_TOOL_METHODS: &[(&str, &str, &str)] =
    &[(GAME_VOICE_SAY, "game-voice", "voice_chat.say")];

/// 从内置插件表建（只认内置插件：第三方插件拿不到入口的方法，ADR 041 D7）。插件没装的那一项不登记。
pub fn build(plugins: &[Arc<dyn Plugin>]) -> MethodTable {
    let mut table = MethodTable::builtin();
    for plugin in plugins {
        let manifest = plugin.manifest();
        for spec in &manifest.send_to_game {
            if let Err(e) = table.register(Method::chat_client(&manifest.id, &spec.game)) {
                kotone_core::log::log(&format!("methods: {e}"));
            }
        }
    }
    for (entry, plugin, tool) in PLUGIN_TOOL_METHODS {
        let installed = plugins
            .iter()
            .any(|p| p.manifest().id == *plugin && p.tools().iter().any(|t| t.name == *tool));
        if installed {
            table
                .register(Method::plugin_tool(entry, plugin, tool))
                .expect("插件的工具方法不重复");
        }
    }
    table
}

/// 全进程一份。
pub fn table() -> &'static MethodTable {
    static TABLE: OnceLock<MethodTable> = OnceLock::new();
    TABLE.get_or_init(|| build(crate::plugins::plugins::registry()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::output::method::{
        MethodChoices, Scene, Source, CONSOLE, GAME_CHAT_READ, GAME_CHAT_SEND, KEYS, SCREEN,
    };

    /// 照现在的来源登记：三个入口各有方法；英雄联盟客户端（选人阶段）是英雄联盟插件的；游戏语音的方法是插件的真工具。
    #[test]
    fn the_table_holds_today_s_methods() {
        let t = table();
        let ids = |entry: &str| -> Vec<&str> {
            t.all()
                .iter()
                .filter(|m| m.entry == entry)
                .map(|m| m.id.as_str())
                .collect()
        };
        assert_eq!(ids(GAME_CHAT_SEND), [KEYS, CONSOLE, "lol/client"]);
        assert_eq!(ids(GAME_CHAT_READ), [SCREEN]);
        assert_eq!(ids(GAME_VOICE_SAY), ["game-voice/voice_chat.say"]);
        let client = t.get(GAME_CHAT_SEND, "lol/client").unwrap();
        assert_eq!(client.source, Source::Plugin("lol".into()));
        assert_eq!(
            (client.games.as_slice(), client.scene),
            (&["lol".to_string()][..], Some(Scene::ChampSelect))
        );
        for method in t.all().iter().filter(|m| m.tool.is_some()) {
            let plugin = crate::plugins::plugins::registry()
                .iter()
                .find(|p| Some(p.manifest().id.as_str()) == method.plugin_id())
                .unwrap();
            assert!(
                plugin
                    .tools()
                    .iter()
                    .any(|t| Some(t.name.as_str()) == method.tool.as_deref()),
                "{method:?}"
            );
        }
        // 缺省（玩家没改）：选人阶段的英雄联盟走客户端接口，对局里按键；游戏语音走游戏语音插件
        let none = MethodChoices::new();
        let pick = |entry, game, scene| {
            t.pick(entry, game, scene, &none, |m| m.id != CONSOLE)
                .map(|m| m.id.as_str())
        };
        assert_eq!(
            pick(GAME_CHAT_SEND, Some("lol"), Some(Scene::ChampSelect)),
            Some("lol/client")
        );
        assert_eq!(
            pick(GAME_CHAT_SEND, Some("lol"), Some(Scene::InGame)),
            Some(KEYS)
        );
        assert_eq!(
            pick(GAME_VOICE_SAY, None, None),
            Some("game-voice/voice_chat.say")
        );
        assert_eq!(pick(GAME_CHAT_READ, Some("cs2"), None), Some(SCREEN));
    }
}
