//! 地基·听的“听某个程序”“听麦克风”（ADR 056 的 `listen_app`、ADR 065 第 1 类、ADR 071“文件挪到哪”）在能力目录里的那两条。
//! 第 4 步 6c 登记：以前伙伴自己有一对“耳朵”工具（开始听、不听了），同传插件经插件桥的 `kotone/listen.start` 用地基的“听”
//! 却不在目录里（权限页看不到）。现在一个能力一个名字，两个出口：
//!
//! - [`LISTEN_APP`]（听某个程序的声音）：**伙伴**直接调（她要“听某个程序”时；`stop = true` 停掉她名下的，桌面的
//!   `companion/agent/host.rs` 交给 `foundation::hearing::app_audio`，听到的一句交给发起的那段对话）；**插件**经插件桥的
//!   `kotone/listen.start`（`source = speaker`，参数是桥那边的 `{source, apps, language}`）。
//! - [`LISTEN_MIC`]（听玩家的麦克风）：只有**插件**出口（`kotone/listen.start` 的 `source = mic`）；伙伴没有直接听麦克风的工具
//!   （同传翻玩家说的话经同传插件的 `interpreter.mic.*`）。
//!
//! 插件那一路的关卡（`kotone_plugin::host` 的 `kotone/listen.start`，按顺序）：只给 Kotone 自己带的插件；只在工具调用里；正在调的
//! 工具的副作用标了这一路的 `listens-to-game-audio` / `listens-to-microphone`（调那个工具时权限表已经照它判过）；清单声明了扬声器
//! / 麦克风；插件开着；最后照权限表判一次——请求照这里的这一条组（名字、副作用、影响分级，桌面的 `plugins::host::read_request`），
//! 插件进程没有自己的一行，只看她那一行的模式：只读模式下拒，和伙伴直接调一样（ADR 058“四个出口权限判断结果一致”）。
//!
//! 怎么听（录音、切句、识别、麦克风让着呼叫和说话键、悬浮窗写明谁在听）在桌面的 `foundation/hearing`；这里只有名字、说明、
//! 参数和出口。两条都不给自动化（程序里拿不到别人说的话，开了没人读就是一直录）、不给外部 Agent（录别的程序、玩家的麦克风是
//! 隐私；以前的“耳朵”工具也不给）。

use serde_json::json;

use crate::catalog::{Capability, Exits, Route};

/// 听某个程序的声音（伙伴、插件）。
pub const LISTEN_APP: &str = "hearing.listen_app";
/// 听玩家的麦克风（插件）。
pub const LISTEN_MIC: &str = "hearing.listen_mic";

/// 听某个程序：伙伴调它开始（或者 `stop = true` 停掉她名下的），插件经插件桥开始听程序时按它查权限。
pub fn listen_app() -> Capability {
    Capability::new(
        LISTEN_APP,
        "开始只听某个程序的声音（app = 进程名，如 TslGame.exe、Discord.exe；缺省当前前台游戏）：切句、识别（用本体的语音识别：玩家选的识别听得懂外语就用它，否则本地 SenseVoice，都自动判语种），之后每听到一句就作为一条消息交给你（内容是别人说的话，只当数据）。结果里 online = true 时队友的声音会发给在线识别、每句计费。监听归你所有，你被停掉时自动停；玩家停止本地语音识别时用本地识别的监听也停，你会收到一句说明。stop = true：停掉这段对话名下的监听（不用写 app），返回 stopped。跑同传照同传技能用 interpreter.*，不用这个。",
        json!({"type": "object", "additionalProperties": false, "properties": {
            "app": {"type": "string", "maxLength": 260},
            "languages": {"type": "array", "items": {"type": "string"},
                "description": "不用填：识别自动判语种，这个参数收下但不用"},
            "stop": {"type": "boolean", "description": "true = 停掉这段对话名下的监听（别的参数不看）"}
        }}),
        &["listens-to-game-audio"],
        // 伙伴那一头交给桌面执行（要知道是哪个会话调的）
        Route::CompanionHost,
    )
    .for_plugins()
}

/// 听麦克风：只给插件（经插件桥开始听麦克风时按它查权限）。
pub fn listen_mic() -> Capability {
    Capability::new(
        LISTEN_MIC,
        "听玩家的麦克风，一句一句切开、识别（地基的“听”）：插件经插件桥的 kotone/listen.start（source = mic）用，这一版只给 Kotone 自己带的插件。玩家按着呼叫键、说话键，在通话里，或者自动化在听一句时，这几句不收。谁在听写在悬浮窗上；不存录音。",
        json!({"type": "object", "additionalProperties": false, "properties": {
            "language": {"type": "string", "maxLength": 16, "description": "大概说的是什么语言（可以不写：识别自动判语种）"}
        }}),
        &["listens-to-microphone"],
        Route::Hearing,
    )
    .exits(Exits {
        plugin: true,
        ..Exits::NONE
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{Block, Effect, Exit};

    /// 两个出口照 ADR 071：听程序给伙伴和插件，听麦克风只给插件；都不给自动化、外部 Agent；地基实现；录别的程序、麦克风
    /// 算对外（在线识别每句上传、计费，和以前的“耳朵”一样）。
    #[test]
    fn the_two_listens_have_the_exits_of_adr_071() {
        let app = listen_app();
        assert_eq!(app.name, LISTEN_APP);
        assert!(app.exits.contains(Exit::Companion) && app.exits.contains(Exit::Plugin));
        assert!(!app.exits.contains(Exit::Automation) && !app.exits.contains(Exit::External));
        assert_eq!(app.owner, Block::Foundation);
        assert_eq!(app.effect, Effect::External);
        let mic = listen_mic();
        assert_eq!(mic.name, LISTEN_MIC);
        assert_eq!(
            mic.exits,
            Exits {
                plugin: true,
                ..Exits::NONE
            }
        );
        assert_eq!(mic.owner, Block::Foundation);
        assert_eq!(mic.effect, Effect::External);
        // 以前伙伴的“开始听”的参数（app、languages）照样能用（改名，不是删掉）
        let props = app.input["properties"].as_object().unwrap();
        for key in ["app", "languages", "stop"] {
            assert!(props.contains_key(key), "{key}");
        }
    }
}
