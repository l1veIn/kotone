//! 游戏语音插件（第 4 步 3b）经假宿主调：入口 `game_voice.say` 的方法只在入口回调里合成那一句一次、送进（假的）虚拟麦克风、发
//! `game-voice.said`，不整段拿输入锁；状态、装 VB-CABLE（假下载、假提权，不弹 UAC）、改 / 改回 Windows 默认麦克风（假的，不碰真
//! 设备）、卸载时改回；改设置重开转发、“停下”停掉没说完的话；清单、自带的自动化、卡片、英文都对得上。全部用临时目录和假系统。

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gv::cable::{CableDevices, CaptureEndpoint};
use gv::router::RouterConfig;
use gv::voice_chat::{PACK_URL, SETUP, SETUP_ARGS};
use kotone_plugin::bridge::Dirs;
use kotone_plugin::testing::{Fake, FakeHost, Lent};
use kotone_plugin_game_voice as gv;
use serde_json::{json, Map, Value};

const CABLE_IN: &str = "CABLE Input (VB-Audio Virtual Cable)";
const CABLE_OUT: &str = "CABLE Output (VB-Audio Virtual Cable)";

fn endpoint(id: &str, name: &str) -> CaptureEndpoint {
    CaptureEndpoint {
        id: id.into(),
        name: name.into(),
    }
}

/// 假的虚拟麦克风：记下送进来的话、停下了几次、变声器配置与闪避状态。
#[derive(Default)]
struct FakeRoute {
    said: Mutex<Vec<(usize, u32)>>,
    hushed: AtomicUsize,
    mic: Option<String>,
    changers: Mutex<Vec<gv::changer::ChangerConfig>>,
    resets: AtomicUsize,
    companion_speaking: AtomicBool,
    level_bits: std::sync::atomic::AtomicU32,
}

impl gv::Route for FakeRoute {
    fn say(&self, samples: &[f32], sample_rate: u32) -> u64 {
        self.said.lock().unwrap().push((samples.len(), sample_rate));
        (samples.len() as u64 * 1000) / u64::from(sample_rate.max(1))
    }
    fn hush(&self) {
        self.hushed.fetch_add(1, Ordering::SeqCst);
    }
    fn error(&self) -> Option<String> {
        None
    }
    fn active_mic(&self) -> Option<String> {
        self.mic.clone()
    }
    fn sample_rate(&self) -> u32 {
        48_000
    }
    fn set_changer(&self, config: gv::changer::ChangerConfig) {
        self.changers.lock().unwrap().push(config);
    }
    fn reset_changer(&self) {
        self.resets.fetch_add(1, Ordering::SeqCst);
    }
    fn mic_level(&self) -> f32 {
        f32::from_bits(self.level_bits.load(Ordering::Relaxed))
    }
    fn set_companion_speaking(&self, speaking: bool) {
        self.companion_speaking.store(speaking, Ordering::Relaxed);
    }
    fn companion_speaking(&self) -> bool {
        self.companion_speaking.load(Ordering::Relaxed)
    }
}

/// 假系统：VB-CABLE 装没装（`installed`，或者插件数据目录里解压出了安装程序就当装好了）、默认录音设备（设了就变）、开过的转发。
struct FakeSystem {
    installed: bool,
    /// 解压出这个文件以后算装好了（假的“安装程序跑完”）。
    appears_with: Option<std::path::PathBuf>,
    defaults: Mutex<(Option<CaptureEndpoint>, Option<CaptureEndpoint>)>,
    sets: Mutex<Vec<(String, bool)>>,
    started: Mutex<Vec<RouterConfig>>,
    routes: Mutex<Vec<Arc<FakeRoute>>>,
}

impl FakeSystem {
    fn new(installed: bool) -> Arc<Self> {
        Arc::new(Self::bare(installed))
    }

    fn bare(installed: bool) -> Self {
        Self {
            installed,
            appears_with: None,
            defaults: Mutex::new((
                Some(endpoint("{mic}", "麦克风 (USB Audio)")),
                Some(endpoint("{headset}", "耳机麦克风 (Headset)")),
            )),
            sets: Mutex::new(Vec::new()),
            started: Mutex::new(Vec::new()),
            routes: Mutex::new(Vec::new()),
        }
    }

    fn route(&self) -> Option<Arc<FakeRoute>> {
        self.routes.lock().unwrap().last().cloned()
    }
}

impl gv::System for FakeSystem {
    fn detect(&self) -> CableDevices {
        let installed = self.installed || self.appears_with.as_ref().is_some_and(|p| p.is_file());
        if installed {
            CableDevices {
                input: Some(CABLE_IN.into()),
                output: Some(CABLE_OUT.into()),
            }
        } else {
            CableDevices::default()
        }
    }
    fn capture_endpoints(&self) -> Result<Vec<CaptureEndpoint>, String> {
        let mut list = vec![
            endpoint("{mic}", "麦克风 (USB Audio)"),
            endpoint("{headset}", "耳机麦克风 (Headset)"),
        ];
        if self.detect().installed() {
            list.push(endpoint("{cable}", CABLE_OUT));
        }
        Ok(list)
    }
    fn default_capture(
        &self,
    ) -> Result<(Option<CaptureEndpoint>, Option<CaptureEndpoint>), String> {
        Ok(self.defaults.lock().unwrap().clone())
    }
    fn set_default_capture(&self, id: &str, communications: bool) -> Result<(), String> {
        self.sets.lock().unwrap().push((id.into(), communications));
        let found = self
            .capture_endpoints()?
            .into_iter()
            .find(|e| e.id == id)
            .ok_or("没有这个设备")?;
        let mut defaults = self.defaults.lock().unwrap();
        defaults.0 = Some(found.clone());
        if communications {
            defaults.1 = Some(found);
        }
        Ok(())
    }
    fn start(&self, config: RouterConfig) -> Result<Arc<dyn gv::Route>, String> {
        let route = Arc::new(FakeRoute {
            mic: config
                .mic
                .as_ref()
                .map(|_| "麦克风 (USB Audio)".to_string()),
            ..FakeRoute::default()
        });
        self.started.lock().unwrap().push(config);
        self.routes.lock().unwrap().push(route.clone());
        Ok(route)
    }
    fn measure_peak(&self, _device: &str, _ms: u64) -> Result<f32, String> {
        Ok(0.5)
    }
}

fn dirs(root: &Path) -> Dirs {
    let text = |sub: &str| root.join(sub).to_string_lossy().into_owned();
    Dirs {
        data: text("data"),
        cache: text("cache"),
        logs: text("logs"),
    }
}

async fn host_with(system: Arc<FakeSystem>, root: &Path, fake: Fake) -> FakeHost {
    FakeHost::start_with(
        gv::server_with(system),
        Fake {
            builtin: true,
            dirs: Some(dirs(root)),
            ..fake
        },
    )
    .await
    .expect("游戏语音装得上")
}

async fn host(system: Arc<FakeSystem>, root: &Path) -> FakeHost {
    host_with(
        system,
        root,
        Fake {
            synthesize_tools: vec![gv::TOOL_SAY.into()],
            ..Fake::default()
        },
    )
    .await
}

/// 等后台（一启动就开转发、写状态）做完。
async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let started = std::time::Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "一直没有：{what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn call(host: &FakeHost, tool: &str, args: Value) -> Value {
    let out = host.call_tool(tool, args).await.unwrap();
    assert!(!out.is_error, "{tool}: {}", out.text);
    out.structured.unwrap()
}

/// `game-voice.say` 工具：只在宿主标了 `speaks-to-teammates` 的内置插件工具调用里合成并送进虚拟麦克风；
/// 发 `game-voice.said`（这一句、什么时候、连着的最近几句）；不在玩家这边放。
#[tokio::test]
async fn the_say_tool_synthesizes_and_sends_into_the_virtual_mic() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let host = host(system.clone(), root.path()).await;
    eventually("转发开起来", || system.route().is_some()).await;
    let out = host
        .call_tool("game-voice.say", json!({"text": "我去拿龙"}))
        .await
        .unwrap();
    assert!(!out.is_error, "{}", out.text);
    let result = out.structured.unwrap();
    assert_eq!(result["sent"], true);
    assert_eq!(result["durationMs"], 100, "假宿主合成 0.1 秒");
    assert_eq!(
        host.lent(),
        [Lent::Synthesize {
            text: "我去拿龙".into()
        }],
        "只合成这一句一次，没借按键"
    );
    assert_eq!(
        *system.route().unwrap().said.lock().unwrap(),
        [(2400, 24_000)]
    );
    let events = host.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event, "game-voice.said");
    assert_eq!(events[0].data["text"], "我去拿龙");
    let at = events[0].data["atMs"].as_u64().unwrap();
    assert_eq!(
        events[0].data["recent"],
        json!([{"text": "我去拿龙", "atMs": at}])
    );

    // 第二句接着说：recent 带上前一句（自带的自动化照它并进同一张卡片）
    host.call_tool("game-voice.say", json!({"text": "等我一下"}))
        .await
        .unwrap();
    let events = host.events();
    let recent: Vec<&str> = events[1].data["recent"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["text"].as_str().unwrap())
        .collect();
    assert_eq!(recent, ["我去拿龙", "等我一下"]);
    host.close().await;
}

/// 没标 `speaks-to-teammates` 时不能合成；清单里 `visible_to` 含伙伴、自动化、外部 Agent（不直接给页面）；没装 VB-CABLE 时回执说清楚；空话、
/// 太长的话拒。
#[tokio::test]
async fn the_say_tool_requires_speaks_to_teammates_and_says_what_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let unprivileged = host_with(system.clone(), root.path(), Fake::default()).await;
    eventually("转发开起来", || system.route().is_some()).await;
    let out = unprivileged
        .call_tool("game-voice.say", json!({"text": "我去拿龙"}))
        .await
        .unwrap();
    assert!(out.is_error, "{}", out.text);
    assert!(unprivileged.lent().is_empty());
    assert!(system.route().unwrap().said.lock().unwrap().is_empty());
    unprivileged.close().await;

    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let host = host(system.clone(), root.path()).await;
    eventually("转发开起来", || system.route().is_some()).await;
    let manifest = kotone_plugin::Manifest::from_toml(gv::MANIFEST).unwrap();
    let tool = manifest
        .tools
        .iter()
        .find(|t| t.name == gv::TOOL_SAY)
        .unwrap();
    assert_eq!(
        tool.visible_to,
        [
            kotone_plugin::manifest::Audience::Companion,
            kotone_plugin::manifest::Audience::Automation,
            kotone_plugin::manifest::Audience::External,
        ]
    );
    let too_long = "啊".repeat(201);
    let out = host
        .call_tool("game-voice.say", json!({"text": too_long}))
        .await
        .unwrap();
    assert!(out.is_error);
    host.close().await;

    let root = tempfile::tempdir().unwrap();
    let host = self::host(FakeSystem::new(false), root.path()).await;
    let out = host
        .call_tool("game-voice.say", json!({"text": "我去拿龙"}))
        .await
        .unwrap();
    assert!(
        out.is_error && out.text.contains("还没有安装 VB-CABLE"),
        "{}",
        out.text
    );
    assert!(host.lent().is_empty(), "没地方送就不合成");
    assert!(host.events().is_empty());
    host.close().await;
}

/// 状态（和以前的 `voice_chat.status` 一样的字段，旧页面照读）和状态表（ADR 075）：转发在跑、装好了、默认麦克风不是 CABLE。
#[tokio::test]
async fn status_and_the_state_table() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let host = host_with(
        system.clone(),
        root.path(),
        Fake {
            can_synthesize: false,
            ..Fake::default()
        },
    )
    .await;
    eventually("状态写进去", || {
        host.state().is_some_and(|s| s["forwarding"] == true)
    })
    .await;
    let state = host.state().unwrap();
    assert_eq!(state["installed"], true);
    assert_eq!(state["installing"], false);
    assert_eq!(state["defaultIsCable"], false);
    assert_eq!(state["activeMic"], "麦克风 (USB Audio)");
    assert!(state.get("error").is_none());
    let status = call(&host, gv::TOOL_STATUS, json!({})).await;
    for key in [
        "driverInstalled",
        "installing",
        "devices",
        "enabled",
        "includeMic",
        "micDeviceId",
        "micGain",
        "running",
        "activeMic",
        "error",
        "windowsDefaultMic",
        "windowsCommunicationsMic",
        "windowsDefaultIsCable",
        "canRestoreDefaultMic",
        "ttsCanSpeak",
        "attribution",
    ] {
        assert!(status.get(key).is_some(), "status 少了 {key}");
    }
    assert_eq!(status["driverInstalled"], true);
    assert_eq!(status["devices"]["cableInput"], CABLE_IN);
    assert_eq!(status["running"], true);
    assert_eq!(
        status["ttsCanSpeak"], false,
        "照宿主说的（系统语音合成不出）"
    );
    assert_eq!(status["canRestoreDefaultMic"], false);
    host.close().await;

    // 没装：不转发，状态表里写清楚
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(false);
    let host = self::host(system.clone(), root.path()).await;
    eventually("状态写进去", || host.state().is_some()).await;
    let state = host.state().unwrap();
    assert_eq!(
        (state["forwarding"].clone(), state["installed"].clone()),
        (json!(false), json!(false))
    );
    assert_eq!(state["error"], "还没有安装 VB-CABLE");
    assert!(system.started.lock().unwrap().is_empty());
    host.close().await;
}

/// 改设置（不混入自己的麦克风、换音量）：重开转发、照新的设置开；“停下”停掉还没对队友说完的话。
#[tokio::test]
async fn settings_restart_the_router_and_stop_hushes_it() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let mut settings = Map::new();
    settings.insert("mic_gain".into(), json!(150));
    let host = host_with(
        system.clone(),
        root.path(),
        Fake {
            settings,
            settings_version: 1,
            ..Fake::default()
        },
    )
    .await;
    eventually("转发开起来", || system.route().is_some()).await;
    {
        let started = system.started.lock().unwrap();
        assert_eq!(started[0].output, CABLE_IN);
        assert_eq!(started[0].mic.as_deref(), Some("default"));
        assert_eq!(started[0].mic_gain, 1.5);
    }
    let mut change = Map::new();
    change.insert("include_mic".into(), json!(false));
    host.set_settings(change, BTreeMap::new()).await;
    eventually("照新设置重开", || {
        system.started.lock().unwrap().len() == 2
    })
    .await;
    assert_eq!(system.started.lock().unwrap()[1].mic, None);
    eventually("状态跟着变", || {
        host.state().is_some_and(|s| s.get("activeMic").is_none())
    })
    .await;
    host.stop("玩家说停下").await;
    eventually("停掉没说完的", || {
        system.route().unwrap().hushed.load(Ordering::SeqCst) == 1
    })
    .await;
    host.close().await;
}

fn pack_zip() -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut bytes);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("VBCABLE_Setup_x64.exe", options).unwrap();
        zip.write_all(b"MZ fake setup").unwrap();
        zip.start_file("../evil.txt", options).unwrap();
        zip.write_all(b"no").unwrap();
        zip.finish().unwrap();
    }
    bytes.into_inner()
}

/// 装 VB-CABLE：经桥的下载服务下到插件数据目录、解压（包里往外跳的文件不解）、请宿主以管理员身份运行安装程序（假宿主只记下来，
/// 不弹 UAC）、等设备出现、开转发；已经装了什么都不做；玩家没允许管理员权限：说清楚、不算在装。
#[tokio::test]
async fn install_downloads_unpacks_and_asks_the_host_to_elevate() {
    let root = tempfile::tempdir().unwrap();
    let setup = root
        .path()
        .join("data/drivers/vbcable/pack/VBCABLE_Setup_x64.exe");
    let system = Arc::new(FakeSystem {
        appears_with: Some(setup.clone()),
        ..FakeSystem::bare(false)
    });
    let mut downloads = BTreeMap::new();
    downloads.insert(PACK_URL.to_string(), pack_zip());
    let host = host_with(
        system.clone(),
        root.path(),
        Fake {
            downloads,
            ..Fake::default()
        },
    )
    .await;
    let result = call(&host, gv::TOOL_INSTALL, json!({})).await;
    assert_eq!(result["installed"], true, "{result}");
    assert_eq!(result["needsReboot"], false);
    assert_eq!(result["setupExitCode"], 0);
    assert_eq!(
        host.elevated(),
        [(SETUP.to_string(), SETUP_ARGS.to_string())]
    );
    assert!(setup.is_file());
    assert!(!root.path().join("data/drivers/vbcable/evil.txt").exists());
    eventually("装好以后开转发", || system.route().is_some()).await;
    let again = call(&host, gv::TOOL_INSTALL, json!({})).await;
    assert_eq!(again["alreadyInstalled"], true);
    assert_eq!(host.elevated().len(), 1, "装过了不再提权");
    host.close().await;

    let root = tempfile::tempdir().unwrap();
    let mut downloads = BTreeMap::new();
    downloads.insert(PACK_URL.to_string(), pack_zip());
    let host = host_with(
        FakeSystem::new(false),
        root.path(),
        Fake {
            downloads,
            elevated: Err("你没有允许管理员权限，没有安装".into()),
            ..Fake::default()
        },
    )
    .await;
    let out = host.call_tool(gv::TOOL_INSTALL, json!({})).await.unwrap();
    assert!(
        out.is_error && out.text.contains("没有允许"),
        "{}",
        out.text
    );
    let status = call(&host, gv::TOOL_STATUS, json!({})).await;
    assert_eq!(status["installing"], false);
    host.close().await;

    // 下载不了（假宿主不下载）：说清楚
    let root = tempfile::tempdir().unwrap();
    let host = self::host(FakeSystem::new(false), root.path()).await;
    let out = host.call_tool(gv::TOOL_INSTALL, json!({})).await.unwrap();
    assert!(
        out.is_error && out.text.contains("下载 VB-CABLE 失败"),
        "{}",
        out.text
    );
    assert!(host.elevated().is_empty());
    host.close().await;
}

/// 3b 审查 2：下载比工具最多等的还慢（真的是 [`gv::voice_chat::INSTALL_WAIT`]，这里改短成 200 毫秒，假下载要 1 秒）：工具先回
/// `installing`，后台下完以后带着工具调用里拿的提权票据请宿主提权（这时已经不在工具调用里，没有票据会被拒），照样装完、开转发；
/// 没装上（玩家没允许）的原因写进状态表的 `error`、`game-voice.status` 的 `error`，`installing` 回到 false。
#[tokio::test]
async fn a_download_slower_than_the_wait_still_installs_with_the_ticket() {
    let slow = |system: Arc<FakeSystem>, root: &Path, elevated: Result<u32, String>| {
        let mut downloads = BTreeMap::new();
        downloads.insert(PACK_URL.to_string(), pack_zip());
        let dirs = dirs(root);
        async move {
            FakeHost::start_with(
                gv::server_with_install_wait(system, Duration::from_millis(200)),
                Fake {
                    builtin: true,
                    dirs: Some(dirs),
                    downloads,
                    download_delay: Duration::from_secs(1),
                    elevated,
                    ..Fake::default()
                },
            )
            .await
            .expect("游戏语音装得上")
        }
    };
    let root = tempfile::tempdir().unwrap();
    let setup = root
        .path()
        .join("data/drivers/vbcable/pack/VBCABLE_Setup_x64.exe");
    let system = Arc::new(FakeSystem {
        appears_with: Some(setup.clone()),
        ..FakeSystem::bare(false)
    });
    let host = slow(system.clone(), root.path(), Ok(0)).await;
    let first = call(&host, gv::TOOL_INSTALL, json!({})).await;
    assert_eq!(first["installing"], true, "{first}");
    assert_eq!(first["installed"], false);
    assert!(host.elevated().is_empty(), "还在下载");
    eventually("工具回了以后照样提权", || {
        host.elevated().len() == 1
    })
    .await;
    assert_eq!(
        host.elevated(),
        [(SETUP.to_string(), SETUP_ARGS.to_string())]
    );
    eventually("装好以后开转发", || system.route().is_some()).await;
    eventually("状态表写装好了", || {
        host.state().is_some_and(|s| {
            s["installed"] == true && s["installing"] == false && s.get("error").is_none()
        })
    })
    .await;
    host.close().await;

    let root = tempfile::tempdir().unwrap();
    let host = slow(
        FakeSystem::new(false),
        root.path(),
        Err("你没有允许管理员权限，没有安装".into()),
    )
    .await;
    let first = call(&host, gv::TOOL_INSTALL, json!({})).await;
    assert_eq!(first["installing"], true, "{first}");
    eventually("没装上的原因写进状态表", || {
        host.state().is_some_and(|s| {
            s["installing"] == false
                && s["error"]
                    .as_str()
                    .is_some_and(|e| e.contains("没装上") && e.contains("没有允许"))
        })
    })
    .await;
    assert_eq!(host.elevated().len(), 1, "带着票据提权了一次");
    let status = call(&host, gv::TOOL_STATUS, json!({})).await;
    assert_eq!(status["installing"], false);
    assert!(
        status["error"]
            .as_str()
            .is_some_and(|e| e.contains("没有允许")),
        "{status}"
    );
    host.close().await;
}

/// 改 Windows 默认麦克风：设成 CABLE Output 以前记下原来的两个（数据目录的 default-mic.json），已经是 CABLE 时不覆盖；改回照记下的
/// 改（默认、通信各回各的）、忘掉；卸载时（cleanup）改回，没改过的不动；VB-CABLE 不卸。
#[tokio::test]
async fn default_mic_remembers_restores_and_cleanup_puts_it_back() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let host = host(system.clone(), root.path()).await;
    let data = root.path().join("data");
    let set = call(&host, gv::TOOL_DEFAULT_MIC, json!({"use": "cable"})).await;
    assert_eq!(set["defaultMic"], CABLE_OUT);
    let remembered = gv::remembered::load(&data);
    assert_eq!(remembered.previous_default_mic.as_deref(), Some("{mic}"));
    assert_eq!(
        remembered.previous_communications_mic.as_deref(),
        Some("{headset}")
    );
    eventually("状态跟着变", || {
        host.state().is_some_and(|s| s["defaultIsCable"] == true)
    })
    .await;
    // 再设一次：已经是 CABLE，不把 CABLE 当成“原来的”
    call(&host, gv::TOOL_DEFAULT_MIC, json!({"use": "cable"})).await;
    assert_eq!(gv::remembered::load(&data), remembered);
    let status = call(&host, gv::TOOL_STATUS, json!({})).await;
    assert_eq!(status["canRestoreDefaultMic"], true);
    assert_eq!(status["windowsDefaultIsCable"], true);

    let restored = call(&host, gv::TOOL_DEFAULT_MIC, json!({"use": "restore"})).await;
    assert_eq!(restored["restored"], true);
    let defaults = system.defaults.lock().unwrap().clone();
    assert_eq!(defaults.0.unwrap().id, "{mic}");
    assert_eq!(defaults.1.unwrap().id, "{headset}");
    assert!(gv::remembered::load(&data).is_empty());
    let out = host
        .call_tool(gv::TOOL_DEFAULT_MIC, json!({"use": "restore"}))
        .await
        .unwrap();
    assert!(
        out.is_error && out.text.contains("没有记下"),
        "{}",
        out.text
    );

    // 卸载时：改过的改回去
    call(&host, gv::TOOL_DEFAULT_MIC, json!({"use": "cable"})).await;
    let before = system.sets.lock().unwrap().len();
    let cleaned = call(&host, gv::TOOL_CLEANUP, json!({})).await;
    assert_eq!(cleaned["restored"], true);
    assert!(system.sets.lock().unwrap().len() > before);
    assert_eq!(
        system.defaults.lock().unwrap().0.clone().unwrap().id,
        "{mic}"
    );
    // 没改过的：不动
    let before = system.sets.lock().unwrap().len();
    let cleaned = call(&host, gv::TOOL_CLEANUP, json!({})).await;
    assert_eq!(cleaned["restored"], false);
    assert_eq!(system.sets.lock().unwrap().len(), before);
    host.close().await;
}

/// 试一下：往虚拟麦克风放测试音、从 CABLE Output 录回来。
#[tokio::test]
async fn test_plays_a_tone_and_records_it_back() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let host = host(system.clone(), root.path()).await;
    eventually("转发开起来", || system.route().is_some()).await;
    let result = call(&host, gv::TOOL_TEST, json!({})).await;
    assert_eq!(result["ok"], true);
    assert_eq!(result["peak"], 0.5);
    assert_eq!(system.route().unwrap().said.lock().unwrap().len(), 1);
    host.close().await;
}

/// 清单检查（插件标准）没有错；插件只依赖插件桥；工具、受众、方法、事件、状态、往外写的东西和卸载时调的工具都在清单里。
#[test]
fn the_manifest_is_valid_and_the_crate_only_depends_on_the_bridge() {
    use kotone_plugin::manifest::{Activation, ActivationMode, Audience};
    let manifest = kotone_plugin::Manifest::from_toml(gv::MANIFEST).unwrap();
    let problems: Vec<_> = manifest
        .validate(&kotone_plugin::Rules { builtin: true })
        .into_iter()
        .filter(|p| p.is_error())
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    let cargo = include_str!("../Cargo.toml");
    for line in cargo
        .lines()
        .filter(|l| l.trim_start().starts_with("kotone"))
    {
        let name = line.trim_start().split(['.', ' ', '=']).next().unwrap();
        assert_eq!(name, "kotone-plugin", "{line}");
    }
    assert_eq!(manifest.id, gv::ID);
    assert_eq!(
        manifest.activation,
        Some(Activation::Mode(ActivationMode::Always))
    );
    let everyone = [
        Audience::Companion,
        Audience::Automation,
        Audience::External,
        Audience::Page,
    ];
    for tool in [
        gv::TOOL_STATUS,
        gv::TOOL_INSTALL,
        gv::TOOL_DEFAULT_MIC,
        gv::TOOL_TEST,
        gv::TOOL_CHANGER_SET,
        gv::TOOL_CHANGER_STATUS,
    ] {
        let declared = manifest.tools.iter().find(|t| t.name == tool).unwrap();
        assert_eq!(
            declared.visible_to, everyone,
            "{tool}：和以前的 voice_chat.* 一样谁都给"
        );
    }
    for tool in [
        gv::TOOL_RVC_DOWNLOAD,
        gv::TOOL_RVC_CLEANUP,
        gv::TOOL_RVC_VOICE_IMPORT,
        gv::TOOL_RVC_VOICE_RENAME,
        gv::TOOL_RVC_VOICE_DELETE,
        gv::TOOL_RVC_VOICE_UPDATE,
    ] {
        let declared = manifest.tools.iter().find(|t| t.name == tool).unwrap();
        assert_eq!(declared.visible_to, [Audience::Page], "{tool}");
    }
    let say_declared = manifest
        .tools
        .iter()
        .find(|t| t.name == gv::TOOL_SAY)
        .unwrap();
    assert_eq!(
        say_declared.visible_to,
        [
            Audience::Companion,
            Audience::Automation,
            Audience::External
        ],
        "game-voice.say 给伙伴、自动化、外部 Agent，不直接给页面"
    );
    let cleanup_declared = manifest
        .tools
        .iter()
        .find(|t| t.name == gv::TOOL_CLEANUP)
        .unwrap();
    assert!(
        cleanup_declared.visible_to.is_empty(),
        "{}",
        gv::TOOL_CLEANUP
    );
    assert!(manifest.methods.is_empty(), "不再声明 [[methods]]");
    let event = manifest.event("game-voice.said").unwrap();
    assert!(!event.external, "照旧不给外部 Agent");
    assert!(manifest.state.is_some());
    let declares = manifest.declares.as_ref().unwrap();
    assert_eq!(declares.cleanup.as_deref(), Some(gv::TOOL_CLEANUP));
    assert_eq!(declares.external_writes.len(), 2);
    assert_eq!(
        declares.network,
        [
            "download.vb-audio.com",
            "api.nuget.org",
            "hf-mirror.com",
            "huggingface.co",
            "modelscope.cn"
        ]
    );
    let fields: Vec<&str> = manifest
        .settings
        .as_ref()
        .unwrap()
        .fields
        .iter()
        .map(|f| f.id.as_str())
        .collect();
    assert_eq!(
        fields,
        [
            "include_mic",
            "mic_device",
            "mic_gain",
            "changer_mode",
            "changer_preset",
            "changer_pitch",
            "changer_monitor"
        ]
    );
    // 旧名对新名：入口的方法换成入口自己的名字
    let old: Vec<&str> = gv::OLD_TOOLS.iter().map(|(o, _)| *o).collect();
    assert_eq!(
        old,
        [
            "voice_chat.status",
            "voice_chat.install",
            "voice_chat.default_mic",
            "voice_chat.say",
            "voice_chat.test"
        ]
    );
}

/// 用嘴说还是打字的那条规矩写在技能的一句说明里（插件开着时她的上下文里就有，不只在按需读的全文里）；工具名是新的。
#[test]
fn the_skill_carries_the_voice_or_typing_rule_in_its_description() {
    let (name, text) = gv::SKILLS[0];
    assert_eq!(name, "game-voice");
    let description = text
        .lines()
        .find_map(|l| l.strip_prefix("description: "))
        .unwrap();
    for must in ["game-voice.say", "game_chat.send", "打字"] {
        assert!(description.contains(must), "{must}");
    }
    assert!(!text.contains("voice_chat."), "旧工具名");
}

/// 原来那条 said 推送的卡片（`pushes.rs` 的 `plan`：上一句说完 2 分钟内、不满 20 句的并进同一张，key 是第一句的时间）：自带的
/// “替你说了一句以后留一张卡片”照事件的 `recent` 分组，规矩写在程序里——这里只看程序和清单对得上（真的跑程序、比卡片的回放测试在
/// 外壳：`apps/desktop/src-tauri/src/plugins/game_voice.rs`）。
#[test]
fn the_bundled_automations_are_valid_and_all_embedded() {
    use kotone_plugin::bundle::{validate_path, Level};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let report = validate_path(dir, &kotone_plugin::Rules { builtin: true }).unwrap();
    let fails: Vec<String> = report
        .sections
        .iter()
        .flat_map(|s| &s.lines)
        .filter(|l| l.level == Level::Fail)
        .map(|l| l.text.clone())
        .collect();
    assert!(fails.is_empty(), "{fails:?}");
    let mut on_disk: Vec<(String, String)> = std::fs::read_dir(dir.join("automations"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "luau"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                std::fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    on_disk.sort();
    let mut embedded: Vec<(String, String)> = gv::AUTOMATIONS
        .iter()
        .map(|(n, t)| (n.to_string(), t.to_string()))
        .collect();
    embedded.sort();
    assert_eq!(embedded, on_disk);
    for (file, text) in gv::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(text).unwrap();
        assert!(
            header.default_enabled,
            "{file}：默认开（和以前的推送、本机那一遍一样）"
        );
        for param in &header.params {
            assert!(!param.description.is_empty(), "{file} {}", param.id);
        }
    }
    let said = gv::AUTOMATIONS
        .iter()
        .find(|(f, _)| *f == "said.luau")
        .unwrap()
        .1;
    assert!(said.contains(gv::SAID_CARD));
}

/// 清单、自带的自动化、首页和卡片里给玩家看的字都有英文；英文里没有用不到的条目。
#[test]
fn every_player_facing_text_has_an_english_translation() {
    let en: Map<String, Value> = serde_json::from_str(include_str!("../messages/en.json")).unwrap();
    let mut wanted: Vec<String> = Vec::new();
    for app in [gv::HOME_APP, gv::SAID_APP] {
        for marker in ["t(\"", "N(\""] {
            for (at, _) in app.match_indices(marker) {
                let before = app[..at].chars().last();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                    continue;
                }
                let rest = &app[at + marker.len() - 1..];
                let literal: String = serde_json::Deserializer::from_str(rest)
                    .into_iter::<String>()
                    .next()
                    .unwrap()
                    .unwrap();
                wanted.push(literal);
            }
        }
    }
    assert!(wanted.len() > 40, "页面里认出的字太少：{}", wanted.len());
    let manifest = kotone_plugin::Manifest::from_toml(gv::MANIFEST).unwrap();
    wanted.push(manifest.name.clone());
    wanted.push(manifest.description.clone());
    wanted.extend(manifest.tools.iter().filter_map(|t| t.title.clone()));
    wanted.extend(manifest.events.iter().map(|e| e.label.clone()));
    wanted.extend(manifest.pages.iter().map(|p| p.title.clone()));
    for card in &manifest.cards {
        wanted.push(card.title.clone());
        wanted.push(card.description.clone());
    }
    for (file, text) in gv::AUTOMATIONS {
        let header = kotone_plugin::bundle::parse_automation(text).unwrap();
        assert!(!header.name.is_empty(), "{file}");
        wanted.push(header.name.clone());
        wanted.push(header.description.clone());
        for param in &header.params {
            wanted.push(param.label.clone());
            wanted.push(param.description.clone());
        }
    }
    for field in &manifest.settings.unwrap().fields {
        wanted.push(field.label.clone());
        wanted.push(field.description.clone());
    }
    wanted.retain(|w| !w.is_empty());
    let missing: Vec<&String> = wanted.iter().filter(|w| !en.contains_key(*w)).collect();
    assert!(missing.is_empty(), "没有英文：{missing:?}");
    let unused: Vec<&String> = en.keys().filter(|k| !wanted.contains(k)).collect();
    assert!(unused.is_empty(), "用不到的英文：{unused:?}");
}

/// 送首页、卡片的 HTML：翻译嵌进 `MESSAGES`，其余一字不改；首页是清单里的页面、卡片是清单里的卡片；旧地址（3c 以前外壳里的
/// 页面）指到它们；首页调的工具都给页面；“说一句”跑插件带的自动化“试说一句”（它经地基的入口说），页面不直接调入口和插件的方法。
#[test]
fn the_card_carries_its_translations() {
    for (app, key, english) in [
        (gv::SAID_APP, "她对队友说了", "She said to teammates"),
        (
            gv::HOME_APP,
            "实时变声器控制",
            "Real-Time Voice Changer Controls",
        ),
    ] {
        let html = gv::app_html(app);
        assert_eq!(app.matches(gv::MESSAGES_SLOT).count(), 1);
        assert!(!html.contains(gv::MESSAGES_SLOT));
        let start = html.find("var MESSAGES = ").unwrap() + "var MESSAGES = ".len();
        let end = start
            + html[start..]
                .find(";\n")
                .or_else(|| html[start..].find(";\r\n"))
                .unwrap();
        let embedded: Value = serde_json::from_str(&html[start..end]).unwrap();
        assert_eq!(embedded["en"][key], english);
        assert!(!html[start..end].contains("</"));
        let (before, after) = app.split_once(gv::MESSAGES_SLOT).unwrap();
        assert!(html.starts_with(before) && html.ends_with(after));
    }
    let manifest = kotone_plugin::Manifest::from_toml(gv::MANIFEST).unwrap();
    let cards: Vec<&str> = manifest.cards.iter().map(|c| c.uri.as_str()).collect();
    assert_eq!(cards, [gv::SAID_CARD]);
    let pages: Vec<&str> = manifest.pages.iter().map(|p| p.uri.as_str()).collect();
    assert_eq!(pages, [gv::HOME_PAGE]);
    assert_eq!(
        gv::OLD_PAGES,
        [
            ("ui://kotone/game-voice/home", gv::HOME_PAGE),
            ("ui://kotone/game-voice/said", gv::SAID_CARD)
        ]
    );
    for tool in [
        gv::TOOL_STATUS,
        gv::TOOL_INSTALL,
        gv::TOOL_DEFAULT_MIC,
        gv::TOOL_TEST,
        gv::TOOL_MICS,
        gv::TOOL_CHANGER_SET,
        gv::TOOL_RVC_DOWNLOAD,
        gv::TOOL_RVC_CLEANUP,
        gv::TOOL_RVC_VOICE_IMPORT,
        gv::TOOL_RVC_VOICE_RENAME,
        gv::TOOL_RVC_VOICE_DELETE,
        gv::TOOL_RVC_VOICE_UPDATE,
    ] {
        assert!(gv::HOME_APP.contains(&format!("call(\"{tool}\"")), "{tool}");
        let declared = manifest.tools.iter().find(|t| t.name == tool).unwrap();
        assert!(
            declared
                .visible_to
                .contains(&kotone_plugin::manifest::Audience::Page),
            "{tool}"
        );
    }
    // “说一句”跑这个插件带的自动化“试说一句”（`kotone.automation.run`，记为玩家）；页面不直接调 game-voice.say
    assert!(gv::HOME_APP.contains("call(\"kotone.automation.run\", { automation: \"try-say\" })"));
    assert!(!gv::HOME_APP.contains("call(\"game_voice.say\""));
    assert!(!gv::HOME_APP.contains(&format!("call(\"{}\"", gv::TOOL_SAY)));
    let try_say = gv::AUTOMATIONS
        .iter()
        .find(|(f, _)| *f == "try-say.luau")
        .unwrap()
        .1;
    let header = kotone_plugin::bundle::parse_automation(try_say).unwrap();
    assert!(
        kotone_plugin::bundle::AUTOMATION_TRIGGER_KEYS
            .iter()
            .all(|k| !header.rest.contains_key(*k)),
        "只在页面上点了才跑"
    );
    assert!(try_say.contains("tool(\"game-voice.say\""));
}

/// `game-voice.mics`（只给首页）：录音设备里能写进 `mic_device` 的，不含 CABLE Output，标出 Windows 默认的那个。
#[tokio::test]
async fn mics_lists_real_recording_devices_without_cable_output() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let host = host(system.clone(), root.path()).await;
    let result = call(&host, gv::TOOL_MICS, json!({})).await;
    let mics = result["mics"].as_array().unwrap();
    assert!(!mics.is_empty());
    assert!(mics
        .iter()
        .all(|m| !m["name"].as_str().unwrap().starts_with("CABLE Output")));
    assert_eq!(
        mics.iter().filter(|m| m["isDefault"] == true).count(),
        1,
        "{mics:?}"
    );
    host.close().await;
}

/// 实时变声器工具（`game-voice.changer_set` / `game-voice.changer_status`）、`status` 字段、重启后从 `data/changer.json` 恢复、
/// 设置页修改热更新，以及 `companion_audible` 自动闪避。
#[tokio::test]
async fn changer_tools_persist_live_update_and_companion_ducks() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let host = host_with(
        system.clone(),
        root.path(),
        Fake {
            settings_version: 1,
            ..Fake::default()
        },
    )
    .await;
    eventually("转发开起来", || system.route().is_some()).await;
    let route = system.route().unwrap();
    route
        .level_bits
        .store(0.42_f32.to_bits(), Ordering::Relaxed);

    let initial = call(&host, gv::TOOL_CHANGER_STATUS, json!({})).await;
    assert_eq!(initial["enabled"], false);
    assert_eq!(initial["preset"], "off");
    assert_eq!(initial["presets"].as_array().unwrap().len(), 6);
    assert_eq!(initial["micLevel"], 0.42);

    let updated = call(
        &host,
        gv::TOOL_CHANGER_SET,
        json!({"preset": "loli", "pitchSemitones": 1.5, "monitor": true}),
    )
    .await;
    assert_eq!(updated["enabled"], true);
    assert_eq!(updated["preset"], "loli");
    assert_eq!(updated["pitchSemitones"], 1.5);
    assert_eq!(updated["effectiveSemitones"], 6.0);
    assert_eq!(updated["monitor"], true);
    assert_eq!(system.started.lock().unwrap().len(), 1, "不重启音频流");
    assert_eq!(
        route.changers.lock().unwrap().last().unwrap().preset,
        gv::changer::ChangerPreset::Loli
    );

    let st = call(&host, gv::TOOL_STATUS, json!({})).await;
    assert_eq!(st["changer"]["preset"], "loli");
    assert_eq!(st["micLevel"], 0.42);
    assert_eq!(st["companionDucking"], false);

    // 琴音本地出声时触发闪避
    host.set_companion_audible(true);
    eventually("开启闪避", || {
        route.companion_speaking.load(Ordering::Relaxed)
    })
    .await;
    host.set_companion_audible(false);
    eventually("解除闪避", || {
        !route.companion_speaking.load(Ordering::Relaxed)
    })
    .await;

    // 设置页改回 radio：不重启音频流，热更新并覆盖持久化
    let mut change = Map::new();
    change.insert("changer_preset".into(), json!("radio"));
    host.set_settings(change, BTreeMap::new()).await;
    eventually("热更新为 radio", || {
        route
            .changers
            .lock()
            .unwrap()
            .last()
            .is_some_and(|c| c.preset == gv::changer::ChangerPreset::Radio)
    })
    .await;
    assert_eq!(
        system.started.lock().unwrap().len(),
        1,
        "仅变声设置不重启流"
    );
    host.close().await;

    // 重启后（即使宿主设置为空），仍从 data/changer.json 恢复 radio
    let system2 = FakeSystem::new(true);
    let host2 = self::host(system2.clone(), root.path()).await;
    eventually("重启后开转发", || system2.route().is_some()).await;
    let restored = call(&host2, gv::TOOL_CHANGER_STATUS, json!({})).await;
    assert_eq!(restored["preset"], "radio");
    host2.close().await;
}

#[tokio::test]
async fn status_reads_kotone_channel_share_state_from_host() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let host = host_with(
        system,
        root.path(),
        Fake {
            kotone_state: Some(json!({
                "hearing": {
                    "ready": true,
                    "wakeModelReady": true,
                    "listening": [],
                    "channelShare": {
                        "enabled": true,
                        "active": true,
                        "listeningProcesses": ["KOOK.exe"],
                        "mirrorDevice": CABLE_IN,
                        "mirrorReady": true,
                        "permissionMode": "chat-only"
                    }
                }
            })),
            ..Fake::default()
        },
    )
    .await;
    let st = call(&host, gv::TOOL_STATUS, json!({})).await;
    assert_eq!(st["wakeModelReady"], true);
    assert_eq!(st["channelShare"]["enabled"], true);
    assert_eq!(st["channelShare"]["active"], true);
    assert_eq!(
        st["channelShare"]["listeningProcesses"],
        json!(["KOOK.exe"])
    );
    assert_eq!(st["channelShare"]["mirrorReady"], true);
    assert_eq!(st["channelShare"]["permissionMode"], "chat-only");
    host.close().await;
}

fn encode_varint_test(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let byte = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            break;
        } else {
            out.push(byte | 0x80);
        }
    }
}

fn encode_len_field_test(field: u32, data: &[u8], out: &mut Vec<u8>) {
    encode_varint_test((u64::from(field) << 3) | 2, out);
    encode_varint_test(data.len() as u64, out);
    out.extend_from_slice(data);
}

fn encode_varint_field_test(field: u32, val: u64, out: &mut Vec<u8>) {
    encode_varint_test(u64::from(field) << 3, out);
    encode_varint_test(val, out);
}

fn synthetic_rvc_v2_onnx_bytes(sr: &str) -> Vec<u8> {
    let mut graph = Vec::new();
    encode_len_field_test(2, b"rvc_v2_synth", &mut graph);
    for (name, ty, dims) in [
        ("phone", 1, &[-1_i64, -1, 768][..]),
        ("phone_lengths", 7, &[1][..]),
        ("pitch", 7, &[1, -1][..]),
        ("pitchf", 1, &[1, -1][..]),
        ("ds", 7, &[1][..]),
        ("rnd", 1, &[1, 192, -1][..]),
    ] {
        let mut shape = Vec::new();
        for &d in dims {
            let mut dim = Vec::new();
            if d >= 0 {
                encode_varint_field_test(1, d as u64, &mut dim);
            } else {
                encode_len_field_test(2, b"T", &mut dim);
            }
            encode_len_field_test(1, &dim, &mut shape);
        }
        let mut tensor_type = Vec::new();
        encode_varint_field_test(1, ty as u64, &mut tensor_type);
        encode_len_field_test(2, &shape, &mut tensor_type);
        let mut type_proto = Vec::new();
        encode_len_field_test(1, &tensor_type, &mut type_proto);
        let mut vi = Vec::new();
        encode_len_field_test(1, name.as_bytes(), &mut vi);
        encode_len_field_test(2, &type_proto, &mut vi);
        encode_len_field_test(11, &vi, &mut graph);
    }
    let mut shape = Vec::new();
    let mut dim = Vec::new();
    encode_varint_field_test(1, 1, &mut dim);
    encode_len_field_test(1, &dim, &mut shape);
    let mut tt = Vec::new();
    encode_varint_field_test(1, 1, &mut tt);
    encode_len_field_test(2, &shape, &mut tt);
    let mut tp = Vec::new();
    encode_len_field_test(1, &tt, &mut tp);
    let mut out_vi = Vec::new();
    encode_len_field_test(1, b"audio", &mut out_vi);
    encode_len_field_test(2, &tp, &mut out_vi);
    encode_len_field_test(12, &out_vi, &mut graph);

    let mut model = Vec::new();
    encode_len_field_test(3, b"pytorch", &mut model);
    encode_len_field_test(8, &graph, &mut model);
    let mut meta = Vec::new();
    encode_len_field_test(1, b"sample_rate", &mut meta);
    encode_len_field_test(2, sr.as_bytes(), &mut meta);
    encode_len_field_test(14, &meta, &mut model);
    model
}

#[tokio::test]
async fn rvc_voice_management_mode_switching_persistence_and_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let system = FakeSystem::new(true);
    let host = host_with(
        system.clone(),
        root.path(),
        Fake {
            settings_version: 1,
            ..Fake::default()
        },
    )
    .await;
    eventually("转发开起来", || system.route().is_some()).await;
    let route = system.route().unwrap();

    // 1. 尚无声线时切入 RVC 模式：允许切换并标记 needsVoice = true
    let empty_rvc = call(&host, gv::TOOL_CHANGER_SET, json!({"mode": "rvc"})).await;
    assert_eq!(empty_rvc["mode"], "rvc");
    assert_eq!(empty_rvc["needsVoice"], true);

    // 2. 导入两个本地 .onnx 声线（非 RVC 模型拒收）
    let bad_path = root.path().join("bad.txt");
    std::fs::write(&bad_path, b"not onnx").unwrap();
    let err = host
        .call_tool(gv::TOOL_RVC_VOICE_IMPORT, json!({"path": bad_path}))
        .await
        .unwrap();
    assert!(err.is_error);

    let v1_src = root.path().join("Kotone_48k.onnx");
    std::fs::write(&v1_src, synthetic_rvc_v2_onnx_bytes("48000")).unwrap();
    let imp1 = call(
        &host,
        gv::TOOL_RVC_VOICE_IMPORT,
        json!({"path": v1_src, "name": "琴音少女"}),
    )
    .await;
    assert_eq!(imp1["voice"]["id"], "kotone-48k");
    assert_eq!(imp1["voice"]["sampleRate"], 48_000);

    let v2_src = root.path().join("Uncle_32k.onnx");
    std::fs::write(&v2_src, synthetic_rvc_v2_onnx_bytes("32000")).unwrap();
    let imp2 = call(
        &host,
        gv::TOOL_RVC_VOICE_IMPORT,
        json!({"path": v2_src, "name": "磁性低音"}),
    )
    .await;
    assert_eq!(imp2["voice"]["id"], "uncle-32k");
    assert_eq!(imp2["voice"]["sampleRate"], 32_000);

    // 3. 重命名与独立参数调整
    let renamed = call(
        &host,
        gv::TOOL_RVC_VOICE_RENAME,
        json!({"id": "uncle-32k", "name": "低沉大叔"}),
    )
    .await;
    assert_eq!(renamed["voice"]["name"], "低沉大叔");

    let updated = call(
        &host,
        gv::TOOL_RVC_VOICE_UPDATE,
        json!({
            "id": "uncle-32k",
            "pitchSemitones": -3.5,
            "rmsMixRate": 0.6,
            "silenceThresholdDb": -42.0,
            "f0Engine": "rmvpe",
            "device": "cpu"
        }),
    )
    .await;
    assert_eq!(updated["voice"]["params"]["pitchSemitones"], -3.5);
    assert_eq!(updated["voice"]["params"]["f0Engine"], "rmvpe");
    assert_eq!(updated["voice"]["params"]["device"], "cpu");

    // 4. 通过 voiceName 模糊切换声线：自动进 RVC 模式并加载该声线参数
    let sw = call(&host, gv::TOOL_CHANGER_SET, json!({"voiceName": "大叔"})).await;
    assert_eq!(sw["mode"], "rvc");
    assert_eq!(sw["rvc"]["activeVoiceId"], "uncle-32k");
    assert_eq!(sw["rvc"]["activeVoiceName"], "低沉大叔");
    assert_eq!(sw["rvc"]["activeParams"]["pitchSemitones"], -3.5);
    assert_eq!(sw["rvc"]["activeParams"]["f0Engine"], "rmvpe");
    assert_eq!(
        route
            .changers
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .rvc
            .voice_id
            .as_deref(),
        Some("uncle-32k")
    );

    // 切到 DSP、再切回 Off、再切回 RVC
    let dsp = call(&host, gv::TOOL_CHANGER_SET, json!({"preset": "loli"})).await;
    assert_eq!(dsp["mode"], "dsp");
    let off = call(&host, gv::TOOL_CHANGER_SET, json!({"preset": "off"})).await;
    assert_eq!(off["mode"], "off");
    let back_rvc = call(&host, gv::TOOL_CHANGER_SET, json!({"mode": "rvc"})).await;
    assert_eq!(back_rvc["mode"], "rvc");
    assert_eq!(back_rvc["rvc"]["activeVoiceId"], "uncle-32k");
    host.close().await;

    // 5. 重启后保留 RVC 模式与声线独立参数
    let system2 = FakeSystem::new(true);
    let host2 = self::host(system2.clone(), root.path()).await;
    eventually("重启后开转发", || system2.route().is_some()).await;
    let restored = call(&host2, gv::TOOL_CHANGER_STATUS, json!({})).await;
    assert_eq!(restored["mode"], "rvc");
    assert_eq!(restored["rvc"]["activeVoiceId"], "uncle-32k");
    assert_eq!(restored["rvc"]["activeParams"]["pitchSemitones"], -3.5);

    // 6. 删除一条声线并验证清理全部 RVC 资产
    let del = call(
        &host2,
        gv::TOOL_RVC_VOICE_DELETE,
        json!({"id": "uncle-32k"}),
    )
    .await;
    assert_eq!(del["deleted"], "uncle-32k");
    assert_eq!(del["rvc"]["activeVoiceId"], Value::Null);

    let cleaned = call(&host2, gv::TOOL_RVC_CLEANUP, json!({"target": "all"})).await;
    assert_eq!(cleaned["cleaned"], "all");
    assert_eq!(cleaned["changer"]["mode"], "off");
    assert!(!root.path().join("data/rvc").exists());
    host2.close().await;
}
