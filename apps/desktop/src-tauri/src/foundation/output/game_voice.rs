//! 说到游戏语音里（ADR 061 的入口 `game_voice.say`）：照方法登记（[`super::methods`]）挑方法，在入口回调里调它。方法是游戏语音
//! 插件经插件桥登记的工具 `game-voice.say`（第 4 步 3b，ADR 068；以前是老插件表的 `voice_chat.say`）：入口回调本身不拿输入锁、
//! 按工具时限（`plugins::host::call_method`），回调里桥借给它合成她的声音一次（只合成入口给的这一句）。选中的方法失败了只回执
//! 失败，不换下一个。老宿主的插件登记的方法（现在没有）照旧走 `plugins::call`。
//!
//! 出口第 4 步 3b 打开（第 3 步待定第 25 条）：她（`companion/agent/host.rs`）、外部 Agent（工具服务交给桌面，
//! `foundation/catalog.rs` 的 `output_tool`）、自动化的 `tool("game_voice.say")`（`foundation/catalog.rs` 的 `call`）都经这里。
//! 游戏语音插件关着（没有方法）时回执说“游戏语音没开”。

use std::time::Instant;

use kotone_core::catalog::tool::ToolResult;
use kotone_core::catalog::Caller;
use kotone_core::input_lock::INPUT_LOCK_WAIT;
use kotone_core::output::method::{Method, MethodCall, MethodChoices, MethodTable, GAME_VOICE_SAY};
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
    // 现在在玩的游戏（游戏库的状态；ADR 069 第 4 期以前是“当前游戏配置”）
    let game = super::game_chat_read::method_game(super::game_chat_read::playing().as_ref());
    let method = pick(&super::methods::current(), &settings.game_methods, &game)?;
    // 方法用她的声音合成这一句：合成费用记给要说这句的那一方（ADR 067）
    kotone_core::usage::claim_speech_by(text, caller.clone());
    if let Some(plugin) = method
        .plugin_id()
        .filter(|p| crate::plugins::host::hosts(p))
    {
        // 插件桥新宿主里的插件：入口回调（只回执，不换下一个方法）
        let plugin = plugin.to_string();
        let reply = crate::plugins::host::call_method(MethodCall {
            method,
            caller,
            game: Some(game),
            args: json!({ "text": text }),
            wait_until: Instant::now() + INPUT_LOCK_WAIT,
            cancel: Default::default(),
        })
        .await
        .map_err(|failure| format!("{plugin}：{failure}"))?;
        let mut result = ToolResult::content(json!(reply.text));
        result.structured_content = reply.structured;
        return Ok(result);
    }
    let tool = method.tool.expect("pick 只交回工具方法");
    crate::plugins::plugins::call(app, &tool, &json!({ "text": text }), caller).await
}

/// 没有方法时的回执（游戏语音插件关着、没装）。
pub const NO_METHOD: &str =
    "游戏语音没开：在「插件」→「游戏语音」打开它（要先装虚拟麦克风 VB-CABLE），才能说给队友听";

/// 挑中的方法（要是插件的工具）。
fn pick(table: &MethodTable, choices: &MethodChoices, game: &str) -> Result<Method, String> {
    let method = table
        .pick(GAME_VOICE_SAY, Some(game), None, choices, |_| true)
        .ok_or(NO_METHOD)?;
    if method.tool.is_none() {
        return Err(format!("{} 不是插件的工具", method.id));
    }
    Ok(method.clone())
}

/// 挑中的方法是哪个插件工具（[`say`] 的判断那一半，测试直接调）。没有方法、挑中的不是工具都说清楚；只交回一个，不换下一个。
#[cfg(test)]
fn method_tool(table: &MethodTable, choices: &MethodChoices, game: &str) -> Result<String, String> {
    pick(table, choices, game).map(|m| m.tool.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::output::method::Method;

    /// 入口经方法登记挑方法：游戏语音插件经插件桥登记的 `game-voice.say`（第 4 步 3b 以前是老插件表的 `voice_chat.say`，从老来源
    /// 那一份里来；现在由新宿主登记，这里照它登记的样子放进表里）；玩家给这个游戏选了登记过的另一个方法就用它，选了没有的照先后；
    /// 没有方法（游戏语音没开）、方法不是工具都说清楚、不乱调。
    #[test]
    fn the_entry_picks_its_method_from_the_table() {
        let none = MethodChoices::new();
        assert!(
            method_tool(super::super::methods::table(), &none, "lol")
                .unwrap_err()
                .contains("游戏语音没开"),
            "游戏语音插件没在跑：没有方法"
        );
        let mut table = super::super::methods::table().clone();
        table
            .register(Method::plugin_tool(
                GAME_VOICE_SAY,
                "game-voice",
                "game-voice.say",
            ))
            .unwrap();
        assert_eq!(
            method_tool(&table, &none, "lol").as_deref(),
            Ok("game-voice.say")
        );
        table
            .register(Method::plugin_tool(GAME_VOICE_SAY, "demo", "demo.say"))
            .unwrap();
        table
            .register(Method::plugin(GAME_VOICE_SAY, "demo", "not-a-tool"))
            .unwrap();
        // 两个都是专门插件：照登记先后
        assert_eq!(
            method_tool(&table, &none, "lol").as_deref(),
            Ok("game-voice.say")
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
            Ok("game-voice.say")
        );
        assert_eq!(
            method_tool(&table, &choose("nope"), "lol").as_deref(),
            Ok("game-voice.say")
        );
        assert!(method_tool(&table, &choose("demo/not-a-tool"), "lol")
            .unwrap_err()
            .contains("不是插件的工具"));
        assert!(method_tool(&MethodTable::builtin(), &none, "lol")
            .unwrap_err()
            .contains("游戏语音没开"));
    }
}
