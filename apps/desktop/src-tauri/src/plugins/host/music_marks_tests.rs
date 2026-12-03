//! “玩家开的”按调用记账（ADR 062 第 2 期，第 4 步 4a 审查后）：真宿主 + 网易云插件（[`kotone_plugin_music::app::server_with`]
//! 给假网易云、假播放器）+ [`builtin::call_on`]（`BridgePlugin::call` 走的就是它），四种来历调放歌——自动化放的不标、她处理玩家
//! 亲口的话那一轮放的标、玩家刚在页面上点了的那一次放的标、同时有一次页面读状态（`music.state`）时标记不丢也不被借走；再看
//! “停下”跳过标着的音乐、照停没标的。
//!
//! 放行规则只有一份：[`HostGate`]（`DesktopHost` 带着的就是它）。`DesktopHost` 要真的 `AppHandle`、全局的标记表，单元测试里
//! 不用它；这里的 [`CallHost`] 只把标上 / 去掉转给 `HostGate`（标记表、点击记录是这个测试自己的），不另写规则。

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kotone_core::bus::Bus;
use kotone_core::catalog::Caller;
use kotone_core::stop::PlayerStarted;
use kotone_plugin::host::{HostConfig, Launch, PluginHost, Services};
use kotone_plugin_api::{BoxFuture, Host, Observation};
use kotone_plugin_music as music;
use music::testing::{Built, LOGIN};
use serde_json::{json, Map, Value};

use super::builtin::call_on;
use crate::plugins::gate::{CallEnd, CallScope, HostGate, PageClicks};

/// 宿主给的服务：登录过（凭据库里有网易云的登录）；“停下”问的“标着没有”、插件去掉标记都用这个测试自己的标记表。
struct Svc {
    marks: Arc<PlayerStarted>,
}

impl Services for Svc {
    fn secret_get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(key.ends_with(":netease").then(|| LOGIN.to_string()))
    }
    fn secret_set(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Ok(())
    }
    fn player_started(&self, plugin: &str) -> bool {
        self.marks.any(plugin)
    }
    fn player_started_clear(&self, plugin: &str, key: Option<&str>) {
        match key {
            Some(key) => {
                self.marks.clear(plugin, key);
            }
            None => {
                self.marks.clear_owner(plugin);
            }
        }
    }
}

/// 一次调用的那份 Host（`DesktopHost::for_call`）：标上 / 去掉“玩家开的”交给 [`HostGate`]。
struct CallHost {
    gate: HostGate,
    marks: Arc<PlayerStarted>,
    clicks: Arc<PageClicks>,
}

impl Host for CallHost {
    fn plugin(&self) -> &str {
        music::ID
    }
    fn enabled(&self) -> bool {
        true
    }
    fn source_enabled(&self, _: &str) -> bool {
        true
    }
    fn settings(&self) -> Value {
        json!({})
    }
    fn data_dir(&self) -> PathBuf {
        PathBuf::new()
    }
    fn spawn(&self, _: BoxFuture<'static, ()>) {}
    fn process_ids(&self, _: &str) -> Vec<u32> {
        Vec::new()
    }
    fn process_command_line(&self, _: u32) -> Option<String> {
        None
    }
    fn game_observe(&self, _: &str, _: Observation) {}
    fn game_claim(&self, _: &str, _: bool) {}
    fn game_event(&self, _: &str, _: &str, _: &str, _: Map<String, Value>, _: Option<f64>) {}
    fn mark_player_started(&self, key: &str) -> Result<(), String> {
        self.gate
            .mark_player_started(&self.marks, key, &self.clicks, Instant::now())
    }
    fn clear_player_started(&self, key: &str) {
        self.gate.clear_player_started(&self.marks, key);
    }
}

/// 调用的来历。
#[derive(Clone, Copy, Debug)]
enum Via {
    /// 自动化（玩家写的）。
    Automation,
    /// 她处理玩家亲口的话的那一轮。
    HerTurn,
    /// 音乐页（走插件桥的内置插件的页面调用记为玩家，`call_from_page` 补上“是页面”）。
    Page,
}

struct Rig {
    host: PluginHost,
    built: Built,
    marks: Arc<PlayerStarted>,
    clicks: Arc<PageClicks>,
    adapter: &'static kotone_plugin_api::Manifest,
    _home: tempfile::TempDir,
}

impl Rig {
    async fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let marks = Arc::new(PlayerStarted::default());
        let host = PluginHost::new(
            HostConfig::new(home.path(), "0.2.0-test"),
            Arc::new(Svc {
                marks: marks.clone(),
            }),
            Arc::new(Bus::default()),
        );
        let manifest = super::builtin::launches()
            .into_iter()
            .map(|(manifest, _)| manifest)
            .find(|m| m.id == music::ID)
            .expect("网易云音乐是内置插件");
        let built = Built::default();
        let build = built.build(true);
        host.add(
            manifest,
            Launch::in_process(move || music::app::server_with(build.clone())),
        )
        .expect("装得上");
        let adapter = crate::plugins::plugins::builtins()
            .find(|p| p.manifest().id == music::ID)
            .expect("老表里找得到走插件桥的网易云")
            .manifest();
        let rig = Self {
            host,
            built,
            marks,
            clicks: Arc::new(PageClicks::default()),
            adapter,
            _home: home,
        };
        // 起来、查过账号（登录过）
        rig.call(Via::Automation, music::TOOL_STATE, json!({}))
            .await
            .unwrap();
        let started = Instant::now();
        while rig
            .host
            .state_of(music::ID)
            .and_then(|s| s.get("loggedIn").cloned())
            != Some(json!(true))
        {
            assert!(started.elapsed() < Duration::from_secs(8), "一直没登录上");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        rig
    }

    /// 这一次调用的那份 Host（和 `plugins::call` → `DesktopHost::for_call` 一样：调用范围 + 来历）。
    fn scope(&self, from: Via, tool: &str) -> (CallHost, CallEnd) {
        let (caller, players_words, page) = match from {
            Via::Automation => (
                Caller::automation("a-1", kotone_core::catalog::Author::Player),
                false,
                false,
            ),
            Via::HerTurn => (Caller::companion(), true, false),
            Via::Page => (Caller::Player, false, true),
        };
        let (scope, end) = CallScope::open(music::ID, tool, &caller);
        let scope = scope.players_turn(&caller, players_words).page_call(page);
        let host = CallHost {
            gate: HostGate::for_call(self.adapter, scope),
            marks: self.marks.clone(),
            clicks: self.clicks.clone(),
        };
        (host, end)
    }

    async fn call(&self, from: Via, tool: &str, args: Value) -> Result<Value, String> {
        let (scope, _end) = self.scope(from, tool);
        let out = call_on(&self.host, "网易云音乐", tool, args, &scope).await?;
        Ok(out.structured_content.unwrap_or(Value::Null))
    }

    async fn play(&self, from: Via) {
        let out = self
            .call(
                from,
                music::TOOL_PLAYER,
                json!({"action": "play", "query": "晴天"}),
            )
            .await
            .unwrap();
        assert_eq!(out["status"], "playing", "{from:?}");
    }

    async fn pause(&self) {
        self.call(Via::HerTurn, music::TOOL_PLAYER, json!({"action": "pause"}))
            .await
            .unwrap();
        assert!(!self.marked(), "暂停了：插件经桥去掉标记");
    }

    /// 页面读一次状态（音乐页每秒一次），玩家刚在音乐页上点过。
    async fn page_reads_state(&self) {
        self.clicks.record(music::ID, Instant::now());
        self.call(Via::Page, music::TOOL_STATE, json!({}))
            .await
            .unwrap();
    }

    fn marked(&self) -> bool {
        self.marks.marked(music::ID, music::PLAYING)
    }
}

/// 四种来历放歌：自动化放的不标；她处理玩家亲口的话那一轮放的、玩家刚在页面上点了的那一次放的标上（暂停了去掉）；页面没点过
/// 的那一次放的不标。
#[tokio::test]
async fn only_her_turn_or_a_fresh_click_marks_the_music() {
    let rig = Rig::new().await;

    rig.play(Via::Automation).await;
    assert!(!rig.marked(), "自动化放的不标");

    rig.play(Via::HerTurn).await;
    assert!(rig.marked(), "她处理玩家亲口的话那一轮放的");
    rig.pause().await;

    rig.play(Via::Page).await;
    assert!(!rig.marked(), "页面调的、玩家没点过：不标");
    rig.clicks.record(music::ID, Instant::now());
    rig.play(Via::Page).await;
    assert!(rig.marked(), "玩家刚在音乐页上点了的那一次放的");

    // 标着的时候自动化又放了一首：这一次的不是玩家要的了，去掉
    rig.play(Via::Automation).await;
    assert!(!rig.marked(), "自动化换了歌：去掉");
    rig.host.shutdown().await;
}

/// 放歌慢（假播放器等 300 毫秒）的同时页面读一次状态、玩家刚点过音乐页：自动化放的不被页面那一次“认领”成玩家开的；她放的
/// 标记也不被页面那一次拿走。
#[tokio::test]
async fn a_concurrent_state_read_neither_takes_nor_lends_the_mark() {
    let rig = Rig::new().await;
    rig.built.deck().play_delay_ms.store(300, Ordering::SeqCst);

    let reads = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        rig.page_reads_state().await;
    };
    tokio::join!(rig.play(Via::Automation), reads);
    assert!(
        !rig.marked(),
        "自动化放的：页面同时读状态、玩家刚点过，也不标"
    );

    let reads = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        rig.page_reads_state().await;
    };
    tokio::join!(rig.play(Via::HerTurn), reads);
    assert!(rig.marked(), "她放的：页面同时读了一次状态，标记还在");
    rig.page_reads_state().await;
    assert!(rig.marked(), "之后再读也还在");
    rig.host.shutdown().await;
}

/// “停下”（`stop_methods`）跳过标着“玩家开的”的音乐，没标的照停（插件收到停下、歌停掉）。
#[tokio::test]
async fn stop_spares_the_music_the_player_started() {
    let rig = Rig::new().await;
    let deck = rig.built.deck();

    rig.play(Via::HerTurn).await;
    assert!(rig.marked());
    let stops = deck.stops.load(Ordering::SeqCst);
    let stopped = rig.host.stop_methods("玩家按了停下");
    assert_eq!(stopped.notified, 0, "标着的音乐不通知");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(deck.stops.load(Ordering::SeqCst), stops, "玩家开的不停");
    assert_eq!(deck.state.lock().unwrap().status, music::Status::Playing);

    rig.play(Via::Automation).await;
    assert!(!rig.marked());
    let stopped = rig.host.stop_methods("玩家按了停下");
    assert_eq!(stopped.notified, 1, "没标的通知到");
    let started = Instant::now();
    while deck.stops.load(Ordering::SeqCst) == stops {
        assert!(started.elapsed() < Duration::from_secs(8), "一直没停");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.host.shutdown().await;
}
