//! 说到游戏语音里（ADR 061 的入口 `game_voice.say`）：照方法登记（[`super::methods`]）挑方法，在入口回调里调它。第 2 步的方法
//! 只有游戏语音插件的工具 `voice_chat.say`（用她的声音合成一次、送进虚拟麦克风）；调它的那一次宿主借给它合成她的声音
//! （`Host::synthesize`，只在入口回调里放行，`plugins/gate.rs`）。选中的方法失败了只回执失败，不换下一个。
//!
//! 出口照第 2 期关着（目录里 `game_voice.say` 不给任何出口）：她、外部 Agent、热键、插件页面照旧直接调方法 `voice_chat.say`，
//! 宿主认得出那是这个入口登记的方法（`methods::table().entry_of_tool`）。名字什么时候对外露、她的工具清单换不换成入口的名字，
//! 出口延到 065 / 068 方法经桥注册时再定（会改她的工具清单，玩家看得到；待玩家定）。

use kotone_core::catalog::Caller;
use kotone_core::output::method::{MethodChoices, MethodTable, GAME_VOICE_SAY};
use kotone_plugin_api::ToolResult;
use serde_json::json;
use tauri::{AppHandle, Manager};

/// 入口：照登记挑方法（玩家给当前游戏选过的 > 专门插件 > 游戏库 > 内置默认），把 `text` 交给它。
pub async fn say(app: &AppHandle, text: &str, caller: Caller) -> Result<ToolResult, String> {
    let settings = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    let game = super::game_chat_read::active_profile(&settings).id;
    let tool = method_tool(super::methods::table(), &settings.game_methods, &game)?;
    crate::plugins::plugins::call(app, &tool, &json!({ "text": text }), caller).await
}

/// 挑中的方法是哪个插件工具（[`say`] 的判断那一半，测试直接调）。没有方法、挑中的不是工具都说清楚；只交回一个，不换下一个。
fn method_tool(table: &MethodTable, choices: &MethodChoices, game: &str) -> Result<String, String> {
    let method = table
        .pick(GAME_VOICE_SAY, Some(game), None, choices, |_| true)
        .ok_or("没有能说到游戏语音里的方法（游戏语音插件没装）")?;
    method
        .tool
        .clone()
        .ok_or_else(|| format!("{} 不是插件的工具", method.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::output::method::Method;

    /// 入口经方法登记挑方法：照现在的来源是游戏语音插件的 `voice_chat.say`；玩家给这个游戏选了登记过的另一个方法就用它，
    /// 选了没有的照先后；没有方法、方法不是工具都说清楚、不乱调。
    #[test]
    fn the_entry_picks_its_method_from_the_table() {
        let none = MethodChoices::new();
        assert_eq!(
            method_tool(super::super::methods::table(), &none, "lol").as_deref(),
            Ok("voice_chat.say")
        );
        let mut table = super::super::methods::table().clone();
        table
            .register(Method::plugin_tool(GAME_VOICE_SAY, "demo", "demo.say"))
            .unwrap();
        table
            .register(Method::plugin(GAME_VOICE_SAY, "demo", "not-a-tool"))
            .unwrap();
        // 两个都是专门插件：照登记先后
        assert_eq!(
            method_tool(&table, &none, "lol").as_deref(),
            Ok("voice_chat.say")
        );
        let choose = |id: &str| {
            let mut choices = MethodChoices::new();
            choices
                .entry("lol".into())
                .or_default()
                .insert(GAME_VOICE_SAY.into(), id.into());
            choices
        };
        assert_eq!(
            method_tool(&table, &choose("demo/demo.say"), "lol").as_deref(),
            Ok("demo.say")
        );
        // 玩家只给英雄联盟选了：别的游戏照先后
        assert_eq!(
            method_tool(&table, &choose("demo/demo.say"), "cs2").as_deref(),
            Ok("voice_chat.say")
        );
        assert_eq!(
            method_tool(&table, &choose("nope"), "lol").as_deref(),
            Ok("voice_chat.say")
        );
        assert!(method_tool(&table, &choose("demo/not-a-tool"), "lol")
            .unwrap_err()
            .contains("不是插件的工具"));
        assert!(method_tool(&MethodTable::builtin(), &none, "lol")
            .unwrap_err()
            .contains("没有能说到游戏语音里的方法"));
    }
}
