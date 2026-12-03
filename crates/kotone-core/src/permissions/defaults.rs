//! 伙伴那一行没有规则时的默认（ADR 014 §5，参照 Claude Code / Codex / dsh；ADR 059 照搬进权限表，一条没改）：
//!
//! - 默认需要询问：改设置与配置、删除、退出 / 重启、管理员提权、开机自启、下载模型、
//!   **AI 新写的程序第一次运行**（`automation.run` 带 `source`）；读状态、截图、识别、播报、
//!   提醒、打字、运行已保存的自动化、停止，直接执行；不认识的副作用标记一律询问。
//! - 一共 63 条：默认允许的 32 种副作用（059 的快照里是 30 种；ADR 073 第 2 期加了第 31 种 `writes-config`：她经配置目录改
//!   非敏感配置；第 4 步 6a 加了第 32 种 `listens-to-microphone`：ADR 056“读麦克风算只读”，和听程序的声音一样直接做；这两种
//!   都不在快照里）、默认要问的 28 种、加上 `.delete` / `.clear` 结尾、AI 新写的程序、不认识的标记三条
//!   （快照 `apps/desktop/src-tauri/src/foundation/snapshots/059-permissions-before.json` 逐条锁住）。

use super::{Decision, Request};

/// 只读模式下仍可用的副作用（读屏幕、临时产物、播报）：只有一份，在地基的能力目录里（ADR 058）。
const READ_ONLY_EFFECTS: &[&str] = crate::catalog::capability::READ_ONLY_LABELS;

/// 默认直接执行的副作用。
const ALLOWED_EFFECTS: &[&str] = &[
    "creates-artifact",
    "registers-window-references",
    "releases-artifact",
    "creates-ocr-result",
    "mutates-chat-tracking",
    "captures-screen",
    "speaks-or-shows-text",
    "may-speak",
    "input",
    "records-run",
    "creates-reminder",
    "stops-automation",
    "cancels-download",
    "writes-automations",
    "focuses-window",
    // ADR 021 / 022：记忆过注入扫描；监听有“正在听”的提示。
    // ADR 029 第二期：交给后台只在玩家开口的那一轮能做（桌面端检查），后台要确认的事经主会话问玩家。
    "writes-memory",
    "spawns-session",
    "sends-session",
    "stops-session",
    "delegates-task",
    "stops-task",
    "listens-to-game-audio",
    // 第 4 步 6a（同传插件的 interpreter.mic.start）：ADR 056“读麦克风算‘只读’。不另加限制，但‘谁在听’一定显示在悬浮窗上”，
    // 和听程序的声音同一个标准，默认直接做（悬浮窗写着哪个插件在听你的麦克风）
    "listens-to-microphone",
    // 请玩家粘贴 Key：输入框本身就是玩家的同意，Key 不经过模型。
    "requests-credentials",
    // ADR 026：联网搜索、读网页。只读、每次 0.005 元；网页由 DeepSeek 的服务器去抓，碰不到本机。
    "web-request",
    // ADR 030：后台执行命令、写文件。默认“允许”，真正什么时候先问玩家由 kotone-exec 的 `check`
    // 决定（读过外面的东西、删除类命令、第一次改游戏目录……）；玩家设成询问 / 禁止照常生效。
    "runs-command",
    "writes-file",
    // ADR 031：后台在 Kotone 的浏览器里操作网页。默认“允许”：第一次打开某个网站由桌面端经主会话问玩家（权限表里
    // `site:<域名>` 的规则），登录、验证码、付款交给玩家（browser.handover），密码框不让输入。播放 / 暂停 Kotone 浏览器里的歌。
    "browses-web",
    "plays-media",
    // ADR 038：在 Kotone 窗口里打开一个页面（不把窗口拉到前面）。
    "shows-ui",
    // ADR 046：她运行的已保存自动化里，玩家在「自动化」页允许过的工具（见 CONFIRMED_TOOL_EFFECT）。
    CONFIRMED_TOOL_EFFECT,
    // ADR 073“玩家定的”第一条（2026-11-30）：她经配置目录改非敏感配置（config.set / config.revert）默认直接改，每次都在当前会话
    // 留一张带「撤销」的回执；凭据、权限表、提权开关经它一律改不了（`config::ops::refusal`）。玩家设成先问 / 禁止照常生效。
    crate::catalog::host::WRITES_CONFIG,
];

/// 她运行已保存的自动化（`saved.<id>`）时，程序里玩家在「自动化」页允许过的工具，默认要问的那些副作用换成这一个
/// （`kotone_agent::catalog::saved_entry`，ADR 046 D3）：默认允许——确认过的不在聊天里再问一次；但不算只读——只读模式照样拒。
/// 玩家把这个自动化设成“先问我”、禁止照常生效。
pub const CONFIRMED_TOOL_EFFECT: &str = "runs-confirmed-tools";

/// 这个副作用默认要问（要问的、不认识的）：确认过的工具只换掉这些（[`CONFIRMED_TOOL_EFFECT`]）。
pub fn asks_by_default(effect: &str) -> bool {
    !ALLOWED_EFFECTS.contains(&effect)
}

/// 默认询问的副作用及原因。
const ASK_EFFECTS: &[(&str, &str)] = &[
    ("writes-settings", "会修改设置"),
    ("writes-credentials", "会保存 Key"),
    ("deletes-credentials", "会删除 Key"),
    ("writes-profiles", "会修改游戏配置"),
    ("deletes-files", "会删除文件"),
    ("deletes-history", "会删除历史记录"),
    ("writes-files", "会写入文件"),
    ("moves-files", "会移动文件"),
    ("downloads-model", "会下载模型（可能很大）"),
    ("writes-registry", "会修改开机自启"),
    ("quits-application", "会退出 Kotone"),
    ("restarts-application", "会重启 Kotone"),
    ("shows-uac-prompt", "会请求管理员权限"),
    ("loads-local-model", "会加载本地识别"),
    ("unloads-local-model", "会卸下本地识别"),
    ("may-register-hotkeys", "可能改动热键"),
    ("llm-request", "会调用付费的 AI 接口"),
    ("launches-program", "会打开游戏"),
    ("closes-program", "会关闭游戏"),
    ("sends-game-input", "会在游戏里操作鼠标键盘"),
    (
        "installs-driver",
        "会安装虚拟声卡 VB-CABLE（Windows 会请求管理员权限）",
    ),
    ("writes-system-audio", "会修改 Windows 的默认麦克风"),
    ("speaks-to-teammates", "会用麦克风对游戏里的队友说话"),
    ("writes-skills", "会修改技能"),
    ("writes-soul", "会修改琴音的人格（SOUL.md）"),
    // ADR 038 第 3.5 步：照 LeagueAkari 操作英雄联盟客户端（有封号风险，LeagueAkari #523）
    (
        "controls-game-client",
        "会操作英雄联盟客户端（接受对局、选 / 禁英雄）",
    ),
    // MCP 方案第七节第 3 条（照 Codex 的 writes）：第三方插件（别人的 MCP 服务器）的工具，由
    // 第三方插件那一层（外壳 `plugins::host::third_party`）标。没标只读的第一次问（玩家可以对这个工具“总是允许”，就是伙伴那一行里一条“允许”）；
    // 标了只读的，信任这个服务器之前也问一次（注解是服务器自己说的，不当安全边界）。
    ("third-party-action", "第三方插件的操作"),
    (
        "third-party-read",
        "第三方插件的工具（它说只读，但你还没信任这个插件）",
    ),
];

pub(super) fn read_only(request: &Request) -> bool {
    request
        .side_effects
        .iter()
        .all(|e| READ_ONLY_EFFECTS.contains(e))
}

/// 由副作用与名字推出的默认规则。
pub fn default_decision(request: &Request) -> Decision {
    if request.new_program.is_some() {
        return Decision::Ask {
            reason: "AI 新写的程序第一次运行".into(),
        };
    }
    let name = request.name;
    // 输出的第一档不算删数据：`overlay.clear` 只收起自己画在屏幕上的临时标注（ADR 074 第 2 期）
    if (name.ends_with(".delete") || name.ends_with(".clear"))
        && !super::FIRST_TIER_OUTPUTS.contains(&name)
    {
        return Decision::Ask {
            reason: "会删除数据".into(),
        };
    }
    for effect in &request.side_effects {
        if let Some((_, reason)) = ASK_EFFECTS.iter().find(|(e, _)| e == effect) {
            return Decision::Ask {
                reason: (*reason).into(),
            };
        }
        if !ALLOWED_EFFECTS.contains(effect) {
            return Decision::Ask {
                reason: format!("有未归类的副作用（{effect}）"),
            };
        }
    }
    Decision::Allow
}
