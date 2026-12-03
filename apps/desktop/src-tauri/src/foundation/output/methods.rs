//! 方法登记（ADR 061“入口和方法”）在桌面端：三个入口共用的那一份。规则（入口 + 游戏 + 场景、先后、玩家按游戏改）在
//! `kotone_core::output::method`；这里照**现在的来源**登记（第 2 步，插件桥做好以后改由插件经桥的 `[[methods]]` 登记，
//! ADR 065）：
//!
//! - 本体内置的：截屏识别 `screen`（`game_chat.read`）。发聊天的按键（以前本体的按键发法 `keys`、控制台通道 `console`）
//!   ADR 069 第 2 期下半起是游戏库插件经桥登记的按键数据（下面的 [`current`]；地基不写死“回车 → 打字 → 回车”，原则 6）；
//! - 内置插件清单里的 `[[send_to_game]]`：那个游戏客户端的聊天接口（英雄联盟，选人阶段；`lol/client`）；
//! - 插件桥新宿主里插件清单的 `[[methods]]`（ADR 065 第 3 期，[`current`]）：按键数据由地基照着按，工具由宿主回调
//!   （`plugins::host::call_method`）。游戏语音插件的 `game-voice.say`（`game_voice.say` 的方法）第 4 步 3b 起也在这里：入口回调
//!   期间桥借给它合成她的声音（以前是老插件表的 `voice_chat.say`，这里写死的一行 `PLUGIN_TOOL_METHODS` 删掉了）。
//!
//! “玩家按游戏改方法”这一期只有数据（设置 `gameMethods`）和判断，没有界面（位置 ADR 069 定）。

use std::sync::{Arc, OnceLock};

use kotone_core::output::method::{Method, MethodTable};
use kotone_plugin_api::Plugin;

/// 从内置插件表建（只认内置插件）。插件没装的那一项不登记。第三方插件（玩家 `mcp.json` 里的，ADR 065 第 5 期起在插件桥的
/// 新宿主里）0.2 清单里声明的 `[[methods]]` 不在这里：玩家给它打开了“接管入口方法”才进方法表（ADR 067 第 3 期，
/// `plugins::host::third_party_method_open`，单独一个开关，不跟第二档绑）。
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
    table
}

/// 全进程一份（本体内置的、老来源登记的）。
pub fn table() -> &'static MethodTable {
    static TABLE: OnceLock<MethodTable> = OnceLock::new();
    TABLE.get_or_init(|| build(crate::plugins::plugins::registry()))
}

/// 现在的方法登记：[`table`] 加上插件桥新宿主里插件现在登记着的（ADR 065 第 3 期：插件停了、出错了、被关了就撤掉，
/// 所以每次挑方法时现取；第三方插件的不在里面，见 [`build`]）。同一个入口里 id 已经有的以先登记的为准。
pub fn current() -> MethodTable {
    table().clone().with(live())
}

/// 每次挑方法时现取的那几个：插件桥新宿主里登记着的，加上游戏库没在跑时经游戏库关着时的数据退路（待玩家定）读的游戏库按键数据（`fallback_methods`：
/// 锚点第 68 行与原则 6 的取舍待玩家定，进度日志 1c；游戏库在跑时是空的，不会两份）。
pub fn live() -> Vec<Method> {
    let mut methods = crate::plugins::host::methods();
    methods.extend(crate::plugins::game_library::library::fallback_methods());
    methods
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::output::method::{
        MethodChoices, Scene, Source, GAME_CHAT_READ, GAME_CHAT_SEND, GAME_VOICE_SAY, SCREEN,
    };

    /// ADR 065 第 3 期：新宿主里还没有登记方法的插件（内置插件第 4 步才迁；ADR 069 第 1 期迁过来的游戏库没有方法），现在的方法
    /// 登记和以前一样（玩家看到的不变）。
    #[test]
    fn the_current_table_is_today_s_while_the_new_host_is_empty() {
        assert_eq!(current(), *table());
    }

    /// 照现在的来源登记：英雄联盟客户端（选人阶段）是英雄联盟插件的；读游戏聊天是本体的截屏识别。游戏语音的方法第 4 步 3b 起由
    /// 插件经桥登记（插件开着才有，[`current`] 现取），老来源这一份里没有了（以前这里断言有 `game-voice/voice_chat.say`）。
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
        // 发聊天的按键不是本体的了（游戏库经桥登记，ADR 069 第 2 期下半）
        assert_eq!(ids(GAME_CHAT_SEND), ["lol/client"]);
        assert_eq!(ids(GAME_CHAT_READ), [SCREEN]);
        assert!(ids(GAME_VOICE_SAY).is_empty(), "游戏语音的方法经插件桥登记");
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
        // 缺省（玩家没改）：选人阶段的英雄联盟走客户端接口，对局里没有本体的方法（按键数据在游戏库，插件桥登记）；游戏语音的
        // 也在插件桥（插件关着时没有方法，入口回执“游戏语音没开”）
        let none = MethodChoices::new();
        let pick = |entry, game, scene| {
            t.pick(entry, game, scene, &none, |_| true)
                .map(|m| m.id.as_str())
        };
        assert_eq!(
            pick(GAME_CHAT_SEND, Some("lol"), Some(Scene::ChampSelect)),
            Some("lol/client")
        );
        assert_eq!(pick(GAME_CHAT_SEND, Some("lol"), Some(Scene::InGame)), None);
        assert_eq!(pick(GAME_VOICE_SAY, None, None), None);
        assert_eq!(pick(GAME_CHAT_READ, Some("cs2"), None), Some(SCREEN));
    }
}
