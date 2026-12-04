//! 还在旧插件表里的那一层（第 4 步 8d-1，ADR 068）：外壳经旧契约 `kotone_plugin_api::Plugin` 用英雄联盟，这里把它接到插件
//! 自己的代码上——旧宿主包成插件自己的 [`crate::host::Host`]（[`LegacyHost`]），工具结果、截图识别、本地文字识别换成旧契约的
//! 类型，日志接到 Kotone 的日志文件。**8d-2b 上插件桥时整个文件删掉**（连同 `Cargo.toml` 里的 kotone-plugin-api、kotone-core）。
//!
//! 进程、命令行照旧问旧宿主：外壳的 `DesktopHost` 背后调插件自己的 [`crate::system`]（8d-1 从 kotone-platform-windows 搬来的），
//! 外壳测试里的替身也管得到。
//!
//! 第 4 步 8d-2a：插件别处只用自己的类型（工具的标记表 [`crate::tools`]、页面 [`crate::app::AppPage`]、聊天
//! [`crate::chat::ChatSend`] 这些），旧契约的类型只在这里换过去：旧清单（`legacy/plugin-0.1.toml`，[`manifest`]）、旧的工具清单
//! （照 0.2 清单 `plugin.toml` 的说明和参数、加上 [`crate::tools`] 的几张表拼出来，[`tool_specs`]；和 8d-2a 以前一字不差，
//! `tests/fixtures/068-8d-old-tools.json` 锁着）、页面资源（[`app_resource`]）、发到游戏。

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use kotone_plugin_api as api;
use serde_json::{Map, Value};

use crate::host::{BoxFuture, Host, LocalOcr, ScreenText, ToolResult};
use crate::LolPlugin;

/// 旧清单（`kotone_plugin_api` 的写法，旧插件表、外壳读；8d-2b 删）。
pub fn manifest() -> &'static api::Manifest {
    static MANIFEST: OnceLock<api::Manifest> = OnceLock::new();
    MANIFEST.get_or_init(|| {
        api::Manifest::parse(include_str!("legacy/plugin-0.1.toml"))
            .expect("plugins/lol/src/legacy/plugin-0.1.toml")
    })
}

/// 旧插件表里工具结果用哪个页面显示（旧地址；0.2 清单里是结果卡片 `result_card`）。
const OLD_TOOL_PAGES: &[(&str, &str)] = &[
    (crate::tools::TOOL_SCOUT, crate::pages::PAGE_MATCH),
    (crate::tools::TOOL_PLAYER, crate::pages::PAGE_PLAYER),
    (crate::tools::TOOL_GAME, crate::pages::PAGE_GAME),
    (
        crate::tools::TOOL_CHAMPION,
        crate::stats_tools::PAGE_CHAMPION,
    ),
    (crate::tools::TOOL_TIER, crate::stats_tools::PAGE_TIER),
    (crate::tools::TOOL_CHAMPIONS, crate::pages::PAGE_SETTINGS),
    (
        crate::tools::TOOL_AUGMENT_OCR,
        crate::pushes::PAGE_AUGMENT_OCR,
    ),
];

/// 旧插件表里的副作用标记（8d-2a 以前那一份，一字不差）：0.2 起 [`crate::tools::SIDE_EFFECTS`] 给下载识别模型补了
/// `downloads-model`（8d-2b 切过去时它从只读变成动本机），旧插件表这几天照旧。
fn old_side_effects(name: &str) -> &'static [&'static str] {
    match name {
        crate::tools::TOOL_CLIENT | crate::tools::TOOL_IMPORT => &["controls-game-client"],
        crate::tools::TOOL_SHOUT => &["input"],
        _ => &[],
    }
}

/// 旧插件表看到的工具（[`crate::tools::OLD_TOOLS`]，照这个顺序）：说明、参数来自 0.2 清单；谁看得到照 `visible_to`（她、自动化、
/// 外部 Agent 任一个 → Model，页面 → App）；要的开关、副作用、不可信、只给后台照 [`crate::tools`] 的几张表；页面照旧地址。
pub(crate) fn tool_specs() -> Vec<api::ToolSpec> {
    use kotone_plugin::manifest::Audience;
    let manifest = crate::plugin::manifest();
    crate::tools::OLD_TOOLS
        .iter()
        .map(|name| {
            let tool = manifest
                .tool(name)
                .unwrap_or_else(|| panic!("0.2 清单里没有 {name}"));
            let mut spec =
                api::ToolSpec::new(&tool.name, &tool.description, tool.input_schema.clone())
                    .needs(crate::tools::needs(name))
                    .side_effects(old_side_effects(name));
            if crate::tools::UNTRUSTED_TOOLS.contains(name) {
                spec = spec.untrusted();
            }
            if !crate::tools::BACKGROUND_ONLY.contains(name) {
                spec = spec.instant();
            }
            if let Some((_, page)) = OLD_TOOL_PAGES.iter().find(|(tool, _)| tool == name) {
                spec = spec.page(page);
            }
            let mut visibility = Vec::new();
            if tool.visible_to.iter().any(|a| {
                matches!(
                    a,
                    Audience::Companion | Audience::Automation | Audience::External
                )
            }) {
                visibility.push(api::Visibility::Model);
            }
            if tool.visible_to.contains(&Audience::Page) {
                visibility.push(api::Visibility::App);
            }
            spec.visibility = visibility;
            spec
        })
        .collect()
}

/// 旧地址的页面资源（MCP App）：同一个打包、CommunityDragon 的 CSP、不要边框。
pub(crate) fn app_resource(uri: &str) -> Option<api::Resource> {
    let page = crate::app::app_page(uri)?;
    Some(
        api::Resource::app(&page.uri, page.html)
            .csp(api::Csp {
                resource_domains: vec![crate::app::CDRAGON.to_string()],
                ..api::Csp::default()
            })
            .prefers_border(false),
    )
}

/// 发到游戏：旧契约的请求换成插件自己的（取消跟着旧的走），结果换回去。
fn chat_request(request: &api::ChatSend) -> crate::chat::ChatSend {
    let cancel = request.cancel.clone();
    crate::chat::ChatSend {
        game: request.game.clone(),
        lines: request.lines.clone(),
        channel: request.channel.clone(),
        deadline: request.deadline,
        cancel: crate::chat::CancelToken::follow(move || cancel.is_cancelled()),
    }
}

fn stop_code(code: crate::chat::StopCode) -> api::StopCode {
    use crate::chat::StopCode as Ours;
    match code {
        Ours::NoChatHere => api::StopCode::NoChatHere,
        Ours::NoSuchChannel => api::StopCode::NoSuchChannel,
        Ours::ClientUnavailable => api::StopCode::ClientUnavailable,
        Ours::ClientRejected => api::StopCode::ClientRejected,
        Ours::ClientNoReply => api::StopCode::ClientNoReply,
        Ours::TimeUp => api::StopCode::TimeUp,
        Ours::Cancelled => api::StopCode::Cancelled,
    }
}

fn chat_stop(stop: crate::chat::ChatStop) -> api::ChatStop {
    api::ChatStop::new(stop_code(stop.code), stop.message)
}

fn chat_result(
    result: Result<crate::chat::ChatSent, crate::chat::ChatStop>,
) -> Result<api::ChatSent, api::ChatStop> {
    result
        .map(|sent| api::ChatSent {
            channel: sent.channel,
            channel_name: sent.channel_name,
            sent_lines: sent.sent_lines,
            stopped: sent.stopped.map(chat_stop),
        })
        .map_err(chat_stop)
}

/// 旧宿主包成插件自己的宿主接口。
pub(crate) struct LegacyHost(Arc<dyn api::Host>);

impl LegacyHost {
    pub(crate) fn wrap(host: Arc<dyn api::Host>) -> Arc<dyn Host> {
        // 日志照旧写进 Kotone 的日志文件。已经接上的（插件桥那一层接的）不覆盖
        crate::log::set_sink_if_unset(kotone_core::log::log);
        Arc::new(Self(host))
    }
}

impl Host for LegacyHost {
    fn enabled(&self) -> bool {
        self.0.enabled()
    }
    fn source_enabled(&self, source: &str) -> bool {
        self.0.source_enabled(source)
    }
    fn app_version(&self) -> String {
        self.0.app_version()
    }
    fn settings(&self) -> Value {
        self.0.settings()
    }
    fn update_settings(&self, patch: Value) -> Result<(), String> {
        self.0.update_settings(patch)
    }
    fn data_dir(&self) -> PathBuf {
        self.0.data_dir()
    }
    fn spawn(&self, task: BoxFuture<'static, ()>) {
        self.0.spawn(task)
    }
    // 进程、命令行照旧问外面的宿主（外壳的 `DesktopHost` 调的是插件的 [`crate::system`]，测试替身也管得到）
    fn process_ids(&self, exe: &str) -> Vec<u32> {
        self.0.process_ids(exe)
    }
    fn process_command_line(&self, pid: u32) -> Option<String> {
        self.0.process_command_line(pid)
    }
    fn game_event(
        &self,
        game: &str,
        kind: &str,
        source: &str,
        data: Map<String, Value>,
        game_time: Option<f64>,
    ) {
        self.0.game_event(game, kind, source, data, game_time)
    }
    fn send_to_game(
        &self,
        text: &str,
        channel: Option<&str>,
    ) -> BoxFuture<'static, Result<Value, String>> {
        self.0.send_to_game(text, channel)
    }
    fn screen_text(
        &self,
        process: &str,
        region: [f64; 4],
        local_only: bool,
    ) -> BoxFuture<'static, Result<Vec<ScreenText>, String>> {
        let read = self.0.screen_text(process, region, local_only);
        Box::pin(async move {
            read.await.map(|lines| {
                lines
                    .into_iter()
                    .map(|l| ScreenText {
                        text: l.text,
                        rect: l.rect,
                    })
                    .collect()
            })
        })
    }
    fn local_ocr(&self) -> LocalOcr {
        match self.0.local_ocr() {
            api::LocalOcr::Ready { model, name } => LocalOcr::Ready { model, name },
            api::LocalOcr::Missing { model, name, bytes } => {
                LocalOcr::Missing { model, name, bytes }
            }
            api::LocalOcr::Failed { reason } => LocalOcr::Failed { reason },
        }
    }
    fn download_local_ocr(&self) -> BoxFuture<'static, Result<(), String>> {
        self.0.download_local_ocr()
    }
}

/// 工具结果换成旧契约的。
fn to_api(result: ToolResult) -> api::ToolResult {
    let mut out = api::ToolResult::content(result.content);
    out.structured_content = result.structured_content;
    out.ui = result.ui.map(|ui| api::UiRef {
        uri: ui.uri,
        params: ui.params,
    });
    out
}

impl api::Plugin for LolPlugin {
    fn manifest(&self) -> &api::Manifest {
        manifest()
    }

    fn tools(&self) -> Vec<api::ToolSpec> {
        tool_specs()
    }

    fn call<'a>(
        &'a self,
        host: Arc<dyn api::Host>,
        tool: &'a str,
        arguments: &'a Value,
    ) -> api::BoxFuture<'a, Result<api::ToolResult, String>> {
        let host = LegacyHost::wrap(host);
        Box::pin(async move { self.tool(&host, tool, arguments).await.map(to_api) })
    }

    fn start(self: Arc<Self>, host: Arc<dyn api::Host>) {
        self.watch(LegacyHost::wrap(host));
    }

    fn resource(&self, uri: &str) -> Option<api::Resource> {
        app_resource(uri)
    }

    /// 自带的自动化（ADR 067 第 5 期）：宿主记成实例。
    fn automations(&self) -> &'static [(&'static str, &'static str)] {
        crate::AUTOMATIONS
    }

    /// 页面要的图（ADR 039 D6）：素材层 [`crate::client::assets`]（缓存 → 客户端 → CommunityDragon），只放行三个前缀下的图片。
    fn asset<'a>(
        &'a self,
        host: Arc<dyn api::Host>,
        path: &'a str,
    ) -> api::BoxFuture<'a, Option<api::Asset>> {
        let host = LegacyHost::wrap(host);
        Box::pin(async move {
            let asset = self.fetch_asset(host.as_ref(), path).await.ok()?;
            Some(api::Asset {
                mime_type: asset.mime.into(),
                bytes: asset.bytes,
            })
        })
    }

    /// 发到游戏（ADR 041 D3）：客户端在前台时（选英雄、房间里）经客户端的聊天接口发（[`crate::chat`]）。
    fn send_to_game<'a>(
        &'a self,
        host: Arc<dyn api::Host>,
        request: &'a api::ChatSend,
    ) -> api::BoxFuture<'a, Result<api::ChatSent, api::ChatStop>> {
        let host = LegacyHost::wrap(host);
        Box::pin(
            async move { chat_result(self.send_chat(host.as_ref(), &chat_request(request)).await) },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 结果原样换过去（给她的、给页面的、页面地址）。
    #[test]
    fn results_keep_everything() {
        let plain = to_api(ToolResult::content(serde_json::json!({"text": "x"})));
        assert_eq!(
            plain,
            api::ToolResult::content(serde_json::json!({"text": "x"}))
        );
        let paged = to_api(
            ToolResult::content(serde_json::json!("a"))
                .with_page(crate::pages::PAGE_MATCH, serde_json::json!({"k": 1})),
        );
        assert_eq!(
            paged,
            api::ToolResult::content(serde_json::json!("a"))
                .with_page(crate::pages::PAGE_MATCH, serde_json::json!({"k": 1}))
        );
    }

    /// 旧插件表看到的工具和 8d-2a 以前（`tools.rs` 的 `specs()`）一字不差：说明、参数、谁看得到、页面、开关、副作用、不可信、
    /// 马上返回。`068-8d-old-tools.json` 是 8d-2a 改之前照旧代码导出的。
    #[test]
    fn the_old_tool_list_is_unchanged() {
        let before: Value =
            serde_json::from_str(include_str!("../tests/fixtures/068-8d-old-tools.json")).unwrap();
        let now = serde_json::to_value(tool_specs()).unwrap();
        assert_eq!(now, before);
        manifest().check_tools(&tool_specs()).unwrap();
    }

    /// 发到游戏的结果、停在哪换成旧契约的（同样的值）。
    #[test]
    fn chat_results_keep_everything() {
        use crate::chat::{ChatSent, ChatStop, StopCode};
        let sent = chat_result(Ok(ChatSent {
            channel: "team".into(),
            channel_name: "选英雄的聊天".into(),
            sent_lines: 2,
            stopped: None,
        }))
        .unwrap();
        assert_eq!(
            sent,
            api::ChatSent {
                channel: "team".into(),
                channel_name: "选英雄的聊天".into(),
                sent_lines: 2,
                stopped: None,
            }
        );
        for (ours, theirs) in [
            (StopCode::NoChatHere, api::StopCode::NoChatHere),
            (StopCode::NoSuchChannel, api::StopCode::NoSuchChannel),
            (
                StopCode::ClientUnavailable,
                api::StopCode::ClientUnavailable,
            ),
            (StopCode::ClientRejected, api::StopCode::ClientRejected),
            (StopCode::ClientNoReply, api::StopCode::ClientNoReply),
            (StopCode::TimeUp, api::StopCode::TimeUp),
            (StopCode::Cancelled, api::StopCode::Cancelled),
        ] {
            assert_eq!(ours.as_str(), theirs.as_str());
            assert_eq!(
                chat_result(Err(ChatStop::new(ours, "m"))).unwrap_err(),
                api::ChatStop::new(theirs, "m")
            );
        }
        // 取消跟着旧的走
        let request = api::ChatSend {
            game: "lol".into(),
            lines: vec!["gg".into()],
            channel: "team".into(),
            deadline: std::time::Instant::now(),
            cancel: api::CancelToken::default(),
        };
        let ours = chat_request(&request);
        assert!(!ours.cancel.is_cancelled());
        request.cancel.cancel();
        assert!(ours.cancel.is_cancelled());
        assert_eq!(
            (ours.lines, ours.channel),
            (vec!["gg".to_string()], "team".to_string())
        );
    }

    /// 本地文字识别的三种状态和旧契约的序列化一样（页面、事件里用的是这个样子）。
    #[test]
    fn local_ocr_states_look_the_same() {
        let ours = [
            LocalOcr::Ready {
                model: "m".into(),
                name: "n".into(),
            },
            LocalOcr::Missing {
                model: "m".into(),
                name: "n".into(),
                bytes: 3,
            },
            LocalOcr::Failed { reason: "r".into() },
        ];
        let theirs = [
            api::LocalOcr::Ready {
                model: "m".into(),
                name: "n".into(),
            },
            api::LocalOcr::Missing {
                model: "m".into(),
                name: "n".into(),
                bytes: 3,
            },
            api::LocalOcr::Failed { reason: "r".into() },
        ];
        for (a, b) in ours.iter().zip(theirs.iter()) {
            assert_eq!(
                serde_json::to_value(a).unwrap(),
                serde_json::to_value(b).unwrap()
            );
        }
        assert_eq!(
            serde_json::to_value(ScreenText {
                text: "t".into(),
                rect: [0.1, 0.2, 0.3, 0.4]
            })
            .unwrap(),
            serde_json::to_value(api::ScreenText {
                text: "t".into(),
                rect: [0.1, 0.2, 0.3, 0.4]
            })
            .unwrap()
        );
    }
}
