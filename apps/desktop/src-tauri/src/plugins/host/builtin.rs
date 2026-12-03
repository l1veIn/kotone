//! Kotone 自己带的、走插件桥的插件（第 4 步起，ADR 068 / 069）：编进 Kotone、在 Kotone 进程里跑（进程内传输）。
//!
//! 一个内置插件在这里登记一行 [`Builtin`]（清单、怎么建它的服务、工具的副作用标记），其余都是通用的：
//!
//! - **宿主**：[`launches`] 交给 `super::builtin_plugins`，新宿主照清单的 `activation` 起停（一直开着的启动时起；玩家关了的不起），
//!   事件进事件目录、`[state]` 进状态表、`signal` 进“等游戏的插件”那一套——都是宿主的事。
//! - **老插件表的那些路**（她的工具清单、自动化的 `tool()`、热键、工具服务给外部 Agent、插件页的卡片和开关）：每个内置插件包成
//!   一个老 `Plugin`（[`BridgePlugin`]，和第三方插件的 `RemotePlugin` 一个思路），`plugins.rs` 把 [`adapters`] 和内置表
//!   `registry()` 一起看。调工具就是调新宿主里的那个工具。第 4 步迁完、`kotone-plugin-api` 删掉时这一层跟着删。
//! - **给谁**：老表只有“给模型”“给页面”两种，新清单的 `visible_to` 分四种。老表里给模型的那一种照旧当总闸，再按
//!   [`Audiences`] 分开：她的清单只收 `companion`，自动化的 `tool()` 和热键只收 `automation`，工具服务（外部 Agent）只收
//!   `external`，页面只收 `page`（`plugins.rs` 的 `offers_among`、`specs_among`、`audience_refusal`）。
//! - **默认开不开**：[`Builtin::enabled_by_default`]，插件页的开关和新宿主（`DesktopServices::plugin_enabled`）都照它。
//! - **询问规则**：新清单只有四档 `effect`，老的权限表认的是副作用标记（能力目录的 `EFFECT_OF`）。每个不是只读的工具在
//!   [`Builtin::side_effects`] 里写它的标记（和本体同类工具一样，例如开游戏 `launches-program`），测试锁住标记都认得、档位对得上。

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use kotone_plugin::host::{CallError, Launch};
use kotone_plugin::manifest::Audience;
use kotone_plugin::sdk::PluginServer;
use kotone_plugin_api::{AgentText, BoxFuture, Host, Plugin, ToolResult, ToolSpec, Visibility};
use serde_json::{json, Value};

/// 一个编进 Kotone 的、走插件桥的内置插件。
pub struct Builtin {
    /// 清单（`include_str!("…/plugin.toml")`）。
    pub manifest: &'static str,
    /// 建它的服务（每次起插件建一个新的）。
    pub server: fn() -> PluginServer,
    /// 不是只读的工具 → 副作用标记（能力目录 `EFFECT_OF` 里的；询问规则照它）。只读的不用写。
    pub side_effects: &'static [(&'static str, &'static [&'static str])],
    /// 会经玩家的 AI 连接把东西发给服务商的工具（工具服务的 `dataEgress = connection-dependent`）：影响分级至少算对外（锚点四级；
    /// 和能力目录的 `Capability::data_egress` 一样），询问 / 允许照旧只看副作用标记。
    pub data_egress: &'static [&'static str],
    /// 不进主会话的工具（ADR 029：主会话只给一小套马上返回、常用的；不马上返回的、不常用的只给后台的事）。自动化、外部 Agent
    /// 照清单的 `visible_to` 照旧给。别的都算马上返回、进主会话。
    pub background_only: &'static [&'static str],
    /// 结果里有别人写的字（歌名、歌手、歌单名、玩家名……）的工具：按不可信数据交给她（老工具说明的 `untrusted`，和本体同类工具
    /// 一样）。
    pub untrusted: &'static [&'static str],
    /// 玩家没动过开关时开不开（照它迁过来之前的老清单：游戏库开；以后的游戏语音、原神关）。
    pub enabled_by_default: bool,
    /// 自带的自动化（插件文件夹里的 `automations/*.luau`，crate 用 `include_str!` 编进来：（文件名，文字））。编进 Kotone 的插件
    /// 没有可读的文件夹，启动时交给宿主（`PluginHost::embed_automations`），和第三方插件文件夹里的走同一套读法、实例、升级
    /// （ADR 067 / 069 第 3 期）。
    pub automations: &'static [(&'static str, &'static str)],
    /// 给玩家看的字的翻译（插件文件夹里的 `messages/<语言>.json`，`include_str!` 编进来：（语言，文字））：清单里写的中文就是键
    /// （ADR 066“国际化”）。插件页的名字、说明、卡片和页面标题照它显示，外壳交给界面（`plugins_list` 的 `bridge.i18n`）。
    pub messages: &'static [(&'static str, &'static str)],
    /// 技能（插件文件夹里的 `skills/<id>/SKILL.md`：（技能 id，全文））：插件开着时她的上下文里有技能名和一句说明，要用时读全文
    /// （锚点原则 5；`kotone_agent::plugin_skills`）。
    pub skills: &'static [(&'static str, &'static str)],
    /// 页面还在外壳里时的旧地址 → 现在清单里的地址（ADR 068：内置插件的界面搬进插件，例如游戏语音的
    /// `ui://kotone/game-voice/home` → `ui://game-voice/home`）。她的 `ui.open`、热键（“打开页面”升级成的自动化）、以前对话里的卡片
    /// 记着旧地址：`ui.open` 照它改（[`moved_page`]），界面照 `plugins_list` 的 `bridge.oldPages` 改。
    pub old_pages: &'static [(&'static str, &'static str)],
    /// 工具 → 要哪些数据开关（清单 `[[sources]]` 的 id）开着（老工具说明的 `needs`）：开关关着时她、自动化、外部 Agent 的清单里
    /// 没有它，调了回 `{status: "disabled"}`（和搬上桥以前插件自己回的一样，[`BridgePlugin`]）。新清单的工具没有 `needs`
    /// （事件、页面才有），搬上来以前就有的照旧写在这里。
    pub needs: &'static [(&'static str, &'static [&'static str])],
    /// 关联的游戏（游戏 id，插件 crate 自己给，外壳不写游戏 id）：搬上桥以前老清单的 `games`。合成的老清单照列
    /// （[`BridgePlugin::new`]）——插件信息里“对应的游戏”、自动化页按游戏分组、开局 / 退出游戏复位哪些命名空间、`ask()` 按局
    /// 计数（ADR 075“按插件清单的 games 认”）都照它。新清单只有 `[activation] on_game` 写游戏，不是按游戏启动的（原神
    /// `always`，第 4 步 5a）在这里补上；按游戏启动的那几个游戏也算（合成时并进来）。
    pub games: &'static [&'static str],
    /// 搬上插件桥那一期还要照旧的老东西（[`Legacy`]；第 4 步 6a 同传，ADR 071 第 2、3 期删）。别的都是 None。
    pub legacy: Option<Legacy>,
}

/// 内置插件搬上插件桥那一期还要照旧的老东西（第 4 步 6a 同传：ADR 071 第 2 期换掉页面、第 3 期删推送和给她的规矩，那时这一层
/// 跟着删）。插件桥上没有老宿主的推送、替玩家对她说一句、她的耳朵在听什么：插件在结构化结果里写明要外壳做的
/// （[`Legacy::directive`] 那一项），这里照做，结果换成搬上桥以前的样子（[`call_bridged`]）。
#[derive(Debug, Clone, Copy)]
pub struct Legacy {
    /// 老格式的清单（`kotone-plugin-api`）：它的页面（外壳里的 Svelte）、推送、给她的规矩并进合成的老清单（[`BridgePlugin::new`]）。
    pub manifest: &'static str,
    /// 结构化结果里交给外壳的那一项的键：`{"say": 一句话}` 替玩家对她说（`Host::player_says`，只在玩家刚在页面上点了的那一次
    /// 放行）→ `said`；`{"push": 推送, "off": 关着时的话, "failed": 推不出去时的话}` 推送（`Host::push`，照老清单和玩家的开关）→
    /// `shown`（/ `note`）；`{"event": {"kind", "data"}}` 报到现在在玩的游戏上（`Host::game_event`，没有在玩的不报）；
    /// `{"listeners": 后台任务名, "pluginApps": [插件自己在听的程序]}`
    /// → `listening`、`sessionListeners`（`Host::listening`、`Host::background_task_listeners`，都并上 `pluginApps`；任务没在跑时
    /// `sessionListeners` 照旧是 null）。
    pub directive: &'static str,
    /// （工具，参数名）：调这个工具没写这个参数时照她的耳朵补上（只在听一个程序时就是它，`Host::listening`）。
    pub app_from_listening: &'static [(&'static str, &'static str)],
}

/// 内置插件“带的自动化记成实例以后、给新实例绑默认键以前”要做的事：外壳、自动化库 → 不要绑新装默认键的实例
/// （`<插件>.<自动化>`）。做升级搬迁这类只有那个插件懂的事。
pub type AfterInstances =
    fn(&tauri::AppHandle, &kotone_script::library::AutomationLibrary) -> Vec<String>;

/// 登记了 [`AfterInstances`] 的内置插件（不写进 [`BUILTINS`]：那张表测试里到处用，放进去会把外壳的热键登记、对话框一路链进
/// 测试程序，Windows 上测试程序起不来）。
const AFTER_INSTANCES: &[AfterInstances] = &[
    // 语音输入：0.1 / rc 的说话键和另外四个键搬过来（ADR 072，第 4 步 2c）
    crate::plugins::voice_input::move_old_hotkeys,
];

/// 插件带的自动化记成实例以后（`automation::bundled::refresh`）：挨个调内置插件登记的 [`AfterInstances`]，合起来返回不要绑新装
/// 默认键的实例。
pub fn after_instances(
    app: &tauri::AppHandle,
    library: &kotone_script::library::AutomationLibrary,
) -> Vec<String> {
    AFTER_INSTANCES
        .iter()
        .flat_map(|hook| hook(app, library))
        .collect()
}

/// 现在的内置插件（按插件页的顺序）。
pub const BUILTINS: &[Builtin] = &[
    Builtin {
        manifest: kotone_plugin_game_library::MANIFEST,
        server: kotone_plugin_game_library::server,
        // 和本体的 game.launch / game.close / game.focus 一样（ADR 058 / 059）：开、关游戏默认先问，切前台默认直接做；
        // 去更新会打开启动器，算“开程序”
        side_effects: &[
            ("game-library.launch", &["launches-program"]),
            ("game-library.update", &["launches-program"]),
            ("game-library.close", &["closes-program"]),
            ("game-library.focus", &["focuses-window"]),
            // 导入游戏改的是游戏库（认游戏、启动、图标）：和本体改游戏配置的 profiles.save 一样
            ("game-library.import", &["writes-profiles"]),
            // 切频道改的是游戏库里这个游戏现在选的频道（ADR 069 第 2 期下半）：和改游戏配置同一类
            ("game-library.channel.next", &["writes-profiles"]),
            // 只给「游戏库」页的（ADR 069 第 4 期，页面上玩家点的）：存一个游戏、删 / 恢复改的是游戏库；控制台通道的开关往游戏
            // 目录写 autoexec.cfg / kotone_say.cfg（和本体的 console_chat_set 一样是写文件）
            ("game-library.save", &["writes-profiles"]),
            ("game-library.remove", &["writes-profiles"]),
            ("game-library.console", &["writes-files"]),
        ],
        // 主会话只给找、看、开、切、关（ADR 029）；导入导出、去更新、切频道不常用，给后台的事（ADR 069 第 4 期审查 8）
        data_egress: &[],
        background_only: &[
            "game-library.import",
            "game-library.export",
            "game-library.update",
            "game-library.channel.next",
        ],
        untrusted: &[],
        enabled_by_default: true,
        // 对局复盘（ADR 069 第 3 期）
        automations: kotone_plugin_game_library::AUTOMATIONS,
        messages: kotone_plugin_game_library::MESSAGES,
        skills: kotone_plugin_game_library::SKILLS,
        old_pages: &[],
        needs: &[],
        games: &[],
        legacy: None,
    },
    // 语音输入（ADR 070）：文字处理和识别记录（以前本体的 postprocess.* / history.*），自带“语音输入”那条自动化（第 2 期）
    Builtin {
        manifest: kotone_plugin_voice_input::MANIFEST,
        server: kotone_plugin_voice_input::server,
        side_effects: &[
            // 处理一句、记下发没发出去：往自己的识别记录里写一条（和自动化写执行记录一样，默认直接做）
            ("voice-input.process", &["records-run"]),
            ("voice-input.mark", &["records-run"]),
            // 和本体以前的 history.delete / history.clear 一样：删识别记录默认先问
            ("voice-input.records.delete", &["deletes-history"]),
            ("voice-input.records.clear", &["deletes-history"]),
            // 重发（ADR 070 第 2 期）：替玩家往游戏聊天里打字，和地基的 game_chat.send 一样（程序里调不了，自动化用 chat()）
            ("voice-input.resend", &["input"]),
        ],
        // 润色、翻译（单做一步，和开着它们时的处理一句、试一试）把玩家的话发给伙伴那条连接的服务商：对外（以前本体的
        // postprocess.test 也是 connection-dependent、对外）；询问 / 允许的格子和以前一样（不加标记）
        data_egress: &[
            "voice-input.polish",
            "voice-input.translate",
            "voice-input.try",
            "voice-input.process",
        ],
        // 以前的 postprocess.* / history.* 都不在主会话里（ADR 029：不是马上返回的那一小套）；照旧，全给后台的事
        background_only: &[
            "voice-input.filter",
            "voice-input.polish",
            "voice-input.translate",
            "voice-input.process",
            "voice-input.mark",
            "voice-input.try",
            "voice-input.status",
            "voice-input.records",
            "voice-input.records.delete",
            "voice-input.records.clear",
            "voice-input.resend",
        ],
        untrusted: &[],
        enabled_by_default: true,
        // “语音输入”和四条附带的（ADR 070 第 2 期）
        automations: kotone_plugin_voice_input::AUTOMATIONS,
        messages: kotone_plugin_voice_input::MESSAGES,
        skills: kotone_plugin_voice_input::SKILLS,
        old_pages: &[],
        needs: &[],
        games: &[],
        legacy: None,
    },
    // 游戏语音（ADR 020 / 068，第 4 步 3b 从老插件表搬上来）：虚拟麦克风 VB-CABLE、转发、入口 game_voice.say 的方法
    Builtin {
        manifest: kotone_plugin_game_voice::MANIFEST,
        server: kotone_plugin_game_voice::server,
        // 和以前的 voice_chat.* 逐格一样：装驱动要弹 UAC、改 Windows 默认麦克风、往游戏语音里放声音（测试音、说一句）；卸载时
        // 改回默认麦克风和改它同一类
        side_effects: &[
            (
                "game-voice.install",
                &["installs-driver", "shows-uac-prompt"],
            ),
            ("game-voice.default_mic", &["writes-system-audio"]),
            ("game-voice.test", &["speaks-to-teammates"]),
            ("game-voice.say", &["speaks-to-teammates"]),
            ("game-voice.cleanup", &["writes-system-audio"]),
        ],
        data_egress: &[],
        // 以前主会话只拿 status 和 say（马上返回）；说给队友听现在是入口 game_voice.say（她的内置那一条，主会话照旧拿），装、
        // 改默认麦克风、试一下照旧给后台的事
        background_only: &[
            "game-voice.install",
            "game-voice.default_mic",
            "game-voice.test",
        ],
        untrusted: &[],
        // 以前的老清单 enabled_by_default = false（原来的 voiceChat.enabled 默认关）
        enabled_by_default: false,
        // 替你说了一句以后留一张卡片、你自己也听一遍（以前的 said 推送和插件在玩家这边放的那一遍）
        automations: kotone_plugin_game_voice::AUTOMATIONS,
        messages: kotone_plugin_game_voice::MESSAGES,
        skills: kotone_plugin_game_voice::SKILLS,
        // 3c 以前的首页、“她对队友说了”页面（外壳里的 Svelte）
        old_pages: kotone_plugin_game_voice::OLD_PAGES,
        needs: &[],
        games: &[],
        legacy: None,
    },
    // 网易云音乐（ADR 034 / 038 / 068，第 4 步 4a 从老插件表搬上来）：她的 music.player（以前叫 music）、音乐页的 music.*、
    // 登录过期的事件和自带的“登录过期提醒”
    Builtin {
        manifest: kotone_plugin_music::MANIFEST,
        server: kotone_plugin_music::server,
        // 她的 music.player 和以前的 music 逐格一样：放歌（plays-media）。只给页面的 music.* 第 4 步 4b 照实标（4a 待定 2）：
        // 登录（开网易云的登录小窗、存凭据）、取消（关小窗）、退出（删凭据、停歌）、放歌、控制（放歌；音量存进设置）、换音质（存进
        // 设置）。只给页面的工具不进她、自动化、外部 Agent 的清单，页面调用记为玩家、不问：标记只让分级照实，玩家看到的不变
        side_effects: &[
            (kotone_plugin_music::TOOL_PLAYER, &["plays-media"]),
            (
                kotone_plugin_music::TOOL_LOGIN_START,
                &["shows-ui", "writes-credentials"],
            ),
            (kotone_plugin_music::TOOL_LOGIN_CANCEL, &["shows-ui"]),
            (
                kotone_plugin_music::TOOL_LOGOUT,
                &["deletes-credentials", "plays-media"],
            ),
            (kotone_plugin_music::TOOL_PLAY, &["plays-media"]),
            (
                kotone_plugin_music::TOOL_CONTROL,
                &["plays-media", "writes-settings"],
            ),
            (kotone_plugin_music::TOOL_SET_QUALITY, &["writes-settings"]),
        ],
        data_egress: &[],
        // 以前 music 马上返回、进主会话；只给页面的那些不给模型，这一格不影响它们
        background_only: &[],
        // 歌名、歌手、歌单名是网易云上别人写的（和以前的 music 一样）
        untrusted: &[kotone_plugin_music::TOOL_PLAYER],
        // 放歌以前一直都在（老清单 enabled_by_default = true）
        enabled_by_default: true,
        // 登录过期提醒（以前的 login 推送）
        automations: kotone_plugin_music::AUTOMATIONS,
        messages: kotone_plugin_music::MESSAGES,
        skills: kotone_plugin_music::SKILLS,
        // 以前推送的“登录过期”卡片（ui://kotone/music/login）→ 插件的卡片；音乐页（ui://kotone/music/home，4b 搬进插件）→
        // 插件的音乐页
        old_pages: kotone_plugin_music::OLD_PAGES,
        needs: &[],
        games: &[],
        legacy: None,
    },
    // 原神（ADR 047 第 3 期 / 068，第 4 步 5a 从老插件表搬上来）：驱动玩家装的 BetterGI，事件和自带的“BetterGI 任务进度”
    Builtin {
        manifest: kotone_plugin_genshin::MANIFEST,
        server: kotone_plugin_genshin::server,
        // 和以前的 genshin.* 逐格一样：run 启动 BetterGI、BetterGI 替玩家操作原神的键鼠（要确认）。只给页面的“一键填好”改的是
        // BetterGI 的配置文件：以前没标；新清单写的是 `effect = "local"`（不是只读），档位要有标记对得上，照实标 writes-files
        // （页面上玩家点的不进询问规则，她、自动化、外部 Agent 都调不了它：玩家看到的不变）。卸载时的 cleanup 改回它（谁都
        // 不给，不进老表）
        side_effects: &[
            (
                kotone_plugin_genshin::TOOL_RUN,
                &["launches-program", "sends-game-input"],
            ),
            (kotone_plugin_genshin::TOOL_WEBHOOK, &["writes-files"]),
            (kotone_plugin_genshin::TOOL_CLEANUP, &["writes-files"]),
        ],
        data_egress: &[],
        // 以前给她的 genshin.* 都马上返回、进主会话；只给页面的“一键填好”以前没标马上返回（不进主会话，照旧）
        background_only: &[kotone_plugin_genshin::TOOL_WEBHOOK],
        // 日志、名字是 BetterGI / 玩家写的字（和以前的 genshin.status 一样）
        untrusted: &[kotone_plugin_genshin::TOOL_STATUS],
        // 以前的老清单 enabled_by_default = false（要玩家自己装了 BetterGI）
        enabled_by_default: false,
        // BetterGI 任务进度（以前的 runs 推送）
        automations: kotone_plugin_genshin::AUTOMATIONS,
        messages: kotone_plugin_genshin::MESSAGES,
        skills: kotone_plugin_genshin::SKILLS,
        // 以前推送的“BetterGI 的运行”卡片（ui://kotone/genshin/run）→ 插件的卡片；首页 5b 以前在外壳里
        // （ui://kotone/genshin/home）→ 插件的首页
        old_pages: kotone_plugin_genshin::OLD_PAGES,
        // 以前每个 genshin.* 都要“驱动 BetterGI”开着（老工具说明的 needs）
        needs: &[
            (
                kotone_plugin_genshin::TOOL_LIST,
                &[kotone_plugin_genshin::SOURCE],
            ),
            (
                kotone_plugin_genshin::TOOL_STATUS,
                &[kotone_plugin_genshin::SOURCE],
            ),
            (
                kotone_plugin_genshin::TOOL_RUN,
                &[kotone_plugin_genshin::SOURCE],
            ),
            (
                kotone_plugin_genshin::TOOL_STOP,
                &[kotone_plugin_genshin::SOURCE],
            ),
            (
                kotone_plugin_genshin::TOOL_WEBHOOK,
                &[kotone_plugin_genshin::SOURCE],
            ),
        ],
        // 以前的老清单 games = ["genshin"]：插件信息“对应原神”、自动化页按原神分组、原神退出时复位它的状态表、ask() 按局计数
        // （5a 审查：搬上桥时丢了）
        games: kotone_plugin_genshin::GAMES,
        legacy: None,
    },
    // 同传（ADR 021 / 038 / 071，第 4 步 6a 从老插件表搬上来）：听某几个程序的声音、玩家的麦克风（每句发“听到一句”的事件）；
    // 旧的 interpreter.show、推送“这局的同传”、同传页面（外壳里的 Svelte）、给她的规矩这一期照旧（[`Legacy`]）
    Builtin {
        manifest: kotone_plugin_interpreter::MANIFEST,
        server: kotone_plugin_interpreter::server,
        // 开始听：程序的声音和本体的 voice.listen.start 一样（listens-to-game-audio）；玩家的麦克风另一个标记
        // （listens-to-microphone，默认先问）。interpreter.show 和以前一样（会在屏幕上显示字）。页面的开始 / 停止替玩家对她说一句、
        // 发起她的一轮（以前没标：只给页面，页面上玩家点的不进询问规则；新清单写的是 `effect = "external"`，档位要有标记对得上，
        // 照实标 submits-assistant-request——她、自动化、外部 Agent 都调不了它们，玩家看到的不变）
        side_effects: &[
            (
                kotone_plugin_interpreter::TOOL_SPEAKER_START,
                &["listens-to-game-audio"],
            ),
            (
                kotone_plugin_interpreter::TOOL_MIC_START,
                &["listens-to-microphone"],
            ),
            (
                kotone_plugin_interpreter::TOOL_SHOW,
                &["speaks-or-shows-text"],
            ),
            (
                kotone_plugin_interpreter::TOOL_PAGE_START,
                &["submits-assistant-request"],
            ),
            (
                kotone_plugin_interpreter::TOOL_PAGE_STOP,
                &["submits-assistant-request"],
            ),
        ],
        data_egress: &[],
        // 听的那几个都不马上返回（read 要等、start 要开录音和识别）、只给后台的事（ADR 029、071：她的后台的事自己去取）；
        // interpreter.show 以前就不进主会话
        background_only: &[
            kotone_plugin_interpreter::TOOL_SPEAKER_START,
            kotone_plugin_interpreter::TOOL_SPEAKER_READ,
            kotone_plugin_interpreter::TOOL_MIC_START,
            kotone_plugin_interpreter::TOOL_MIC_READ,
            kotone_plugin_interpreter::TOOL_STOP,
            kotone_plugin_interpreter::TOOL_STATUS,
            kotone_plugin_interpreter::TOOL_SHOW,
            // 只给页面的三个以前没标马上返回（照旧）
            kotone_plugin_interpreter::TOOL_PAGE_STATUS,
            kotone_plugin_interpreter::TOOL_PAGE_START,
            kotone_plugin_interpreter::TOOL_PAGE_STOP,
        ],
        // 听到的原文是别人（或者玩家自己）说的话：按不可信数据交给她
        untrusted: &[
            kotone_plugin_interpreter::TOOL_SPEAKER_READ,
            kotone_plugin_interpreter::TOOL_MIC_READ,
        ],
        // 以前的老清单 enabled_by_default = true（同传以前一直能用）
        enabled_by_default: true,
        automations: kotone_plugin_interpreter::AUTOMATIONS,
        messages: kotone_plugin_interpreter::MESSAGES,
        skills: kotone_plugin_interpreter::SKILLS,
        old_pages: kotone_plugin_interpreter::OLD_PAGES,
        needs: &[],
        games: &[],
        legacy: Some(Legacy {
            manifest: kotone_plugin_interpreter::LEGACY_MANIFEST,
            directive: kotone_plugin_interpreter::legacy::DIRECTIVE,
            app_from_listening: kotone_plugin_interpreter::legacy::APP_FROM_LISTENING,
        }),
    },
];

/// 这个工具会经玩家的 AI 连接把东西发给服务商（某个内置插件的 [`Builtin::data_egress`]）：影响分级至少算对外。授权对话框照它
/// 给工具分级（2a 待定 6：语音输入的润色、翻译、试一试、处理一句显示“对外”，和工具服务的 `dataEgress` 一致）。
pub fn sends_data_out(tool: &str) -> bool {
    BUILTINS.iter().any(|b| b.data_egress.contains(&tool))
}

/// 这个工具的副作用标了 `input`（替玩家往游戏里打字、按键：语音输入的重发）：插件只在调这样的工具时能经桥发到游戏聊天
/// （`kotone/game_chat.send`，ADR 070 第 2 期审查后）。
pub fn types_into_games(tool: &str) -> bool {
    BUILTINS.iter().any(|b| {
        b.side_effects
            .iter()
            .any(|(name, effects)| *name == tool && effects.contains(&"input"))
    })
}

/// 这个工具的副作用标了开这一路要的标记（[`kotone_plugin::bridge::ListenSource::side_effect`]：同传的 `speaker.start` 标
/// `listens-to-game-audio`、`mic.start` 标 `listens-to-microphone`）：插件只在调这样的工具时能经桥开始听（`kotone/listen.start`，
/// 第 4 步 6a 审查后；和 [`types_into_games`] 一样）。
pub fn listens(tool: &str, source: kotone_plugin::bridge::ListenSource) -> bool {
    let label = source.side_effect();
    BUILTINS.iter().any(|b| {
        b.side_effects
            .iter()
            .any(|(name, effects)| *name == tool && effects.contains(&label))
    })
}

/// 内置插件的名字（清单的 `name`，例如“同传”）；不是内置插件的用 id。
pub fn name_of(plugin: &str) -> String {
    find(plugin).map_or_else(|| plugin.to_string(), |b| parse(b).name)
}

fn parse(builtin: &Builtin) -> kotone_plugin::Manifest {
    kotone_plugin::Manifest::from_toml(builtin.manifest).expect("内置插件的清单写对了（测试锁着）")
}

/// 这个插件是不是走插件桥的内置插件；是的话玩家没动过开关时开不开（[`Builtin::enabled_by_default`]）。
pub fn enabled_by_default(plugin: &str) -> Option<bool> {
    BUILTINS
        .iter()
        .find(|b| parse(b).id == plugin)
        .map(|b| b.enabled_by_default)
}

/// 走插件桥的内置插件的工具给谁（清单的 `visible_to`）：工具名 → 给谁。
pub struct Audiences(BTreeMap<String, Vec<Audience>>);

impl Audiences {
    pub fn of(builtins: &[Builtin]) -> Self {
        Self(
            builtins
                .iter()
                .flat_map(|b| parse(b).tools)
                .map(|t| (t.name, t.visible_to))
                .collect(),
        )
    }

    /// `tool` 给不给 `audience`。不是走插件桥的内置插件的工具（老内置插件、第三方、本体）不归这里管：回 true，照别处的规矩。
    pub fn sees(&self, tool: &str, audience: Audience) -> bool {
        self.0.get(tool).map_or(true, |a| a.contains(&audience))
    }
}

/// 现在的内置插件的 [`Audiences`]。
pub fn audiences() -> &'static Audiences {
    static AUDIENCES: OnceLock<Audiences> = OnceLock::new();
    AUDIENCES.get_or_init(|| Audiences::of(BUILTINS))
}

/// 新宿主要装的（清单 + 进程内跑）。
pub fn launches() -> Vec<(kotone_plugin::Manifest, Launch)> {
    BUILTINS
        .iter()
        .map(|b| (parse(b), Launch::in_process(b.server)))
        .collect()
}

/// 每个内置插件自带的自动化：（插件 id，文件）。
pub fn automations() -> Vec<(String, &'static [(&'static str, &'static str)])> {
    BUILTINS
        .iter()
        .filter(|b| !b.automations.is_empty())
        .map(|b| (parse(b).id, b.automations))
        .collect()
}

/// 开着的内置插件带来的技能（[`Builtin::skills`]；`SKILL.md` 开头不合法的不算，测试锁着都合法）。
pub fn skills(
    settings: &kotone_core::settings::Settings,
) -> Vec<kotone_agent::plugin_skills::PluginSkill> {
    BUILTINS
        .iter()
        .zip(adapters())
        .filter(|(_, adapter)| crate::plugins::plugins::enabled(settings, adapter.manifest()))
        .flat_map(|(builtin, adapter)| {
            let id = adapter.manifest().id.clone();
            builtin.skills.iter().filter_map(move |(_, text)| {
                kotone_agent::plugin_skills::PluginSkill::parse(&id, text)
            })
        })
        .collect()
}

/// 内置插件的翻译（[`Builtin::messages`]）：`{"default": "zh-CN", "messages": {"en": {原文: 译文}}}`，和第三方插件的
/// `remote.i18n` 一个样子（界面同一套读法，`pluginI18n.ts`）。
pub fn i18n(builtin: &Builtin) -> Value {
    let messages: serde_json::Map<String, Value> = builtin
        .messages
        .iter()
        .filter_map(|(lang, text)| {
            serde_json::from_str::<Value>(text)
                .ok()
                .map(|v| (lang.to_string(), v))
        })
        .collect();
    json!({"default": "zh-CN", "messages": messages})
}

/// 搬上桥以前老宿主存的凭据（插件 id，短名，以前的条目名）：宿主拼的 `plugin:<插件 id>:<短名>` 照旧读写以前那个条目（ADR 072：
/// 条目名不变，升级后不用重新登录）。
const LEGACY_SECRETS: &[(&str, &[(&str, &str)])] =
    &[(kotone_plugin_music::ID, kotone_plugin_music::LEGACY_SECRETS)];

/// `key`（宿主拼好的 `plugin:<插件 id>:<短名>`）是搬上桥以前就有的凭据：以前的条目名。
pub fn legacy_secret(key: &str) -> Option<&'static str> {
    LEGACY_SECRETS.iter().find_map(|(plugin, secrets)| {
        secrets
            .iter()
            .find(|(name, _)| kotone_plugin::host::secret_entry(plugin, name) == key)
            .map(|(_, old)| *old)
    })
}

/// 这个插件是不是走插件桥的内置插件；是的话给它那一行。
pub fn find(plugin: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().find(|b| parse(b).id == plugin)
}

/// 插件页要的、走插件桥的内置插件多出来的那些（`plugins_list` 的 `bridge`）：翻译、清单里的页面（MCP App），和它是不是
/// 声明了游戏信号的那个（游戏库：侧栏「游戏列表」显示它的页面，ADR 069 第 4 期）；页面搬进插件以前的旧地址（[`Builtin::old_pages`]，
/// 没有就不写）。
pub fn describe(builtin: &Builtin) -> Value {
    let manifest = parse(builtin);
    let library = manifest.events.iter().any(|e| e.signal.is_some());
    let mut out = json!({
        "i18n": i18n(builtin),
        "pages": manifest.pages.iter().map(|p| json!({"uri": p.uri, "title": p.title})).collect::<Vec<_>>(),
        "library": library,
        // 工具的显示名（清单 `[[tools]] title`）：界面找不到中文名时用（聊天里工具那一行、后台的事、「设置 → 权限」）
        "tools": manifest.tools.iter().filter_map(|t| t.title.as_ref().map(|title| json!({"name": t.name, "title": title}))).collect::<Vec<_>>(),
    });
    // 左侧栏底部的小页面（清单 `[sidebar]`，ADR 066 固定位置，同一时间只给一个插件：界面照 `ui.sidebarApp` 挑谁占着）
    if let Some(sidebar) = &manifest.sidebar {
        out["sidebar"] = json!({"uri": sidebar.uri});
    }
    if !builtin.old_pages.is_empty() {
        out["oldPages"] = builtin
            .old_pages
            .iter()
            .map(|(old, new)| (old.to_string(), json!(new)))
            .collect::<serde_json::Map<_, _>>()
            .into();
    }
    out
}

/// 旧页面地址（[`Builtin::old_pages`]）现在是哪个地址；不是旧地址时 None。
pub fn moved_page(uri: &str) -> Option<&'static str> {
    BUILTINS
        .iter()
        .flat_map(|b| b.old_pages.iter())
        .find(|(old, _)| *old == uri)
        .map(|(_, new)| *new)
}

/// 走插件桥的内置插件清单里的一个页面（`[[pages]]`，不算卡片）：（插件 id，页面标题）；不是时 None。
pub fn page_of(uri: &str) -> Option<(String, String)> {
    BUILTINS.iter().find_map(|b| {
        let manifest = parse(b);
        let title = manifest.pages.iter().find(|p| p.uri == uri)?.title.clone();
        Some((manifest.id, title))
    })
}

/// 走插件桥的内置插件登记的事件（清单 `[[events]]`，事件全名、名字、数据字段），给插件页和界面的事件目录（`plugins_list`）。
pub fn event_specs(builtin: &Builtin) -> Vec<kotone_core::catalog::EventSpec> {
    kotone_plugin::host::catalog_entries(&parse(builtin), true)
        .into_iter()
        .map(|entry| entry.spec)
        .collect()
}

/// 每个内置插件在老插件表里的样子（插件页、开关、她的工具清单、工具服务这些现有的路不另开一套）。
pub fn adapters() -> &'static [Arc<dyn Plugin>] {
    static ADAPTERS: OnceLock<Vec<Arc<dyn Plugin>>> = OnceLock::new();
    ADAPTERS.get_or_init(|| {
        BUILTINS
            .iter()
            .map(|b| Arc::new(BridgePlugin::new(b)) as Arc<dyn Plugin>)
            .collect()
    })
}

/// 一个走插件桥的内置插件包成的老 `Plugin`：清单照新清单合成，工具调新宿主。
pub struct BridgePlugin {
    manifest: kotone_plugin_api::Manifest,
    tools: Vec<ToolSpec>,
    /// [`Builtin::needs`]：调工具前查开关。
    needs: &'static [(&'static str, &'static [&'static str])],
    /// [`Builtin::legacy`]：调完照插件写明的替它做。
    legacy: Option<Legacy>,
}

impl BridgePlugin {
    pub(crate) fn new(builtin: &Builtin) -> Self {
        let bridge = parse(builtin);
        // 关联的游戏：内置表补的（老清单的 `games`）加上按游戏启动的（`[activation] on_game`）
        let mut games: Vec<String> = builtin.games.iter().map(|g| g.to_string()).collect();
        if let Some(kotone_plugin::manifest::Start::OnGame(on_game)) = bridge.start() {
            games.extend(
                on_game
                    .into_iter()
                    .filter(|g| !builtin.games.contains(&g.as_str())),
            );
        }
        let mut manifest: kotone_plugin_api::Manifest = serde_json::from_value(json!({
            "id": bridge.id,
            "name": bridge.name,
            "description": bridge.description,
            "enabled_by_default": builtin.enabled_by_default,
            "games": games,
            // 一句概览（插件页、工具清单用）；技能（`skills/`）另走 `kotone_agent::plugin_skills`（[`skills`]）
            "agent": AgentText {
                overview: format!("{}：{}", bridge.name, bridge.description),
                rule: String::new(),
            },
            // 数据开关（风险说明在上面，插件页“风险和许可”弹窗照它）、许可：照新清单（ADR 065 / 043 D8）。老表的开关、工具和
            // 页面的 `needs`、事件的“为什么不会发生”都照它认
            "sources": bridge.sources.iter().map(|s| json!({
                "id": s.id,
                "name": s.name,
                "description": s.description,
                "enabled_by_default": s.enabled_by_default,
                "risk": s.risk,
            })).collect::<Vec<_>>(),
            "notices": bridge.notices.iter().map(|n| json!({
                "id": n.id,
                "title": n.title,
                "body": n.body,
                "links": n.links,
            })).collect::<Vec<_>>(),
            // 页面都是插件自己的 MCP App（`describe` 的 `pages`），老表里不列（外壳里的页面第 4 步 5b 删完了）
            "pages": [],
        }))
        .expect("合成的清单字段都对");
        // 搬上桥那一期还照旧的（[`Legacy`]）：老清单的页面（外壳里的 Svelte）、推送、给她的话照老清单
        if let Some(legacy) = &builtin.legacy {
            let old = kotone_plugin_api::Manifest::parse(legacy.manifest)
                .expect("内置插件的老清单写对了（测试锁着）");
            manifest.pages = old.pages;
            manifest.pushes = old.pushes;
            manifest.agent = old.agent;
            // 外壳替它报的事件要老清单里登记着（`Host::game_event` 照它收）；事件目录、插件页照新清单（不重复）
            manifest.events = old.events;
        }
        // 谁都不给的工具（`visible_to = []`，例如宿主自己问的热词）不进老表
        let tools = bridge
            .tools
            .iter()
            .filter(|tool| !tool.visible_to.is_empty())
            .map(|tool| tool_spec(builtin, tool))
            .collect();
        Self {
            manifest,
            tools,
            needs: builtin.needs,
            legacy: builtin.legacy,
        }
    }
}

impl BridgePlugin {
    /// 工具要的数据开关（[`Builtin::needs`]）有关着的：回 `{status: "disabled", text: "<插件>的“<开关>”关着"}`（搬上桥以前插件
    /// 自己回的那一句）；都开着 None。
    fn source_off(&self, tool: &str, on: impl Fn(&str) -> bool) -> Option<ToolResult> {
        let (_, needs) = self.needs.iter().find(|(name, _)| *name == tool)?;
        let off = needs.iter().find(|s| !on(s))?;
        let source = self
            .manifest
            .sources
            .iter()
            .find(|s| s.id == *off)
            .map_or(*off, |s| s.name.as_str());
        Some(ToolResult::content(json!({
            "status": "disabled",
            "text": format!("{}插件的“{source}”关着", self.manifest.name),
        })))
    }
}

/// 新清单的一个工具 → 老的工具说明：给她、自动化、外部 Agent 任何一个的算“给模型”（老表的总闸；具体给谁照 [`Audiences`]
/// 再分），给页面的算“给页面”；副作用标记照 [`Builtin::side_effects`]。
fn tool_spec(builtin: &Builtin, tool: &kotone_plugin::manifest::Tool) -> ToolSpec {
    let effects = builtin
        .side_effects
        .iter()
        .find(|(name, _)| *name == tool.name)
        .map_or(&[][..], |(_, effects)| *effects);
    let mut spec = ToolSpec::new(&tool.name, &tool.description, tool.input_schema.clone())
        .side_effects(effects);
    if let Some((_, needs)) = builtin.needs.iter().find(|(name, _)| *name == tool.name) {
        spec = spec.needs(needs);
    }
    if builtin.data_egress.contains(&tool.name.as_str()) {
        spec = spec.data_egress("connection-dependent");
    }
    if builtin.untrusted.contains(&tool.name.as_str()) {
        spec = spec.untrusted();
    }
    if !builtin.background_only.contains(&tool.name.as_str()) {
        spec = spec.instant();
    }
    let mut visibility = Vec::new();
    if tool.visible_to.iter().any(|a| {
        matches!(
            a,
            Audience::Companion | Audience::Automation | Audience::External
        )
    }) {
        visibility.push(Visibility::Model);
    }
    if tool.visible_to.contains(&Audience::Page) {
        visibility.push(Visibility::App);
    }
    spec.visibility = visibility;
    spec
}

/// 新宿主回的 → 老的工具结果：文字给她，`structuredContent` 原样给页面；插件说没做成的给 Err（她看到的是失败）。
fn to_result(outcome: kotone_plugin::host::ToolOutcome) -> Result<ToolResult, String> {
    if outcome.is_error {
        return Err(if outcome.text.trim().is_empty() {
            "插件说没做成，没说原因".to_string()
        } else {
            outcome.text
        });
    }
    let mut out = ToolResult::content(Value::String(outcome.text));
    out.structured_content = outcome.structured;
    Ok(out)
}

/// 经新宿主调一个走插件桥的内置插件的工具（`name` 是插件给玩家看的名字，报错用）。“玩家开的”按这一次调用记账（ADR 062 第 2 期，
/// 第 4 步 4a 审查后）：插件在**这一次**的结果里声明的（`ToolOutcome::player_started`），照**这一次**调用的来历认——`scope`
/// 是这一次调用的那份 Host（带着调用范围：玩家刚在页面上点了的那一次页面调用、她处理玩家亲口的话的那一轮），标不上的去掉同名
/// 的旧标记。同时进行的别的调用（页面隔一秒读一次状态）各认各的，拿不走、也借不到这一次的。
pub(crate) async fn call_on(
    host: &kotone_plugin::host::PluginHost,
    name: &str,
    tool: &str,
    arguments: Value,
    scope: &dyn Host,
) -> Result<ToolResult, String> {
    let called = host.call_tool(tool, arguments).await;
    if let Ok(outcome) = &called {
        for key in &outcome.player_started {
            if scope.mark_player_started(key).is_err() {
                scope.clear_player_started(key);
            }
        }
    }
    match called {
        Ok(outcome) => to_result(outcome),
        Err(CallError::NotRunning { status, .. }) => Err(format!(
            "「{name}」{}（{status:?}）",
            kotone_plugin::host::NOT_RUNNING
        )),
        Err(e) => Err(e.to_string()),
    }
}

/// 老表里调一个走插件桥的内置插件的工具（[`BridgePlugin`] 的 `call`）：[`call_on`]，有 [`Legacy`] 的先照她的耳朵补参数、调完照
/// 插件写明的替它做（[`apply_legacy`]）。
pub(crate) async fn call_bridged(
    host: &kotone_plugin::host::PluginHost,
    legacy: Option<&Legacy>,
    name: &str,
    tool: &str,
    mut arguments: Value,
    scope: &dyn Host,
) -> Result<ToolResult, String> {
    if let Some(legacy) = legacy {
        fill_from_listening(legacy, tool, &mut arguments, scope);
    }
    let out = call_on(host, name, tool, arguments, scope).await?;
    match legacy {
        Some(legacy) => apply_legacy(legacy, scope, out),
        None => Ok(out),
    }
}

/// [`Legacy::app_from_listening`]：没写那个参数（或者是空的）、她的耳朵只在听一个程序时，补上它（搬上桥以前插件自己经
/// `Host::listening` 补的）。
fn fill_from_listening(legacy: &Legacy, tool: &str, arguments: &mut Value, scope: &dyn Host) {
    let Some((_, param)) = legacy.app_from_listening.iter().find(|(t, _)| *t == tool) else {
        return;
    };
    let Some(args) = arguments.as_object_mut() else {
        return;
    };
    let given = args
        .get(*param)
        .and_then(Value::as_str)
        .is_some_and(|v| !v.trim().is_empty());
    if given {
        return;
    }
    let listening = scope.listening();
    if let [only] = listening.as_slice() {
        args.insert(param.to_string(), json!(only));
    }
}

/// 插件在结构化结果里写明要外壳做的（[`Legacy::directive`]）照做，结果换成搬上桥以前的样子：那一项去掉，`said` / `shown`（/
/// `note`） / `listening`、`sessionListeners` 补上，整个对象给她、也给页面（以前的 `ToolResult::content`）。没写的原样返回。
/// 替玩家说被拒（玩家没刚在页面上点）是失败，和以前一样。
pub(crate) fn apply_legacy(
    legacy: &Legacy,
    scope: &dyn Host,
    mut out: ToolResult,
) -> Result<ToolResult, String> {
    let Some(mut content) = out.structured_content.take() else {
        return Ok(out);
    };
    let Some(directive) = content
        .as_object_mut()
        .and_then(|c| c.remove(legacy.directive))
    else {
        out.structured_content = Some(content);
        return Ok(out);
    };
    if let Some(text) = directive.get("say").and_then(Value::as_str) {
        scope.player_says(text)?;
        content["said"] = json!(text);
    }
    if let Some(push) = directive.get("push") {
        let push: kotone_plugin_api::Push =
            serde_json::from_value(push.clone()).map_err(|e| format!("插件给的推送不对：{e}"))?;
        // 关着、推不出去时的那句话插件给（`off`，`failed` 里的 `{error}` 换成原因；推不出去的原因宿主记了日志）
        let note = |key: &str| directive.get(key).and_then(Value::as_str).unwrap_or("");
        let shown = match scope.push(push) {
            Ok(kotone_plugin_api::PushOutcome::Off) => json!({"shown": false, "note": note("off")}),
            Ok(_) => json!({"shown": true}),
            Err(e) => json!({
                "shown": false,
                "note": note("failed").replace("{error}", &e),
            }),
        };
        if let (Some(content), Some(shown)) = (content.as_object_mut(), shown.as_object()) {
            content.extend(shown.clone());
        }
    }
    // 报到现在在玩的游戏上（老清单里登记过的，`Host::game_event` 查），没有在玩的游戏就不报——和搬上桥以前插件自己报的一样
    if let Some(event) = directive.get("event") {
        let kind = event.get("kind").and_then(Value::as_str).unwrap_or("");
        let data = event
            .get("data")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if let Some(playing) = scope.playing_game() {
            scope.game_event(&playing.game, kind, scope.plugin(), data, None);
        }
    }
    if let Some(task) = directive.get("listeners").and_then(Value::as_str) {
        // 插件自己在听的程序（6a 里新工具也给她的后台的事：她当同传时用了它们，旧页面照样显示在听）并进她的耳朵和那个后台任务
        let plugin_apps: Vec<String> = directive
            .get("pluginApps")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let merge = |mut list: Vec<String>| {
            for app in &plugin_apps {
                if !list.iter().any(|a| a.eq_ignore_ascii_case(app)) {
                    list.push(app.clone());
                }
            }
            list
        };
        content["listening"] = json!(merge(scope.listening()));
        content["sessionListeners"] = json!(scope.background_task_listeners(task).map(merge));
    }
    Ok(ToolResult::content(content))
}

impl Plugin for BridgePlugin {
    fn manifest(&self) -> &kotone_plugin_api::Manifest {
        &self.manifest
    }

    fn tools(&self) -> Vec<ToolSpec> {
        self.tools.clone()
    }

    fn call<'a>(
        &'a self,
        _host: Arc<dyn Host>,
        tool: &'a str,
        arguments: &'a Value,
    ) -> BoxFuture<'a, Result<ToolResult, String>> {
        Box::pin(async move {
            // 要的数据开关关着（一段对话里她的工具清单不变，开关可能中途关了）：和搬上桥以前插件自己回的一样，不叫插件
            if let Some(off) = self.source_off(tool, |s| _host.source_enabled(s)) {
                return Ok(off);
            }
            let host = super::host().ok_or("插件桥还没起来")?;
            call_bridged(
                host,
                self.legacy.as_ref(),
                &self.manifest.name,
                tool,
                arguments.clone(),
                _host.as_ref(),
            )
            .await
        })
    }

    /// 宿主自己起一直开着的（玩家关了的不起），这里不用做什么。
    fn start(self: Arc<Self>, _host: Arc<dyn Host>) {}

    /// 玩家在插件页开、关了它：关了就停（它报过开着的游戏当关了，等游戏的插件过一会儿停）；开了、一直开着的就起。
    fn settings_changed(&self, host: Arc<dyn Host>) {
        let id = self.manifest.id.clone();
        let on = host.enabled();
        host.spawn(Box::pin(async move {
            // 宿主还没开始（启动时一直开着的由 `PluginHost::start` 起，先接上游戏事件再起）：不抢在它前面起，免得报信号的插件
            // 头一轮报的“游戏开了”没人接
            if super::GAMES.get().is_none() {
                return;
            }
            let Some(plugin_host) = super::host() else {
                return;
            };
            let Some(status) = plugin_host.status(&id) else {
                return;
            };
            use kotone_plugin::host::Status;
            let running = matches!(status.status, Status::Running | Status::Starting);
            if !on && running {
                plugin_host.stop(&id).await;
            } else if on && !running && status.status != Status::Error {
                let always = plugin_host
                    .manifest(&id)
                    .and_then(|m| m.start())
                    .is_some_and(|s| s == kotone_plugin::manifest::Start::Always);
                if always {
                    let _ = plugin_host.ensure_started(&id).await;
                }
            }
        }));
    }
}

#[cfg(test)]
#[path = "interpreter_tests.rs"]
mod interpreter_tests;

#[cfg(test)]
#[path = "genshin_tests.rs"]
mod genshin_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::catalog::Effect as Tier;
    use kotone_plugin::manifest::Effect;

    /// 插件经桥发到游戏聊天只在副作用标了 `input` 的工具调用里（ADR 070 第 2 期审查后）：语音输入只有重发是；处理一句、记下
    /// 发没发出去、看识别记录都不是。
    #[test]
    fn only_tools_marked_input_may_type_into_games() {
        assert!(types_into_games("voice-input.resend"));
        for tool in [
            "voice-input.process",
            "voice-input.mark",
            "voice-input.records",
            "game-library.channel.next",
            "nope.resend",
        ] {
            assert!(!types_into_games(tool), "{tool}");
        }
    }

    /// 搬上插件桥以前就带着不止一个副作用标记的工具（老表逐格照旧，第 4 步 5a）：（工具，[（标记，它在能力目录里的档位）]，最后
    /// 一个是定档位的那个、和清单的 `effect` 一样，前面的正好低一档）。原神的 genshin.run：启动 BetterGI（开程序，动本机）、
    /// BetterGI 替玩家操作原神的键鼠（游戏输入，游戏）——档位是“游戏”，开程序那个标记是“动本机”。别的工具照旧一个标记、和档位
    /// 一样。
    const MORE_THAN_ONE_MARKER: &[(&str, &[(&str, Tier)])] = &[(
        kotone_plugin_genshin::TOOL_RUN,
        &[
            ("launches-program", Tier::Local),
            ("sends-game-input", Tier::Game),
        ],
    )];

    /// 能力目录的档位从低到高第几档（`Read` 0、`Local` 1、`Game` 2、`External` 3）。
    fn tier(effect: Tier) -> usize {
        [Tier::Read, Tier::Local, Tier::Game, Tier::External]
            .iter()
            .position(|e| *e == effect)
            .expect("四档之一")
    }

    /// 每个内置插件的清单按内置插件查没有错误；不是只读的工具都写了副作用标记，标记能力目录都认得、档位和清单的 `effect`
    /// 一样（老表的询问规则照标记走，对不上就会多问或少问）；只读的工具不带标记。
    #[test]
    fn builtin_tools_carry_side_effects_matching_their_effect() {
        use kotone_core::catalog::EFFECT_OF;
        assert!(!BUILTINS.is_empty());
        for builtin in BUILTINS {
            let manifest = parse(builtin);
            let errors: Vec<_> = manifest
                .validate(&kotone_plugin::Rules { builtin: true })
                .into_iter()
                .filter(|p| p.is_error())
                .collect();
            assert!(errors.is_empty(), "{}：{errors:?}", manifest.id);
            for (name, _) in builtin.side_effects {
                assert!(
                    manifest.tools.iter().any(|t| t.name == *name),
                    "{name} 不是 {} 的工具",
                    manifest.id
                );
            }
            for name in builtin.data_egress {
                assert!(
                    manifest.tools.iter().any(|t| t.name == *name),
                    "{name} 不是 {} 的工具",
                    manifest.id
                );
            }
            for tool in &manifest.tools {
                let spec = tool_spec(builtin, tool);
                // 清单写的档位就是老表算出来的（标记、外发）
                assert_eq!(
                    spec.effect().as_str(),
                    tool.effect.as_str(),
                    "{}",
                    tool.name
                );
                let egress = builtin.data_egress.contains(&tool.name.as_str());
                if tool.effect == Effect::Read {
                    assert!(spec.side_effects.is_empty(), "{}", tool.name);
                    continue;
                }
                assert!(
                    egress || !spec.side_effects.is_empty(),
                    "{} 没写副作用标记",
                    tool.name
                );
                // 搬上桥以前就带着两个标记的（逐格照旧，[`MORE_THAN_ONE_MARKER`]）：标记一字不差，每个标记的档位照表，
                // 最后一个和清单的档位一样、前面的正好低一档
                if let Some((_, marked)) = MORE_THAN_ONE_MARKER
                    .iter()
                    .find(|(name, _)| *name == tool.name)
                {
                    let labels: Vec<&str> = marked.iter().map(|(label, _)| *label).collect();
                    assert_eq!(spec.side_effects, labels, "{}", tool.name);
                    let (top, below) = marked.split_last().expect("不止一个");
                    assert_eq!(top.1.as_str(), tool.effect.as_str(), "{}", tool.name);
                    for (label, want) in marked.iter() {
                        let (_, effect) = EFFECT_OF
                            .iter()
                            .find(|(l, _)| l == label)
                            .unwrap_or_else(|| panic!("{}：能力目录不认得 {label}", tool.name));
                        assert_eq!(effect, want, "{}：{label}", tool.name);
                    }
                    for (label, effect) in below {
                        assert_eq!(tier(*effect) + 1, tier(top.1), "{}：{label}", tool.name);
                    }
                    continue;
                }
                for label in &spec.side_effects {
                    let (_, effect) = EFFECT_OF
                        .iter()
                        .find(|(l, _)| l == label)
                        .unwrap_or_else(|| panic!("{}：能力目录不认得 {label}", tool.name));
                    // 外发的工具标记可以低一档（处理一句：写识别记录是动本机，发给服务商是对外）
                    if egress {
                        assert!(effect.as_str() != "game", "{}：{label}", tool.name);
                    } else {
                        assert_eq!(
                            effect.as_str(),
                            tool.effect.as_str(),
                            "{}：{label}",
                            tool.name
                        );
                    }
                }
            }
        }
    }

    /// 游戏库在老表里的样子：id、名字、默认开；六个工具在老表里是“给模型”的、马上返回，但第 1d 期以前只给自动化（她和外部
    /// Agent 还用本体的 game.*，免得两套重复）；开关游戏要问的标记和本体的 game.launch / game.close 一样，切前台和 game.focus 一样。
    /// 第 1e 期（ADR 069 第 4 期）「游戏库」页搬进插件：除了关游戏、切频道，这些工具也给页面；另有五个只给页面的（列游戏、存、
    /// 删 / 恢复、图标、控制台通道），在老表里只“给页面”。第 1f 期（ADR 069 第 4 期下半）删了本体的 game.* 和 profiles.*：
    /// 不是只给页面的工具也给她和外部 Agent（她的主会话也有：都是马上返回的）；副作用标记照删以前本体那几个工具的（写死在这里）。
    #[test]
    fn the_game_library_adapter_mirrors_the_old_game_tools() {
        let adapter = adapters()
            .iter()
            .find(|p| p.manifest().id == "game-library")
            .expect("游戏库包成了老插件");
        let m = adapter.manifest();
        assert_eq!(m.name, "游戏库");
        assert!(m.enabled_by_default);
        let tools = adapter.tools();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "game-library.find",
                "game-library.launch",
                "game-library.close",
                "game-library.focus",
                "game-library.update",
                "game-library.state",
                "game-library.export",
                "game-library.import",
                // ADR 069 第 2 期下半新加（没有专门插件的游戏切频道，只给自动化）；热词工具谁都不给（宿主问），不进老表
                "game-library.channel.next",
                // ADR 069 第 4 期：只给「游戏库」页的
                "game-library.games",
                "game-library.save",
                "game-library.remove",
                "game-library.icon",
                "game-library.console"
            ]
        );
        // 主会话（ADR 029）只拿找、看、开、切、关和只给页面的那几个；导入导出、去更新、切频道只给后台的事（审查 8）
        for t in &tools {
            assert_eq!(
                t.instant,
                !BUILTINS[0].background_only.contains(&t.name.as_str()),
                "{}",
                t.name
            );
        }
        assert_eq!(BUILTINS[0].background_only.len(), 4);
        let page_only = [
            "game-library.games",
            "game-library.save",
            "game-library.remove",
            "game-library.icon",
            "game-library.console",
        ];
        let automation_only = ["game-library.close", "game-library.channel.next"];
        for tool in &tools {
            let name = tool.name.as_str();
            if page_only.contains(&name) {
                assert!(!tool.for_model() && tool.for_app(), "{name}");
                assert!(!audiences().sees(name, Audience::Companion), "{name}");
                assert!(!audiences().sees(name, Audience::External), "{name}");
                assert!(!audiences().sees(name, Audience::Automation), "{name}");
                assert!(audiences().sees(name, Audience::Page), "{name}");
            } else {
                assert!(tool.for_model(), "{name}");
                assert!(audiences().sees(name, Audience::Companion), "{name}");
                assert!(audiences().sees(name, Audience::External), "{name}");
                assert!(audiences().sees(name, Audience::Automation), "{name}");
                let page = !automation_only.contains(&name);
                assert_eq!(tool.for_app(), page, "{name}");
                assert_eq!(audiences().sees(name, Audience::Page), page, "{name}");
            }
        }
        let effects = |name: &str| {
            tools
                .iter()
                .find(|t| t.name == name)
                .unwrap()
                .side_effects
                .clone()
        };
        // 删以前本体那几个工具的副作用标记（game.launch / close / focus、profiles.save）
        let old_effects = |name: &str| -> Vec<String> {
            let effects: &[&str] = match name {
                "game.launch" => &["launches-program"],
                "game.close" => &["closes-program"],
                "game.focus" => &["focuses-window"],
                "profiles.save" => &["writes-profiles"],
                _ => panic!("{name}"),
            };
            effects.iter().map(|e| e.to_string()).collect()
        };
        assert_eq!(effects("game-library.launch"), old_effects("game.launch"));
        assert_eq!(effects("game-library.close"), old_effects("game.close"));
        assert_eq!(effects("game-library.focus"), old_effects("game.focus"));
        assert_eq!(effects("game-library.import"), old_effects("profiles.save"));
        assert!(effects("game-library.find").is_empty());
        assert!(effects("game-library.state").is_empty());
        assert!(effects("game-library.export").is_empty());
        assert_eq!(effects("game-library.channel.next"), ["writes-profiles"]);
        assert_eq!(effects("game-library.save"), old_effects("profiles.save"));
        assert_eq!(effects("game-library.remove"), ["writes-profiles"]);
        assert_eq!(effects("game-library.console"), ["writes-files"]);
        assert!(effects("game-library.games").is_empty());
        assert!(effects("game-library.icon").is_empty());
    }

    /// 语音输入在老表里的样子（ADR 070 第 1 期）：接替本体以前的识别记录 `history.list / delete / clear` 和文字处理
    /// `postprocess.processors / test`。给她、自动化、外部 Agent 的十个（和以前一样都不在主会话里，ADR 029），只给页面的两个
    /// （放录音、默认屏蔽词表）；删识别记录的副作用标记和以前的 `history.delete / clear` 一样（默认先问），处理一句、记下发没发出去
    /// 是往自己的记录里写一条（`records-run`，默认直接做），别的只读。
    #[test]
    fn the_voice_input_adapter_takes_over_the_old_history_and_postprocess_tools() {
        let adapter = adapters()
            .iter()
            .find(|p| p.manifest().id == "voice-input")
            .expect("语音输入包成了老插件");
        assert_eq!(adapter.manifest().name, "语音输入");
        let tools = adapter.tools();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "voice-input.filter",
                "voice-input.polish",
                "voice-input.translate",
                "voice-input.process",
                "voice-input.mark",
                "voice-input.resend",
                "voice-input.try",
                "voice-input.status",
                "voice-input.records",
                "voice-input.records.delete",
                "voice-input.records.clear",
                "voice-input.audio",
                "voice-input.blocklist"
            ]
        );
        let page_only = ["voice-input.audio", "voice-input.blocklist"];
        let not_on_page = ["voice-input.process", "voice-input.mark"];
        for tool in &tools {
            let name = tool.name.as_str();
            // 重发（第 2 期）：替玩家打字，她、外部 Agent、“没发出去”卡片上的按钮能调，自动化的程序里不给（用 chat()）
            if name == "voice-input.resend" {
                assert!(tool.for_model() && tool.for_app() && !tool.instant);
                assert!(!audiences().sees(name, Audience::Automation));
                for audience in [Audience::Companion, Audience::External, Audience::Page] {
                    assert!(audiences().sees(name, audience), "{name}");
                }
                continue;
            }
            if page_only.contains(&name) {
                assert!(!tool.for_model() && tool.for_app(), "{name}");
                for audience in [
                    Audience::Companion,
                    Audience::Automation,
                    Audience::External,
                ] {
                    assert!(!audiences().sees(name, audience), "{name}");
                }
                continue;
            }
            assert!(tool.for_model(), "{name}");
            assert!(!tool.instant, "{name} 不在主会话里");
            for audience in [
                Audience::Companion,
                Audience::Automation,
                Audience::External,
            ] {
                assert!(audiences().sees(name, audience), "{name}");
            }
            let page = !not_on_page.contains(&name);
            assert_eq!(tool.for_app(), page, "{name}");
            assert_eq!(audiences().sees(name, Audience::Page), page, "{name}");
        }
        let effects = |name: &str| -> Vec<String> {
            tools
                .iter()
                .find(|t| t.name == name)
                .unwrap()
                .side_effects
                .clone()
        };
        // 以前的 history.delete / history.clear（kotone-core 的能力目录，ADR 070 第 1 期删了）
        assert_eq!(effects("voice-input.records.delete"), ["deletes-history"]);
        assert_eq!(effects("voice-input.records.clear"), ["deletes-history"]);
        assert_eq!(effects("voice-input.process"), ["records-run"]);
        assert_eq!(effects("voice-input.mark"), ["records-run"]);
        assert_eq!(effects("voice-input.resend"), ["input"]);
        for name in [
            "voice-input.filter",
            "voice-input.polish",
            "voice-input.translate",
            "voice-input.try",
            "voice-input.status",
            "voice-input.records",
        ] {
            assert!(effects(name).is_empty(), "{name}");
        }
    }

    /// ADR 070 第 1 期验收：玩家在插件页关了语音输入，它的工具哪个目录里都没有（她的工具清单、自动化的 `tool()` 和热键、工具服务
    /// 给外部 Agent 的）；开着时都有。本体以前的 `history.*` / `postprocess.*` 不管开关都不在了。
    #[test]
    fn voice_input_tools_leave_every_catalog_when_it_is_off() {
        let count = |settings: &kotone_core::settings::Settings| {
            let hers: usize = crate::plugins::plugins::offers_for(settings)
                .iter()
                .filter(|o| o.plugin == "voice-input")
                .map(|o| o.tools.len())
                .sum();
            let automation: usize = crate::plugins::plugins::automation_offers_for(settings)
                .iter()
                .filter(|o| o.plugin == "voice-input")
                .map(|o| o.tools.len())
                .sum();
            let external = crate::exits::tool_service::hosted_tool_specs(settings)
                .iter()
                .filter(|s| {
                    s["name"]
                        .as_str()
                        .is_some_and(|n| n.starts_with("voice-input."))
                })
                .count();
            (hers, automation, external)
        };
        let mut settings = kotone_core::settings::Settings::default();
        // 第 2 期加了重发（voice-input.resend）：她、外部 Agent 有，自动化的程序里没有（替玩家打字，程序用 chat()）
        assert_eq!(count(&settings), (11, 10, 11), "默认开着");
        settings
            .plugins
            .entry("voice-input".into())
            .or_default()
            .enabled = Some(false);
        assert_eq!(count(&settings), (0, 0, 0), "关了哪儿都没有");
        let catalog = crate::foundation::catalog::catalog();
        for old in [
            "history.list",
            "history.delete",
            "history.clear",
            "postprocess.processors",
            "postprocess.test",
        ] {
            assert!(catalog.get(old).is_none(), "{old}");
        }
    }

    /// 玩家没动过开关时开不开：照那个插件迁过来之前的老清单（游戏库是新的、默认开；以后迁的游戏语音、原神老清单是关，迁过来
    /// 也关）。插件页的开关（老表的清单）和新宿主（`DesktopServices::plugin_enabled`）都照 [`Builtin::enabled_by_default`]。
    #[test]
    fn builtins_keep_their_old_default_switch() {
        // 语音输入（ADR 070 第 1 期）：以前是本体的文字处理、识别记录（一直都在），迁过来也开着；游戏语音（第 4 步 3b）老清单是
        // 关，迁过来也关；网易云音乐（第 4 步 4a）老清单是开，迁过来也开；原神（第 4 步 5a）老清单是关，迁过来也关
        let expected: &[(&str, bool)] = &[
            ("game-library", true),
            ("voice-input", true),
            ("game-voice", false),
            ("music", true),
            // 原神（第 4 步 5a）老清单是关（要玩家自己装了 BetterGI），迁过来也关
            ("genshin", false),
            // 同传（第 4 步 6a）老清单是开（同传以前一直能用），迁过来也开
            ("interpreter", true),
        ];
        let actual: Vec<(String, bool)> = BUILTINS
            .iter()
            .map(|b| (parse(b).id, b.enabled_by_default))
            .collect();
        assert_eq!(
            actual,
            expected
                .iter()
                .map(|(id, on)| (id.to_string(), *on))
                .collect::<Vec<_>>()
        );
        for (builtin, adapter) in BUILTINS.iter().zip(adapters()) {
            let id = &adapter.manifest().id;
            assert_eq!(
                adapter.manifest().enabled_by_default,
                builtin.enabled_by_default,
                "{id}"
            );
            assert_eq!(enabled_by_default(id), Some(builtin.enabled_by_default));
            // 迁过来的（老表里有同名的）：和老清单一样
            if let Some(old) = crate::plugins::plugins::registry()
                .iter()
                .find(|p| p.manifest().id == *id)
            {
                assert_eq!(
                    old.manifest().enabled_by_default,
                    builtin.enabled_by_default,
                    "{id} 迁过来以后默认开关变了"
                );
            }
        }
        assert_eq!(enabled_by_default("someone-elses"), None);
    }

    /// 内置插件的技能和翻译（ADR 069 第 4 期，锚点原则 5）：编进来的 `SKILL.md` 开头都合法、技能名就是文件夹名；插件开着时她
    /// 有游戏库的技能，关了就没有；翻译是 JSON、给插件页的样子和第三方的 `remote.i18n` 一样；游戏库带着它的页面、标着是游戏库。
    #[test]
    fn builtin_skills_and_messages_reach_her_and_the_ui() {
        for builtin in BUILTINS {
            let id = parse(builtin).id;
            for (name, text) in builtin.skills {
                let skill = kotone_agent::plugin_skills::PluginSkill::parse(&id, text)
                    .unwrap_or_else(|| panic!("{id} 的技能 {name} 开头不对"));
                assert_eq!(skill.info.name, *name, "{id}");
            }
            for (lang, text) in builtin.messages {
                let parsed: Value = serde_json::from_str(text)
                    .unwrap_or_else(|e| panic!("{id} 的 messages/{lang}.json 不是 JSON：{e}"));
                assert!(parsed.is_object(), "{id} {lang}");
            }
        }
        let mut settings = kotone_core::settings::Settings::default();
        let names = |s: &kotone_core::settings::Settings| -> Vec<(String, String)> {
            skills(s)
                .into_iter()
                .map(|k| (k.plugin, k.info.name))
                .collect()
        };
        // 网易云音乐（第 4 步 4a）默认开：以前清单 [agent] 的那条规矩成了它的技能
        assert_eq!(
            names(&settings),
            [
                ("game-library".to_string(), "game-library".to_string()),
                ("voice-input".to_string(), "voice-input".to_string()),
                ("music".to_string(), "music".to_string())
            ]
        );
        settings
            .plugins
            .entry("game-library".into())
            .or_default()
            .enabled = Some(false);
        assert_eq!(
            names(&settings),
            [
                ("voice-input".to_string(), "voice-input".to_string()),
                ("music".to_string(), "music".to_string())
            ]
        );
        settings
            .plugins
            .entry("voice-input".into())
            .or_default()
            .enabled = Some(false);
        assert_eq!(
            names(&settings),
            [("music".to_string(), "music".to_string())]
        );
        settings.plugins.entry("music".into()).or_default().enabled = Some(false);
        assert!(names(&settings).is_empty());
        // 原神（第 4 步 5a）默认关：开了才有它的技能（以前清单 [agent] 的那条规矩）
        settings
            .plugins
            .entry("genshin".into())
            .or_default()
            .enabled = Some(true);
        assert_eq!(
            names(&settings),
            [("genshin".to_string(), "genshin".to_string())]
        );

        let library = describe(find("game-library").unwrap());
        assert_eq!(library["i18n"]["default"], "zh-CN");
        assert_eq!(library["i18n"]["messages"]["en"]["游戏库"], "Game library");
        assert_eq!(
            library["pages"],
            json!([{"uri": "ui://game-library/main", "title": "游戏库"}])
        );
        assert_eq!(library["library"], true);
        // 语音输入的两页（识别记录、文字处理）；不是游戏库
        let voice = describe(find("voice-input").unwrap());
        assert_eq!(voice["i18n"]["messages"]["en"]["语音输入"], "Voice input");
        assert_eq!(
            voice["pages"],
            json!([
                {"uri": "ui://voice-input/records", "title": "识别记录"},
                {"uri": "ui://voice-input/processing", "title": "文字处理"}
            ])
        );
        assert_eq!(voice["library"], false);
        assert!(voice.get("oldPages").is_none());
        // 游戏语音（第 4 步 3c）：首页，和页面搬进插件以前的旧地址
        let game_voice = describe(find("game-voice").unwrap());
        assert_eq!(
            game_voice["pages"],
            json!([{"uri": "ui://game-voice/home", "title": "游戏语音"}])
        );
        assert_eq!(
            game_voice["oldPages"],
            json!({
                "ui://kotone/game-voice/home": "ui://game-voice/home",
                "ui://kotone/game-voice/said": "ui://game-voice/cards/said"
            })
        );
        assert_eq!(
            moved_page("ui://kotone/game-voice/home"),
            Some("ui://game-voice/home")
        );
        assert_eq!(moved_page("ui://game-voice/home"), None);
        assert_eq!(
            page_of("ui://game-voice/home"),
            Some(("game-voice".to_string(), "游戏语音".to_string()))
        );
        assert_eq!(page_of("ui://game-voice/cards/said"), None);
        // 工具的名字（聊天里工具那一行、后台的事、「设置 → 权限」那一列找不到中文名时用，ADR 066“国际化”经 `i18n` 翻译）
        let tools = game_voice["tools"].as_array().unwrap();
        assert!(tools.contains(&json!({"name": "game-voice.install", "title": "安装虚拟麦克风"})));
        assert!(tools.contains(&json!({"name": "game-voice.status", "title": "游戏语音的状态"})));
        assert!(game_voice.get("sidebar").is_none());
        // 网易云音乐（第 4 步 4b）：音乐页、左侧栏底部的小播放条（`[sidebar]`）；两个旧地址（音乐页、以前推送的登录卡片）
        let music = describe(find("music").unwrap());
        assert_eq!(
            music["pages"],
            json!([{"uri": "ui://music/home", "title": "网易云音乐"}])
        );
        assert_eq!(music["sidebar"], json!({"uri": "ui://music/mini"}));
        assert_eq!(
            music["oldPages"],
            json!({
                "ui://kotone/music/login": "ui://music/cards/login",
                "ui://kotone/music/home": "ui://music/home"
            })
        );
        assert_eq!(
            page_of("ui://music/home"),
            Some(("music".to_string(), "网易云音乐".to_string()))
        );
        assert_eq!(page_of("ui://music/mini"), None);
        assert!(find("lol").is_none());
    }

    /// 控制台通道的开关搬进了游戏库（ADR 069 第 4 期）：游戏库往 autoexec.cfg 写的那一行，发聊天时地基照旧认得（同一个格式，
    /// 写入时间读得回来，用来判断游戏是不是在打开之前启动的）。
    #[test]
    fn the_foundation_reads_the_console_line_the_game_library_writes() {
        use kotone_platform_windows::console_chat;
        use kotone_plugin_game_library::console;
        let at = 1_796_263_445_000;
        let line = console::bind_line("F23", at);
        let bind = console_chat::find_bind(format!("fps_max 240\n{line}\n").as_bytes())
            .expect("地基认得游戏库写的那一行");
        assert_eq!(bind.key, "F23");
        assert_eq!(bind.written_at.map(|t| t.timestamp_millis()), Some(at));
        // 反过来：以前本体写的那一行（本地时间带时区）游戏库也认得（玩家升级前打开过的，页面上照旧显示开着，关得掉）
        let old = "bind \"F22\" \"exec kotone_say\" // Kotone 2026-12-03 10:04:05 +08:00";
        assert_eq!(
            console_chat::find_bind(old.as_bytes())
                .and_then(|b| b.written_at)
                .map(|t| t.timestamp_millis()),
            Some(at),
            "和本体写的格式一样"
        );
        let mine = console::find_bind(old.as_bytes()).expect("游戏库认得旧的那一行");
        assert_eq!(mine.key, "F22");
        assert_eq!(mine.written_at.map(|(_, ms)| ms), Some(at));
        assert!(console::without_bind(old.as_bytes()).is_empty());
    }

    /// 新宿主的结果 → 老的：文字给她、结构化的给页面；插件说没做成的是失败。
    #[test]
    fn outcomes_become_old_tool_results() {
        let ok = to_result(kotone_plugin::host::ToolOutcome {
            is_error: false,
            text: "好".into(),
            structured: Some(json!({"a": 1})),
            raw: Value::Null,
            player_started: Vec::new(),
        })
        .unwrap();
        assert_eq!(ok.content, json!("好"));
        assert_eq!(ok.structured_content, Some(json!({"a": 1})));
        let failed = to_result(kotone_plugin::host::ToolOutcome {
            is_error: true,
            text: String::new(),
            structured: None,
            raw: Value::Null,
            player_started: Vec::new(),
        });
        assert!(failed.unwrap_err().contains("没做成"));
    }

    /// ADR 069 第 1 期验收：游戏库（真的清单和代码，换上假电脑：假进程表）看到一个它认得的游戏（游戏库自带的游戏表里第一个，
    /// 外壳里不写游戏 id）的进程，报“游戏开了”，等这个游戏的插件起来；进程没了过一会儿停。本体游戏中心的 `game.started` 不再
    /// 算数。玩家关了游戏库：等游戏的插件不起（游戏中心照样发 `game.started` 也不起），别的插件不受影响。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn on_game_plugins_follow_the_game_library() {
        use kotone_core::bus::{Bus, Event};
        use kotone_core::catalog::{Caller, EventCatalog};
        use kotone_plugin::host::{HostConfig, Limits, PluginHost, Services, Status};
        use kotone_plugin::sdk::ToolOutput;
        use kotone_plugin_game_library::system::FakeSystem;
        use std::sync::Mutex;
        use std::time::{Duration, Instant};

        /// 玩家在插件页开关游戏库。
        #[derive(Default)]
        struct Switch(Mutex<bool>);
        impl Services for Switch {
            fn plugin_enabled(&self, plugin: &str) -> bool {
                plugin != kotone_plugin_game_library::ID || !*self.0.lock().unwrap()
            }
        }
        let game = kotone_plugin_game_library::watch::known_games()
            .into_iter()
            .next()
            .expect("游戏库认得几个游戏");
        let process = game.process_names[0].clone();
        let waiter: &'static str = Box::leak(
            format!(
                r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "waiter"
name = "等游戏"
version = "0.2.0"
activation = {{ on_game = ["{}"] }}

[[tools]]
name = "waiter.ping"
description = "在不在"
effect = "read"
visible_to = ["automation"]
"#,
                game.id
            )
            .into_boxed_str(),
        );
        const ALWAYS: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "always-on"
name = "一直开着"
version = "0.2.0"
activation = "always"

[[tools]]
name = "always-on.ping"
description = "在不在"
effect = "read"
visible_to = ["automation"]
"#;
        fn ping(manifest: &'static str, tool: &'static str) -> PluginServer {
            PluginServer::from_toml(manifest)
                .unwrap()
                .tool(tool, |_, _| async { Ok(ToolOutput::text("在")) })
        }

        let home = tempfile::tempdir().unwrap();
        let bus = Arc::new(Bus::default().checking_schema(true));
        let switch = Arc::new(Switch::default());
        let mut config = HostConfig::new(home.path(), "0.2.0-test");
        config.limits = Limits {
            on_game_linger: Duration::from_millis(100),
            ..Limits::default()
        };
        let host = PluginHost::new(config, switch.clone(), bus.clone());
        let system = Arc::new(FakeSystem::default());
        let fake = system.clone();
        host.add(
            kotone_plugin::Manifest::from_toml(kotone_plugin_game_library::MANIFEST).unwrap(),
            Launch::in_process(move || {
                kotone_plugin_game_library::server_with(fake.clone(), Duration::from_millis(20))
            }),
        )
        .unwrap();
        host.add(
            kotone_plugin::Manifest::from_toml(waiter).unwrap(),
            Launch::in_process(move || ping(waiter, "waiter.ping")),
        )
        .unwrap();
        host.add(
            kotone_plugin::Manifest::from_toml(ALWAYS).unwrap(),
            Launch::in_process(|| ping(ALWAYS, "always-on.ping")),
        )
        .unwrap();
        let mut catalog = EventCatalog::generic();
        for entry in host.catalog_entries() {
            catalog.add(entry).unwrap();
        }
        bus.set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
        let status = |id: &str| host.status(id).unwrap().status;
        async fn wait(what: &str, ok: impl Fn() -> bool) {
            let start = Instant::now();
            while !ok() {
                assert!(start.elapsed() < Duration::from_secs(20), "等不到：{what}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        let game_center = |kind: &str| {
            bus.publish(Event::new(kind, Caller::Kotone).in_game(&game.id))
                .unwrap();
        };

        let _games = host.start(Vec::new).await;
        assert_eq!(status(kotone_plugin_game_library::ID), Status::Running);
        assert_eq!(status("waiter"), Status::NotStarted);
        // 游戏中心的 game.started 不算数了
        game_center("game.started");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(status("waiter"), Status::NotStarted);
        // 游戏开了（假进程表）：游戏库报“游戏开了”，等它的插件起来；状态表里有它
        system.set(&[process.as_str()], None);
        wait("等这个游戏的插件起来", || {
            status("waiter") == Status::Running
        })
        .await;
        wait("状态表里有它", || {
            host.config()
                .state
                .get(kotone_plugin_game_library::ID, Some("running"))
                .ok()
                .flatten()
                == Some(json!([game.id]))
        })
        .await;
        // 关了：过一会儿停
        system.set(&[], None);
        wait("等这个游戏的插件停", || {
            status("waiter") == Status::NotStarted
        })
        .await;

        // 玩家关了游戏库（插件页的开关：外壳的 settings_changed 停它）
        *switch.0.lock().unwrap() = true;
        host.stop(kotone_plugin_game_library::ID).await;
        assert_eq!(status(kotone_plugin_game_library::ID), Status::Stopped);
        // 停了的游戏库不再看进程（后台循环跟着连接收手）
        tokio::time::sleep(Duration::from_millis(100)).await;
        let polls = system.polls();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(system.polls(), polls, "停了以后不再看进程");
        system.set(&[process.as_str()], Some(process.as_str()));
        game_center("game.started");
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(
            status("waiter"),
            Status::NotStarted,
            "游戏库关着，等游戏的插件不起"
        );
        // 别的插件不受影响
        assert_eq!(status("always-on"), Status::Running);
        host.shutdown().await;
    }

    /// ADR 069 第 2 期（修 1a 记下的过渡期回归）：等“玩家自己加的游戏”的插件（第三方 on_game 插件写的是玩家那个游戏的 id）
    /// 照样跟着游戏库起停——玩家的游戏存在游戏库的数据目录里（宿主分配的那个），游戏库看进程认得它。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn on_game_plugins_follow_games_the_player_added() {
        use kotone_core::bus::Bus;
        use kotone_core::catalog::EventCatalog;
        use kotone_plugin::host::{HostConfig, Limits, PluginHost, Services, Status};
        use kotone_plugin::sdk::ToolOutput;
        use kotone_plugin_game_library::library::{Edit, Library};
        use kotone_plugin_game_library::system::FakeSystem;
        use std::time::{Duration, Instant};

        struct On;
        impl Services for On {}
        const WAITER: &str = r#"
manifest_version = 2
kotone = ">=0.2"
bridge_api = 1
id = "players-game"
name = "等玩家的游戏"
version = "0.2.0"
activation = { on_game = ["my-game"] }

[[tools]]
name = "players-game.ping"
description = "在不在"
effect = "read"
visible_to = ["automation"]
"#;
        let home = tempfile::tempdir().unwrap();
        let bus = Arc::new(Bus::default().checking_schema(true));
        let mut config = HostConfig::new(home.path(), "0.2.0-test");
        config.limits = Limits {
            on_game_linger: Duration::from_millis(100),
            ..Limits::default()
        };
        let host = PluginHost::new(config, Arc::new(On), bus.clone());
        // 玩家自己加的游戏（旧页面写穿、导入、升级搬来的都存在这里）
        Library::open(host.plugin_dir(kotone_plugin_game_library::ID).join("data"))
            .save(
                &Edit {
                    id: "my-game".into(),
                    name: "我的游戏".into(),
                    process_names: vec!["MyGame.exe".into()],
                    launch_path: String::new(),
                    icon: None,
                },
                None,
            )
            .unwrap();
        let system = Arc::new(FakeSystem::default());
        let fake = system.clone();
        host.add(
            kotone_plugin::Manifest::from_toml(kotone_plugin_game_library::MANIFEST).unwrap(),
            Launch::in_process(move || {
                kotone_plugin_game_library::server_with(fake.clone(), Duration::from_millis(20))
            }),
        )
        .unwrap();
        host.add(
            kotone_plugin::Manifest::from_toml(WAITER).unwrap(),
            Launch::in_process(|| {
                PluginServer::from_toml(WAITER)
                    .unwrap()
                    .tool("players-game.ping", |_, _| async {
                        Ok(ToolOutput::text("在"))
                    })
            }),
        )
        .unwrap();
        let mut catalog = EventCatalog::generic();
        for entry in host.catalog_entries() {
            catalog.add(entry).unwrap();
        }
        bus.set_lookup(Arc::new(move |kind: &str| catalog.info(kind)));
        let status = |id: &str| host.status(id).unwrap().status;
        async fn wait(what: &str, ok: impl Fn() -> bool) {
            let start = Instant::now();
            while !ok() {
                assert!(start.elapsed() < Duration::from_secs(20), "等不到：{what}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        let _games = host.start(Vec::new).await;
        assert_eq!(status("players-game"), Status::NotStarted);
        system.set(&["MyGame.exe"], None);
        wait("等玩家的游戏的插件起来", || {
            status("players-game") == Status::Running
        })
        .await;
        system.set(&[], None);
        wait("游戏关了，它停", || {
            status("players-game") == Status::NotStarted
        })
        .await;
        host.shutdown().await;
    }

    /// ADR 069 第 2 期（审查改的）：地基运行时认得的游戏从状态表里读——声明了游戏信号的内置插件（游戏库）的命名空间的 `known`，
    /// 玩家自己加的游戏、两个兼容标记都在；游戏库被关掉，宿主清空它的命名空间，地基就什么都不认（热键的“只在游戏里”不触发、
    /// 不做提权提示和独占全屏保护）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_foundation_reads_known_games_from_the_game_library_state() {
        use kotone_core::bus::Bus;
        use kotone_core::known_games::games_in;
        use kotone_plugin::host::{HostConfig, PluginHost, Services, Status};
        use kotone_plugin_game_library::library::{Edit, Library};
        use kotone_plugin_game_library::system::FakeSystem;
        use std::time::{Duration, Instant};

        struct On;
        impl Services for On {}
        let home = tempfile::tempdir().unwrap();
        let host = PluginHost::new(
            HostConfig::new(home.path(), "0.2.0-test"),
            Arc::new(On),
            Arc::new(Bus::default()),
        );
        Library::open(host.plugin_dir(kotone_plugin_game_library::ID).join("data"))
            .save(
                &Edit {
                    id: "my-game".into(),
                    name: "我的游戏".into(),
                    process_names: vec!["MyGame.exe".into()],
                    launch_path: String::new(),
                    icon: None,
                },
                None,
            )
            .unwrap();
        let system = Arc::new(FakeSystem::default());
        host.add(
            kotone_plugin::Manifest::from_toml(kotone_plugin_game_library::MANIFEST).unwrap(),
            Launch::in_process(move || {
                kotone_plugin_game_library::server_with(system.clone(), Duration::from_millis(20))
            }),
        )
        .unwrap();
        let sources = crate::plugins::game_library::library::game_signal_plugins(&host);
        assert_eq!(sources, [kotone_plugin_game_library::ID]);
        let known = || games_in(host.state_store(), &sources);
        assert!(known().is_empty(), "游戏库还没起来：什么都不认");
        let _games = host.start(Vec::new).await;
        let start = Instant::now();
        while !known().iter().any(|g| g.id == "my-game") {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "等不到游戏库写状态表"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let games = known();
        assert_eq!(games.len(), 6, "自带的五个加玩家的一个");
        let mine = games.iter().find(|g| g.id == "my-game").unwrap();
        assert!(mine.matches("mygame.EXE"));
        assert!(mine.needs_elevated_input && mine.exclusive_fullscreen);
        host.stop(kotone_plugin_game_library::ID).await;
        assert_ne!(
            host.status(kotone_plugin_game_library::ID).unwrap().status,
            Status::Running
        );
        assert!(known().is_empty(), "游戏库关了：地基什么都不认");
        host.shutdown().await;
    }
}
