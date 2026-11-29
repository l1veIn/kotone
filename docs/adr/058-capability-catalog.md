# ADR 058：一份能力目录，四个出口

落在：**地基**。每个能力只定义一次（名字、参数、影响分级、权限检查），从四个出口露出去：给伙伴的工具、给自动化的 Lua 函数、给插件进程的插件桥、给外部 Agent 的工具服务 / MCP / 命令行（原则 5，待办 2 的前半）。

状态：已采纳（2026-11-29）· 第 2 步第 3 期 · 依赖：ADR 055、057

## 玩家能看到什么变化

几乎没有。两处小变化：

- 自己写过自动化的玩家：程序里的 `toast(...)` 改叫 `danmaku(...)`，`push(...)` 改叫 `line(...)`（ADR 061 定的名字）。升级时 Kotone 自动替你改好，「自动化」页里那条会标一句“已按新名字改写”。
- 「自动化」页“程序能调的工具”列表和她能用的工具、外部 Agent 能用的工具从同一份清单生成，三边说法一致。

## 现状（照代码核实，2026-11-29）

- **四个出口各有各的清单。**
  - 伙伴：`kotone-agent/src/catalog.rs` 的 `Catalog::build`（`:897-931`）拼七类来源：内置动作 6、工作区 / 后台的事 / 耳朵 13、`game_chat.send` 1、工具服务的 82、命令和文件 5、浏览器 7、插件和已保存的自动化。主会话固定拿 31 个（`main_offers`），后台的事排除 9 个（`SUBAGENT_EXCLUDED`）。
  - 自动化：`kotone-script/src/lib.rs:730-1134` 定义 29 个 Lua 全局函数，宿主接口 `ScriptHost`（`:104-149`），外加 `tool()`。
  - 外部 Agent：工具服务 `BASE_TOOLS` 24 + `HOST_TOOLS` 66 = 90 个（`kotone-tools/src/catalog.rs:15-66`、`catalog_host.rs:77-143`）；对外的 MCP 服务端在 `kotone-cli/src/mcp.rs`（不在 `kotone-mcp`，它只是客户端），固定 6 个工具加改名后的动态工具，不输出 `sideEffects` 和 annotations（`:191-219`）；命令行 17 个子命令。
  - 插件：`trait Host` 约 40 个方法（`kotone-plugin-api/src/lib.rs:804`）。
- **同一件事定义了好几次**：说一句有 `speak` / `say()` / `agent.reply` / `Host::speak` 四个名字，落到三个不同的桌面函数；截屏至少三条路径（`game_session.rs:106`、`companion.rs:233`、工具服务的 GDI 截屏）；游戏状态有 `game.state` / `game_focused()` / `Host::playing_game`。
- **影响分级没有标准。** 只有自由写的 `sideEffects` 字符串：`game.act` 标 `sends-game-input` 默认要问，`game_chat.send` 标 `input` 默认允许，Lua 按键什么都不标，`Host::speak` 什么都不标。
- **“谁在调用”有四套写法**：`Speaker`（`send_to_game.rs:63`）、`plugins::Caller`（`plugins.rs:715`）、`InputUser`（`input_lock.rs:27`）、执行记录里的 `sessionId`。
- 管 Kotone 自己的工具（`settings.*`、`models.*`、`app.*`、`elevation.*`……）的实现集中在外壳 `tool_config.rs`（1204 行），不在它们所属的块里。

## 设计

### 目录里的一条

`kotone-core::catalog`：

```rust
pub struct Capability {
    pub name: &'static str,        // 唯一的名字，四个出口都用它
    pub description: Text,         // 给模型和给玩家的说明（国际化，ADR 065）
    pub input: Schema,             // JSON Schema
    pub output: Option<Schema>,
    pub effect: Effect,            // Read | Local | Game | External（只读 / 动本机 / 动游戏 / 对外）
    pub exits: Exits,              // 给哪几个出口：Companion | Automation | Plugin | External
    pub companion_only: bool,      // 伙伴自己的东西（记忆、技能、灵魂），只给她
    pub visible_to_model: bool,    // false = 只给界面调（MCP Apps 的 visibility: ["app"]）
    pub timeout: Timeout,          // 默认 10 秒，最长 60 秒，超时转后台的事（锚点“时限和频率”）
    pub owner: Block,              // 哪一块实现它
}
```

- **影响分级四档**，就是锚点权限那一行的“只读 / 动本机 / 动游戏 / 对外”：
  - 只读：看状态、读文件、截屏、OCR、读麦克风（但见 ADR 056 对“听一句”的限制）。
  - 动本机：改设置、存自动化、下载、开关程序。
  - 动游戏：往游戏里按键、打字、点鼠标，操作游戏客户端。
  - 对外：发到游戏聊天、说到游戏语音里、联网发东西、花钱。
- 插件的工具也登记进目录（ADR 065）。照锚点“其余标准细节照查漏清单（`gaps-standard`）的建议”里工具的影响分级那一条（清单原文已删，在 git 历史里）：第三方插件自己声明的分级只用来显示；判断要不要问时，第三方的声明一律按“宁可多问”算，只有内置插件的声明才算数。
- **事件目录**（ADR 057 建的）和能力目录放在一起，合起来是“一份目录”。
- **调用方**用 ADR 057 定义的 `Caller`。权限表（ADR 059）、输入锁（ADR 060）、输出的来源标记（ADR 061）、用量的来源（ADR 067）都用它。

### “现在的状态”

原则 4 说伙伴不订阅总线，要么被 `ask()` 叫起来，要么用“现在的状态”工具自己去查。地基提供这一个能力 `kotone.state`（只读，四个出口都有）：现在在玩什么（地基记着总线上最近的游戏库事件）、听在不在、谁在听、谁在干活（ADR 064）、每个插件的状态和它的数据源可不可用（ADR 065）。游戏的细节（阶段、最近的事）由游戏库自己的 `game-library.state` 给，`kotone.state` 不去调别的插件。

### 四个出口都是从目录生成的

| 出口 | 怎么生成 |
|---|---|
| 伙伴的工具 | `kotone-agent` 的 `Catalog::build` 改成“从目录里取 `exits` 含 Companion 的”，再加伙伴自己的筛选（主会话只拿快的，后台的事拿全部）。`main_offers` 这类规则留在伙伴里，它决定的是“她这一轮拿哪些”，不是“有哪些” |
| 自动化的 Lua | 每个 `exits` 含 Automation 的能力，Lua 里都能用 `tool("名字", {…})` 调；常用的几个另外有全局函数（`say`、`danmaku`、`card`、`line`、`chat`、`ask`、`ask_player`、`listen`、`key`、`click`……），全局函数只是 `tool()` 的简写，名字、参数、权限检查和目录里那一条完全一样 |
| 插件桥 | ADR 065。插件进程只能调目录里 `exits` 含 Plugin 的，并且只在入口回调期间能调“动游戏”那一档 |
| 外部 Agent | `kotone-tools` 的 `BASE_TOOLS` / `HOST_TOOLS` 改成从目录生成；MCP 服务端（`kotone-cli/src/mcp.rs`）列工具时带上 annotations（`readOnlyHint` 等，从 `effect` 推出来）；命令行 `kotone-cli tools list` 同一份 |

### 实现交还给所属的块

`tool_config.rs` 里的实现按 `owner` 拆回去：设置、模型、提权、开机启动、诊断、用量归 `foundation/`；游戏相关的归 `plugins/game_library/`（ADR 069 搬走）；伙伴的归 `companion/`。外壳只负责在启动时把每块的处理函数注册进目录。

### 名字

- 一个能力一个名字，`<命名空间>.<动作>` 或单个词。地基直接碰玩家的几个输出用单个词（`say`、`danmaku`、`card`、`ask`、`ask_player`），要由插件给方法的入口用 `<入口>.<动作>`（`game_chat.send`、`game_voice.say`），都在 ADR 061 定；插件的一律 `<插件 id>.` 开头（ADR 065）。
- 现在重复的几组合并成一个：说一句 → `say`（`speak`、`agent.reply`、`Host::speak` 都并进来）；截屏 → `screen.capture`（三条路径合成一条，`game.look` 是它加编号元素的那一层）；游戏状态 → `game.state`（ADR 069 以后叫 `game-library.state`），`Host::playing_game` 和 Lua 的 `game_focused()` 改读 `kotone.state`。
- 改名的地方在 0.2.0 一次改完，不留旧名（0.2.0 是一次性断点）。玩家自己写的自动化里用到旧函数名的，ADR 072 在升级时按对照表改写源码。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-core/src/games/catalog.rs` | `kotone-core/src/catalog/events.rs` |
| （新） | `kotone-core/src/catalog/{mod,capability,state}.rs`（`events.rs`、`caller.rs` 是 ADR 057 建的） |
| `foundation/tool_call.rs`（热键和 `tool()` 共用的按来源调工具） | `foundation/catalog.rs` |
| `exits/tool_config.rs` | 拆回 `foundation/`、`companion/`、`plugins/game_library/`；`exits/` 只剩 `tool_service.rs` |
| `kotone-tools/src/catalog.rs`、`catalog_host.rs` | 只剩“从目录生成工具服务的列表”，手写的定义删掉 |
| `kotone-agent/src/body.rs`、`catalog.rs` 里的静态表 | 只剩伙伴的筛选规则 |

## 分几期

1. 建能力目录、`Effect`、`kotone.state`；把现有每个工具登记进去（只是包一层，不改行为），四个出口从目录读。测试：四个出口列出的工具和改之前一致（快照比对）。
2. 合并重复的能力（说一句、截屏、游戏状态），改名一次改完。
3. `tool_config.rs` 拆回各块；MCP 服务端带 annotations；`docs/tool-service.md` 和 `integrations/skills/kotone/SKILL.md` 里的工具表改成从目录生成。

## 怎么验收

- 每个出口的工具列表都是从目录生成的：删掉目录里一条，四个出口同时少了它（测试）。
- 同一个能力在四个出口的名字、参数 Schema 和权限判断结果一致（表驱动测试：能力 × 调用方 → 决定）。
- 全仓库没有第二处手写工具清单：`grep` 不到 `HOST_BUILTINS`、`BASE_TOOLS` 之类的静态表。
- 外部 Agent 用 MCP 列工具时能看到 `readOnlyHint`。

## 风险

- **改名牵连多**：`speak` 改 `say` 会碰到伙伴的系统提示、技能、测试。在第 2 期一次改完，改之前先列全引用点。
- **伙伴的前缀缓存**：工具清单变了，一段对话里的缓存会失效一次。只在升级后第一段对话发生，可以接受。
