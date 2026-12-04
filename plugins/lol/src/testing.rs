//! 测试用（第 4 步 8d-3）：本机的假接口（按路径现算 JSON），和连着它的英雄联盟插件。插件自己的测试、外壳的状态表端到端
//! （`apps/desktop/src-tauri/src/automation/on_when_tests.rs`，真英雄联盟插件经插件桥写状态表、`on.when` 触发）用；不找客户端进程的
//! 命令行、不连真的客户端和局内接口（玩家可能正在这台电脑上打游戏）。

use std::sync::Arc;
use std::time::Duration;

use kotone_plugin::sdk::PluginServer;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::client::{Lcu, Live, CLIENT_PROCESS};
use crate::plugin::{wired, Processes, Switch, Wiring, ASSET_WAIT};
use crate::LolPlugin;

/// 假接口按路径（带查询串）回的 JSON；None 回 404。
pub type Route = Arc<dyn Fn(&str) -> Option<Value> + Send + Sync>;

/// 假接口回一个路径之前等多久（第 4 步 8d-3 审查：局内接口回得慢的时候关开关）。等之前就调：测试可以拿它知道请求到了。
pub type Delay = Arc<dyn Fn(&str) -> Duration + Send + Sync>;

/// 状态表手动走一拍（[`crate::LolPlugin::manual_state_ticks`]；不按真的 1 秒，满负载下测试也不会因为拍子晚了挂）。
pub struct StateTicks(pub(crate) tokio::sync::mpsc::UnboundedSender<()>);

impl StateTicks {
    /// 走一拍：状态表那个循环照这一拍写一份（或者补写空的）。
    pub fn tick(&self) {
        let _ = self.0.send(());
    }
}

/// 在 127.0.0.1 的随机端口上起一个假接口（http），回它的地址（`http://127.0.0.1:<端口>`）。要在 tokio 里调。
pub async fn serve(route: Route) -> String {
    serve_slow(route, Arc::new(|_: &str| Duration::ZERO)).await
}

/// 同 [`serve`]，每个请求先等 `delay` 给的那么久再回。
pub async fn serve_slow(route: Route, delay: Delay) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (route, delay) = (route.clone(), delay.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match socket.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
                tokio::time::sleep(delay(&path)).await;
                let (code, value) = match route(&path) {
                    Some(v) => (200, v),
                    None => (404, serde_json::json!({"message": "not found"})),
                };
                let data = value.to_string();
                let head = format!(
                    "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(data.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// 英雄联盟插件，当作已经连上了 `client`（假的本机客户端，令牌 `tok`），局内接口连 `live`；找客户端进程照 `processes`
/// （要给 `LeagueClientUx.exe` 一个 pid，命令行不用给），数据开关照 `switch`。日志不接到桥上（全局只有一份）。状态表手动走拍
/// （返回的 [`StateTicks`]）。
pub fn server_for_test(
    processes: Arc<dyn Processes>,
    switch: Switch,
    client: &str,
    live: &str,
) -> (PluginServer, StateTicks) {
    let plugin = LolPlugin::with_live(Live::with_base(live).expect("局内接口的测试客户端"));
    let ticks = plugin.manual_state_ticks();
    let pid = processes
        .ids(CLIENT_PROCESS)
        .first()
        .copied()
        .expect("processes 要给 LeagueClientUx.exe 一个 pid");
    crate::watcher::connect_for_test(&plugin, pid, Lcu::with_base(client, "tok"));
    let server = wired(
        Arc::new(plugin),
        Wiring {
            switch,
            processes,
            log_to_bridge: false,
            asset_wait: ASSET_WAIT,
        },
    );
    (server, ticks)
}
