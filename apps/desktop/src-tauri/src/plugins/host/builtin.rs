//! Kotone 自己带的、走插件桥的插件（第 4 步起，ADR 068 / 069）：编进 Kotone、在 Kotone 进程里跑（进程内传输）。
//!
//! 一个内置插件在这里登记一行 [`Builtin`]（清单、怎么建它的服务、工具的副作用标记），其余都是通用的：
//!
//! - **宿主**：[`launches`] 交给 `super::builtin_plugins`，新宿主照清单的 `activation` 起停（一直开着的启动时起；玩家关了的不起），
//!   事件进事件目录、`[state]` 进状态表、`signal` 进“等游戏的插件”那一套——都是宿主的事。
//! - **插件表的那些路**（她的工具清单、自动化的 `tool()`、热键、工具服务给外部 Agent、插件页的卡片和开关）：每个内置插件是插件表
//!   里的一项 `plugins::PluginEntry`（[`entry_of`]，和第三方插件一样），`plugins.rs` 的 `builtins` 就是 [`entries`]（一期的内置表
//!   ADR 068 收尾删了；第 9d 期以前包成老插件契约的 `Plugin`）。调工具就是调新宿主里的那个工具（[`call`]）。
//! - **给谁**：老表只有“给模型”“给页面”两种，新清单的 `visible_to` 分四种。老表里给模型的那一种照旧当总闸，再按
//!   [`Audiences`] 分开：她的清单只收 `companion`，自动化的 `tool()` 和热键只收 `automation`，工具服务（外部 Agent）只收
//!   `external`，页面只收 `page`（`plugins.rs` 的 `offers_among`、`specs_among`、`audience_refusal`）。
//! - **默认开不开**：[`Builtin::enabled_by_default`]，插件页的开关和新宿主（`DesktopServices::plugin_enabled`）都照它。
//! - **询问规则**：新清单只有四档 `effect`，老的权限表认的是副作用标记（能力目录的 `EFFECT_OF`）。每个不是只读的工具在
//!   [`Builtin::side_effects`] 里写它的标记（和本体同类工具一样，例如开游戏 `launches-program`），测试锁住标记都认得、档位对得上。

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use crate::plugins::plugins::{PlayerMarks, PluginEntry, PluginKind, Reference};
use kotone_core::catalog::tool::{ToolResult, ToolSpec, Visibility};
use kotone_plugin::host::{CallError, Launch};
use kotone_plugin::manifest::Audience;
use kotone_plugin::sdk::PluginServer;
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
    /// 没有它，调了回 `{status: "disabled"}`（和搬上桥以前插件自己回的一样，[`call`]）。新清单的工具没有 `needs`
    /// （事件、页面才有），搬上来以前就有的照旧写在这里。
    pub needs: &'static [(&'static str, &'static [&'static str])],
    /// 学过做法的开源项目（名字，地址）：插件信息里的“参考”（ADR 049 D7）。0.2 清单没有这一节，搬上桥以前老清单的
    /// `[[references]]` 由插件 crate 给，外壳照列进合成的老清单（第 4 步 8d-2b 加的：英雄联盟的 LeagueAkari、aramhex）。
    pub references: &'static [(&'static str, &'static str)],
    /// 聊天页最上面的「准备好了吗」（ADR 051）里给这个插件一行：插件开着、这个数据开关（清单 `[[sources]]` 的 id）开着才算好，
    /// 不好时按钮当场打开（`plugins_list` 的 `bridge.ready`）。第 4 步 9e-1 起由插件 crate 给（插件 crate 导出的 `READY_SOURCE`，
    /// 这里只引用；以前外壳的聊天页认英雄联盟）。
    pub ready_source: Option<&'static str>,
    /// 她的工具清单里这个插件的工具归哪一组（`kotone_agent::catalog::GROUPS` 的 id；`tools.find` 按组找）：None 归“应用”。第 4 步
    /// 9e-1 以前 `kotone_agent::catalog::group_of` 按插件 id 把英雄联盟、网易云的归“游戏”，照旧由插件 crate 导出的 `TOOL_GROUP`
    /// 给，这里只引用。
    pub tool_group: Option<&'static str>,
}

/// 内置插件“带的自动化记成实例以后、给新实例绑默认键以前”要做的事（`startup::upgrade::instances`）：做升级搬迁这类只有那个插件懂的
/// 事。拿到的是启动时 / 测试里同一份东西（`KOTONE_HOME`、设置仓库、自动化库、权限表……，[`crate::startup::upgrade::HookContext`]），
/// 交回做完的样子（不要绑新装默认键的实例、记的几笔、存好的设置）；要 `AppHandle` 的事（通知界面、重新登记热键）由调它的那一层做。
pub type AfterInstances =
    fn(&crate::startup::upgrade::HookContext<'_>) -> crate::startup::upgrade::HookOutcome;

/// 登记了 [`AfterInstances`] 的内置插件（不写进 [`BUILTINS`]：那张表测试里到处用，放进去会把外壳的热键登记、对话框一路链进
/// 测试程序，Windows 上测试程序起不来）。
const AFTER_INSTANCES: &[AfterInstances] = &[
    // 语音输入：0.1 / rc 的说话键和另外四个键搬过来（ADR 072，第 4 步 2c）
    crate::plugins::voice_input::move_old_hotkeys,
    // 英雄联盟：绑在以前四条一键喊话命令上的键改绑到同名的自带自动化（ADR 072，第 4 步 8b-3；8d-2b 起英雄联盟走插件桥，照旧）
    crate::plugins::lol::move_shout_hotkeys,
];

/// 插件带的自动化记成实例以后（`startup::upgrade::instances`）：挨个调内置插件登记的 [`AfterInstances`]。
pub(crate) fn after_instances_in(
    context: &crate::startup::upgrade::HookContext<'_>,
) -> Vec<crate::startup::upgrade::HookOutcome> {
    AFTER_INSTANCES.iter().map(|hook| hook(context)).collect()
}

/// 以前 Kotone 自带的、写在旧游戏配置里的陪玩说明（ADR 072“写给她的游戏说明”：rc.17 把自带的游戏配置连同它写到了磁盘上，升级时
/// 和它一样的不算玩家写的，不搬进她的记忆）：这个游戏 id 的原文（几段时一段一行），没有是 None。原文由带这个游戏的内置插件的 crate
/// 从 git 历史里取（只有英雄联盟有过，`kotone_plugin_lol::upgrade::SHIPPED_COMPANION_NOTES`）。
pub(crate) fn shipped_companion_notes(game: &str) -> Option<String> {
    let texts: Vec<&str> = SHIPPED_COMPANION_NOTES
        .iter()
        .flat_map(|table| table.iter())
        .filter(|(id, _)| *id == game)
        .map(|(_, text)| *text)
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

/// 各内置插件 crate 导出的以前自带的陪玩说明（（游戏 id，原文））。
const SHIPPED_COMPANION_NOTES: &[&[(&str, &str)]] =
    &[kotone_plugin_lol::upgrade::SHIPPED_COMPANION_NOTES];

/// CS2 插件（[`BUILTINS`] 里的那一个）：数据开关“收 CS2 的数据”照宿主现读（插件桥没有“数据开关变了”的通知，第 4 步 7a
/// 审查：关着时插件关端口、清状态、工具回“数据开关关着”）。宿主还没建好时（测试）当开着。
fn cs2_server() -> PluginServer {
    kotone_plugin_cs2::server_switched(
        Arc::new(kotone_plugin_cs2::system::Windows),
        Arc::new(|| {
            super::host().map_or(true, |h| {
                h.source_enabled(kotone_plugin_cs2::ID, kotone_plugin_cs2::SOURCE)
            })
        }),
    )
}

/// 英雄联盟插件（[`BUILTINS`] 里的那一个，第 4 步 8d-2b）：数据开关（读客户端数据、用网上的统计、OP.GG、操作客户端、在客户端里
/// 发聊天）照宿主现读（照 CS2：插件桥没有“数据开关变了”的通知）。宿主还没建好时（测试）照清单里每个开关的默认值（“操作客户端”
/// 默认关）。
fn lol_server() -> PluginServer {
    let defaults = kotone_plugin_lol::plugin::default_switch();
    kotone_plugin_lol::server_switched(Arc::new(move |source: &str| match super::host() {
        Some(h) => h.source_enabled(kotone_plugin_lol::ID, source),
        None => defaults(source),
    }))
}

/// 带的自动化热键按下时 `chat()` 算“玩家自己的语音输入”的内置插件（ADR 070 第 2 期：前台是什么窗就往哪发、不受“允许自动化
/// 输入”管，`automation::grants::speaks_as_player`）：只有语音输入。别的进程内的内置插件（第 4 步 8d-2b 搬上桥的英雄联盟一键喊话）
/// 照“替你发”：绑前台的游戏窗口、要这个游戏允许自动化输入（和它在旧插件表里时一样，待玩家定）。
pub const PLAYERS_VOICE: &[&str] = &[kotone_plugin_voice_input::ID];

/// 0.2.0 以前能绑“调一个工具”热键、搬上插件桥以后清单不给自动化（`visible_to` 没有 `automation`）的工具：英雄联盟的一键喊话
/// `lol.shout`（第 4 步 8d-2b 审查）。照旧留在热键和程序用的目录里（`plugins::automation_offers_for`）——以前绑的热键照旧能按
/// （玩家自己按的，`Caller::hotkey()` 调得到，`plugins::audience_refusal`），权限照它那一行；程序里照旧调不了（它本来就过不了
/// `program_callable`：往游戏里打字，测试锁着），也不会有新的（ADR 063：热键只剩叫她、运行自动化两种）。升级时这种热键照
/// ADR 072“程序里调不了的工具……照旧留着能按，记一笔”（`hotkey_bind::program_kind` 判成 `Refused`）。别的自动化调它照旧拒。
pub const KEPT_FOR_OLD_HOTKEYS: &[&str] = &[kotone_plugin_lol::tools::TOOL_SHOUT];

/// 玩家在插件页关掉时先调清单 `[declares] cleanup`、再停的内置插件（第 4 步 7a 审查：CS2 搬上桥以前，老插件被关掉时删掉
/// Kotone 写进游戏 cfg 目录的文件，搬上来以后照旧；只有 CS2，原神、游戏语音关掉时照旧只停）。
const CLEANUP_WHEN_TURNED_OFF: &[&str] = &[kotone_plugin_cs2::ID];
/// 关掉时调 cleanup 最多等多久（等不到照样停）。
const CLEANUP_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// 现在的内置插件（按插件页的顺序）。
pub const BUILTINS: &[Builtin] = &[
    // 英雄联盟（ADR 035 / 043 / 068，第 4 步 8d-2b 从老插件表搬上来）：本机客户端和局内接口、战绩、统计，选人 / 加载 / 局内的
    // lol.* 事件和自带的 17 条自动化（以前的推送、一键喊话）。排在最前面：插件页、她的清单里照旧是第一个
    Builtin {
        manifest: kotone_plugin_lol::MANIFEST,
        server: lol_server,
        // 和以前的 lol.* 逐格一样（插件给的表）：操作客户端（lol.client、一键导入）默认先问；一键喊话和 game_chat.send 一样打字；
        // 下载本地识别模型以前没标（算只读），新清单写的是动本机（`downloads-model`，只给页面，玩家看到的不变）；新加的
        // lol.chat_send（谁都不给，选人阶段经客户端发的方法）、lol.control_set（只给页面，改操作客户端的偏好）照实标
        side_effects: kotone_plugin_lol::tools::SIDE_EFFECTS,
        data_egress: &[],
        // 以前给她、马上返回的那一套照旧（插件给的表：只给页面的、一键喊话的几行……不进主会话）
        background_only: kotone_plugin_lol::tools::BACKGROUND_ONLY,
        // 带玩家名、别人写的字的（以前老工具说明的 untrusted）
        untrusted: kotone_plugin_lol::tools::UNTRUSTED_TOOLS,
        // 以前的老清单 enabled_by_default = true
        enabled_by_default: true,
        // 以前的推送（开局战绩、这局总结、今天的状态、选英雄、三选一、局内提醒……）和四条一键喊话（第 4 步 8b）
        automations: kotone_plugin_lol::AUTOMATIONS,
        messages: kotone_plugin_lol::MESSAGES,
        skills: kotone_plugin_lol::SKILLS,
        // 以前的 MCP App 地址（`ui://kotone/lol/…`）→ 0.2 清单的页面、卡片；旧设置页落到首页
        old_pages: kotone_plugin_lol::OLD_PAGES,
        // 以前老工具说明的 needs（读客户端数据、用网上的统计、操作客户端）
        needs: kotone_plugin_lol::tools::TOOL_NEEDS,
        references: kotone_plugin_lol::REFERENCES,
        // 聊天页「准备好了吗」里一行：插件开着、读客户端开着（LoL happy path，ADR 051；第 4 步 9e-1 以前外壳的聊天页认英雄联盟）
        ready_source: kotone_plugin_lol::READY_SOURCE,
        // 她的工具清单里归“游戏”组（第 4 步 9e-1 以前 kotone-agent 按插件 id 认）
        tool_group: kotone_plugin_lol::TOOL_GROUP,
    },
    // CS2（ADR 036 D9 / 047 第 3 期 / 068，第 4 步 7a 从老插件表搬上来）：收 CS2 官方游戏状态接口的数据，事件、状态表和自带的
    // 四条自动化（下包倒数、赛点、半场、比赛结束：以前的五个推送）。排在最前面：插件页、她的清单里照旧在 LoL 后面、游戏库前面
    Builtin {
        manifest: kotone_plugin_cs2::MANIFEST,
        server: cs2_server,
        // 以前的 cs2.* 都没标副作用。只给页面的“写入游戏的配置文件”开关（cs2.cfg）往 CS2 的 cfg 目录写、删文件：新清单写的是
        // `effect = "local"`（不是只读），档位要有标记对得上，照实标 writes-files（和 5a 原神只给页面的“一键填好”一样：页面上
        // 玩家点的不进询问规则，她、自动化、外部 Agent 都调不了它，玩家看到的不变）。卸载时的 cleanup 删 cfg、放回备份（谁都
        // 不给，不进老表）
        side_effects: &[
            (kotone_plugin_cs2::TOOL_CFG, &["writes-files"]),
            (kotone_plugin_cs2::TOOL_CLEANUP, &["writes-files"]),
        ],
        data_egress: &[],
        // 以前 cs2.state / cs2.rounds 马上返回、进主会话；只给页面的 status / cfg 以前没标马上返回（不进主会话，照旧）
        background_only: &[kotone_plugin_cs2::TOOL_STATUS, kotone_plugin_cs2::TOOL_CFG],
        untrusted: &[],
        // 以前的老清单 enabled_by_default = true（ADR 036 D9：缺省就收）
        enabled_by_default: true,
        automations: kotone_plugin_cs2::AUTOMATIONS,
        messages: kotone_plugin_cs2::MESSAGES,
        skills: kotone_plugin_cs2::SKILLS,
        // 首页、“这一局”“下包倒数”第 4 步 7b 搬进插件（MCP App）：以前外壳里的三个地址 → 首页、两种卡片
        old_pages: kotone_plugin_cs2::OLD_PAGES,
        // 以前的 cs2.* 没有数据开关（老工具说明没写 needs）。7a 审查：新加的“收 CS2 的数据”照开关做到底——关着时这一局的
        // 两个工具她、自动化、外部 Agent 的清单里没有，调了回“数据开关关着”（插件自己也照开关回同样的意思）；只给页面的
        // status / cfg 不要它（页面上照旧看得到 cfg 的开关）
        needs: &[
            (kotone_plugin_cs2::TOOL_STATE, &[kotone_plugin_cs2::SOURCE]),
            (kotone_plugin_cs2::TOOL_ROUNDS, &[kotone_plugin_cs2::SOURCE]),
        ],
        references: &[],
        ready_source: None,
        tool_group: None,
    },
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
        references: &[],
        ready_source: None,
        tool_group: None,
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
            // 阶段 3B：游戏方案管理（只给页面）、切换频道、发送游戏聊天
            ("voice-input.profiles.save", &["writes-profiles"]),
            ("voice-input.profiles.delete", &["writes-profiles"]),
            ("voice-input.profiles.reset", &["writes-profiles"]),
            ("voice-input.channel.next", &["writes-profiles"]),
            ("voice-input.send", &["input"]),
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
            "voice-input.channel.next",
            "voice-input.channel.current",
            "voice-input.send",
        ],
        untrusted: &[],
        enabled_by_default: true,
        // “语音输入”和四条附带的（ADR 070 第 2 期）
        automations: kotone_plugin_voice_input::AUTOMATIONS,
        messages: kotone_plugin_voice_input::MESSAGES,
        skills: kotone_plugin_voice_input::SKILLS,
        old_pages: &[],
        needs: &[],
        references: &[],
        ready_source: None,
        tool_group: None,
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
        references: &[],
        ready_source: None,
        tool_group: None,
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
        references: &[],
        ready_source: None,
        // 她的工具清单里归“游戏”组（第 4 步 9e-1 以前 kotone-agent 按插件 id 认）
        tool_group: kotone_plugin_music::TOOL_GROUP,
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
        references: &[],
        ready_source: None,
        tool_group: None,
    },
    // 同传（ADR 021 / 038 / 071，第 4 步 6a 从老插件表搬上来）：听某几个程序的声音、玩家的麦克风（每句发“听到一句”的事件）；
    // 6b：技能、MCP App 首页、自带的两条自动化（首页的“开始”跑它们）；6c 删了旧的显示一句的工具、推送“这局的同传”和外壳替它做
    // 的那一层（旧对话里的旧卡片经 OLD_PAGES 落到她用 card 放的那一种样子）
    Builtin {
        manifest: kotone_plugin_interpreter::MANIFEST,
        server: kotone_plugin_interpreter::server,
        // 开始听：程序的声音和地基的 hearing.listen_app 一样（listens-to-game-audio）；玩家的麦克风另一个标记
        // （listens-to-microphone，默认先问）。6b 删了页面替玩家对她说一句的
        // interpreter.page.start / stop（submits-assistant-request）：首页的“开始”改跑自带的自动化。只给首页的“保存设置”照实标
        // writes-settings（和音乐页换音质一样：页面调用记为玩家、不问，标记只让分级照实）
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
                kotone_plugin_interpreter::TOOL_HOME_SAVE,
                &["writes-settings"],
            ),
        ],
        data_egress: &[],
        // 听的那几个都不马上返回（read 要等、start 要开录音和识别）、只给后台的事（ADR 029、071：她的后台的事自己去取）
        background_only: &[
            kotone_plugin_interpreter::TOOL_SPEAKER_START,
            kotone_plugin_interpreter::TOOL_SPEAKER_READ,
            kotone_plugin_interpreter::TOOL_MIC_START,
            kotone_plugin_interpreter::TOOL_MIC_READ,
            kotone_plugin_interpreter::TOOL_STOP,
            kotone_plugin_interpreter::TOOL_STATUS,
            // 只给首页的两个（和以前只给页面的 interpreter.page.* 一样不标马上返回）
            kotone_plugin_interpreter::TOOL_HOME,
            kotone_plugin_interpreter::TOOL_HOME_SAVE,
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
        references: &[],
        ready_source: None,
        tool_group: None,
    },
];

/// 内置插件清单里写了结果卡片的工具（`[[tools]] result_card`，第 4 步 7b 审查：插件标准的一格，以前是外壳里一张表）→ 卡片地址。
/// 老表的 `page` 照它写（界面找“哪个工具开的这张卡片”），结果照它带上卡片（[`with_result_card`]）。
pub fn result_card(tool: &str) -> Option<&'static str> {
    static CARDS: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    CARDS
        .get_or_init(|| {
            BUILTINS
                .iter()
                .flat_map(|b| parse(b).tools)
                .filter_map(|t| Some((t.name, t.result_card?)))
                .collect()
        })
        .get(tool)
        .map(String::as_str)
}

/// 结果带上这个工具的结果卡片（[`result_card`]）：这一次带了结构化结果（卡片的数据）才带——带不带由插件每次自己定，没在打时
/// CS2 只回字。没有结果卡片的工具原样。
fn with_result_card(tool: &str, mut out: ToolResult) -> ToolResult {
    if let Some(card) = result_card(tool) {
        if out.structured_content.is_some() {
            out.ui = Some(kotone_core::catalog::tool::UiRef {
                uri: card.to_string(),
                params: Value::Null,
            });
        }
    }
    out
}

/// 走插件桥的内置插件的一张卡片（清单 `[[cards]]`）：（插件名，插件的第一个整页 `[[pages]]`，没有时 None）；不是卡片时 None。
/// 卡片只在聊天里显示：`ui.open`、热键打开它时照这个说清楚（第 4 步 7b 审查），对外（工具服务）不带它（外部宿主读不到）。
pub fn card_of(uri: &str) -> Option<(String, Option<String>)> {
    BUILTINS.iter().find_map(|b| {
        let manifest = parse(b);
        manifest.cards.iter().find(|c| c.uri == uri)?;
        Some((manifest.name, manifest.pages.first().map(|p| p.uri.clone())))
    })
}

/// 工具服务（外部 Agent、MCP）里的一个工具不带内置插件的卡片（`_meta.ui.resourceUri`）：插件桥的页面、卡片不进工具服务的
/// `resources/list`，外部宿主读不到（`resources/read` 回“没有资源”），带了只会让它去读一个读不到的东西（第 4 步 7b 审查：
/// 结果卡片只在 Kotone 里显示）。
pub fn without_cards_for_outside(mut spec: Value) -> Value {
    let card = spec["_meta"]["ui"]["resourceUri"]
        .as_str()
        .is_some_and(|uri| card_of(uri).is_some());
    if card {
        if let Some(ui) = spec["_meta"]["ui"].as_object_mut() {
            ui.remove("resourceUri");
        }
    }
    spec
}

/// 给工具服务的结果不带内置插件的卡片（同 [`without_cards_for_outside`]；结构化结果照给）。
pub fn result_for_outside(mut out: ToolResult) -> ToolResult {
    if out.ui.as_ref().is_some_and(|ui| card_of(&ui.uri).is_some()) {
        out.ui = None;
    }
    out
}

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

/// 她的设置说明 `plugins.*` 里“现有插件”那一段（第 4 步 9e-2）：照每个内置插件的清单（名字、一句话、数据开关、设置的短名）和
/// 默认开不开（[`Builtin::enabled_by_default`]）。启动时交给地基（`kotone_core::config::foundation::set_plugins`，[`guide_her_settings`]），
/// `crates/` 不依赖插件。
pub fn her_settings_guide() -> Vec<kotone_core::config::foundation::PluginGuide> {
    use kotone_core::config::foundation::{PluginGuide, SourceGuide};
    BUILTINS
        .iter()
        .map(|builtin| {
            let manifest = parse(builtin);
            PluginGuide {
                id: manifest.id,
                name: manifest.name,
                enabled_by_default: builtin.enabled_by_default,
                description: manifest.description,
                sources: manifest
                    .sources
                    .into_iter()
                    .map(|s| SourceGuide {
                        id: s.id,
                        name: s.name,
                        description: s.description,
                        enabled_by_default: s.enabled_by_default,
                        risky: !s.risk.trim().is_empty(),
                    })
                    .collect(),
                settings: manifest
                    .settings
                    .map(|s| s.fields.into_iter().map(|f| f.id).collect())
                    .unwrap_or_default(),
            }
        })
        .collect()
}

/// 把 [`her_settings_guide`] 交给地基（启动时一次；测试里看她的设置说明以前也调）。
pub fn guide_her_settings() {
    kotone_core::config::foundation::set_plugins(&her_settings_guide());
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

    /// 热键和程序用的目录收不收 `tool`：给自动化的，加上 [`KEPT_FOR_OLD_HOTKEYS`]。
    pub fn in_program_catalog(&self, tool: &str) -> bool {
        self.sees(tool, Audience::Automation) || KEPT_FOR_OLD_HOTKEYS.contains(&tool)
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
        .zip(entries())
        .filter(|(_, adapter)| crate::plugins::plugins::enabled(settings, adapter))
        .flat_map(|(builtin, adapter)| {
            let id = adapter.id.clone();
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

/// 插件页要的、走插件桥的内置插件多出来的那些（`plugins_list` 的 `bridge`）：翻译、清单里的页面（MCP App）和卡片（第 4 步 7b：
/// 她调工具的结果用插件的卡片显示时，卡片头上一行写它的名字，[`result_card`]），和它是不是声明了游戏信号的那个（游戏库：侧栏「游戏库」显示它的页面，ADR 069 第 4 期）；页面搬进插件以前的旧地址（[`Builtin::old_pages`]，
/// 没有就不写）。
pub fn describe(builtin: &Builtin) -> Value {
    let manifest = parse(builtin);
    let library = manifest.events.iter().any(|e| e.signal.is_some());
    let mut out = json!({
        "i18n": i18n(builtin),
        // 页面要的数据开关（`needs`，第 4 步 8e）：关着时插件页说要打开哪个，不放一块打不开的页面
        "pages": manifest.pages.iter().map(|p| {
            let mut page = json!({"uri": p.uri, "title": p.title});
            if !p.needs.is_empty() {
                page["needs"] = json!(p.needs);
            }
            page
        }).collect::<Vec<_>>(),
        // 卡片在悬浮窗里（只有摘要）点开去哪一页（`page`）：第 4 步 8e 由清单声明（以前外壳认英雄联盟的“这局”）
        "cards": manifest.cards.iter().map(|c| {
            let mut card = json!({"uri": c.uri, "title": c.title});
            if let Some(page) = &c.page {
                card["page"] = json!(page);
            }
            card
        }).collect::<Vec<_>>(),
        // 页面自己带导航（`[ui] app_nav`）：插件页不画一排切换
        "appNav": manifest.ui.as_ref().is_some_and(|ui| ui.app_nav),
        // 声明的热键（`[[resources]] kind = "hotkey"`，第 4 步 8e）：插件页「设置」里每个一行“去绑键”
        "hotkeys": manifest.resources.iter().filter(|r| r.kind == kotone_plugin::ResourceKind::Hotkey).map(|r| json!({
            "id": r.id,
            "label": r.label.clone().unwrap_or_else(|| r.id.clone()),
            "description": r.description,
        })).collect::<Vec<_>>(),
        "library": library,
        // 工具的显示名（清单 `[[tools]] title`）：界面找不到中文名时用（聊天里工具那一行、后台的事、「设置 → 权限」）
        "tools": manifest.tools.iter().filter_map(|t| t.title.as_ref().map(|title| json!({"name": t.name, "title": title}))).collect::<Vec<_>>(),
        // 副作用标了 `input` 的工具（替玩家往游戏聊天里发，[`types_into_games`]）：聊天里那一行折叠时写发出去的字（第 4 步 9e-1，
        // 以前界面认英雄联盟的一键喊话）
        "typesIntoGames": builtin.side_effects.iter().filter(|(_, effects)| effects.contains(&"input")).map(|(name, _)| *name).collect::<Vec<_>>(),
    });
    if let Some(source) = builtin.ready_source {
        out["ready"] = json!({"source": source});
    }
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

/// 走插件桥的内置插件的设置（`ui://kotone/<插件 id>/settings`：App 里“去设置”的链接，也是搬上桥以前的设置页地址）：清单里有
/// `[settings]` 或数据开关的（插件页上有“设置”）回插件 id；别的 None。她 `ui.open` 它、热键打开它时打开插件页的设置（第 4 步
/// 8d-2b 审查：英雄联盟的旧设置页以前落到首页）。
pub fn settings_page_of(uri: &str) -> Option<String> {
    let id = uri
        .strip_prefix("ui://kotone/")?
        .strip_suffix("/settings")?;
    BUILTINS.iter().find_map(|b| {
        let manifest = parse(b);
        (manifest.id == id && (manifest.settings.is_some() || !manifest.sources.is_empty()))
            .then_some(manifest.id)
    })
}

/// 在悬浮窗里点开一张卡片时进哪个插件的哪一页（清单 `[[cards]] page`，第 4 步 8e）：（插件 id，页面地址）；卡片没写时 None（打开
/// Kotone、定位到聊天里的那张卡片）。旧地址（[`moved_page`]）先换成新的；落到整页的旧卡片（以前的开局战绩记着整页的地址）照
/// 点开去这一页的那张卡片算。
pub fn card_page_of(uri: &str) -> Option<(String, String)> {
    let uri = moved_page(uri).unwrap_or(uri);
    BUILTINS.iter().find_map(|b| {
        let manifest = parse(b);
        let page = match manifest.cards.iter().find(|c| c.uri == uri) {
            Some(card) => card.page.clone()?,
            None => manifest
                .cards
                .iter()
                .find_map(|c| c.page.as_deref().filter(|p| *p == uri))?
                .to_string(),
        };
        Some((manifest.id, page))
    })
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

/// 每个内置插件在插件表里的那一项（插件页、开关、她的工具清单、工具服务这些现有的路不另开一套）。
pub fn entries() -> &'static [Arc<PluginEntry>] {
    static ENTRIES: OnceLock<Vec<Arc<PluginEntry>>> = OnceLock::new();
    ENTRIES.get_or_init(|| BUILTINS.iter().map(|b| Arc::new(entry_of(b))).collect())
}

/// 一个走插件桥的内置插件在插件表里的那一项：照新清单（加上 [`Builtin`] 里补的）合成，工具调新宿主（ADR 068 收尾第 9d 期以前
/// 包成老插件契约的 `Plugin`，叫 `BridgePlugin`）。
pub(crate) fn entry_of(builtin: &Builtin) -> PluginEntry {
    let bridge = parse(builtin);
    // 关联的游戏：清单的 `games` 加上按游戏启动的（`[activation] on_game`，[`kotone_plugin::Manifest::all_games`]）。第 4 步 9e-1
    // 以前清单没有 `games`，由内置表补（`Builtin::games`，搬上桥以前老清单的 `games`）
    let games = bridge.all_games();
    // 谁都不给的工具（`visible_to = []`，例如宿主自己问的热词）不进插件表
    let tools = bridge
        .tools
        .iter()
        .filter(|tool| !tool.visible_to.is_empty())
        .map(|tool| tool_spec(builtin, tool))
        .collect();
    PluginEntry {
        id: bridge.id,
        name: bridge.name,
        description: bridge.description,
        enabled_by_default: builtin.enabled_by_default,
        games,
        // 给她的一句概览不在清单里（ADR 068 收尾删了 `[agent]`）：`plugins.rs` 的 `offers_among` 照名字和说明写；技能
        // （`skills/`）另走 `kotone_agent::plugin_skills`（[`skills`]）
        // 数据开关（风险说明在上面，插件页“风险和许可”弹窗照它）、许可：照新清单（ADR 065 / 043 D8）。开关、工具的 `needs`、
        // 事件的“为什么不会发生”都照它认
        sources: bridge.sources,
        notices: bridge.notices,
        // 参考（ADR 049 D7）：插件信息里列出来（0.2 清单没有这一节，[`Builtin::references`]）
        references: builtin
            .references
            .iter()
            .map(|(name, url)| Reference {
                name: name.to_string(),
                url: url.to_string(),
            })
            .collect(),
        // 页面都是插件自己的 MCP App（`describe` 的 `pages`），插件表里不列（外壳里的页面第 4 步 7b 删完了：最后是 CS2 的）
        kind: PluginKind::Builtin {
            tools,
            needs: builtin.needs,
        },
    }
}

/// 工具要的数据开关（[`Builtin::needs`]）有关着的：回 `{status: "disabled", text: "<插件>的“<开关>”关着"}`（搬上桥以前插件
/// 自己回的那一句）；都开着 None。
fn source_off(
    plugin: &PluginEntry,
    needs: &[(&str, &[&str])],
    tool: &str,
    on: impl Fn(&str) -> bool,
) -> Option<ToolResult> {
    let (_, needs) = needs.iter().find(|(name, _)| *name == tool)?;
    let off = needs.iter().find(|s| !on(s))?;
    let source = plugin.source(off).map_or(*off, |s| s.name.as_str());
    Some(ToolResult::content(json!({
        "status": "disabled",
        "text": format!("{}插件的“{source}”关着", plugin.name),
    })))
}

/// 新清单的一个工具 → 老的工具说明：给她、自动化、外部 Agent 任何一个的算“给模型”（老表的总闸；具体给谁照 [`Audiences`]
/// 再分），给页面的算“给页面”；副作用标记照 [`Builtin::side_effects`]；结果卡片照清单的 `result_card`（[`result_card`]）。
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
    if let Some(card) = &tool.result_card {
        spec = spec.page(card);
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
/// 是这一次调用的那一份（`plugins::PluginScope`，带着调用范围：玩家刚在页面上点了的那一次页面调用、她处理玩家亲口的话的那一轮），标不上的去掉同名
/// 的旧标记。同时进行的别的调用（页面隔一秒读一次状态）各认各的，拿不走、也借不到这一次的。
pub(crate) async fn call_on(
    host: &kotone_plugin::host::PluginHost,
    name: &str,
    tool: &str,
    arguments: Value,
    scope: &dyn PlayerMarks,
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
        Ok(outcome) => to_result(outcome).map(|out| with_result_card(tool, out)),
        Err(CallError::NotRunning { status, .. }) => Err(format!(
            "「{name}」{}（{status:?}）",
            kotone_plugin::host::NOT_RUNNING
        )),
        Err(e) => Err(e.to_string()),
    }
}

/// 外壳调一个内置插件的工具（`plugins::call` 照 [`PluginKind::Builtin`] 分发到这里）：要的数据开关关着（一段对话里她的工具清单
/// 不变，开关可能中途关了）就和搬上桥以前插件自己回的一样，不叫插件；否则经新宿主调（[`call_on`]）。
pub(crate) async fn call(
    plugin: &PluginEntry,
    needs: &[(&str, &[&str])],
    settings: &kotone_core::settings::Settings,
    tool: &str,
    arguments: &Value,
    scope: &dyn PlayerMarks,
) -> Result<ToolResult, String> {
    if let Some(off) = source_off(plugin, needs, tool, |s| {
        plugin.source_enabled_in(settings, s)
    }) {
        return Ok(off);
    }
    let host = super::host().ok_or("插件桥还没起来")?;
    call_on(host, &plugin.name, tool, arguments.clone(), scope).await
}

/// 玩家在插件页开、关了它（设置保存了，`plugins::settings_changed`）：关了就停（它报过开着的游戏当关了，等游戏的插件过一会儿停）；
/// 开了、一直开着的就起。宿主自己起一直开着的（玩家关了的不起）。
pub(crate) fn settings_changed(plugin: &PluginEntry, settings: &kotone_core::settings::Settings) {
    let id = plugin.id.clone();
    let on = plugin.enabled_in(settings);
    tauri::async_runtime::spawn(async move {
        // 宿主还没开始（启动时一直开着的由 `PluginHost::start` 起，先接上游戏事件再起）：不抢在它前面起，免得报信号的插件
        // 头一轮报的“游戏开了”没人接
        if super::GAMES.get().is_none() {
            return;
        }
        let Some(plugin_host) = super::host() else {
            return;
        };
        follow_switch(plugin_host, &id, on).await;
    });
}

/// 插件开关变了以后对一下插件在不在跑：关了、在跑就停（[`CLEANUP_WHEN_TURNED_OFF`] 里的先调清单的 `cleanup`，最多等
/// [`CLEANUP_WAIT`]）；开着、没在跑、一直开着的起来。
pub(crate) async fn follow_switch(
    plugin_host: &kotone_plugin::host::PluginHost,
    id: &str,
    on: bool,
) {
    let Some(status) = plugin_host.status(id) else {
        return;
    };
    use kotone_plugin::host::Status;
    let running = matches!(status.status, Status::Running | Status::Starting);
    if !on && running {
        let cleanup = CLEANUP_WHEN_TURNED_OFF
            .contains(&id)
            .then(|| plugin_host.manifest(id))
            .flatten()
            .and_then(|m| m.declares)
            .and_then(|d| d.cleanup);
        if let Some(tool) = cleanup {
            match tokio::time::timeout(CLEANUP_WAIT, plugin_host.call_tool(&tool, json!({}))).await
            {
                Ok(Ok(outcome)) if !outcome.is_error => {}
                Ok(Ok(outcome)) => {
                    log::warn!("插件 {id} 关掉时的 {tool} 没做成：{}", outcome.text)
                }
                Ok(Err(e)) => log::warn!("插件 {id} 关掉时的 {tool} 没调成：{e}"),
                Err(_) => log::warn!("插件 {id} 关掉时的 {tool} 超时了"),
            }
        }
        plugin_host.stop(id).await;
    } else if on && !running && status.status != Status::Error {
        let always = plugin_host
            .manifest(id)
            .and_then(|m| m.start())
            .is_some_and(|s| s == kotone_plugin::manifest::Start::Always);
        if always {
            let _ = plugin_host.ensure_started(id).await;
        }
    }
}

#[cfg(test)]
#[path = "interpreter_tests.rs"]
mod interpreter_tests;

#[cfg(test)]
#[path = "genshin_tests.rs"]
mod genshin_tests;

#[cfg(test)]
#[path = "cs2_tests.rs"]
mod cs2_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::catalog::Effect as Tier;
    use kotone_plugin::manifest::Effect;

    /// 第 4 步 9e-2（9e-1 审查）：`on.event` 的说明不再举哪个游戏的事件（游戏的东西不进本体），她写自动化时靠插件技能
    /// （`skills/<id>/SKILL.md`）的“事件”一节查事件名和字段。每个内置插件清单里的每个事件都要写在它的技能里（加了事件忘了写，
    /// 她就不知道能接）。9e-2 审查：事件那一行还要写出 schema 里每个字段的原名（`on.match` 用原名；她存的自动化按原名
    /// 对应的下划线参数填值）。
    #[test]
    fn every_event_is_in_the_plugin_skill() {
        for builtin in BUILTINS {
            let manifest = parse(builtin);
            if manifest.events.is_empty() {
                continue;
            }
            let sections: Vec<String> = builtin
                .skills
                .iter()
                .filter_map(|(_, text)| events_section(text))
                .collect();
            assert!(!sections.is_empty(), "{} 的技能要有“事件”一节", manifest.id);
            for event in &manifest.events {
                let head = format!("- `{}`", event.name);
                let line = sections
                    .iter()
                    .flat_map(|section| section.lines())
                    .find(|line| line.starts_with(&head))
                    .unwrap_or_else(|| {
                        panic!("{} 的技能“事件”一节里没有 {}", manifest.id, event.name)
                    });
                let fields = event
                    .schema
                    .get("properties")
                    .and_then(|p| p.as_object())
                    .map(|p| p.keys().cloned().collect::<Vec<_>>())
                    .unwrap_or_default();
                for field in fields {
                    assert!(
                        line.contains(&format!("`{field}`")),
                        "{} 的技能里 {} 那一行没写字段原名 {field}",
                        manifest.id,
                        event.name
                    );
                }
            }
        }
    }

    /// 技能里“事件”那一节：先去掉 `\r`（CRLF 签出的仓库），只取到下一个二级标题为止。
    fn events_section(text: &str) -> Option<String> {
        let text = text.replace('\r', "");
        let rest = text.split_once("\n## 事件\n")?.1;
        Some(rest.split("\n## ").next().unwrap_or(rest).to_string())
    }

    /// 切法本身：CRLF 也认，后面一节（例如英雄联盟的“页面”）里的东西不算进“事件”。
    #[test]
    fn the_events_section_stops_at_the_next_heading_and_reads_crlf() {
        let text =
            "# x\r\n\r\n## 事件\r\n\r\n- `a.one` 一：`f`\r\n\r\n## 页面\r\n\r\n- `a.two`\r\n";
        let section = events_section(text).unwrap();
        assert!(section.contains("- `a.one` 一：`f`"));
        assert!(!section.contains("a.two"));
        assert!(!section.contains('\r'));
        assert_eq!(events_section("# 没有事件\n## 页面\n"), None);
    }

    /// 插件经桥发到游戏聊天只在副作用标了 `input` 的工具调用里（ADR 070 第 2 期审查后 / 阶段 3B）：语音输入的重发与发送是；
    /// 处理一句、记下发没发出去、看识别记录、切频道都不是。
    #[test]
    fn only_tools_marked_input_may_type_into_games() {
        assert!(types_into_games("voice-input.resend"));
        assert!(types_into_games("voice-input.send"));
        for tool in [
            "voice-input.process",
            "voice-input.mark",
            "voice-input.records",
            "voice-input.channel.next",
            "voice-input.channel.current",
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
        let adapter = entries()
            .iter()
            .find(|p| p.id == "game-library")
            .expect("游戏库包成了老插件");
        let m: &crate::plugins::plugins::PluginEntry = adapter;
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
        // 主会话（ADR 029）只拿找、看、开、切、关和只给页面的那几个；导入导出、去更新、切频道只给后台的事（审查 8）。第 4 步 7a
        // CS2 排到了内置表最前面（插件页的顺序照旧），游戏库那一行按 id 找（以前写的是第一行）
        let library = find("game-library").unwrap();
        for t in &tools {
            assert_eq!(
                t.instant,
                !library.background_only.contains(&t.name.as_str()),
                "{}",
                t.name
            );
        }
        assert_eq!(library.background_only.len(), 4);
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
        let adapter = entries()
            .iter()
            .find(|p| p.id == "voice-input")
            .expect("语音输入包成了老插件");
        assert_eq!(adapter.name, "语音输入");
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
                "voice-input.blocklist",
                "voice-input.profiles.list",
                "voice-input.profiles.save",
                "voice-input.profiles.delete",
                "voice-input.profiles.reset",
                "voice-input.channel.next",
                "voice-input.channel.current",
                "voice-input.send",
            ]
        );
        let page_only = [
            "voice-input.audio",
            "voice-input.blocklist",
            "voice-input.profiles.list",
            "voice-input.profiles.save",
            "voice-input.profiles.delete",
            "voice-input.profiles.reset",
        ];
        let not_on_page = ["voice-input.process", "voice-input.mark"];
        for tool in &tools {
            let name = tool.name.as_str();
            // 重发、发送（第 2 期 / 阶段 3B）：替玩家打字，她、外部 Agent、页面能调，自动化的程序里不给（用 chat()）
            if matches!(name, "voice-input.resend" | "voice-input.send") {
                assert!(
                    tool.for_model() && tool.for_app() && !tool.instant,
                    "{name}"
                );
                assert!(!audiences().sees(name, Audience::Automation), "{name}");
                for audience in [Audience::Companion, Audience::External, Audience::Page] {
                    assert!(audiences().sees(name, audience), "{name}");
                }
                continue;
            }
            // 查询当前频道（阶段 3B）：给自动化、伙伴、页面，不给外部 Agent
            if name == "voice-input.channel.current" {
                assert!(
                    tool.for_model() && tool.for_app() && !tool.instant,
                    "{name}"
                );
                assert!(!audiences().sees(name, Audience::External), "{name}");
                for audience in [Audience::Companion, Audience::Automation, Audience::Page] {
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
        assert_eq!(effects("voice-input.send"), ["input"]);
        assert_eq!(effects("voice-input.channel.next"), ["writes-profiles"]);
        assert_eq!(effects("voice-input.profiles.save"), ["writes-profiles"]);
        assert_eq!(effects("voice-input.profiles.delete"), ["writes-profiles"]);
        assert_eq!(effects("voice-input.profiles.reset"), ["writes-profiles"]);
        for name in [
            "voice-input.filter",
            "voice-input.polish",
            "voice-input.translate",
            "voice-input.try",
            "voice-input.status",
            "voice-input.records",
            "voice-input.profiles.list",
            "voice-input.channel.current",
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
        // 第 2 期加了重发（voice-input.resend），阶段 3B 加了 channel.next（全三方）、channel.current（她+自动化）、send（她+外部）
        assert_eq!(count(&settings), (14, 12, 13), "默认开着");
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
            // 英雄联盟（第 4 步 8d-2b）老清单是开（`enabled_by_default = true`），迁过来也开；排在最前面（插件页照旧第一个）
            ("lol", true),
            // CS2（第 4 步 7a）老清单是开（ADR 036 D9：缺省就收），迁过来也开；排在最前面（插件页照旧在 LoL 后面、游戏库前面）
            ("cs2", true),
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
        for (builtin, adapter) in BUILTINS.iter().zip(entries()) {
            let id = &adapter.id;
            assert_eq!(
                adapter.enabled_by_default, builtin.enabled_by_default,
                "{id}"
            );
            assert_eq!(enabled_by_default(id), Some(builtin.enabled_by_default));
            // （迁过来的和老表里同名的那个比默认开关：8d-2b 起老表空了，英雄联盟的老清单照上面 expected 里写的；老表 ADR 068
            // 收尾删了，那一支跟着删）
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
        // 网易云音乐（第 4 步 4a）默认开：以前清单 [agent] 的那条规矩成了它的技能；同传（第 4 步 6b）默认开，同样；CS2（第 4 步
        // 7a）默认开，同样；英雄联盟（第 4 步 8d-2b）默认开，同样（以前清单 [agent] 的概览和规矩，8d-2a 写成了技能）
        let it = |id: &str| (id.to_string(), id.to_string());
        assert_eq!(
            names(&settings),
            [
                it("lol"),
                it("cs2"),
                it("game-library"),
                it("voice-input"),
                it("music"),
                it("interpreter")
            ]
        );
        // 英雄联盟关了就没有它的技能
        settings.plugins.entry("lol".into()).or_default().enabled = Some(false);
        assert_eq!(names(&settings)[0], it("cs2"));
        // CS2 关了就没有它的技能（下面照以前一个个关）
        settings.plugins.entry("cs2".into()).or_default().enabled = Some(false);
        assert_eq!(
            names(&settings),
            [
                it("game-library"),
                it("voice-input"),
                it("music"),
                it("interpreter")
            ]
        );
        settings
            .plugins
            .entry("game-library".into())
            .or_default()
            .enabled = Some(false);
        assert_eq!(
            names(&settings),
            [it("voice-input"), it("music"), it("interpreter")]
        );
        settings
            .plugins
            .entry("voice-input".into())
            .or_default()
            .enabled = Some(false);
        assert_eq!(names(&settings), [it("music"), it("interpreter")]);
        settings.plugins.entry("music".into()).or_default().enabled = Some(false);
        assert_eq!(names(&settings), [it("interpreter")]);
        settings
            .plugins
            .entry("interpreter".into())
            .or_default()
            .enabled = Some(false);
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
        // 语音输入的三页（识别记录、文字处理、游戏方案）；不是游戏库
        let voice = describe(find("voice-input").unwrap());
        assert_eq!(voice["i18n"]["messages"]["en"]["语音输入"], "Voice input");
        assert_eq!(
            voice["pages"],
            json!([
                {"uri": "ui://voice-input/records", "title": "识别记录"},
                {"uri": "ui://voice-input/processing", "title": "文字处理"},
                {"uri": "ui://voice-input/profiles", "title": "游戏方案"}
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
        // 英雄联盟（第 4 步 8d-2b）也搬上了插件桥（以前这里断言它还不在）：首页、旧地址（旧的设置页落到主页）
        let lol = describe(find("lol").unwrap());
        assert_eq!(lol["oldPages"]["ui://kotone/lol/home"], "ui://lol/home");
        // 旧的设置页不改地址（8d-2b 审查）：宿主认得它，打开插件页的设置
        assert_eq!(lol["oldPages"].get("ui://kotone/lol/settings"), None);
        assert_eq!(
            settings_page_of("ui://kotone/lol/settings").as_deref(),
            Some("lol")
        );
        assert_eq!(settings_page_of("ui://kotone/nope/settings"), None);
        assert_eq!(settings_page_of("ui://kotone/lol/home"), None);
        assert_eq!(
            lol["oldPages"]["ui://kotone/lol/champ-select"],
            "ui://lol/cards/champ-select"
        );
        assert_eq!(
            page_of("ui://lol/home"),
            Some(("lol".to_string(), "主页".to_string()))
        );
    }

    /// 第 4 步 8e：以前外壳自己认英雄联盟“这局”的地址，现在都由清单声明——页面自己带导航（`appNav`）、
    /// 页面要的数据开关（`needs`）和悬浮窗里点开卡片去哪一页（`page`；8e 审查删了 `floating`：悬浮窗里一律只有摘要，ADR 066，
    /// 清单里没有这一项了，这里也不给）。悬浮窗里点开局战绩（新地址、她查的这局、旧对话里记着整页旧地址的）进「这局」，别的卡片
    /// 定位到聊天里（None）；别的插件不受影响。
    #[test]
    fn floating_cards_and_app_nav_come_from_the_manifest() {
        let lol = describe(find("lol").unwrap());
        assert_eq!(lol["appNav"], true);
        let card = |uri: &str| {
            lol["cards"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["uri"] == uri)
                .cloned()
                .unwrap()
        };
        for uri in ["ui://lol/cards/opening", "ui://lol/cards/match"] {
            assert!(card(uri).get("floating").is_none(), "{uri}");
            assert_eq!(card(uri)["page"], "ui://lol/match", "{uri}");
        }
        for uri in ["ui://lol/cards/summary", "ui://lol/cards/augment-pick"] {
            assert!(card(uri).get("floating").is_none(), "{uri}");
            assert!(card(uri).get("page").is_none(), "{uri}");
        }
        let page = |uri: &str| {
            lol["pages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["uri"] == uri)
                .cloned()
                .unwrap()
        };
        assert_eq!(page("ui://lol/match")["needs"], json!(["client"]));
        assert_eq!(page("ui://lol/tier")["needs"], json!(["stats"]));
        assert!(page("ui://lol/home").get("needs").is_none());
        let to_match = Some(("lol".to_string(), "ui://lol/match".to_string()));
        for uri in [
            "ui://lol/cards/opening",
            "ui://lol/cards/match",
            "ui://lol/match",
            "ui://kotone/lol/match",
        ] {
            assert_eq!(card_page_of(uri), to_match, "{uri}");
        }
        for uri in [
            "ui://lol/cards/summary",
            "ui://kotone/lol/today",
            "ui://lol/home",
            "ui://cs2/cards/match",
            "ui://nope/x",
        ] {
            assert_eq!(card_page_of(uri), None, "{uri}");
        }
        for id in ["cs2", "game-library", "voice-input", "music"] {
            assert_eq!(describe(find(id).unwrap())["appNav"], false, "{id}");
        }
        // 声明的热键（插件「设置」里“去绑键”）：照清单 `[[resources]] kind = "hotkey"`，别的资源不算
        assert_eq!(
            lol["hotkeys"],
            json!([{
                "id": "shout",
                "label": "一键喊话",
                "description": "自带的四条一键喊话（喊对面闪现、对面战绩、我方战绩、开黑情况）用热键触发：按一下，把几行发到队伍聊天",
            }])
        );
        assert_eq!(
            describe(find("voice-input").unwrap())["hotkeys"][0]["id"],
            "talk"
        );
        assert_eq!(describe(find("cs2").unwrap())["hotkeys"], json!([]));
    }

    /// 第 4 步 9e-1：聊天页「准备好了吗」里给哪个插件一行、看哪个数据开关（`bridge.ready`），和聊天里哪些工具的那一行写发出去的字
    /// （`bridge.typesIntoGames`）都由插件桥给，界面不认插件 id；她的工具分组由内置插件表给，kotone-agent 不认插件 id。以前只认
    /// 英雄联盟（读客户端）、它的一键喊话、英雄联盟和网易云归“游戏”：照旧是它们。
    #[test]
    fn the_ready_row_the_tools_that_type_and_the_tool_group_come_from_the_plugin_table() {
        for builtin in BUILTINS {
            let manifest = parse(builtin);
            let described = describe(builtin);
            match builtin.ready_source {
                Some(source) => {
                    assert!(
                        manifest.sources.iter().any(|s| s.id == source),
                        "{}",
                        manifest.id
                    );
                    assert_eq!(described["ready"], json!({"source": source}));
                }
                None => assert!(described.get("ready").is_none(), "{}", manifest.id),
            }
            let typing: Vec<&str> = described["typesIntoGames"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.as_str().unwrap())
                .collect();
            for tool in manifest.tools.iter().map(|t| t.name.as_str()) {
                assert_eq!(typing.contains(&tool), types_into_games(tool), "{tool}");
            }
        }
        let ready: Vec<String> = BUILTINS
            .iter()
            .filter(|b| b.ready_source.is_some())
            .map(|b| parse(b).id)
            .collect();
        assert_eq!(ready, [kotone_plugin_lol::ID]);
        // 她的工具清单里归“游戏”组的插件（第 4 步 9e-1 以前 kotone-agent 按插件 id 认）：照旧是英雄联盟和网易云，别的归“应用”
        let game: Vec<String> = BUILTINS
            .iter()
            .filter(|b| b.tool_group.is_some())
            .map(|b| {
                assert_eq!(b.tool_group, Some("game"));
                parse(b).id
            })
            .collect();
        assert_eq!(game, [kotone_plugin_lol::ID, kotone_plugin_music::ID]);
        assert_eq!(
            describe(find(kotone_plugin_lol::ID).unwrap())["typesIntoGames"],
            json!([kotone_plugin_lol::tools::TOOL_SHOUT])
        );
        assert_eq!(
            describe(find("voice-input").unwrap())["typesIntoGames"],
            json!(["voice-input.resend", "voice-input.send"])
        );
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
