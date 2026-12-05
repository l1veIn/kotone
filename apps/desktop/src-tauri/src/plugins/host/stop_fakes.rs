//! 测“停下”的第 5 件（ADR 062：插件方法跟着停，标着“玩家开的”的插件不停）用的一份真的插件桥宿主，里面装几个进程内的假插件：
//! 每个插件只有一个 `on_stop` 钩子，记下收到了几次“停下”通知。“玩家开的”照给的标记表认（外壳的宿主服务也是这样问的，
//! `Services::player_started`）。
//!
//! ADR 068 收尾（第 9c 期）以前这些测试拿一个实现旧契约 `Plugin::stop` 的替身（`Stoppable`）交给旧插件表那条停法；那条停法随旧表
//! 删了，插件桥的宿主（`PluginHost::stop_methods`）是现在唯一的停法，测试照它改写。

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kotone_core::stop::PlayerStarted;
use kotone_plugin::host::{HostConfig, Launch, PluginHost, Services};
use kotone_plugin::sdk::PluginServer;

/// 宿主服务：只回答“玩家开的”（照标记表）。
struct Marks(Arc<PlayerStarted>);

impl Services for Marks {
    fn player_started(&self, plugin: &str) -> bool {
        self.0.any(plugin)
    }
}

/// 装着几个假插件、都起来了的宿主。
pub(crate) struct Stoppables {
    pub host: PluginHost,
    counts: BTreeMap<String, Arc<AtomicUsize>>,
    _home: tempfile::TempDir,
}

fn manifest(id: &str) -> String {
    format!(
        "manifest_version = 2\nkotone = \">=0.2\"\nbridge_api = 1\nid = \"{id}\"\nname = \"{id}\"\n\
         version = \"0.2.0\"\nactivation = \"always\"\n"
    )
}

impl Stoppables {
    /// `ids` 这几个插件装上、起来；“玩家开的”照 `marks` 认。
    pub async fn new(ids: &[&str], marks: Arc<PlayerStarted>) -> Self {
        let home = tempfile::tempdir().unwrap();
        let host = PluginHost::new(
            HostConfig::new(home.path(), "0.2.0-test"),
            Arc::new(Marks(marks)),
            Arc::new(kotone_core::bus::Bus::default()),
        );
        let mut counts = BTreeMap::new();
        for id in ids {
            let count = Arc::new(AtomicUsize::new(0));
            counts.insert(id.to_string(), count.clone());
            let text = manifest(id);
            let launch = Launch::in_process(move || {
                let count = count.clone();
                PluginServer::from_toml(&text)
                    .unwrap()
                    .on_stop(move |_bridge, _reason| {
                        let count = count.clone();
                        async move {
                            count.fetch_add(1, Ordering::SeqCst);
                        }
                    })
            });
            let manifest = kotone_plugin::Manifest::from_toml(&manifest(id)).unwrap();
            host.add(manifest, launch).unwrap();
            host.ensure_started(id).await.unwrap();
        }
        Self {
            host,
            counts,
            _home: home,
        }
    }

    /// `id` 收到了几次“停下”。
    pub fn stopped(&self, id: &str) -> usize {
        self.counts[id].load(Ordering::SeqCst)
    }

    /// 等 `id` 收到 `n` 次“停下”（通知是另起任务发的），最多 5 秒。
    pub async fn wait_stopped(&self, id: &str, n: usize) {
        let started = Instant::now();
        while self.stopped(id) < n {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "{id} 一直没收到第 {n} 次停下（收到 {} 次）",
                self.stopped(id)
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub async fn shutdown(self) {
        self.host.shutdown().await;
    }
}
