//! 还在旧插件表里的那一层（第 4 步 8d-1，ADR 068）：外壳经旧契约 `kotone_plugin_api::Plugin` 用英雄联盟，这里把它接到插件
//! 自己的代码上——旧宿主包成插件自己的 [`crate::host::Host`]（[`LegacyHost`]），工具结果、截图识别、本地文字识别换成旧契约的
//! 类型，日志接到 Kotone 的日志文件。**8d-2b 上插件桥时整个文件删掉**（连同 `Cargo.toml` 里的 kotone-plugin-api、kotone-core）。
//!
//! 进程、命令行照旧问旧宿主：外壳的 `DesktopHost` 背后调插件自己的 [`crate::system`]（8d-1 从 kotone-platform-windows 搬来的），
//! 外壳测试里的替身也管得到。

use std::path::PathBuf;
use std::sync::Arc;

use kotone_plugin_api as api;
use serde_json::{Map, Value};

use crate::host::{BoxFuture, Host, LocalOcr, ScreenText, ToolResult};
use crate::LolPlugin;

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
        crate::manifest()
    }

    fn tools(&self) -> Vec<api::ToolSpec> {
        crate::tools::specs()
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
        crate::app::resource(uri)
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
        Box::pin(async move { self.send_chat(host.as_ref(), request).await })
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
