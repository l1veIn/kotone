//! 游戏库插件（ADR 069）：“电脑里有什么游戏”。走插件桥（ADR 065），编进 Kotone、在 Kotone 进程里跑（进程内传输）。
//!
//! - 游戏：自带的（`data/games.json`）加玩家自己加的、改过的（插件数据目录，[`library`]）；认游戏、启动、图标唯一的来源，外壳
//!   也经这个 crate 读（[`library::Library`]）；
//! - 工具：`find`（找本机装了的游戏）、`launch`、`close`、`focus`、`update`、`state`、`export`（导出一个游戏的小 JSON）、
//!   `import`（导入小 JSON 或旧的 `.kprofile`）、`channel.next`（切到下一个频道）、`hotwords`（识别时的热词，清单 `[hotwords]`）；
//! - 发聊天的方法（ADR 069 第 2 期下半，[`chat`]）：每个游戏的按键数据写进状态表 `chat`，清单里 `keys_in_state = "chat"` 的
//!   方法让宿主照着登记 `game_chat.send`，地基照着按；
//! - 事件：`started` / `stopped`（清单里声明成“游戏开了 / 关了”的信号，等游戏的插件照它们启动、停下）、`focused` /
//!   `unfocused`；
//! - 状态表：`known`（认得的游戏、两个兼容标记和聊天区，地基从这里读）、`running`、`foreground`、`startedAt`、`chat`、
//!   `channel`（每个游戏现在选的频道），变化时 `state.patch`；
//! - 自带的自动化（[`AUTOMATIONS`]）：对局复盘 `match-recap`（游戏关了，一局够长、这局有记录就叫她整理，ADR 069 第 3 期）；
//! - 「游戏库」页（ADR 069 第 4 期）：MCP App `ui://game-library/main`（`app/main.html`，不用任何库、不连网），本机装了的游戏、
//!   启动 / 切到前台 / 更新，每个游戏一页（怎么认它、启动路径、图标、两个兼容标记、聊天键、频道、热词、控制台通道），导出导入。
//!   页面经桥调标了 `page` 的工具（只给页面的：`games`、`save`、`remove`、`icon`、`console`）；给玩家看的字的英文在
//!   `messages/en.json`，送页面时嵌进去（[`app_html`]），页面按宿主给的语言挑；
//! - 技能（[`SKILLS`]）、文字（[`MESSAGES`]）：编进 Kotone 的插件没有可读的文件夹，外壳把它们交给她的上下文和插件页（ADR 066）。
//!
//! 外壳拿 [`MANIFEST`] 和 [`server`] 登记成内置插件；测试用 [`server_with`] 换上假电脑（[`system::FakeSystem`]）。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use kotone_plugin::bridge::EmitParams;
use kotone_plugin::sdk::{Bridge, Context, LogLevel, PluginServer, ToolError, ToolOutput};
use serde_json::{json, Value};

pub mod chat;
pub mod console;
pub mod find;
mod kprofile;
pub mod library;
mod page;
pub mod system;
pub mod upgrade;
pub mod watch;

use find::InstalledGame;
use library::Library;
use system::System;
use watch::{Change, Tracker};

/// 清单（`plugin.toml`）。
pub const MANIFEST: &str = include_str!("../plugin.toml");
/// 自带的自动化（`automations/*.luau`，（文件名，文字））：编进 Kotone 的插件没有可读的文件夹，外壳把它们交给宿主
/// （`PluginHost::embed_automations`），和第三方插件文件夹里的走同一套读法、实例、升级（ADR 067 / 069 第 3 期）。
pub const AUTOMATIONS: &[(&str, &str)] = &[(
    "match-recap.luau",
    include_str!("../automations/match-recap.luau"),
)];
/// 技能（`skills/<名字>/SKILL.md`，（名字，文字））：她的上下文里只放名字和一句描述，要用时读全文（锚点原则 5）。
pub const SKILLS: &[(&str, &str)] = &[(
    "game-library",
    include_str!("../skills/game-library/SKILL.md"),
)];
/// 给玩家看的字的翻译（`messages/<语言>.json`，（语言，文字））：清单里写的中文就是键（ADR 066“国际化”）。
pub const MESSAGES: &[(&str, &str)] = &[("en", include_str!("../messages/en.json"))];
/// 「游戏库」页的地址（清单 `[[pages]]`）。
pub const PAGE: &str = "ui://game-library/main";
/// 「游戏库」页（MCP App）的 HTML，文字还没嵌进去（[`app_html`]）。
pub const APP: &str = include_str!("../app/main.html");
/// 页面里放文字的那个位置：`const MESSAGES = /*KOTONE_MESSAGES*/{};`。
pub const MESSAGES_SLOT: &str = "/*KOTONE_MESSAGES*/{}";
/// 插件 id。
pub const ID: &str = "game-library";
/// 多久看一次进程和前台（和本体游戏中心原来的轮询一样）。
pub const POLL: Duration = Duration::from_secs(2);
/// 切到前台后等游戏重绘一下，紧接着的截图 / 识别才拿得到画面（和原来的 `game.focus` 一样）。
const AFTER_FOCUS: Duration = Duration::from_millis(250);

/// 真的这台电脑上的游戏库。
pub fn server() -> PluginServer {
    server_with(Arc::new(system::Windows), POLL)
}

struct Inner {
    system: Arc<dyn System>,
    tracker: Mutex<Tracker>,
    /// 游戏库（宿主给了数据目录以后换成数据目录里的，[`Inner::library_for`]）。
    library: Mutex<Library>,
    /// 页面要过的图标（已安装游戏的 id → 字节；None = 取不到），取一次就记住。
    icons: Mutex<std::collections::HashMap<String, Option<Vec<u8>>>>,
}

impl Inner {
    fn tracker(&self) -> std::sync::MutexGuard<'_, Tracker> {
        self.tracker.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn library(&self) -> Library {
        self.library
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 游戏库：还没接上数据目录就照宿主给的接上（握手里的 `dirs.data`）。
    fn library_for(&self, bridge: &Bridge) -> Library {
        let mut library = self.library.lock().unwrap_or_else(|e| e.into_inner());
        if library.dir().is_none() {
            if let Some(dirs) = bridge.dirs() {
                *library = Library::open(dirs.data);
            }
        }
        library.clone()
    }

    /// 看进程前换上游戏库现在认得的游戏和每个游戏发聊天的按键数据。
    fn refresh_known(&self) {
        let library = self.library();
        let known = library.games().iter().map(library::Game::known).collect();
        let chat = json!(library.chat_methods());
        let mut tracker = self.tracker();
        tracker.set_known(known);
        tracker.set_chat(chat);
    }
}

/// 换一台电脑、换轮询间隔（测试）。
pub fn server_with(system: Arc<dyn System>, poll: Duration) -> PluginServer {
    let inner = Arc::new(Inner {
        system,
        tracker: Mutex::new(Tracker::new(watch::known_games())),
        library: Mutex::new(Library::builtin_only()),
        icons: Mutex::new(Default::default()),
    });
    let tool = |f: fn(Arc<Inner>, Context, Value) -> ToolFuture| {
        let inner = inner.clone();
        move |ctx: Context, args: Value| f(inner.clone(), ctx, args)
    };
    let watcher = inner.clone();
    PluginServer::from_toml(MANIFEST)
        .expect("plugin.toml")
        .tool(
            "game-library.find",
            tool(|i, _, a| Box::pin(find_tool(i, a))),
        )
        .tool(
            "game-library.launch",
            tool(|i, c, a| Box::pin(launch(i, c, a))),
        )
        .tool(
            "game-library.close",
            tool(|i, c, a| Box::pin(close(i, c, a))),
        )
        .tool(
            "game-library.focus",
            tool(|i, c, a| Box::pin(focus(i, c, a))),
        )
        .tool(
            "game-library.update",
            tool(|i, c, a| Box::pin(update(i, c, a))),
        )
        .tool(
            "game-library.state",
            tool(|i, c, a| Box::pin(state(i, c, a))),
        )
        .tool(
            "game-library.export",
            tool(|i, c, a| Box::pin(export(i, c, a))),
        )
        .tool(
            "game-library.import",
            tool(|i, c, a| Box::pin(import(i, c, a))),
        )
        .tool(
            "game-library.channel.next",
            tool(|i, c, a| Box::pin(channel_next(i, c, a))),
        )
        .tool(
            "game-library.hotwords",
            tool(|i, c, a| Box::pin(hotwords(i, c, a))),
        )
        .tool(
            "game-library.games",
            tool(|i, c, a| Box::pin(page::games(i, c, a))),
        )
        .tool(
            "game-library.save",
            tool(|i, c, a| Box::pin(page::save(i, c, a))),
        )
        .tool(
            "game-library.remove",
            tool(|i, c, a| Box::pin(page::remove(i, c, a))),
        )
        .tool(
            "game-library.icon",
            tool(|i, c, a| Box::pin(page::icon(i, c, a))),
        )
        .tool(
            "game-library.console",
            tool(|i, c, a| Box::pin(page::console(i, c, a))),
        )
        .app(PAGE, app_html())
        .on_start(move |bridge| watch_loop(watcher.clone(), bridge, poll))
}

type ToolFuture = kotone_plugin::sdk::BoxFuture<Result<ToolOutput, ToolError>>;

/// 「游戏库」页的 HTML：把 `messages/` 里的翻译嵌进 [`MESSAGES_SLOT`]（`{"en": {"原文": "译文"}}`；`</` 写成 `<\/`，
/// 字里有 `</script>` 也关不掉脚本）。浏览器预览（`apps/desktop/vite.config.ts`）照同样的规矩嵌。
pub fn app_html() -> String {
    let messages: serde_json::Map<String, Value> = MESSAGES
        .iter()
        .map(|(lang, text)| {
            let parsed: Value =
                serde_json::from_str(text).expect("messages/*.json 是 JSON（测试锁着）");
            (lang.to_string(), parsed)
        })
        .collect();
    let json = Value::Object(messages).to_string().replace("</", "<\\/");
    APP.replacen(MESSAGES_SLOT, &json, 1)
}

/// 在后台线程上问电脑（读注册表、枚举窗口可能要几百毫秒）。
async fn blocking<T: Send + 'static>(
    inner: &Arc<Inner>,
    f: impl FnOnce(&dyn System) -> T + Send + 'static,
) -> Result<T, ToolError> {
    let system = inner.system.clone();
    tokio::task::spawn_blocking(move || f(system.as_ref()))
        .await
        .map_err(|e| ToolError::new(format!("看电脑时出错：{e}")))
}

// ---------------------------------------------------------------- 看进程

/// 一直开着：每 `poll` 看一轮进程和前台，有变化就发事件、补状态表。和宿主断了（停下、崩了）就收手。
async fn watch_loop(inner: Arc<Inner>, bridge: Bridge, poll: Duration) {
    inner.library_for(&bridge);
    // 第一次写状态表前换上数据目录里的游戏（玩家自己加的），`known` 一开始就全
    let refreshed = inner.clone();
    let _ = tokio::task::spawn_blocking(move || refreshed.refresh_known()).await;
    let mut last = inner.tracker().state();
    if let Err(e) = bridge.state_put(last.clone()).await {
        bridge
            .log(LogLevel::Warning, format!("写状态表失败：{e}"))
            .await;
    }
    while !bridge.is_closed() {
        // 玩家可能刚加了、改了、去掉了游戏（文件很小，每轮读一次）
        let refreshed = inner.clone();
        let _ = tokio::task::spawn_blocking(move || refreshed.refresh_known()).await;
        let seen = blocking(&inner, |s| (s.processes(), s.foreground(), s.now_ms())).await;
        if let Ok((processes, foreground, now)) = seen {
            // 刚开的游戏问一下它的进程真正是什么时候开始的（游戏库重启过也照真的算，`Tracker::step_with`）：只在看到“开了”
            // 的那一轮问，读一次进程表、开几个进程句柄，很快
            let system = inner.system.clone();
            let started = move |game: &watch::KnownGame| system.started_ms(&|p| game.matches(p));
            let (changes, current) = {
                let mut tracker = inner.tracker();
                let changes = tracker.step_with(&processes, foreground.as_deref(), now, &started);
                (changes, tracker.state())
            };
            // 先写状态表、再发事件：收到 started 的自动化去读状态表，已经能看到这个游戏。
            if let Some(patch) = watch::state_patch(&last, &current) {
                match bridge.state_patch(patch).await {
                    Ok(()) => last = current,
                    Err(e) => {
                        bridge
                            .log(LogLevel::Warning, format!("写状态表失败：{e}"))
                            .await
                    }
                }
            }
            for change in changes {
                emit(&bridge, &change).await;
            }
        }
        tokio::time::sleep(poll).await;
    }
}

async fn emit(bridge: &Bridge, change: &Change) {
    let params = EmitParams {
        event: format!("{ID}.{}", change.short()),
        data: change.data(),
        game: Some(change.game().to_string()),
        match_id: None,
        game_time: None,
    };
    if let Err(e) = bridge.emit_with(params).await {
        bridge
            .log(
                LogLevel::Warning,
                format!("发 {ID}.{} 失败：{e}", change.short()),
            )
            .await;
    }
}

// ---------------------------------------------------------------- 工具

fn text_arg<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

async fn find_tool(inner: Arc<Inner>, args: Value) -> Result<ToolOutput, ToolError> {
    let query = text_arg(&args, "query").map(str::to_string);
    let games = blocking(&inner, move |s| s.installed(query.as_deref())).await?;
    Ok(ToolOutput::json(json!({ "games": games })))
}

/// 工具里说的一个游戏：游戏库认得的（`lol`、玩家自己加的……）或 `find` 给的已安装游戏（`steam:570`……）。
struct Target {
    name: String,
    process_names: Vec<String>,
    /// 玩家填的启动路径（有就照它启动）。
    launch_path: String,
    /// 对应的已安装游戏（启动、更新要；认得的游戏按进程名、名字去 `find` 里对）。
    installed: Option<InstalledGame>,
}

async fn resolve(
    inner: &Arc<Inner>,
    ctx: &Context,
    args: &Value,
    need_installed: bool,
) -> Result<Target, ToolError> {
    let id = text_arg(args, "game")
        .ok_or_else(|| ToolError::new("要给 game：游戏 id 或已安装游戏 id"))?
        .to_string();
    let library = inner.library_for(ctx.bridge());
    let lookup = id.clone();
    let known = blocking(inner, move |_| library.get(&lookup)).await?;
    if let Some(game) = known {
        let installed = if need_installed {
            let (name, processes) = (game.name.clone(), game.process_names.clone());
            blocking(inner, move |s| {
                find::find_match(&s.installed(None), &name, &processes).cloned()
            })
            .await?
        } else {
            None
        };
        return Ok(Target {
            name: game.name,
            process_names: game.process_names,
            launch_path: game.launch_path,
            installed,
        });
    }
    let wanted = id.clone();
    let found = blocking(inner, move |s| {
        s.installed(None).into_iter().find(|g| g.id == wanted)
    })
    .await?
    .ok_or_else(|| {
        ToolError::new(format!(
            "不认得 {id}：游戏库认得的有 {}，装了的游戏用 game-library.find 看",
            inner
                .library()
                .games()
                .iter()
                .map(|g| g.id.as_str())
                .collect::<Vec<_>>()
                .join("、")
        ))
    })?;
    Ok(Target {
        name: found.name.clone(),
        process_names: found.process_names.clone(),
        launch_path: String::new(),
        installed: Some(found),
    })
}

fn matches(process_names: &[String], process: &str) -> bool {
    process_names
        .iter()
        .any(|p| p.eq_ignore_ascii_case(process))
}

async fn launch(inner: Arc<Inner>, ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let target = resolve(&inner, &ctx, &args, true).await?;
    let names = target.process_names.clone();
    let running = !names.is_empty()
        && blocking(&inner, move |s| {
            s.processes().iter().any(|p| matches(&names, p))
        })
        .await?;
    if running {
        return Ok(ToolOutput::json(
            json!({"launched": false, "alreadyRunning": true, "game": target.name}),
        ));
    }
    // 玩家填了启动路径的照它（和旧的 game.launch 一样）
    if !target.launch_path.trim().is_empty() {
        ctx.bridge()
            .desktop_open(target.launch_path.trim())
            .await
            .map_err(|e| ToolError::new(format!("打开「{}」失败：{}", target.name, e.message)))?;
        return Ok(ToolOutput::json(json!({
            "launched": true,
            "alreadyRunning": false,
            "game": target.name,
            "via": "launchPath",
        })));
    }
    let installed = target.installed.ok_or_else(|| {
        ToolError::new(format!(
            "没在这台电脑上找到「{}」：用 game-library.find 看看装了哪些游戏",
            target.name
        ))
    })?;
    let command = installed
        .launch
        .as_deref()
        .ok_or_else(|| ToolError::new(format!("不知道怎么启动「{}」", installed.name)))?;
    ctx.bridge()
        .desktop_open(command)
        .await
        .map_err(|e| ToolError::new(format!("打开「{}」失败：{}", installed.name, e.message)))?;
    Ok(ToolOutput::json(json!({
        "launched": true,
        "alreadyRunning": false,
        "game": installed.name,
        "via": installed.source,
    })))
}

/// 这个游戏看得见的窗口（没最小化的在前）。
async fn game_windows(
    inner: &Arc<Inner>,
    target: &Target,
) -> Result<Vec<system::Window>, ToolError> {
    if target.process_names.is_empty() {
        return Err(ToolError::new(format!(
            "不知道「{}」的进程名，认不出它的窗口",
            target.name
        )));
    }
    let names = target.process_names.clone();
    let mut windows = blocking(inner, move |s| {
        s.windows()
            .into_iter()
            .filter(|w| matches(&names, &w.process))
            .collect::<Vec<_>>()
    })
    .await?;
    windows.sort_by_key(|w| w.minimized);
    if windows.is_empty() {
        return Err(ToolError::new(format!(
            "「{}」没有在运行（没找到它的窗口）",
            target.name
        )));
    }
    Ok(windows)
}

fn window_json(window: &system::Window) -> Value {
    json!({"title": window.title, "process": window.process, "minimized": window.minimized})
}

async fn close(inner: Arc<Inner>, ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let target = resolve(&inner, &ctx, &args, false).await?;
    let windows = game_windows(&inner, &target).await?;
    let handles: Vec<u64> = windows.iter().map(|w| w.handle).collect();
    let requested = blocking(&inner, move |s| {
        handles.into_iter().filter(|h| s.close(*h).is_ok()).count()
    })
    .await?;
    Ok(ToolOutput::json(
        json!({"requested": requested, "game": target.name}),
    ))
}

async fn focus(inner: Arc<Inner>, ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let target = resolve(&inner, &ctx, &args, false).await?;
    let windows = game_windows(&inner, &target).await?;
    let window = &windows[0];
    ctx.bridge()
        .window_focus(window.handle)
        .await
        .map_err(|e| ToolError::new(e.message))?;
    tokio::time::sleep(AFTER_FOCUS).await;
    Ok(ToolOutput::json(
        json!({"focused": window_json(window), "game": target.name}),
    ))
}

/// 去更新时打开的启动器（Steam 另算）。
fn launcher(system: &dyn System, game: &InstalledGame) -> Option<String> {
    let program = |launch: &str| -> Option<String> {
        let rest = launch.trim().strip_prefix('"')?;
        let end = rest.find('"')?;
        Some(find::command(&rest[..end], &[]))
    };
    match game.source.as_str() {
        // 这几家的启动命令就是启动器（Riot 去掉 --launch-product：只打开 Riot 客户端）
        "riot" | "tencent" | "wegame" => game.launch.as_deref().and_then(program),
        "epic" => Some("com.epicgames.launcher://".into()),
        "hoyoplay" => system
            .hoyoplay_launcher()
            .map(|exe| find::command(&exe, &[])),
        "battlenet" => Some(
            system
                .battlenet_client()
                .map(|exe| find::command(&exe, &[]))
                .unwrap_or_else(|| "battlenet://".into()),
        ),
        _ => None,
    }
}

async fn update(inner: Arc<Inner>, ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let target = resolve(&inner, &ctx, &args, true).await?;
    let game = target.installed.ok_or_else(|| {
        ToolError::new(format!(
            "没在这台电脑上找到「{}」：用 game-library.find 看看装了哪些游戏",
            target.name
        ))
    })?;
    if let Some(appid) = game.id.strip_prefix("steam:").map(str::to_string) {
        let id = appid.clone();
        let acf = blocking(&inner, move |s| s.steam_manifest(&id))
            .await?
            .ok_or_else(|| {
                ToolError::new(format!(
                    "没找到「{}」的 Steam 清单（appmanifest_{appid}.acf）",
                    game.name
                ))
            })?;
        let state = find::steam_update_state(&acf).ok_or_else(|| {
            ToolError::new(format!("「{}」的 Steam 清单里没有 StateFlags", game.name))
        })?;
        let opened = if state.needs_update() {
            ctx.bridge()
                .desktop_open(&format!("steam://nav/games/details/{appid}"))
                .await
                .map_err(|e| ToolError::new(format!("打开 Steam 失败：{}", e.message)))?;
            Some("steam")
        } else {
            None
        };
        return Ok(ToolOutput::json(json!({
            "game": game.name,
            "needsUpdate": state.needs_update(),
            "state": state.as_str(),
            "opened": opened,
        })));
    }
    let source = game.source.clone();
    let probe = game.clone();
    let command = blocking(&inner, move |s| launcher(s, &probe))
        .await?
        .ok_or_else(|| {
            ToolError::new(format!(
                "「{}」不是经启动器装的，Kotone 不知道怎么更新它",
                game.name
            ))
        })?;
    ctx.bridge()
        .desktop_open(&command)
        .await
        .map_err(|e| ToolError::new(format!("打开启动器失败：{}", e.message)))?;
    Ok(ToolOutput::json(json!({
        "game": game.name,
        "needsUpdate": null,
        "opened": source,
    })))
}

async fn state(inner: Arc<Inner>, ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    inner.library_for(ctx.bridge());
    let refreshed = inner.clone();
    blocking(&inner, move |_| refreshed.refresh_known()).await?;
    let only = text_arg(&args, "game");
    Ok(ToolOutput::json(inner.tracker().report(only)))
}

/// 导出一个游戏的小 JSON（认游戏、启动；`library::Library::export`）。
async fn export(inner: Arc<Inner>, ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let id = text_arg(&args, "game")
        .ok_or_else(|| ToolError::new("要给 game：游戏 id"))?
        .to_string();
    let library = inner.library_for(ctx.bridge());
    let out = blocking(&inner, move |_| library.export(&id))
        .await?
        .map_err(ToolError::new)?;
    Ok(ToolOutput::json(out))
}

/// 导入一个游戏（导出的小 JSON 或旧的 `.kprofile`）：已经有这个 id 的改它，没有的加成玩家自己的游戏（[`Library::import`]）。
async fn import(inner: Arc<Inner>, ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let path = text_arg(&args, "path").map(str::to_string);
    let data = match text_arg(&args, "data") {
        Some(data) => {
            Some(page::base64_decode(data).ok_or_else(|| ToolError::new("data 不是 base64"))?)
        }
        None => None,
    };
    if path.is_some() == data.is_some() {
        return Err(ToolError::new(
            "要给 path（文件的完整路径）或 data（文件的内容），给一个",
        ));
    }
    let library = inner.library_for(ctx.bridge());
    if library.dir().is_none() {
        return Err(ToolError::new("宿主没给游戏库数据目录，存不了"));
    }
    let game = blocking(&inner, move |_| match (&path, &data) {
        (Some(path), _) => library.import_file(std::path::Path::new(path)),
        (_, Some(bytes)) => library.import_bytes(bytes),
        _ => unreachable!(),
    })
    .await?
    .map_err(ToolError::new)?;
    let refreshed = inner.clone();
    blocking(&inner, move |_| refreshed.refresh_known()).await?;
    Ok(ToolOutput::json(json!({ "imported": game })))
}

/// 切到下一个频道（ADR 069；以前语音输入“切换频道”的做法，ADR-008）：按声明的顺序循环，没切过的从默认频道的下一个开始；只有
/// 一个频道的游戏不切。`game` 不给是在前台的游戏，没有就是最早开的那个在运行的。切到的记在状态表 `channel`（自动化发聊天时
/// 照它选频道）；不改游戏库里的默认频道。
async fn channel_next(
    inner: Arc<Inner>,
    ctx: Context,
    args: Value,
) -> Result<ToolOutput, ToolError> {
    let library = inner.library_for(ctx.bridge());
    let game = match text_arg(&args, "game") {
        Some(game) => game.to_string(),
        None => {
            let state = inner.tracker().state();
            state["foreground"]
                .as_str()
                .or_else(|| state["running"][0].as_str())
                .map(str::to_string)
                .ok_or_else(|| ToolError::new("现在没有在玩的游戏：要给 game"))?
        }
    };
    let lookup = game.clone();
    let chat = blocking(&inner, move |_| library.chat(&lookup))
        .await?
        .ok_or_else(|| ToolError::new(format!("游戏库里没有 {game}")))?;
    let channels = &chat.keys.channels;
    if channels.len() < 2 {
        return Ok(ToolOutput::json(json!({
            "game": game,
            "switched": false,
            "reason": "这个游戏只有一个频道",
        })));
    }
    let next = {
        let mut tracker = inner.tracker();
        let current = tracker
            .channel(&game)
            .and_then(|id| channels.iter().position(|c| c.id == id));
        let base = current.unwrap_or_else(|| channels.iter().position(|c| c.default).unwrap_or(0));
        let next = &channels[(base + 1) % channels.len()];
        tracker.set_channel(&game, &next.id);
        next.clone()
    };
    if let Err(e) = ctx
        .bridge()
        .state_patch(json!({ "channel": { game.clone(): next.id.clone() } }))
        .await
    {
        ctx.bridge()
            .log(LogLevel::Warning, format!("写状态表失败：{e}"))
            .await;
    }
    Ok(ToolOutput::json(json!({
        "game": game,
        "switched": true,
        "channel": next.id,
        "label": next.label,
    })))
}

/// 识别时的热词（清单 `[hotwords]`：“听”开始识别时宿主按现在在玩的游戏来问，`*` = 没有在玩的游戏）。
async fn hotwords(inner: Arc<Inner>, ctx: Context, args: Value) -> Result<ToolOutput, ToolError> {
    let game = text_arg(&args, "game").unwrap_or(chat::ANY).to_string();
    let library = inner.library_for(ctx.bridge());
    let words = blocking(&inner, move |_| library.hotwords(&game)).await?;
    Ok(ToolOutput::json(json!({ "words": words })))
}
