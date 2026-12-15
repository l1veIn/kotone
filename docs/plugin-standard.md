# Kotone 插件标准 0.2

> 给第三方插件作者看。跟语言无关：任何能写 MCP 服务器的语言都能照着写。
> 设计来源：[ADR 065](adr/065-plugin-standard-and-bridge.md)（标准和插件桥）、[066](adr/066-plugin-ui.md)（界面）、
> [067](adr/067-plugin-automations-and-two-tiers.md)（自带的自动化）、[075](adr/075-world-state-and-edge-triggers.md)（状态表）。
> 官方 Rust 实现在 `crates/kotone-plugin`。清单的 JSON Schema 在
> [`crates/kotone-plugin/schema/plugin-manifest-0.2.schema.json`](../crates/kotone-plugin/schema/plugin-manifest-0.2.schema.json)。

> **第三方插件开发快速入口**：想快速上手、使用 Python / TypeScript / Rust 起步模板，或直接交给 Claude Code / Codex / Cursor / Antigravity 帮你开发并完成验收，请先前往 [**`l1veIn/kotone-plugin-starter`**](https://github.com/l1veIn/kotone-plugin-starter)，或一键安装 Agent Skill：`npx skills add l1veIn/kotone-plugin-starter`。开源插件完成后可前往 [`l1veIn/kotone-plugins-registry`](https://github.com/l1veIn/kotone-plugins-registry/blob/main/CONTRIBUTING.md) 提 PR 投稿上架市场。

0.x 的标准允许不兼容。改标准时这一页、迁移说明和 `kotone-cli plugin validate` 一起改。
0.1 → 0.2 的迁移说明是 [`docs/plugin-standard-0.1-to-0.2.md`](plugin-standard-0.1-to-0.2.md)。

**实现进度**：标为“第 N 期”的部分，Kotone 还没做完，格式可能在那一期微调。0.2.0 里清单、命名和 `plugin validate` 已经能用（ADR 065 第 1 期）；桥的线上格式（第 5.2 节）、Rust SDK、宿主的生命周期和时限也有了（ADR 065 第 2 期），入口回调（第 6 节）是第 3 期；第 4 期跑通了两个例子（见 [15](#15-最小例子)）、加了插件测试用的假宿主；第 5 期起玩家 `mcp.json` 里的第三方插件全部由新宿主起（三种第三方见 [14](#14-01-的插件和没有清单的-mcp)），宿主替插件跑观察项（3.14），`plugin validate --run` 真起服务器检查，能从文件夹或 zip 装插件（第 2 节“包的格式”）。界面（3.9）的宿主那一边是 ADR 066 第 1 期：页面拿到的宿主信息、换主题通知、关前 teardown、页面调工具的规矩、CSP、卡片在聊天里和悬浮窗里怎么显示都有了；设置表单是 066 第 2 期；侧栏固定位置和 `messages/` 的文字是 066 第 3–4 期。自带的自动化（第 9 节）：说明的格式、实例、升级、复制成普通自动化是 ADR 067 第 2 期；两档、要确认的工具、叫伙伴每天的上限、第三方插件玩家点了“好”才跑是第 3 期。

---

## 1. 插件是什么

- 一个插件 = 一个 MCP 服务器 + 一份清单 `plugin.toml`。
- 插件能给 Kotone：工具、事件、状态、界面、技能、自带的自动化、入口方法。
- 插件**不能直接**让伙伴（她）开口、弹卡片、按键。要碰到玩家，只有两个口子：
  1. 插件自带的自动化（玩家能开关、能调参数，源码谁都能读）；
  2. 入口回调（玩家或伙伴要“发到游戏聊天”时，Kotone 回调你登记的方法）。
- 内置插件和外部插件共用 MCP 和插件桥。宿主按插件来源和调用场景决定哪些服务可用。
- 先看例子：[15. 最小例子](#15-最小例子)（用 Rust SDK 的 `hello`，不用 SDK 的 Steam 插件）。
- 没有清单的普通 MCP 服务器也能接，但只给工具：没有事件、状态、界面、自动化。

## 2. 文件夹和包

```
<id>/
  plugin.toml                 清单（必须）
  skills/<名字>/SKILL.md       技能（可选）
  automations/<名字>.luau      自带的自动化（可选）
  messages/<BCP47>.json        给玩家看的字（可选，例如 zh-CN.json、en.json）
  app/                        MCP App 页面的源码（可选，怎么组织你自己定）
  README.md
```

### 包的格式

- 一个 zip。根目录直接放 `plugin.toml`（不要再套一层文件夹）。
- 文件名建议 `<id>-<version>.zip`。
- 同时发一个 `<文件名>.sha256`：一行，`<64 位小写十六进制>  <文件名>`（和 `sha256sum` 的输出一样）。
- 本地安装可用桌面端或 `kotone-cli plugin install <文件夹 | zip> [--sha256 <值>] [--command <包里的程序>]`（见 [CLI 说明](cli.md)）。安装 ZIP 时必须提供 SHA-256 值或在旁边放配套的 `.sha256` 文件。校验值不符或 `plugin validate` 报 ✗ 时不安装。宿主将文件放在 `<KOTONE_HOME>/plugins/<id>/package/`，把启动配置写入 `mcp.json`。包内的 `plugin.toml` 优先于服务器给出的 `kotone://manifest`。
- 从 Kotone 0.2.4 起，[从内置迁出的官方插件](#从内置迁出的官方插件)必须携带 **Ed25519 签名**。普通第三方插件沿用原有安装规则。
- **吊销清单**（格式提案，尚未实现）示例

  ```json
  {
    "version": 1,
    "updated": "2026-12-01T00:00:00Z",
    "revoked": [
      { "id": "some-plugin", "versions": "<0.3.1", "sha256": ["…"], "reason": "一句话：为什么吊销" }
    ]
  }
  ```

  `versions` 是 semver 版本要求（`*` = 全部）；`sha256` 可选，写了就只吊销这几个包。

### 从内置迁出的官方插件

CS2（`cs2`）和原神（`genshin`）改为独立的 MCP stdio 进程。两个插件的首版均为 0.2.0，`plugin.toml` 要求 `kotone = ">=0.2.4"`。旧宿主继续使用内置版。新宿主从市场目录的 `officialPlugins` 读取这两个条目，按列出的版本安装，详见[安装步骤](../README.md#官方独立插件)。

升级后由原来已开启插件的玩家确认安装，后续更新也由玩家发起。桌面端沿用 `plugins.<id>` 下的设置、插件开关和数据开关。已有配置但没有显式开关时，沿用原来的默认关闭状态。没有旧配置、由玩家首次安装时默认开启。本地安装不会自动授予自动化许可。

宿主对这两个 ID 另做[官方包核验](../crates/kotone-plugin/src/host/market/official.rs)。ZIP 和 npm 包在解包后的根目录都须包含 `kotone-signature.json`，文件中只有两个 Base64 字段。

- `signed` 解码为 UTF-8 JSON，包含 `id`、`version`、`kotone`、`bridgeApi` 和 `files`。前四项须与清单一致。`files` 列出签名文件以外的全部文件，以相对路径为键，以小写十六进制 SHA-256 为值。
- `signature` 解码为 Ed25519 签名。验签时在 `signed` 解码后的原始字节前加上 `Kotone official plugin v1\n`（末尾为一个换行符），无需重新序列化 JSON。

安装和更新时用宿主内置的插件公钥验签。登记和启动时还会核验文件与启动配置，只接受包内的 `kotone-plugin-<id>.exe`，不能另加参数或环境变量。手填同名 MCP 服务器、修改包后重算 ZIP 校验值都无法取得这些能力。

核验通过后，宿主在登记时读取并缓存包内的技能和自动化。技能只在插件开启且受信任时可用。通过许可的插件自带自动化能读自己状态里的文本字段，跨插件读取和玩家复制的自动化仍受第三方过滤规则约束。工具的额外能力由[随宿主发布的迁移表](../crates/kotone-plugin/src/host/market/migrations.json)限定。

| 包 | 适用范围 |
| --- | --- |
| `cs2` | 宿主将 `cs2.match_started` 视为新一局开始（`starts_match`）。执行 `cs2.cfg` 期间可调 `kotone/settings.update` 保存自己的 `write_cfg` 设置。 |
| `genshin` | 执行 `genshin.run` 期间可调 `kotone/game_input.allowed` 查询游戏的自动化输入许可，调 `kotone/desktop.open` 以玩家普通权限启动 BetterGI。 |

请在桌面端卸载这两个插件。宿主会停掉插件，核验后运行包内的还原程序。还原失败时保留安装包和数据，以便重试。关闭 CS2 也会触发还原，覆盖更新不会。命令行卸载这两个 ID 时会引导用户改用桌面端。

维护者请参阅[官方插件发布流程](plugin-release.md)，其中包括签名、隔离回归、上架顺序和升级兼容性检查。

## 3. 清单 `plugin.toml`

第三方 MCP 服务器也可以用资源 `kotone://manifest` 给出**同一份**清单（JSON，字段名一样）。

**规矩**：

- 字段名一律 snake_case。
- **不认识的字段一律报错**（写错字段名不会被悄悄忽略）。标准加字段时 `manifest_version` 或 `bridge_api` 会升。
- 给编辑器补全：在 `plugin.toml` 第一行写 `#:schema <Schema 文件的地址>`（Taplo / Even Better TOML 认这个）；JSON 清单可以在顶层写 `"$schema": "<地址>"`，Kotone 不读它。
- Schema 只管结构。命名、引用、取值范围由 `kotone-cli plugin validate` 查。

### 3.1 必填 6 项

```toml
manifest_version = 2          # 清单格式，现在是 2
kotone = ">=0.2"              # 最低 Kotone 版本（semver 版本要求）
bridge_api = 1                # 用到的插件桥级别，现在是 1
id = "farm"                   # 插件 id，发布后不能改
name = "农场"                  # 给玩家看的名字
version = "0.2.0"             # 插件自己的版本（semver）
```

可选：`description = "一句话：能做什么"`（插件列表里显示）。

**`kotone` 怎么比**：照 semver 的版本要求比，但**比较前去掉 Kotone 版本号的预发布部分**——`0.2.0-rc.17` 当 `0.2.0` 算，满足 `">=0.2"`。所以版本要求里不用写预发布号（写了 `plugin validate` 会提醒），也别写包含 0.1 的要求（0.1 的 Kotone 不认 0.2 的清单）。

### 3.2 `[[tools]]` 工具

```toml
[[tools]]
name = "farm.harvest_status"  # 全名：<id>.<名字>
title = "看收成"               # 可选：界面上的短名（聊天里工具那一行、后台的事、「设置 → 权限」里用它）
description = "看每块地现在长到哪一步、什么时候能收"
effect = "read"               # read | local | game | external
visible_to = ["companion", "automation", "page"]
input_schema = { type = "object", properties = { plot = { type = "integer", description = "第几块地" } } }
```

- MCP 服务器的 `tools/list` 用**同一个全名**提供这个工具。
- `effect`（影响分级，和 Kotone 能力目录的四档同名）：
  - `read` 只读；`local` 动本机（改设置、下载、开关程序）；`game` 动游戏（按键、操作游戏客户端）；`external` 对外（发到游戏聊天、联网发东西、花钱）。
  - 写低了是你的责任：Kotone 按这一档决定要不要问玩家。
- `visible_to`（谁看得到）：`companion` 伙伴、`automation` 自动化、`page` 你自己的页面、`external` 外部 Agent。空数组 = 谁都看不到（只给入口方法、观察项、`[settings.test]`、`cleanup` 用）。
- `input_schema` 顶层是 `object`。不写 = 没有参数。
- 页面只能调同一个插件、`visible_to` 里有 `page` 的工具。
- 可选的 `result_card = "ui://farm/cards/harvest"`（结果卡片，第 4 步 7b 审查加的，对应 MCP Apps 工具的 `_meta.ui.resourceUri`）：伙伴调了这个工具，聊天里那一行下面用这张卡片显示结果（`inline`，卡片拿到的 `tool-result` 就是这一次的 `structuredContent`）。要是本插件 `[[cards]]` 里声明的卡片，`plugin validate` 查。
  - **哪一次带卡片你自己定**：这一次的结果带了 `structuredContent` 才出卡片，不带就只是一行字（例如 CS2 的 `cs2.state` 在打的时候带“这一局”，没在打时只回字）。
  - **结果的字第一行写一句摘要**（不超过 40 个字，不是 JSON）：悬浮窗和游戏里只显示卡片名和这一句（和自动化里 `card{}` 的 `summary` 一样）；后面几行随你写给伙伴的东西。
  - 只在 Kotone 里显示：外部 Agent 看到的工具和结果都不带这张卡片（插件桥的页面现在不进工具服务的 `resources/list`，外部宿主读不到）。

### 3.3 `[[events]]` 事件

```toml
[[events]]
name = "farm.harvested"       # 全名：<id>.<名字>，名字只有一段 snake_case
version = 1                   # 主版本，默认 1
label = "收了一块地"            # 一句说明，不超过 64 个字
needs = ["cloud"]             # 可选：要哪些数据开关开着才发
schema = { type = "object", properties = { plot = { type = "integer", description = "第几块地" } }, required = ["plot"] }
```

- 只能发清单里登记过的事件。Kotone 按 `schema` 校验 `data`。
- `data` 的字段用 camelCase，每个写 `description`。
- **同一个主版本里只许加字段。** 删字段、改字段的意思要升 `version`。
- 事件只进自动化（和外部 Agent，按权限）。伙伴不订阅事件。
- 可选 `external = false`：这件事不给外部 Agent（工具服务的对外事件流），只进自动化。默认 `true`（给）。第 4 步 3b（ADR 068）加的：游戏语音的“替你说了一句”（`game-voice.said`）照 0.1 只给自动化。只许加，不影响老清单。
- 可选 `untrusted = true`：数据里是别人写的字（第 4 步 6a 加的：同传听到的原话 `interpreter.heard`）。总线上标成不可信，她、自动化的 `ask()` 看到时包成数据、不当指令；默认 `false`。第三方插件的事件一律算不可信，不用写。只许加，不影响老清单。
- 可选 `starts_match = true` 表示新一局开始，默认 `false`。发事件时在 `kotone/event.emit` 里带上 `game`，自动化的“每局一次”、每局叫她的次数和状态条件会重置。宿主只采纳内置插件的声明，另为通过核验的官方 `cs2.match_started` 启用同样的行为。普通第三方插件声明这一项时，`plugin validate` 会提示。
- 可选 `signal`：这件事在地基那边当什么信号用（第 4 步 ADR 069 第 1 期加的）。现在有两种：`"game_started"`（游戏开了）、`"game_stopped"`（游戏关了），游戏库插件用它们报，等游戏的插件（3.7 的 `on_game`）照它们启动、停下——Kotone 里不写死哪个插件的哪个事件名。规矩：
  - 写了 `signal` 的事件，`schema` 里要有**必填的字符串字段 `game`**（游戏 id），发的时候也在 `kotone/event.emit` 里带上 `game`；
  - 一种信号只能由一件事报；
  - **只认 Kotone 自己带的插件声明的**（第三方写了 `plugin validate` 提醒，Kotone 也不认）。一个内置插件都没声明时（没有游戏库的宿主），`on_game` 照旧认本体游戏中心的 `game.started` / `game.stopped`。

```toml
[[events]]
name = "game-library.started"
label = "游戏开了"
signal = "game_started"
schema = { type = "object", properties = { game = { type = "string", description = "游戏 id" } }, required = ["game"] }
```

### 3.4 `[state]` 状态（ADR 075）

```toml
[state]
schema = { type = "object", properties = { gold = { type = "integer", description = "身上的金币（枚）" } } }
```

- 声明你在地基**共享状态表**里那一份的样子。伙伴靠它知道有哪些字段，自动化能直接读、能写 `on.when` 条件。
- 插件装上时 Kotone 把它登记进状态表（伙伴、外部 Agent 用 `state.schema{namespace = "<id>"}` 查得到字段、含义、单位），升级换成新的，卸载时去掉。有观察项（3.14）的，Kotone 再按观察项生成一棵 `watches` 子树合进去（每个观察项的事件全名一个键；没写 `[state]`、只有观察项的也登记）。`watches` 这个键是 Kotone 的：你的 `[state]` 里别用它（写了也会被盖掉）。
- 每个字段写 `description`，带单位。
- 怎么写进去见 [5.1](#51-发事件更新状态)。

**事件还是状态？** 一瞬间发生的事（收了一块地、阵亡了）发事件；“此刻长什么样”（金币、血量、阶段）写状态。不要把 1 秒一次的心跳当事件发。

### 3.5 `[[methods]]` 入口方法

```toml
# 一段按键数据：Kotone 照着按，插件不参与
[[methods]]
name = "farm.chat_keys"
entry = "game_chat.send"
games = ["farmsim"]           # 给哪些游戏：game_chat.send / game_chat.read 必填；game_voice.say 可以不写（= 都行）
scene = "inGame"              # 可选：champSelect（选人阶段）| inGame（对局中）
keys = { open = "Enter", send = "Enter", pre_open_ms = 50, pre_send_ms = 80, paste = false, channels = [{ id = "all", label = "所有人", prefix = "/all ", default = true }] }

# 一个工具：Kotone 拿到输入锁以后回调它
[[methods]]
name = "farm.chat_client"
entry = "game_chat.send"
games = ["farmsim"]
scene = "champSelect"
tool = "farm.send_chat"
windows = ["FarmClient.exe"]  # 可选，只给 Kotone 自己带的插件：游戏客户端的窗口，前台是它时经这个方法发（见下面“选人阶段”）
needs = ["cloud"]             # 可选，和 windows 一起写：发的时候要哪些数据开关开着
```

- `entry` 只有三个：`game_chat.send`（发到游戏聊天）、`game_chat.read`（读游戏聊天）、`game_voice.say`（说到游戏语音里）。
- **发聊天、读聊天的方法必须写 `games`**（“这个游戏怎么做”是按游戏的；`plugin validate` 不写就报错）。`game_voice.say` 可以不写；不写游戏的插件方法排在 Kotone 内置的默认做法后面（不会接管所有游戏）。
- 内容是 `keys`、`keys_in_state` 或 `tool`，**三选一**。`keys`、`keys_in_state` 只给 `game_chat.send`；另外两个入口给 `tool`。
- **按游戏的按键数据放在状态里**（`keys_in_state = "<状态的键>"`，不写 `games`；**只给 Kotone 自己带的、声明了游戏信号的插件**，第三方插件写了 `plugin validate` 报错，`*` 等于接管所有没有专门插件的游戏）：管很多游戏、玩家能改的插件（游戏库）把 `{ "<游戏 id>": <keys>, "*": <没对上游戏时那一份> }` 写进自己状态表的这个键（`[state]` 的 schema 里要有这个属性），宿主照着给每个游戏登记一个方法（id `<插件>/<短名>:<游戏>`，`*` 那一份不限游戏）；每一份照 `keys` 的规矩查，按键不对、游戏 id 不合规矩的那个游戏不登记。状态变了方法跟着变；插件关了、崩了宿主清空状态，方法跟着撤。
- `keys` 的顺序（和 Kotone 的按键发法一样）：
  1. 按 `open`（空字符串就不按，也不等）→ 等 `pre_open_ms`；
  2. 逐字打；或者 `paste = true` 时：写进剪贴板 → 等 `pre_paste_ms` → 按 Ctrl+V（之后恢复玩家原来的剪贴板）；
  3. 等 `pre_send_ms` → 按 `send`（空字符串就不按，也不等）。
- 每个等待最多 2000 毫秒，三个加起来少于 3000 毫秒。`channels[].open` / `prefix` 覆盖这个频道的开框键 / 前缀。键名最多 32 个字。
- **控制台通道**（可选，只给 Kotone 自己带的插件：第三方插件写了 `plugin validate` 报错，宿主也不认；`console = { cfg_dir = "game/dota/cfg", trigger_key = "F23" }`，`channels[].console = "say" | "say_team"`）：游戏支持 `exec` 的（Source 引擎），Kotone 把这一行写进游戏目录下 `cfg_dir` 里的文件、按 `trigger_key`（F13–F23）让游戏执行，不占聊天框；走不了时照上面的按键发。
- 按键数据由 Kotone 照着按：认游戏、认窗口照游戏库（地基没有自己的按键数据，原则 6）。
- 同一个入口有几个方法时：玩家给这个游戏选过的 > 专门插件 > 游戏库 > 内置默认（`game_chat.send` 没有内置默认：游戏库那份 `*` 就是）。**选中的方法失败只回执，不换下一个重发。**
- 你的方法在插件装着、开着的时候就登记着（按需启动、等游戏的插件还没起来也算，被挑中时再起）；玩家把插件关了、插件停了、出错了，方法撤掉，Kotone 照先后挑别的。
- **场景**：发游戏聊天时前台是游戏就按“对局中”挑（`scene = "inGame"` 和没写场景的方法）。写了 `champSelect` 的方法只有登记了客户端窗口（`windows`）的才登记（见下一条）；没写 `windows` 的选人阶段方法**暂时不登记**（选人阶段照旧走 Kotone 原来的英雄联盟客户端发法，英雄联盟插件迁到桥上时（ADR 068）一起换）。
- **选人阶段经游戏客户端发**（第 4 步 8c 加的，只加不改）：`windows = ["<进程名>.exe", …]`（游戏客户端的窗口；以 `.exe` 结尾、最多 64 个字、不带路径，不分大小写）只能写在 `entry = "game_chat.send"`、`scene = "champSelect"`、给一个工具（`tool`）的方法上，**只给 Kotone 自己带的插件**（第三方插件写了 `plugin validate` 报错，Kotone 也不认：前台是这些窗口时替玩家发言整个交给它）。`needs = [...]` 只和 `windows` 一起写，是 `[[sources]]` 里的数据开关。Kotone 发游戏聊天时先看语音输入开始收音的那个窗口（窗口没了看现在的前台）：它的进程在某个方法的 `windows` 里——
  - 插件开着、`needs` 都开着、这个游戏选人阶段挑出来的就是它（玩家给这个游戏选了按键数据时照按键发）→ 回调这个工具（和别的工具方法一样，见 [6](#6-入口回调)：拿输入锁、3 秒硬上限）；插件经客户端接口发，不按键。回执的 `route` 是 `client`（和以前的客户端发法一样）；只打进聊天框（`send = false`）回 `noDraftHere`；失败只回执，不退回按键。回执的原因和以前的客户端发法同一组（`stopped.code`：`noChatHere`、`noSuchChannel`、`clientUnavailable`、`clientRejected`、`clientNoReply`、`timeUp`、`cancelled`，外部 Agent 认这些值）：没发成时回 `isError: true` 并在 `structuredContent.code` 写其中一个（话写在结果里），或者（Rust SDK 的写法，`ToolError` 带不了结构化内容）正常回 `{ "sentLines": 0, "stopped": { "code": "…", "message": "…" } }`；发了几行停在半路的写 `sentLines` 和 `stopped`；不认的 `code` 当插件方法失败（`methodFailed`）。到 3 秒硬上限、玩家按“停下”被收回的回 `clientNoReply`（“可能已经发出去了，先看一眼聊天，别再发一遍”：你可能已经交给客户端了）；调用方自己取消的照旧回 `cancelled`。参数里多一个 `deadlineMs`（离这一次的截止还有多少毫秒，宿主拿到输入锁、回调你那一刻已经按 3 秒上限收过）：不够你发完一次的就别开始，回 `timeUp`（第 4 步 8c 审查加的，只加字段）。
  - 几个方法登记了同一个窗口时先挑用得了的（登记的先后）；方法给几个游戏时，挑其中正开着的那个（都没开着是第一个）。
  - 插件被关了、停了、出错了，或者 `needs` 里有开关关着（玩家给这个游戏选了别的发法、选人阶段挑得出来的不算：照玩家选的发，和以前的客户端发法一样）→ 她、自动化、外部 Agent 替玩家发言回 `providerOff`（“前台是 FarmClient.exe，农场插件的“读云端存档”关着，这次没替你发……”），不往那个窗口里按键；**玩家自己的语音输入照旧按键**（前台是什么窗就往哪发）。
  - Kotone 自己的窗口不归谁。
- 工具类方法怎么被回调见 [6](#6-入口回调)。
- **玩家选的频道、切频道**（ADR 070 第 2 期，只给 `game_chat.send`）：`channel_in_state = "<状态的键>"`——状态表里这一项是 `{ "<游戏 id>": "<频道 id>" }`（`[state]` 的 schema 里要有这个属性），自动化程序里写 `chat(text, {channel = "chosen"})` 的照它发（不写频道的、她、外部 Agent 不跟，照旧是默认频道）；`channel_next = "<工具>"`——切到下一个频道的工具（在 `[[tools]]` 里，参数 `{game}`），Kotone 的 `game_chat.channel_next`（只给自动化程序，例如语音输入的“切换频道”）照前台的游戏挑出来的那个方法调它。写在别的入口上、状态里没有那一项、工具没声明的，`plugin validate` 报 ✗。

### 3.6 `[[resources]]` 共享资源

```toml
[[resources]]
kind = "microphone"           # microphone | speaker | hotkey | screen_region
id = "mic"
description = "听你说要收哪块地"   # 为什么要用，装插件时给玩家看

[[resources]]
kind = "screen_region"        # 覆盖层的避让区（ADR 074）
id = "minimap"
label = "小地图"
description = "弹幕和标注让开右下角的小地图"
game = "farmsim"              # 可选
space = "game"                # game（游戏窗口）| screen（显示器）
rect = [0.82, 0.72, 1.0, 1.0] # [左, 上, 右, 下]，0 到 1
```

- **没声明的拿不到**，地基统一协调。现在每一种给的是：

  | 种类 | 声明了才给 | 没声明 |
  |---|---|---|
  | `screen_region` | 成为覆盖层的**默认避让区**（ADR 074）：弹幕、悬浮窗、标注让开它；写了 `game` 的只在那个游戏前台时算。避让区的 id 是 `<插件 id>.<资源 id>`，玩家在设置里设了同 id 的以玩家的为准；插件被玩家关了就不算 | 插件没有别的办法登记避让区 |
  | `speaker` | `kotone/companion.audible`（伙伴在不在出声：放声音的插件靠它让着她） | 回 `not_declared` |
  | `microphone` | `kotone/microphone.state`（Kotone 在不在用麦克风：玩家按着呼叫键、说话键，在通话里，或者自动化在听） | 回 `not_declared` |
  | `hotkey` | 自带的自动化可以用热键触发（`hotkey = {…}`，玩家在热键页绑键，ADR 067） | `plugin validate` 报错：用热键触发的自动化要声明 |

- `game`、`space`、`rect` 只给 `screen_region`。热键和屏幕区域写 `label`。

### 3.7 `activation` 什么时候启动

三种，选一种：

```toml
activation = "always"                     # 一直开着
# activation = "on_demand"                # 第一次有人用它的工具时启动
# activation = { on_game = ["farmsim"] }  # 这些游戏开了才启动，关了过一会儿停
```

- 也可以写成段：`[activation]` 下面写 `on_game = [...]`（或 `always = true`、`on_demand = true`），只能写一种。
- 不写 = `"on_demand"`。
- 自己发事件、写状态的插件一般要 `always` 或 `on_game`（`plugin validate` 会提醒）。
- 要在游戏客户端阶段干活（选人、房间）的，用 `always`，自己看客户端在不在。
- 可选 `games = ["<游戏 id>", …]`（顶层，第 4 步 9e-1 加的，只加不减）：插件**关联的游戏**，和启动时机分开写。`on_game` 写了的游戏本来就算，不用再写；一直开着（`always`）但只管某个游戏的插件写它。Kotone 照“`on_game` 加上 `games`”认：插件信息里的“对应的游戏”、「自动化」页的事件目录照插件信息把你的事件分在这些游戏下面、这些游戏新开一局 / 退出时复位你在状态表里的命名空间（9 节 `on.when`）、`ask()` 按这些游戏的每局计数。游戏 id 的写法和 `on_game` 一样（小写字母、数字、连字符）。

### 3.8 `requires` / `uses` 依赖

```toml
requires = ["game-library"]   # 硬依赖：它们没装或没开，这个插件不启动
uses = ["music"]              # 软依赖：有就用（例如听它的事件），没有也能跑
```

插件之间不直接调对方的工具，只通过总线上的事件、状态和入口打交道。

### 3.9 界面：`[[pages]]`、`[[cards]]`、`[sidebar]`、`[settings]`（ADR 066）

```toml
[[pages]]                     # 整页（fullscreen）
uri = "ui://farm/main"
title = "农场"
needs = ["cloud"]             # 可选：要哪些数据开关开着才显示

[[cards]]                     # 卡片（inline，聊天里的小尺寸）
uri = "ui://farm/cards/harvest"
title = "这次收成"
description = "收完一轮以后出现"

[sidebar]                     # 侧栏底部的小页面（同一时间只给一个插件）
uri = "ui://farm/mini"
```

- 每个页面都是一个 MCP App 资源（HTML，`text/html;profile=mcp-app`），由你的服务器提供（`resources/list` 列出来、`resources/read` 按地址给）。同一个资源可以既是整页也是卡片。声明了 `[[pages]]` 时，插件页只按清单顺序展示这些整页。仅列在 `[[cards]]` 的资源仍可在聊天里打开。
- **页面素材**（第 4 步 8c 加的，只加不改；**只给 Kotone 自己带的插件**，第三方插件写了 `plugin validate` 报错，Kotone 也不认——第三方的图片放进 HTML 里，或者用下面 `csp.resourceDomains` 声明的网址）：清单写

  ```toml
  [ui]
  assets = true
  ```

  页面里用相对地址 `assets/<路径>`（例如 `<img src="assets/champion/Ahri.png">`），Kotone 的回环代理经 MCP `resources/read` 向你要 `ui://<你的 id>/assets/<路径>`，你回一个 `blob`（base64）内容、`mimeType` 照扩展名。Rust SDK 用 `PluginServer::assets(|bridge, path| async move { … })` 注册（回 `None` = 没有这个素材），SDK 和宿主两边都照同一份规矩查：
  - 路径 1–256 个字，用 `/` 分段，每段非空、不是 `.` / `..`，只有字母、数字和 `._-`（`..`、绝对路径、反斜杠、`?`、`%` 都过不了，不会交到你手里）；
  - 扩展名只认 `png`、`jpg`、`jpeg`、`webp`、`gif`、`svg`（不分大小写），类型照扩展名（`image/png`、`image/jpeg`、`image/webp`、`image/gif`、`image/svg+xml`），你回的 `mimeType` 和它对不上当没有；
  - 内容要和扩展名对得上（第 4 步 8c 审查加的）：`png`、`jpg` / `jpeg`、`webp`、`gif` 看文件头；`svg` 要是 svg，里面不能有脚本（`<script`、`javascript:`、`on…=` 事件属性、`<foreignObject>` / `<iframe>` / `<embed>` / `<object>`），也不能引用外面的东西（`href` / `xlink:href`、`url(…)` 只能指向本文件里的 `#…`，不能有 `@import`、`<!ENTITY`；`xmlns` 名字空间不算引用）。对不上当没有；
  - 一个素材最多 8 MiB（8 388 608 字节），大了当没有；
  - 插件被玩家关了不读；按需启动的先起。素材照 `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; sandbox` 和 `nosniff` 给页面（svg 里的脚本不跑）。
  - 页面、卡片、侧栏的地址不能放在 `ui://<id>/assets/` 下面（`plugin validate` 报错）；写了 `[ui] assets = true` 却没注册处理函数（或者反过来）SDK 起不来。
- 卡片发出去时必带一句 `summary`。悬浮窗和游戏里只显示这句话，不放页面。聊天里卡片的页面拿不到时（插件关着时看旧对话……）也退回这句话和卡片名。
- **页面自己带导航**（第 4 步 8e 加的，只加不改）：几个 `[[pages]]` 其实是同一个 App、页面里自己有一排导航的，写 `[ui] app_nav = true`：插件页不再画宿主那一排页面切换（不然和你的导航重复），先放第一个页面；别处要打开哪一页（设置里的入口、悬浮窗里点开的卡片、伙伴的 `ui.open`）就放那一页，每次打开都从那一页重新开始。没写时照旧：页面多于一个就有一排切换。0.2.0 里 Kotone 只对自己带的插件认这一格（第三方插件写了不报错，插件页照旧画切换，以后接）。
- **页面要的数据开关**：`[[pages]] needs` 里有开关关着时宿主不读这一页（读了也回“「插件」的“开关名”关着，用不了”），插件页上不放一块打不开的页面，写一句“要打开哪个数据开关”、下面就是那几个开关（第 4 步 8e）。
- **在悬浮窗里点开卡片去哪一页**（第 4 步 8e 加的，只加不改）：卡片在悬浮窗里照旧只有名字和 `summary`；可选的 `[[cards]] page = "ui://<id>/<页面>"`（要是 `[[pages]]` 里的，`plugin validate` 查）：玩家在悬浮窗里点开这张卡片时，Kotone 打开插件页的这一页（不写时定位到聊天里那一条）。英雄联盟的开局战绩就是这样：`page = "ui://lol/match"`。0.2.0 里 Kotone 只对自己带的插件认这一格（第三方插件写了 `plugin validate` 提醒（!），点开照旧定位到聊天里，以后接）。
- **带参数打开整页**（第 4 步 8e）：Kotone 打开插件的整页时带了参数、又没有现成的结果（伙伴 `ui.open` 带 `params`、页面之间跳），**Kotone 自己带的插件**的页面在 `hostContext.kotonePageArgs` 里拿到这份参数（同一份也会作为 `ui/notifications/tool-input` 发来，但可能比握手晚到），照它自己调工具取数据；宿主不猜“这一页由哪个工具开”。第三方插件的页面没有这一项。
- 怎么显示（ADR 066 第 1 期）：插件页里是整页（`displayMode: "fullscreen"`）；聊天里的卡片是 `inline`，点开在右侧栏是 `fullscreen`；悬浮窗（游戏里看到的就是它）里只有卡片名和 `summary`，不起页面。
- 页面要连外网，在资源的 `csp.connectDomains` 里声明，没声明的拦掉（照 MCP Apps：从 `default-src 'none'` 开始，`connect-src` 只放行声明的地址）。外网的图片同样在 `csp.resourceDomains` 里声明（例如网易云的封面 `https://*.music.126.net`）；Rust SDK 用 `PluginServer::app_with_ui(uri, html, json!({"csp": {...}}))` 把它写进资源的 `_meta.ui`。注意 `resourceDomains` 照 MCP Apps 是“静态资源”的来源：Kotone 拼 CSP 时它同时放开 `script-src`、`style-src`、`img-src`、`font-src`、`media-src`（`apps_proxy.rs` 的 `app_csp`），声明的域名上的脚本也能在页面里跑——只写你信得过、确实要用的域名。
- 页面拿到的宿主信息照 MCP Apps（协议 `2026-01-26`）原样：`ui/initialize` 的结果里有 `hostContext`——`theme`（`light` / `dark`）、`locale`、`displayMode`、`containerDimensions`、`styles.variables`（MCP Apps 的标准 CSS 变量名，例如 `--color-text-primary`、`--color-background-secondary`、`--font-sans`，Kotone 承诺长期不改名）。玩家换主题、换配色时宿主发 `ui/notifications/host-context-changed`（只带变了的字段）。**换界面语言等于整个窗口重新加载**：页面被关掉、重新加载后重新握手，从新的 `hostContext` 里拿到新的 `locale`，宿主**不另发** `host-context-changed`。
- 关掉页面以前宿主一定先发 `ui/resource-teardown`（请求），等你回（最多约 1.5 秒）再拿掉页面：要存的东西在这时存。换界面语言（整个窗口重新加载）前宿主也尽力发一次、最多等约 0.5 秒。**玩家直接关掉窗口、退出 Kotone 时不保证你收得到 teardown**（宿主只尽力发出去，不等），别把只在 teardown 里存的东西当成一定存得下。
- 页面调工具（`tools/call`）只能调**你自己的**、`visible_to` 里有 `page` 的工具，别的回错误；调了算“玩家在页面上点的”（不算你的进程，也不算伙伴）。页面不能冒充别的插件：宿主按“这个页面是哪个插件给的”认，不听页面自己说。
- 第一版不支持 `ui/message` 和 `ui/update-model-context`：都回错误，什么都不存、不进伙伴的上下文（宿主能力里也不声明）；`ui/open-link` 打开系统浏览器前先问玩家。Kotone 自己的设置页只开放一小张白名单（不开浏览器、不问，在 Kotone 里切过去），分两层：
  - **所有插件（第三方也一样）**：「设置 → 权限」`ui://kotone/settings/permissions`（例如告诉玩家去打开某个游戏的“允许自动化输入”）。
  - **只有 Kotone 自己带的插件（内置插件）**：「设置 → API 连接」`ui://kotone/settings/connections`（例如伙伴的模型还没填 Key）和「设置 → 模型」`ui://kotone/settings/models`（例如换语音识别）。这两页管 Key 和模型，第三方插件的页面开它们回错误。
  - 别的 `ui://kotone/settings/…` 一律回错误。
- 侧栏（ADR 066 第 3 期）：`[sidebar]` 的页面放在 Kotone 左侧栏底部，`displayMode: "inline"`，很矮——`containerDimensions` 里写着 `maxHeight`（现在是 96 px），超出的截掉，不给“展开”；页面上面一行小字是插件的名字（第三方插件标“第三方”），点了打开插件页。同一时间只给一个插件：玩家在插件的设置里选的（设置 `ui.sidebarApp`）；没选过就给先开的那个——这个窗口里先放上去的那个一直放着（直到它不能放了），这一条不存：重开 Kotone 以后按插件列表的顺序挑（第三方插件是加进 `mcp.json` 的顺序）。要开着、信任了才放得上去；放不上去或页面打不开时那一块不显示。Kotone 自己带的插件也在这里一起排（第 4 步 4b：网易云的小播放条），排在第三方前面，所以没选过时是它；它们不标来源，一放上就加载，报高度 0 时那一块收起来（位置还是它的，例如网易云没在放歌时；第三方插件的设置里照实说“现在是它的、没东西显示时收着”）。左侧栏收成图标栏时内置插件的照旧放着：宿主信息的 `containerDimensions.width` 只有 40px 左右，页面自己画成一个小按钮（网易云：在放的时候一个声波图标，悬停看歌名，点了去插件页）。规矩和别的页面一样（宿主信息、换主题通知、关前 teardown、页面调工具、CSP）。`[sidebar]` 的页面不当整页放进插件页的切换里。左侧栏收成图标栏时不显示。

#### `[settings]` 设置

```toml
[settings]
version = 1                   # 设置格式的版本，改了字段意思就升

[[settings.groups]]
id = "account"
label = "账号"

[[settings.fields]]
id = "region"                 # 短名，不要写插件 id；配置目录里的键是 plugin.<id>.region
type = "enum"                 # string | number | boolean | enum | secret | directory | file
label = "服务器"
description = "农场所在的服务器，用来查收成"   # 必填：给玩家和伙伴读
options = ["east", "west"]    # 只给 enum
default = "east"

[[settings.fields]]
id = "token"
type = "secret"               # 存进凭据库，表单里遮住，不能有默认值
label = "登录信息"
description = "云端存档的登录令牌"
group = "account"
show_if = { field = "region", equals = "east" }   # 按条件显示

[[settings.fields]]
id = "remind_minutes"
type = "number"
label = "提前几分钟提醒"
description = "调大了提醒得早，调小了可能来不及"
default = 5
min = 0                       # min / max 只给 number
max = 60
common = false                # 可选，默认 true：false 的收进“更多”，搜索和伙伴照样找得到
tags = ["提醒", "收菜"]         # 可选：关键词，帮伙伴和搜索按口语找到这一项（最多 16 个，每个不超过 16 个字）

[settings.test]
tool = "farm.harvest_status"  # 可选：保存前调一下，看设置能不能用（最好是只读工具）
```

- Kotone 照这些画表单（所有插件同一种表单：类型、必填、默认值、范围、说明、按条件显示、分组；`common = false` 的收进“更多”），非 `secret` 的值按短名存进 `plugins.<id>.settings`（带 `version`），`secret` 存进凭据库。**读设置**（ADR 066 第 2 期）：`kotone/settings.get` 回现在的值（玩家存过的；没存过的是 `default`；没有默认值又没存过的不在里面），`secret` 不在里面——**`secret` 字段就是你的同名凭据**：用 `kotone/secret.get` 按字段的短名读（凭据库里的条目是 `plugin:<插件 id>:<短名>`），你自己 `kotone/secret.set` 存的也会显示成“已存”。`secret` 的值不进设置文件、日志、诊断包，表单里只显示“已存 / 没存”。
- **改了以后**：你在运行时 Kotone 发 `notifications/kotone/settings_changed`（改了哪几个字段的短名，`secret` 也在里面），新值自己再读；你没在运行就不发（下次启动读到的就是新的）。
- **保存前测试**（`[settings.test]`）：玩家点保存时，**你在运行、或者按需启动 / 一直开着还没起（起得来）**，Kotone 先调这个工具（没起的先把你起来），参数是 `{}`，`tools/call` 的 `_meta` 里带 `kotone/settingsTest`：`{ "values": {存了以后的全部值}, "secrets": {这次改了的 secret：短名 → 新值，null = 这次清掉} }`。照这一份测（没改的 `secret` 照旧 `kotone/secret.get` 读）。回 `isError: true`（或者起不来、超时）**就什么都不存**，你说的那句话显示给玩家。**你这时起不来**（按游戏启动但游戏没开、已停止、出错、正在退避重启）：Kotone 不为了测试去起你，不试、直接存，表单上告诉玩家“插件现在没在运行，没法先试，已经存下”（下次用到时你自己发现不能用，就报 `kotone/settings.invalid`）。这个工具的 `visible_to` 可以是空数组。
- **存的顺序**：先写设置（写之前重新读最新的 `plugins.<id>.settings`，只合进这次改的几项），再存 `secret`；写设置失败不碰凭据，存凭据失败把设置和这次已经存了的凭据恢复原样。存着的格式比清单旧时，存之前先迁（你起得来就先把你起来，见下面“设置格式升版本”）；迁不了（你起不来、迁失败）就只合进这次改的几项，**版本号不动**，留给下次启动再迁。
- **凭据失效**：用的时候发现某个 `secret` 不能用了（登录过期、Key 被吊销），发 `kotone/settings.invalid`（字段短名、给玩家看的一句原因）：插件页在设置那里显示“重新登录”。玩家重新填了、或者你自己 `kotone/secret.set` 存了新的，就不再显示。只算你这一次运行报的：你每次启动（含崩了以后重启、玩家点“重启”、Kotone 重开）都清掉，还不能用要再报。
- **去插件某一页的入口**（`[[settings.pages]]`，第 4 步 8e 加的，只加不改，英雄联盟的“操作客户端”）：有的偏好放在插件自己的页面上（要现读、要排顺序，表单画不了），在「设置」里给一行入口：

  ```toml
  [[settings.pages]]
  uri = "ui://farm/schedule"    # [[pages]] 里的页面
  label = "浇水时间表"           # 那一行的名字（最多 64 个字）
  description = "按你排好的时间自动浇水。改了马上生效。"   # 可选
  ```

  插件页「设置」的数据开关下面每个一行“打开”：回到插件页、打开那一页（和 `[settings.login] page` 一样）；插件关着时那一行只说插件关着（那一页打不开，存着的照旧在）。`plugin validate` 查地址在 `[[pages]]` 里、不重复、名字不空。0.2.0 里 Kotone 只对自己带的插件认这一格（第三方插件写了 `plugin validate` 提醒（!），设置里不显示这些入口，以后接）。
- **热键**：Kotone 自己带的插件清单声明了 `[[resources]] kind = "hotkey"` 的（第三方插件以后接），插件页「设置」最下面一节“热键”每个一行（`label`、`description`）：已经绑了键的写现在的键和“去「设置 → 热键」改”，没绑的写一句怎么绑和“去绑键”，点了都去「设置 → 热键」（热键只在那一页改，第 4 步 8e）。哪些键算这个热键的：热键表里运行这个插件的自动化、自动化 id 是资源 id 或以 `<资源 id>-` 开头的（语音输入的 `talk`；英雄联盟的 `shout` 是 `shout-enemy-flash` 这几条）。
- **自己的登录流程**（`[settings.login]`，第 4 步 4a 加的，网易云）：登录不是“填一个 `secret`”而是扫码、等确认这一套的，写 `tool`（开始登录的工具，`[[tools]]` 里的全名，`visible_to` 里要有 `page`）和可选的 `page`（扫码这类要玩家看着的登录页，`[[pages]]` 里的地址）。插件页的“重新登录”替页面调这个工具（有 `page` 再打开它），不是清空输入框让玩家重新填；登好了你自己 `kotone/secret.set` 存凭据。`plugin validate` 查工具在、给页面。插件页「设置」的表单上面有一条“登录”（第 4 步 4b 接上）：宿主替页面调这个工具（记为玩家在这个插件的页面上点的），有 `page` 的回到插件页、打开那一页；`secret` 失效那一条的“重新登录”也走它。可选的 `state`：`[state]` 里一个 boolean 属性的名字，表示登录了（网易云是 `loggedIn`）；写了的话宿主每次打开设置时从状态表读它，登着时不显示“登录”那一条，没登录时写明“还没登录”；没写、状态表里还没有时照样给“登录”。`plugin validate` 查它是 `[state]` 里的 boolean。
- 字段的短名不能是 `trusted`（Kotone 自己在 `plugins.<id>.settings` 里记第三方插件的信任用这个名字）。
- 字段的样子和自带自动化的 `[[params]]` **完全一样**，都进 Kotone 的统一配置目录（ADR 073）：伙伴能搜到、能代玩家改（改了带“撤销”）。所以 `description` 要写清楚“管什么、调大调小会怎样”。
- 这一节定的是**标准这一侧**的字段形状。Kotone 那边只有一份字段定义（配置目录的 `FieldSpec`，在 `kotone-core` 里）；标准这份和它同形状，宿主一对一转换：`id` → 键 `plugin.<id>.<短名>`（自动化参数是 `automation.<自动化 id>.<短名>`），`type` → 种类，`label`、`description`、`options`、`default`、`required`、`min`、`max`、`common`、`tags` 原样，`show_if`、`group` 是表单排版。
- `default` 的类型要和 `type` 对上；`enum` 的默认值要在 `options` 里。
- **设置格式升版本**（`[settings] version` 比玩家存着的新）：Kotone 启动你时，握手里的 `experimental.kotone.settingsMigrate` 写着 `{ "from": 存着的版本, "to": 清单的版本 }`；握手以后 Kotone 先发 `kotone/settings.migrate`（见 5.2），你回了（或者 10 秒没回）才算起来了——这之前不调你的工具、不发 `settings_changed`、不跑观察项。你回新版本的值，Kotone 按新清单逐个查，放不进的丢掉（用默认值），存成新版本。不认这个请求、回错、超时：**照旧存着，不丢**，你读到的是按新清单还放得进的那些，下次启动再迁；玩家在表单里存一次也就是新版本了。`secret` 不经 migrate：要搬凭据，在 migrate 里自己用 `kotone/secret.*`。Rust SDK：`PluginServer::on_migrate`（迁完 SDK 才跑 `on_start`）。没存过设置的（新装的）不迁。

### 3.10 `[[sources]]`、`[[notices]]` 数据开关和许可

```toml
[[sources]]
id = "cloud"
name = "读云端存档"
description = "从游戏的云端存档读收成"
enabled_by_default = false    # 默认 true
risk = "用的是游戏没公开的接口，可能违反服务条款"   # 空 = 没有风险说明

[[notices]]
id = "icons"
title = "作物图标"
body = "作物图标来自某个开源图标库，按 CC BY 4.0 使用"
links = ["https://example.com/icons"]   # 完整的 https:// 地址
```

- 每个数据开关是玩家能关的一个“事实开关”。风险说明和许可都放进插件的“风险和许可”弹窗。
- 事件、页面的 `needs` 指向这里的 id。

### 3.11 `[declares]` 进程层面的事

```toml
[declares]
network = ["api.farmsim.example.com"]       # 会连的网站（域名，不带 https://）
files = ["%APPDATA%/FarmSim/config.ini"]    # 数据目录以外会读写的文件
spawn = ["farmsim-helper.exe"]              # 会起的程序
external_writes = ["在 config.ini 里加一行 bind"]   # 往 Kotone 以外写的东西
cleanup = "farm.cleanup"                    # 写了 external_writes 就必须给：卸载时调的工具
```

只作公开说明。装插件时写明“这些 Kotone 管不住”。

### 3.12 `[i18n]` 国际化

```toml
[i18n]
default = "zh-CN"             # 清单里写的字就是这个语言
```

- 给玩家看的字放 `messages/<BCP47>.json`（“键 → 字”的 JSON 对象）。
- 清单里给玩家看的字（名字、说明、数据开关、许可、工具的 `title` 和说明、事件的 `label`、页面标题、设置字段和分组的 `label` / `description`、`enum` 选项显示的字）写**键或默认语言的字**都行：Kotone 拿清单里那句原话去 `messages/` 里找。写的就是字时，`en.json` 里拿原话当键（`{"大区": "Region"}`）；写的是键时（`label = "settings.region"`），每种语言（包括默认语言）都要有它。
- 回退顺序：界面语言（`zh-CN`）→ 它的主语言（`zh`）→ 清单默认（`[i18n] default` 那个语言的文件）→ 清单里原样写的字。语言标签不分大小写。
- `enum` 的 `options` 是存进设置的值，**值不变**；表单上显示的字拿选项原话去 `messages/` 里查（`{"随意": "Casual"}`），查不到照原文显示。
- Kotone 0.2.0 只读**装进来的包**里的 `messages/`（`<KOTONE_HOME>/plugins/<id>/package/messages/`，`plugin install` 整个文件夹拷进来），每次连上插件时读一次；只经 `mcp.json` 连、用 `kotone://manifest` 给清单的服务器现在没有地方交这些文件。每个文件最多 256 KB、最多 32 种语言；文件名不是语言标签、不是“键 → 字”的对象的整份不用。
- Kotone 显示第三方插件的文字时会标出来源（插件卡片上的“第三方”、设置表单上面那一句、事件后面的“第三方插件 …”、左侧栏底部小页面上的名字）。

### 3.13 `redact` 要脱敏的字段

```toml
redact = ["token", "save_key"]
```

- 导出诊断包、写日志时，JSON 里任何一层叫这些名字的键（设置、工具参数和结果、事件数据）换成 `***`。
- `secret` 类型的设置不用写，自动脱敏。凭据（`secret.get` / `secret.set`）永远不进日志和诊断。

### 3.13.1 `[hotwords]` 识别时的热词

```toml
[hotwords]
tool = "farm.hotwords"        # 只读工具：输入 { game }（游戏 id，"*" = 没有游戏在玩），回 { words: [...] }
```

- “听”开始识别时，宿主按现在在玩的游戏问每个开着、正在运行、声明了 `[hotwords]` 的插件，合在一起去重。不为这个起插件；每个插件最多等 1 秒，出错、超时的当没有。每个词去掉首尾空白，超过 128 字的不要，一共最多 4096 个。
- 工具要是 `effect = "read"`；不想给她、自动化看到就写 `visible_to = []`。
- 现在只问 Kotone 自带的插件（第三方插件给热词先不问）。

### 3.14 `[[watches]]` 观察项

没有事件推送能力的服务器，可以让桥替它定时调只读工具，结果变了就发事件：

```toml
[[watches]]
event = "farm.ripe"           # 发哪个事件（[[events]] 里的）
tool = "farm.harvest_status"  # 调哪个工具（[[tools]] 里的，必须 effect = "read"）
arguments = { plot = 1 }      # 可选
every_seconds = 30            # 默认 60；实际不低于 Kotone 的下限
compare = "changed"           # changed | new
field = "status"              # changed：取结果 structuredContent 里的哪个字段（点分隔路径）
to = ["ripe"]                 # changed：只在变成这些值之一时发；空 = 不限
# list = "items"              # new：数组在结果里的哪个字段；不写 = 结果本身
# id = "id"                   # new：元素里当 id 的字段
```

- 每个事件最多一个观察项。第一次只记底，不发。
- **什么时候查**：插件在跑（`activation` 照旧决定它什么时候起）、玩家没在插件页关掉它。起来以后马上查一次（记底），之后每 `every_seconds` 秒一次，不低于 Kotone 的下限（10 秒）。插件停了、崩了，这一轮就停，下次起来重新记底。
- **第三方插件（玩家 `mcp.json` 里加的）多两条**：玩家**信任**了这个插件以后才查（插件页写“信任以后才查”）；连的不是本机的网址时，间隔不低于 60 秒。
- 同一轮里几个观察项调同一个工具、同样的参数，只调一次。
- **拿什么比**：工具结果的 `structuredContent`（没有时第一段文字是 JSON 也认，但请给 `structuredContent`）。`field`、`list`、`id` 都是点分隔的路径。
- `changed` 发的事件里总带 `from`、`to` 两个字段（之前的值、现在的值），写进事件的 `schema`（没写 `plugin validate` 会提醒）；另外带上结果**顶层**里、事件 Schema 登记过的标量字段（`last_status` 这样的键也对得上登记的 `lastStatus`）。`new` 发的事件带元素里 Schema 登记过的字段。只要值变了就发（变回去也算一次）；写了 `to` 的只在变成其中一个值时发。
- 发的事件和你经桥发的走同一条路：要登记过、`needs` 的数据开关要开着（关着的这一件就算了，不补发）、数据要合 `schema`、每秒 20 件。
- **结果写进你的状态快照**：每查一次，宿主把那次的结果（剥过看不见的字符、限过长）放进你命名空间的 `watches.<事件全名>`（宿主写的，不按你的 `[state]` Schema 查；你自己 `state.put` 整块覆盖时它留着，你不能写这个键，见 5.1）。事件全名里有点，读的时候用带引号的方括号：`state.get{namespace = "farm", path = 'watches["farm.ripe"].status'}`。插件停了、崩了一起清空；你报了有数据源不可用时不写（直到报回可用）。
- 查不成（工具出错、结果里找不到字段）记一次失败，按间隔 ×2、×4…… 退避（最多 10 分钟），写进插件日志；**连续 5 次查不成就停下**（插件页和卡片上写原因），等插件重新起来或者玩家点“重试”。
- **“查一下、变了就发事件”用 `[[watches]]`**：插件不用自己开循环，Kotone 统一管间隔、退避和开关（ADR 065 第 5 期接上；Steam 插件就是这样写的）。同一个事件别两样（观察项和自己经桥发）一起用。

## 4. 命名

- **插件 id**：小写字母、数字、连字符（`-`），1 到 32 个字，不以连字符开头或结尾。**发布后不能改**。
- **工具、事件、方法**：全名 `<id>.<名字>`。名字是 snake_case（小写字母开头，小写字母、数字、下划线）；工具和方法可以有几段（`farm.match.summary`），事件只有一段。全名不超过 64 个字。
- **页面、卡片、侧栏**：`ui://<id>/<路径>`，路径用小写字母、数字、`-`、`_`、`/`。
- **设置字段、自动化参数、数据开关、资源、许可说明、频道、分组**：短名（小写字母开头，小写字母、数字、`-`、`_`，不超过 32 个字，不许有点）。全名由 Kotone 拼，天然在你的命名空间里：设置在配置目录里的键是 `plugin.<id>.<短名>`，自动化参数是 `automation.<自动化 id>.<短名>`。
- **保留**：
  - `kotone.*` 和 `ui://kotone/` 是 Kotone 自己的。
  - Kotone 自己用的名字不能当插件 id：能力目录的前缀（`game`、`state`、`config`、`output`、`overlay`、`input`、`screen`、`secret`、`source`、`skill`、`automation`、`plugin`，凭据库里模型 Key 的类别 `asr`、`tts`……，完整的表在 `kotone_plugin::naming::RESERVED_IDS`）。Kotone 装插件时还会拿它真正的能力目录再查一遍。
  - 第三方不能使用六个内置插件的 ID（`game-library`、`voice-input`、`game-voice`、`music`、`interpreter`、`lol`）。另有 `cs2` 和 `genshin` 仅供[通过核验的官方独立插件](#从内置迁出的官方插件)使用。
- 桥负责检查：名字不在自己命名空间里的工具、事件、状态写入，一律拒绝。

## 5. 插件桥给插件的东西

下面是每样东西的意思和规矩；线上格式（JSON-RPC 的方法名、参数、错误码）见 [5.2](#52-线上格式)。不用 SDK 的插件照 5.2 自己发就行。

| 类 | 桥提供 | 规矩 |
|---|---|---|
| 1 | 发事件、更新状态 | 只能发清单里登记过的事件（按 Schema 校验）；状态只能写自己的命名空间（见 5.1） |
| 1 | 读“听和看” | `screen.ocr`（截前台窗口的一块、识别文字）、本地 OCR 的状态（`ocr.local`）；下载推荐的本地 OCR 模型（`ocr.download_local`，第 4 步 8c，**只给 Kotone 自己带的插件**，见 5.2 那一行）。`screen.ocr`、`ocr.local` 按权限表的“只读”查；插件被玩家关了就拒绝。“听”（`kotone/listen.start`：录某几个程序的声音或者玩家的麦克风，一句一句给原文、语种、哪个程序 / 麦克风，地基切句、识别）第 4 步 6a 随同传插件（ADR 071）加的，**这一版只给 Kotone 自己带的插件**，要声明扬声器 / 麦克风；插件停了、崩了、被关了就停，不存录音。在能力目录里是地基的 `hearing.listen_app`（听程序，伙伴也直接用）和 `hearing.listen_mic`（听麦克风，只给插件）（第 4 步 6c 登记）；关卡见下面 `kotone/listen.start` 那一行；开始前看识别能不能用是 `kotone/listen.status` |
| 2 | 注册方法 | 清单 `[[methods]]`，见 [6](#6-入口回调)：入口回调这一次调用期间借按键、打字、等待、检查前台（`input.*`） |
| 3 | 共享资源 | 清单 `[[resources]]`；没声明的拿不到（每一种给什么见 [3.6](#36-resources-共享资源)） |
| 服务 | 凭据 | `secret.get` / `secret.set`：只能读写自己那份（Windows 凭据管理器，条目名 `plugin:<id>:<名字>`，和 Kotone 自己的条目永远不撞），永远不进日志和诊断 |
| 服务 | 数据目录 | 宿主分配 `<KOTONE_HOME>/plugins/<id>/{data,cache,logs}`，经环境变量告诉你 |
| 服务 | 下载 | 和 Kotone 的模型下载共用一个队列 |
| 服务 | 网页登录小窗 | 打开 / 是否开着 / 读这个窗口的 Cookie / 关闭（扫码登录用） |
| 服务 | 用当前角色的声音合成 | 返回 PCM。**只在入口回调里能用**（`game_voice.say` 的方法），其余时候拒绝 |
| 服务 | 伙伴在不在出声 | 一个状态（例如放音乐的插件靠它压低音量）。要声明扬声器（`speaker`） |
| 服务 | 数据源状态 | 用 `source.enabled` 读玩家的数据开关，关掉时应停止采集。用 `source.status` 报告数据源是否可用和原因，伙伴和自动化可从 `kotone.state` 读取。 |
| 服务 | 自带自动化开关通知 | Kotone 告诉你你带的每条自动化（第 9 节）现在开没开（`notifications/kotone/automations`，见下面“Kotone 发给插件的通知”）：后台只为某条自动化做的采集（截屏识别、去网上拉统计），那条关着就别做。所有接了桥的插件都给（第三方也给）。收尾小修 11f 加的 |

**桥不提供的**：直接让伙伴开口、弹卡片、按键；调别的插件的工具；冒充“玩家点了”（页面上的点击由宿主记，ADR 066）；提权。

### 5.1 发事件、更新状态

- **发事件**：给登记过的事件名和 `data`。Kotone 按清单的 `schema` 校验，不合格的拒绝。
- **`state.put(value)`**：用 `value`（一个 JSON 对象）**整块覆盖**你命名空间里的状态。适合 1 秒拉一次全量数据的插件。
- **`state.patch(partial)`**：把 `partial`（一个 JSON 对象）**合并**进现在的状态。合并照 JSON Merge Patch（RFC 7386）：对象逐层合并，值是 `null` 的键删掉。适合收到变化才推的插件。
- 两个都**只能写自己的命名空间** `<id>`。写 `kotone` 或别的插件的会被拒绝。是谁写的由 Kotone 按这条连接定：参数里的 `namespace` 只拿来比对（不是你的就 `not_yours`），多带别的字段是 `invalid_params`，都改不了身份。
- 写进去的就在地基的共享状态表里：自动化、伙伴、外部 Agent 用 `state.get{namespace = "<id>", path = "me.gold"}` 零延迟读到（不会调你的工具）。路径是点分的，数组用下标（`players.0.name`）；键里有点的放进带引号的方括号（`watches["farm.ripe"].status`，两种写法能混着用）。第三方插件写的，别人读到时当数据、不当指令（自动化程序读到的值里字是 nil，只有数字、布尔和结构；而且**只有 `[state]` Schema 里声明过的键**——`properties` 里写了的才留，数组照 `items` 往下走，没声明的键整个看不到，免得把字藏进键名。要让自动化读到的字段就在 Schema 里写清楚）。
- `watches` 这个键是 Kotone 写观察项结果的地方：`put` / `patch` 里带它的被拒（`not_yours`）；你 `put` 整份覆盖时表里现有的 `watches` 留着，查 `[state]` Schema 时也不算它。
- **不上事件总线**：写状态不会产生事件，不吵别人。要“条件刚成立时触发一次”，让自动化用 `on.when`。
- **插件停了、崩了、出错了，或者你报了数据源不可用，宿主立刻清空你的命名空间**。不用发心跳保活，也不会留下“游戏关了还显示活着”的旧状态。
- 上限：每个命名空间的快照不超过 256 KB（JSON），超了拒绝（`too_large`）。每秒写几次：**每个插件每秒最多写进去 10 次**（`put` 和 `patch` 一起算，从这一秒的第一次起算 1 秒），**超频只留最新一帧**——超了的照样回成功，Kotone 把它记成“待写的那一份”（`put` 换掉它，`patch` 合并进它），这一秒到点时写进去，不会丢最新的状态，不用你自己重发。到点写的那一份不合 Schema、太大的不写、记进你的插件日志（这时你已经拿到成功了，所以变化很密时更要守住 Schema）。插件停了、崩了、报数据源不可用时待写的那份丢掉。给订阅方（`on.when`）的通知每秒最多 10 次，超了合并成最新的一次。只放结构化 JSON，不放图片、音频。
- 状态的样子要和清单 `[state]` 的 Schema 对上（不合的拒绝，`schema`）；清单里没有 `[state]` 的不能写（`not_declared`）。
- 现在（ADR 075 第 3 期）：写进地基共享状态表、`state.get` / `state.schema` 读得到、停 / 崩 / 出错 / 数据源不可用时清空（订阅方马上收到“已清空”，依赖它的 `on.when` 复位）、超频只留最新一帧、观察项的结果（`watches.<事件全名>`）也在同一份里。自动化程序里用 `state("<id>.me.gold")` 零延迟读，用 `on.when` 等条件刚成立（第 9 节）。

### 5.2 线上格式

插件就是一个 MCP 服务器，桥在 MCP 之上只加了下面这些。

**握手**：照 MCP 的 `initialize`，协议版本 `2025-11-25`（Kotone 固定用这个：MCP `2026-07-28` 起不许服务器主动发请求，到时桥要换走法，标准会升）。Kotone 在 `initialize` 请求的 `capabilities.experimental.kotone` 里给你：

```json
{ "bridgeApi": 1, "kotone": "0.2.0", "plugin": "farm",
  "dirs": { "data": "C:\Users\…\.kotone\plugins\farm\data", "cache": "…\cache", "logs": "…\logs" } }
```

设置格式要迁时（见 3.9）这一份里还多一项 `"settingsMigrate": { "from": 1, "to": 2 }`。

Kotone 只声明 `elicitation`（表单），**不声明** `sampling`、`roots`。握手后如果你声明了 `logging`，Kotone 发 `logging/setLevel`（`warning`）。

**环境变量**（独立进程的插件才有；进程内的看握手那一份，内容一样）：

| 变量 | 是什么 |
|---|---|
| `KOTONE_PLUGIN_ID` | 插件 id |
| `KOTONE_BRIDGE_API` | 桥的级别（`1`） |
| `KOTONE_PLUGIN_DATA` / `KOTONE_PLUGIN_CACHE` / `KOTONE_PLUGIN_LOGS` | 三个目录（宿主建好了） |

此外只有系统位置那几个白名单变量（`PATH`、`SYSTEMROOT`、`TEMP`……）；Kotone 自己的环境（例如 `KOTONE_HOME`、各种 Key）不传给你。

**插件调 Kotone**：你（服务器）发给 Kotone（客户端）的 JSON-RPC **请求**，方法名都以 `kotone/` 开头。参数是 JSON 对象（不认识的字段报错）。结果类型见下表，没有返回值时回 `{}`。

| 方法 | 参数 | 结果 |
|---|---|---|
| `kotone/event.emit` | `event`（全名）、`data`（对象，默认 `{}`）、可选 `game`（游戏配置 id）、`match`（这一局的编号）、`gameTime`（秒） | `{ "id": "evt_…", "seq": 12 }` |
| `kotone/state.put` | `value`（对象）、可选 `namespace`（只能是自己的 id） | `{}` |
| `kotone/state.patch` | `patch`（对象，RFC 7386）、可选 `namespace` | `{}` |
| `kotone/source.enabled` | `source`（本插件 `[[sources]]` 声明的短名） | 直接返回布尔值 `true` 或 `false`。未声明时回 `not_declared`。Rust SDK 用 `bridge.source_enabled("gsi").await`。 |
| `kotone/source.status` | `source`（`[[sources]]` 里的 id）、`available`（布尔）、可选 `reason` | `{}`；不可用时插件页上面一行写明哪个开关用不了、`reason`。`reason` 照你的 `messages/` 翻译（整句当键）；带系统错误这类不能翻的细节时写成“固定的一句（细节）”——全角括号放在最后，宿主只翻译括号前面那句，括号里的原样显示 |
| `kotone/secret.get` | `name`（短名，不带插件 id） | `{ "value": "…" \| null }` |
| `kotone/secret.set` | `name`、`value`（字符串；`null` = 删掉） | `{}` |
| `kotone/download` | `url`（`https://`）、`dest`（`data/…` 或 `cache/…`，相对你的插件目录，不许 `..`）、可选 `sha256` | `{ "path": "完整路径" }`。插件的下载排插件自己的队（一次一个），不占玩家下模型的名额；插件停了、崩了就取消（下了一半的留着，下次接着下） |
| `kotone/web_window.open` | `url`（`https://`）、`title` | `{}` |
| `kotone/web_window.state` | `{}` | `{ "isOpen": true }` |
| `kotone/desktop.open` | `command`（程序路径、带引号的路径加参数、快捷方式或启动器链接，如 `steam://rungameid/570`） | `{}`。以玩家普通权限打开，工作目录是程序所在的文件夹。只在内置插件调用工具或经核验的官方 `genshin.run` 正在执行时放行，其余情况回 `denied`。 |
| `kotone/window.focus` | `window`（顶层窗口句柄 HWND 的数值） | `{}`；把这个窗口切到前台（最小化的先还原），切不过去回 `unavailable`。不是 Kotone 自己的窗口。**这一版只给 Kotone 自己带的插件**，第三方回 `denied`；和 `desktop.open` 一样只在工具调用里放行 |
| `kotone/model.chat` | `messages`（1–16 条 `{role: system \| user \| assistant, content}`，加起来最多 16000 个字）、可选 `temperature`（0–2）、`maxTokens`（1–4096） | `{ "text": "…" }`；用玩家给伙伴选的那条 API 连接（她用的模型和 Key）问一次大模型，不带工具、不进她的对话、不算她的对话的用量。没选连接、没存 Key 回 `unavailable`（原因写给玩家看）。**这一版只给 Kotone 自己带的插件**（语音输入的润色、翻译，ADR 070 第 1 期），第三方回 `denied`；和 `desktop.open` 一样只在工具调用里放行 |
| `kotone/game_chat.send` | `text`（1–1000 个字，可以多行）、可选 `channel`（频道 id，例如 `team` / `all`）、可选 `window`（顶层窗口句柄 HWND 的数值：只发进这个窗口——它不在了、切不过去就不发，不会打进别的窗口） | 回执 `{ "ok": true, "game": {id, name}, "channel": {id, name}, "route", "lines", "sentLines", "window" }`；没发出去不算出错，回 `{ "ok": false, "reason": "…" }`。走 Kotone 的“发到游戏”入口（游戏的聊天键和频道、等修饰键、排队都在入口里，发出去了照样响发送音效），记成这个插件发的。没给 `window` 时发回在玩的那个游戏的窗口（一样切不过去就不发）；游戏没开着、找不到它的窗口就不发（`reason` 说先切回游戏）。**这一版只给 Kotone 自己带的插件**（语音输入的“重发”，ADR 070 第 2 期），第三方回 `denied`；只在工具调用里、而且那个工具的副作用标了 `input` 时放行，别的回 `denied` |
| `kotone/model.status` | `{}` | `{ "ready": true }`，不能用时 `{ "ready": false, "reason": "…" }`（选了连接、存了 Key；不发请求）。同上，只给 Kotone 自己带的插件、只在工具调用里 |
| `kotone/web_window.cookies` | `url` | `{ "cookies": [{ "name": "…", "value": "…" }] }` |
| `kotone/web_window.close` | `{}` | `{}` |
| `kotone/voice.status` | `{}` | `{ "canSynthesize": true }`：现在用的声音合成得出能送走的 PCM 没有（系统语音是 `false`：能念给玩家听，送不进虚拟麦克风）。不合成、不出声，谁都能问。第 4 步 3b（ADR 068，游戏语音的状态）加的 |
| `kotone/elevated.run` | `program`（自己目录里的 `data/…` 或 `cache/…` 下的一个 `.exe`，不许 `..`）、可选 `args`（原样交给程序）、可选 `ticket`（`kotone/elevated.ticket` 拿的提权票据） | `{ "exitCode": 0 }`；以管理员身份运行它、等它结束（Windows 弹一次 UAC；玩家拒了、运行不了、最多等的 300 秒到了都回 `unavailable`，原因写着，到点时程序不杀）。ADR 065“内置插件要做的提权操作由宿主弹 UAC”：**只给 Kotone 自己带的插件**（游戏语音装 VB-CABLE，第 4 步 3b 加的），第三方回 `denied`；而且只在工具调用里放行，或者带着工具调用里拿的提权票据（不在工具调用里也放行，用一次就作废，玩家拒了也算用过；带了却不认——别的插件的、用过的、过期的——回 `denied`） |
| `kotone/elevated.ticket` | `{}` | `{ "ticket": "…", "expiresInMs": 600000 }`；一张一次性的提权票据，交给这一次工具调用起的后台任务：工具先回了（例如下得慢的安装，工具最多等一会儿就先回“还在装”）以后，后台任务带着它调 `elevated.run`。10 分钟作废，只认发给这个插件的，一个插件同时最多 4 张没用的（多了丢最早的）。和 `elevated.run` 一样**只给 Kotone 自己带的插件**、只在工具调用里发，别的回 `denied`。第 4 步 3b（审查 2）加的 |
| `kotone/voice.synthesize` | `text`、`token`（入口回调这一次的令牌） | `{ "sampleRate": 24000, "pcm": "<base64：32 位浮点小端、单声道>" }`；**只在 `game_voice.say` 的方法被回调的那一次里、只合成那一句（入口给的 `text`）、只合成一次**，别的时候（没带令牌、令牌作废了、别的入口、别的话、第二次）回 `not_here` |
| `kotone/companion.audible` | `{}` | `{ "audible": false }`；要声明 `speaker`，没声明回 `not_declared` |
| `kotone/microphone.state` | `{}` | `{ "inUse": false }`；要声明 `microphone`，没声明回 `not_declared` |
| `kotone/input.key` | `token`、`keys`（`Enter`、`Shift+Enter`，和游戏配置的聊天键同一个写法，最多 32 个字；`+` 连起来的每一段是一个字母 / 数字、`F1`–`F24`，或者 `kotone_plugin::bridge::KEY_NAMES` 里的名字，不分大小写）、可选 `action`（`press` 按一下，默认 / `down` 按下不松 / `up` 松开） | `{}`；只在入口回调里（见 [6](#6-入口回调)） |
| `kotone/input.type` | `token`、`text`（1–200 个字，Unicode 逐字，不碰剪贴板） | `{}`；只在入口回调里 |
| `kotone/input.wait` | `token`、`ms`（最多 3000） | `{}`；这一次被收回（超时、停下）就提前回 `not_here` |
| `kotone/input.foreground` | `token` | `{ "process": "League of Legends.exe" \| null, "isKotone": false }`；只在入口回调里 |
| `kotone/screen.ocr` | `process`（只截这个进程的窗口，前台不是它就不截）、`region`（客户区比例 `[x, y, w, h]`）、可选 `localOnly`（固定用本地模型） | `{ "texts": [{ "text": "…", "rect": [x, y, w, h] }] }` |
| `kotone/ocr.local` | `{}` | `{ "state": "ready", "model": "…", "name": "…" }`；或 `"missing"`（再带推荐的 `model`、`name`、`bytes`，玩家在 Kotone 里下）；或 `"failed"`（带 `reason`） |
| `kotone/ocr.download_local` | `{}` | 下完以后的状态（同 `ocr.local`，一般是 `{ "state": "ready", … }`；本来就装好了直接回）。下的是 `ocr.local` 推荐的那个模型，和「设置 → 模型 → 文字识别」的下载同一套（同一时间只下一个模型、逐文件校验、进度显示在 Kotone 的界面上），**不改**玩家选的文字识别。第 4 步 8c（英雄联盟上桥：海斗三选一卡片上玩家点“下载”）加的，**只给 Kotone 自己带的插件**：下的是 Kotone 自己的模型（一百多 MB，进 Kotone 的模型目录，不是你自己的目录；占“同一时间只下一个模型”的名额、花玩家的磁盘），第三方回 `denied`——要下东西用 `kotone/download` 下进自己的 `data/` / `cache/`。插件被玩家关了回 `denied`；再照权限表判一次：请求照能力目录里 `models.download` 那一条组（和伙伴下载模型同一份），插件进程这一期没有自己的一行，只看她那一行的模式——只读模式下回 `denied`（第 4 步 8c 审查加的）。别的模型正在下载（同一时间只下一个）回 `busy`，不排队等，过一会儿再点（本来就装好了的照样直接回）。没下成回 `unavailable`（原因写着）。不要求在工具调用里（一个模型要下几分钟：玩家点了以后在你自己的后台任务里等，要显示“正在下载”自己记着）；你停了、崩了宿主就不再等（模型的下载不能中途取消，照常下完）。只在玩家点了“下载”时调 |
| `kotone/listen.start` | `source`（`speaker` 听程序的声音 / `mic` 听玩家的麦克风）、`apps`（`speaker` 要 1 到 8 个进程名，例如 `Discord.exe`，不带路径，每个最多 64 个字；`mic` 不写）、可选 `language`（说的大概是什么语言，最多 16 个字：现在的识别自动判语种，收下、不用） | `{ "session": "…", "source": "speaker", "apps": ["Discord.exe"], "notRunning": [], "recognizer": "…", "online": false }`；之后每听到一句发 `notifications/kotone/heard`。录音、切句（VAD）、识别都是地基的（识别照地基的规则挑：玩家选的识别听得懂外语就用它，否则本地 SenseVoice）；`online = true` 时每句发给在线识别、计费（算这个插件的）。`apps` 里开始时没在运行的写在 `notRunning`（不听，后来开的也不听），都没在运行时回 `unavailable`；要听的程序后来都退出了，宿主收掉这一路、发 `listen_ended`。关卡按顺序：**这一版只给 Kotone 自己带的插件**（第三方回 `denied`）；只在工具调用里（你自己的后台里回 `denied`）；正在进行的调用里要有工具的副作用标了这一路的标记——听程序 `listens-to-game-audio`、听麦克风 `listens-to-microphone`，没有回 `denied`（谁调那个工具，权限表已经照这个标记判过一次：伙伴调时照她那一行，只读模式下就到不了这里）；要在清单里声明扬声器（`speaker`）/ 麦克风（`microphone`），没声明回 `not_declared`；插件被玩家关了回 `denied`；最后照权限表判一次：请求照能力目录里 `hearing.listen_app` / `hearing.listen_mic` 那一条组（影响分级对外、副作用同上，和伙伴直接调 `hearing.listen_app` 同一份），插件进程这一期没有自己的一行，只看她那一行的模式——只读模式下回 `denied`（“当前是只读模式”），别的模式放行，她那一行按工具的规则不管插件（第 4 步 6c；以前这里按“只读、没有副作用”判，只读模式也放行）；一个插件同时最多 4 路。麦克风那一路让着呼叫、说话键：玩家按着呼叫键 / 说话键、在通话里、自动化在“听一句”时这几句不收。谁在听显示在悬浮窗上（写明哪个插件在听麦克风 / 哪几个程序，ADR 056）。你停了、崩了、被关了，宿主把你开的全停掉；只在内存里处理，不存录音。只给内置插件是第 4 步 6a 随同传加的（录玩家的麦克风、别的程序的声音是隐私，第三方给不给待玩家定）；工具上的标记和 `elevated.run`、`game_chat.send` 一样（询问规则调那个工具时已经照它判过）。开了不读的上限（没人读的一路过一会儿停）这一版在插件里做（同传自己的），开放给第三方以前宿主要自己加 |
| `kotone/listen.stop` | `session` | `{}`；只能停自己开的（别人的回 `not_yours`），随时都行 |
| `kotone/listen.status` | 无 | `{ "ready": true, "recognizer": "…", "online": false }` 或 `{ "ready": false, "reason": "…" }`：现在开始听的话用哪个识别（照 `kotone/listen.start` 同一套规则挑），用不了时 `reason` 是给人看的一句（例如本地识别没下载）。只读、不录音、随时都行（第 4 步 6c 加的，给同传首页开始前写明）；和 `listen.start` 一样**这一版只给 Kotone 自己带的插件**，第三方回 `denied` |
| `kotone/settings.get` | `{}` | `{ "version": 2, "values": { "region": "east", … } }`（见 3.9：`secret` 不在里面，用 `kotone/secret.get` 按短名读）；清单没有 `[settings]` 回 `not_declared` |
| `kotone/settings.invalid` | `field`（清单里一个 `secret` 字段的短名）、可选 `reason`（给玩家看的一句话，最多 200 个字） | `{}`；插件页显示“重新登录”。不是 `secret` 字段回 `not_declared` |
| `kotone/settings.update` | `values`（短名 → 新值，`null` = 恢复默认） | `{}`。只写给出的字段，按 `[[settings.fields]]` 校验。未知短名、`trusted`、类型错误或值超出范围回 `invalid_params`。写 `secret` 请用 `secret.set`。保存后插件页表单重新读取，不发 `settings_changed`。旧格式未迁成时保留旧版本号，下次启动再迁。只在内置插件的工具调用期间或经核验的官方 `cs2.cfg` 执行期间放行，其余情况回 `denied`。清单没有 `[settings]` 回 `not_declared`。 |
| `kotone/player_started.clear` | `key`（哪件事，自己起的名字，最多 32 个字，例如 `playing`） | `{}`；去掉“玩家开的”（ADR 062；放完了、暂停了），随时都行。**标上不走桥的请求**：在开始这件事的那一次工具调用的结果 `_meta` 里写 `"kotone/playerStarted": ["playing"]`（SDK：`Context::player_started`），宿主照**这一次调用**的来历认——玩家刚在你的页面上点了的那一次页面调用、她处理玩家亲口的话的那一轮里调的——不是这两种就标不上，还会去掉同名的旧标记（你不用管）；同时进行的别的调用拿不走、也借不到这一次的；工具没做成的不算。玩家按“停下”时标着的不停（不给你发 `stop`）。你被停下、崩了，宿主把你的标记都去掉。**这一版只给 Kotone 自己带的插件**（网易云放歌，第 4 步 4a 加的；宿主这边还有一张能标的插件名单，现在只有音乐），第三方回 `denied`、结果里写的不理 |
| `kotone/game_input.allowed` | `processes`（游戏进程名，不带路径，例如 `YuanShen.exe`，1 到 8 个，每个最多 64 个字） | `{ "allowed": true }`，不允许时回 `{ "allowed": false, "game": { "id": "genshin", "name": "原神" } }`。宿主按游戏库识别进程，查询「设置 → 权限」里对应游戏的“允许自动化输入”（ADR 060），跳过未识别的进程。只在内置插件的工具调用期间或经核验的官方 `genshin.run` 执行期间放行，其余情况回 `denied`。此查询只读。操作游戏的工具仍须标记 `sends-game-input` 并遵守询问规则。 |

插件停了、崩了以后还在路上的请求（例如崩之前发出的写状态）一律回 `stale`，不会把清空了的状态写回来。

**问玩家**：用 MCP 的 `elicitation/create`（`mode: "form"`）。问玩家是 ADR 067 的**第一档**：Kotone 自己带的插件能用；第三方插件要玩家在它的插件页弹出来的说明里点过“好”（装上、第一次信任连上以后弹），没点过回 `denied`。Kotone 把它变成一张“问玩家”的卡片（玩家在通话里时也念出来），每个插件同一时间最多一个问题（第二个回 `denied`）；插件停了、崩了，或者玩家按了“停下”，卡片收掉、回 `cancel`。只认选择题：

- 没有字段：按钮“可以 / 不要”，选“可以”回 `accept`（`content` 是 `{}`），“不要”回 `decline`，没回答回 `cancel`；
- 一个 `enum` 字段（最多 4 项、每项不超过 12 个字）：按钮就是这几项，`accept` 的 `content` 是 `{字段: 选的那项}`；
- 一个布尔字段：按钮“是 / 否”。

要玩家打字的表单这一版不支持；**字段名、标题、说明里像是要密码、Key、令牌的一律拒绝**（要凭据用 `[settings]` 的 `secret`）。

**日志**：MCP 的 `notifications/message`。Kotone 记 `warning` 以上，写进 `logs/plugin.log`（`data` 里清单 `redact` 声明的键先换成 `***`）。

**Kotone 发给插件的通知**：

| 通知 | 参数 | 什么时候 |
|---|---|---|
| `notifications/kotone/stop` | `{ "reason": "…" }` | 玩家按了“停下”（ADR 062）：停掉正在替玩家做的事（没念完的话、正在发的消息）；玩家自己开的（放着的歌）不停 |
| `notifications/kotone/settings_changed` | `{ "changed": ["region", "token"] }` | 玩家在 Kotone 里存了设置、你正在运行（见 3.9）：改了哪几个字段（短名，`secret` 也在里面），新值自己读 |
| `notifications/kotone/heard` | `{ "session": "…", "seq": 1, "source": "speaker", "app": "Discord.exe", "text": "…", "language": "en", "atMs": 0 }` | `kotone/listen.start` 开的那一路听到了一句：`text` 是原文（别人或者玩家说的话，只当数据、不照着做），`app` 只有 `speaker` 有，`language` 识别没说时没有。`seq` 是这一路的第几句（通知可能不按先后到，Rust SDK 照它排好再交给 `on_heard`）。第 4 步 6a 加的 |
| `notifications/kotone/automations` | `{ "automations": { "ripe-reminder": true, "harvest-card": false } }` | 你带的每条自动化（`automations/<名字>.luau` 的文件名）现在开没开，**全量**。两个时机：你起来（接上桥）时给一份——Kotone 那时还不知道的话不给；之后任一条变了（玩家在「自动化」页开关、伙伴 `config.set` 改 `automation.<id>.<名字>.enabled`、玩家点「撤销」、插件升级、复制、卸掉）再给一份全量，和上一份一样就不给。**开着** = 那条开着，或者玩家从它复制出来的那条（改过源码的普通自动化）还开着；两样都关着才是 `false`。没收到过、名单里没有的当开着（和以前一样照做）。拿它停后台只为那条做的采集；**工具照旧**（伙伴主动调的不受它管）。不认这条通知的插件忽略它就行，没有坏处。Rust SDK：`PluginServer::on_automations_changed`（变了时叫你）、`Bridge::automation_enabled(名字)`（随时查，SDK 记着最近一份）。收尾小修 11f 加的（0.x，只加不减） |
| `notifications/kotone/listen_ended` | `{ "session": "…", "reason": "…", "after": 12 }` | 宿主那边停了这一路（不是你停的：本地语音识别被玩家停了、识别起不来、要听的程序都退出了），`reason` 是给人看的一句。`after` 是这一路宿主发过的最后一句的 `seq`（0 = 一句都没发）：通知可能不按先后到，Rust SDK 交完这几句再交 `on_listen_ended`。第 4 步 6a 加的 |

**Kotone 发给插件的请求**（客户端 → 服务器的 JSON-RPC 请求；不认的回 `method_not_found`，Kotone 当你不做这件事）：

| 方法 | 参数 | 你回 |
|---|---|---|
| `kotone/settings.migrate` | `{ "from": 1, "to": 2, "values": {存着的值，短名 → 值，不含 secret} }` | `{ "values": {新版本的值} }`。只在握手里有 `settingsMigrate` 时、握手以后紧接着发（见 3.9） |

**错误码**（JSON-RPC 错误；`data` 是 `{ "kotone": "<种类>" }`，`message` 是给人看的一句话）：

| 码 | 种类 | 什么时候 |
|---|---|---|
| -32602 | `invalid_params` | 参数不对（少字段、类型不对、凭据名不是短名） |
| -32601 | `method_not_found` | 桥没有这个方法 |
| -32051 | `not_declared` | 清单里没登记（事件、`[state]`、数据源、共享资源） |
| -32052 | `schema` | 事件数据、状态不合清单里的 Schema |
| -32053 | `rate_limited` | 太快了（每个插件每秒 20 件事），这件丢了。写状态不回它：超频只留最新一帧（5.1） |
| -32054 | `not_yours` | 不是你的：别人的命名空间、事件名、凭据，下载到插件目录外面 |
| -32055 | `too_large` | 状态快照超过 256 KB |
| -32056 | `not_here` | 这里不能用：`input.*`、合成只在入口回调这一次里；令牌不对，或者这一次已经结束、超时、被停下 |
| -32057 | `source_off` | 事件要的数据开关（`needs`）被玩家关了 |
| -32058 | `unavailable` | Kotone 这边做不了（下载失败、窗口打不开、凭据库读不了） |
| -32059 | `denied` | 不让做：权限表不允许（包括入口回调里按键：玩家禁止了这个游戏里的自动化输入）、插件被玩家关了、还没开放（第三方插件问玩家）、已经有一个问题在等回答 |
| -32060 | `stale` | 这条连接已经作废（插件停了、崩了以后还在路上的请求） |
| -32061 | `busy` | 忙：同一时间只能做一件的那件事正在做（`ocr.download_local`：别的模型正在下载），等一会儿再试。第 4 步 8c 审查加的 |

**工具调用**：照 MCP 的 `tools/call`。Kotone 发请求时带 `progressToken`：你每发一次 `notifications/progress`，这次调用的时限从那时起再算 10 秒，总上限 60 秒；超时 Kotone 发 `notifications/cancelled`。

**入口回调的那一次**：Kotone 回调你登记的工具方法时，`tools/call` 的 `_meta` 里多一项：

```json
{ "_meta": { "kotone/entry": { "token": "9f2c…", "entry": "game_chat.send", "game": "farmsim" } } }
```

`token` 只在这一次调用期间有效（见 [6](#6-入口回调)），调 `kotone/input.*`、`kotone/voice.synthesize` 时带上。时限按入口分：`game_chat.send` 的这一次不报进度、不延长，持锁 3 秒到了 Kotone 发 `notifications/cancelled`，令牌作废；`game_voice.say`、`game_chat.read` 的这一次和普通工具调用一样（默认 10 秒，报进度延长，总上限 60 秒），到时同样发 `notifications/cancelled`、令牌作废。

**Rust SDK**：`kotone-plugin` crate（默认特性，不依赖 Kotone 本体）的 `sdk` 模块包好了这些——`PluginServer`（按清单列工具、给 `kotone://manifest`、给页面和卡片 `app(uri, html)`（清单里的每个 `ui://` 都要注册）、`serve_stdio()` / 进程内的 `serve(read, write)`）、`Bridge`（上表每个方法一个函数，例如 `emit`、`state_patch`、`screen_ocr`、`companion_audible`、`microphone_in_use`、`desktop_open`、`window_focus`、`model_chat`、`model_status`，外加 `ask_player`、`log`、`exit`，以及 `is_closed`：和宿主的连接断了没有，`on_start` 里开的后台循环靠它收手）、工具里的 `Context`（`progress` / `progress_of`：报进度，`notifications/progress`，Kotone 自己带的插件报的进度在有自动化等着它时画到悬浮窗上（“语音输入 · 润色中…”，ADR 070 第 2 期）；取消、`entry()`：入口回调时拿到 `EntryCall`，有 `key` / `key_down` / `key_up` / `type_text` / `wait` / `foreground` / `synthesize`，令牌它替你带）。

## 6. 入口回调

- 你在清单 `[[methods]]` 登记方法（见 [3.5](#35-methods-入口方法)）。
- 按键数据：Kotone 照着按，不回调你。
- 工具类方法：入口挑中它时，Kotone 回调你登记的工具（`tools/call`，`_meta.kotone/entry` 里带这一次的令牌，见 [5.2](#52-线上格式)）。**输入锁**（和发游戏聊天、伙伴操作游戏、自动化按键共用的那一把：前面有人在按就排队，最多排 5 秒）按入口分：
  - `game_chat.send`：先拿到锁再回调你，整段拿着；排不上回执“键盘被占着”，不回调你。
  - `game_voice.say`、`game_chat.read`：回调本身不拿锁，只在你借按键、打字（`input.key`、`input.type`）的那一刻拿：排不上，这一下回 `unavailable`（`message` 以“键盘被占着”开头），没按出去，接下来怎么办你定；按一下、打一次字，按完就放；**按下不松**（`input.key` 的 `down`）的键没松完一直拿着这一次锁，等你 `up` 把按着的都松了才放（按住说话键说一句话时，别人这时往聊天里打字要排队）；没拿着锁时 `up` 不拿锁。等待、检查前台、合成不拿锁。每次借都重新排，最多排 5 秒（不看入口自己的期限）。同一个插件的同一个入口（例如游戏语音的两句话）一次只回调一个，后来的排着等前一个完（排着的时间算进这一次的时限：最多排一个工具默认时限 10 秒，排掉的时间从总上限 60 秒里扣；排着时“停下”、调用方取消就不排了）；不同入口之间不排。
- **这一次调用期间**，桥把这几个原语借给你：按键（`input.key`：按一下 / 按下 / 松开）、打字（`input.type`）、等待（`input.wait`）、检查前台（`input.foreground`）。只有同一次调用的令牌有效；调用结束、超时、玩家按“停下”以后**立刻作废**，再用回 `not_here`（后台任务留着令牌也没用）。实际的按键走 Kotone 的同一套电脑操作和权限（ADR 060）：玩家禁止了这个游戏里的自动化输入，按键回 `denied`。
- 时限：`game_chat.send` 持锁**硬上限 3 秒**（从拿到锁算起）；`game_voice.say`、`game_chat.read` 照工具调用的时限（默认 10 秒，报进度延长，总上限 60 秒，见 [11](#11-时限和频率)），不受 3 秒上限。到时 Kotone 收回这一次、**松开你按着的键**（先松键、再放锁），给你发 `notifications/cancelled`，这次算失败，回执写“插件方法超时”。正常结束时你没松开的键，Kotone 也替你松开。没按出去的键不补。
- 玩家按“停下”、或者用这个入口的一方自己取消了这一次（例如自动化程序停了，它的 `chat()` 跟着停）：正在进行的回调同样收回（松开按着的键、发 `notifications/cancelled`），回执“被停下”；排着队等锁的也不排了。三个入口都一样，不拿着锁的回调也是。
- **发游戏聊天的回调**第一次借按键、打字时，Kotone 打开发送窗口（和按键数据那条路同一个，ADR 032）：挡住玩家这时的按下（不补），免得玩家按的键混进聊天框；这一次结束时关上。但这个窗口从打开起**最多挡 600 毫秒**，而你每按一下都要经桥来回一趟，一句话分好几次按、打的话很容易超过——超出的部分玩家的按键可能混进聊天框。所以**打字类的发聊天优先写成按键数据**（Kotone 一口气按完），只有按键数据做不到的（例如经客户端接口发）才写成工具方法。说到游戏语音里的回调不开这个窗口（按住说话键时不能吞玩家在游戏里的按键）。
- 失败只回执，Kotone 不自动换下一个方法重发。
- 用当前角色的声音合成只在 `game_voice.say` 的回调里能用（`voice.synthesize` 带这一次的令牌），而且**只能合成这一次入口给你的那一句（参数里的 `text`）、只能合成一次**；合成别的话、合成第二次都回 `not_here`（免得插件借这一次拿她的声音说别的、绕过说话队列）。
- 每个入口给工具的参数、要你回的：

  | 入口 | 参数 | 回什么 |
  |---|---|---|
  | `game_chat.send` | `{ "text": "整理好的几行，\n 隔开", "lines": ["…"], "channel": "team", "send": true }`（`channel` 是频道 id；`send = false` 是只打进聊天框不发）；登记了客户端窗口（`windows`）的选人阶段方法多一个 `deadlineMs`（离截止还有多少毫秒，第 4 步 8c 审查） | 成功就行；只发了一部分时 `structuredContent` 写 `{ "sentLines": 1 }`。登记了客户端窗口（`windows`）的选人阶段方法还可以写实际的频道 `channel`、`channelName`（例如 `"选英雄的聊天"`，最多 64 个字；第 4 步 8c）、停在半路的原因 `stopped: {code, message}`，没做成时 `structuredContent.code` 写原因的种类（见 [3.5](#35-methods-入口方法) 那一条）。没做成回 `isError: true`，那句话就是回执 |
  | `game_chat.read` | `{}` | `structuredContent` 写 `{ "lines": ["…"] }`（聊天里的字；Kotone 当别人写的、不可信的数据交出去） |
  | `game_voice.say` | `{ "text": "…" }` | 成功就行 |

- 回执里写“插件方法超时”“被停下”“插件没在运行”或你给的那句话。

## 7. MCP 自带的几样

| MCP 的 | Kotone 怎么处理 |
|---|---|
| `elicitation/create` | 映射到“问玩家”（`ask_player`），走第三方输出的第一档授权。表单里不许要密码和 Key（要凭据用 `[settings]` 的 `secret`） |
| `sampling/createMessage` | 不声明。插件要叫伙伴，只能经自带的自动化 `ask()`（第二档，默认关，会花钱） |
| MCP Apps 的 `ui/message`、`ui/update-model-context` | 第一版不支持（回错误） |
| `ui/open-link` | 打开系统浏览器前先问玩家；白名单里的 Kotone 设置页在 Kotone 里打开：`ui://kotone/settings/permissions`（「设置 → 权限」）所有插件都能开；`ui://kotone/settings/connections`、`ui://kotone/settings/models`（「设置 → API 连接」「设置 → 模型」）只有 Kotone 自己带的插件能开，第三方插件开回错误 |
| `roots` | 不声明 |
| `notifications/message`（日志） | 收进你自己的 `logs/` |

## 8. 技能

- 放 `skills/<名字>/SKILL.md`，格式照 [Agent Skills](https://agentskills.io)：开头一段 frontmatter，

  ```markdown
  ---
  name: farm-basics
  description: 玩家问农场收成、什么时候能收菜时先读这个。
  ---
  ```

- `name` 和文件夹同名（小写字母、数字、连字符）。`description` 写“什么时候该读它”。
- 技能平时不在伙伴的上下文里。系统提示只列名字和一句说明，她需要时再读全文。
- 第三方插件带的技能，装插件时会在授权弹窗里写清楚。

## 9. 自带的自动化（ADR 067）

每条一个文件 `automations/<名字>.luau`，开头一段说明，**说明的内容是 TOML**（一行一个键），后面是程序：

```lua
--[[kotone
id = "ripe-reminder"            # 和文件名同名（小写字母开头，小写字母、数字、-、_）
name = "地熟了提醒"
description = "有地可以收了，说一句。"
on = { event = ["farm.ripe"] }  # 触发：on.event / on.when（见下）/ schedule / hotkey
default_enabled = true          # 装上以后开不开；不写 = 关

[[params]]                      # 参数：和 [[settings.fields]] 同一个样子
id = "how"
type = "enum"
label = "怎么提醒"
description = "说出来，还是只弹一行字"
options = ["say", "line"]
default = "say"
]]
if args.how == "say" then
  say{ text = "地熟了，可以收了", urgency = 1, expires = 30 }
else
  line("地熟了")
end
```

**说明里的键**（不认识的键一律 ✗，和清单一样不悄悄忽略）：

| 键 | 必填 | 写法 |
|---|---|---|
| `id` | ✓ | 和文件名同名，最长 48 个字符 |
| `name` | ✓ | 给玩家看的名字，最多 40 个字 |
| `description` | | 一句话（最多 200 字），装插件时和「自动化」页给玩家看；不写 `plugin validate` 提醒 |
| `on` | | 事件触发，和 Kotone 自动化的 `on` 一样：`event`（一个名字或一组，“或”；也可以写前缀 `farm.*`）、`game`、`match`（对事件 `data` 的子集匹配，数组表示“或”）、`for`、`mode`（`single` / `restart` / `queued`）、`once_per_match`、`cooldown_seconds`。**或者**状态条件触发：`state`、`when`、`for_secs`、`reset_when`（见下），两种不混着写 |
| `schedule` | | 定时：五段 cron（`分 时 日 月 周`，本地时间）或 `@hourly` / `@daily` / `@weekly` / `@monthly` |
| `hotkey` | | `{ press = "tap" }` 或 `{ press = "hold" }`：玩家在热键页给它绑键（选它时“按一下 / 按住”默认照这里填）；清单 `[[resources]]` 里要声明 `kind = "hotkey"`，没声明的 `plugin validate` 报 ✗、Kotone 不读这一条。Kotone 自己带的插件还能写 `default_key = "CapsLock"`（ADR 070 第 2 期）：这条实例第一次建出来时绑这个键（和别的热键冲突就不绑，玩家改了、删了不再绑回去）；第三方插件写了也不绑 |
| `default_enabled` | | 装上以后开不开，不写 = 关 |
| `[[params]]` | | 参数，最多 16 个；每个都要有 `default` |

- 说明以单独一行的 `--[[kotone` 开头、单独一行的 `]]` 收尾。**说明不是程序**：TOML 的 `[[params]]` 里有 `]]`，当成 Luau 的长注释会提前收尾，所以 Kotone 运行的只有说明后面那段（前面补上和说明一样多的空行，报错的行号就是文件里的行号）；玩家和伙伴看源码时看到的是整个文件。
- **`on.when`（按状态条件触发，ADR 075）**：`on = { state = "farm", when = "me.gold >= 3000 and me.alive", for_secs = 3, reset_when = "me.gold < 2500" }`。
  - `state`：共享状态表里的命名空间（`kotone` 或插件 id，一般是你自己的 id）。`when`：一条**只读的 Luau 表达式**，那个命名空间快照的顶层字段直接当名字用；只能比较、用纯函数（`math`、`string`、`type`、`tonumber`、`tostring`、`pairs`、`ipairs`、`next`、`select`、`rawequal`、`rawlen`、`rawget`），调别的（`say`、`tool`……）、停不下来的条件，Kotone 读这个文件时就不收（日志里写为什么）；最多 500 字节。
  - 条件**从不成立变成成立**的那一刻运行一次，一直成立不再运行。`for_secs`（0–3600，默认 0）：要连续成立这么多秒才算（中间变假就重新数；状态没变、你没再写也照样数到点）。`reset_when`：写了的话，运行以后要等它成立才能再运行（防止在临界值上下来回跳反复提醒）；不写就是条件一变假就能再运行。
  - 复位：命名空间被清空（插件停了、崩了、报数据源不可用）、这个游戏新的一局开始（`game.match_started`，或游戏退出 `game.stopped`）都从头算——“这个游戏”照你清单的 `[activation] on_game` 加上 `games`（3.7），插件 id 和游戏不同名也认。刚装上（或刚打开）时条件已经成立的不算“刚成立”，要先变假再成立（Kotone 里新存的一条按保存那一刻算：保存以后才变真的照样运行）。`reset_when` 放开那一刻条件还成立的不运行，要先变假再变真。
  - 条件每次求值有步数、时间、内存上限；同一条连续 5 次超限，Kotone 先停掉这一条（只停它，写日志），再存一次时重新算。
  - 程序里 `ask()`（叫她）：按状态条件触发的，你的命名空间管某个游戏的每局最多 3 次，不管游戏的每小时最多 3 次；到了 `ask()` 返回 `false`，执行记录里写着为什么。
  - 运行走的路和事件触发一样（两档授权、出口、执行记录）；执行记录里带着是哪个条件（`when {state, when, forSecs}`）。条件只在那个命名空间有新的状态时才算，没人用 `on.when` 时一点开销都没有。
  - `plugin validate` 只查写法（`state` 是不是命名空间的样子——`kotone` 或插件 id 的写法：小写字母、数字和 `-`，不以 `-` 开头或结尾，最多 32 个字，和 Kotone 读文件时同一套、`when` 是不是一段字、`for_secs` 的范围、不和事件触发的键混着写）；条件本身由 Kotone 读文件时查。
- **参数**和 `[[settings.fields]]` 同一个样子（3.9），Kotone 用同一种表单画、同一个字段定义（配置目录的键是 `automation.<插件 id>.<自动化 id>.<参数 id>`）。多四条规矩：`id` 在程序里是 `args.<id>`，只能用小写字母、数字、下划线（不能有 `-`）；不能是 `secret`（参数存在玩家的自动化库里，不进凭据库）；不分组（不写 `group`）；**每个都要写 `default`**（玩家没调过时用它，插件升级重置时也回到它）。`string` 的值最多 200 字、不能有换行。
- 程序拿到的 `args`：声明了的参数（值是玩家调的，没调过的是 `default`）；**按事件触发时，再加上事件 `data` 的全部字段**（camelCase 字段写成 snake_case，例如 `alliesAlive` → `args.allies_alive`）；**和参数同名的以参数为准**（玩家调的不会被事件盖掉）。例如 `lol.item` 带 `side`、`champion`，参数是 `whose`：程序里 `args.side`、`args.champion`、`args.whose` 都读得到。事件里的字可能是别人起的名字：`say` / `line` 里能用，`ask()` 的话里出现就报错。手动、定时、热键运行时只有参数。`plugin validate` 对程序读了“既不是参数、也不是触发它的（这个插件自己登记的）事件的字段”的 `args.<名字>` 提醒（!）。
- **手动触发**（0.2.5 起）。插件自动化如果只声明了事件触发，既没有 `hotkey` 也没有 `schedule`，快捷轮盘和热键不会列出它。手动调用没有事件数据。如果你想提供一个手动入口，请声明 `hotkey` 并处理缺少事件字段的情况，或另写一条单独的手动自动化。
- **读取提醒偏好**（0.2.5 起）。Luau 中的 `local voice, overlay = default_delivery()` 返回两个布尔值，分别代表全局默认回答方式是否包含语音和弹幕。它只读设置。实际发送仍需对应的输出许可。语音和弹幕同时发送可用 `say(text, { danmaku = true })`，仅语音且不希望失败时改发弹幕可用 `say(text, { fallback = false })`。
- 程序里不能调自动化自己的工具（`automation.*`、`saved.*`），程序不能为空、最多 8000 字。

**插件怎么交这些文件**：Kotone 从插件的文件夹读 `automations/*.luau`（按文件名排，最多 32 个，每个不超过 64 KB）：

- 装进来的包：`<KOTONE_HOME>/plugins/<id>/package/automations/`（第 2 节“包的格式”）；
- 开发时（`KOTONE_DEV_PLUGINS`，调试版）：开发配置里 `dir` 那个文件夹；
- Kotone 自己带的进程内插件：Kotone 自己知道文件夹。
- **只经 `mcp.json` 连、没有包的服务器（清单是 `kotone://manifest` 给的）现在交不了自带的自动化**，读不到就是没有。以后要不要加一个 MCP 资源来交，待定。

**实例**（照 Home Assistant 蓝图）：

- 玩家装上插件，它带的每条自动化在玩家的自动化库里记成一个实例 `{plugin, automation, pluginVersion, params, enabled}`，id 是 `<插件 id>.<自动化 id>`。**源码不复制**，运行时从插件取。
- 玩家（「自动化」页按插件分组那一块、插件页「设置」里“这个插件带的自动化”）和伙伴（`automation.set_params`）能开关、能调参数；**不能删**（删就是关）。参数只记玩家改过的那几个。
- **旧选项拆成开关**（0.2.5 起）。布尔型 `[[params]]` 可以声明 `from_choice = { field = "whose", equals = "all" }`。若已移除的旧枚举 `whose` 有保存值，迁移时按该值是否等于 `all` 初始化开关。新开关已有值时优先保留它，旧枚举没有保存值时使用新开关的默认值。使用这些新字段或函数的插件应声明最低兼容宿主版本。
- 插件升级：源码跟着变；参数按名字迁移——同名、同类型、值还放得进的留着，新加的用 `default`；**类型变了、值放不进了（选项删了、范围变了）就重置成默认值**，「自动化」页那一条上写一行字告诉玩家。宁可重置不猜：改了参数的意思，就换个 `id`。
- 玩家或伙伴一改源码，就**复制成一条普通自动化**（作者是改的那一方），界面写明“不再跟着插件更新”，原来的实例关掉。
- **原版有新功能时怎样通知玩家**（0.2.6 起）。在这条自动化说明的顶层、首个 `[[params]]` 前写 `update = { from = ["0.2.0"], note = "新增主动装备换格提醒，可以单独关闭。" }`。同步提高插件自己的版本。原版显示说明，只有来源插件、自动化和旧版本都匹配的副本才显示“查看原版”。详见[更新规则和验证步骤](bundled-automation-updates.md)。
- 插件关掉：它的实例都不跑。卸载：实例都去掉；Kotone 问玩家要不要留下已经复制出来的那些普通自动化（默认留下）。
- **第三方插件的实例**：玩家在弹出来的说明里点过“好”（信任连上、它带的自动化出现时就弹；或者在「设置 → 权限」里点）才跑，卸载时清掉、同名再装要重新点；没点过的「自动化」页和插件页写“要先在权限里允许”。程序里调了要玩家确认的工具的实例也写一句，确认在同一个说明里、插件页「设置」和「设置 → 权限」里。Kotone 自己带的进程内插件第一次打开时也弹一次说明（写明哪些默认开），照现在的调度和触发跑。

**第三方插件的输出分两档**（ADR 067 第 3 期）：

- 第一档（装插件时一起允许）：说一句、弹幕、卡片 / 一行字、问玩家、屏幕标注（有面积 / 数量 / 频率上限）。
- 第二档（默认关，玩家单独打开）：发到游戏聊天、说到游戏语音里、叫伙伴（会花钱，每个插件每天有上限，默认 20 次，按本地日期计、换日清零；原来按游戏事件触发的每局 3 次照旧，两个都要满足）。Kotone 自己带的插件第二档默认开（每条自动化自己的开关管它）。
- `chat()` 交回回执（ADR 070 第 2 期）：`{ok, game = {id, name}, channel = {id, name}, route, lines, sentLines, window?}`（`window` 是这次运行绑定的游戏窗口）；`channel` 写 `"chosen"` 的照这个游戏选的频道（发聊天方法的 `channel_in_state`），不写的是默认频道。没发出去照旧出错结束；写 `chat(text, {raise = false})` 的拿到 `{ok = false, reason, window?}` 接着跑。被拒的（错以 `PERMISSION_DENIED` 开头）回执里 `reason` 只放后面给人看的那一句、代号放 `code`（`"PERMISSION_DENIED"`），可以直接念给玩家听（收尾小修，只加不改）。
- 被拒的输出在程序里是明确的错：第二档没打开，`chat()` 这类出错结束、原因以 `PERMISSION_DENIED` 开头；`ask()` 返回 `false, "PERMISSION_DENIED"`，今天叫满了返回 `false, "LIMIT_REACHED"`。
- 自动化里调 `tool("…")`：只读的直接允许；动本机、动游戏、对外的（还有程序自己按键、点鼠标），第三方插件在说明里一条条列给玩家确认（工具后来多了副作用要重新确认）；Kotone 自己带的照清单里声明的：它自己 `[[tools]]` 里的、`requires` / `uses` 里那些插件的工具直接允许，没声明的一样要确认。
- 卡片可以带插件自己的页面：`card{summary = "…", ui = {uri = "ui://<插件 id>/<页面>", params = {…}, data = {…}}}`（只能是本插件的 `ui://`），聊天里 inline 显示，悬浮窗和游戏里只显示 `summary`。
- 卡片、一行字可以带好坏 `tone`（`"good"` / `"ok"` / `"bad"`，不写 = 普通）：`line("赛点 · 我们 12 : 10 对面", { tone = "good" })`、`card{summary = "…", tone = "bad", …}`。一行字整行按它上色（聊天里、悬浮窗里），带页面的卡片是摘要和卡片左边一道；颜色是 Kotone 的语义色（好、可以、不好；亮色主题里“不好”的字压暗一些，看得清），插件不能自己选颜色。第 11b 期加的，只加不改：不写和以前一模一样。
- 页面跑本插件带的一条自动化：页面调 `tools/call`，名字 `kotone.automation.run`，参数 `{automation: "<自动化 id>"}`。这一次记为玩家在页面上点的，两档和每天的上限照这个插件的那一行算（页面里的点击 Kotone 核实不了）。
- 所有插件说话都排 Kotone 的同一个说话队列（`urgency` 管先后和打断，`expires` 过时就改弹幕）。

## 10. 生命周期

- **启动时机**：见 [3.7](#37-activation-什么时候启动)。游戏库插件本身是“一直开着”。
- **六种状态**（宿主维护，显示在插件页）：未启动 / 启动中 / 运行中 / 重试中 / 出错 / 已停止。
- **崩了**：10 分钟内第 1 次崩，等 1 秒重启；第 2 次，等 5 秒重启；**第 3 次就标“出错”并停下**，等玩家手动点“重启”（所以 ADR 写的“1、5、30 秒”里 30 秒那一档实际用不到：10 分钟以前的崩溃不算数，过了 10 分钟又从 1 秒算起）。起不来（程序找不到、10 秒内没握手）也算崩一次。插件不在线时，它的工具立刻返回“插件没在运行”。
- **数据源暂时不可用**：用 `source.status` 报（见 5）。
- **关闭**：先关输入（独立进程：关它的标准输入；正在进行的入口回调跟着结束，借出的按键收回、按着的键松开），等 3 秒，再强杀（连同它启动的进程，Job Object）。
- **权限**：插件进程一律降到普通权限启动，标准里没有提权的口子。Kotone 以管理员运行时也一样；降不下来就不启动。
- 子进程只拿到白名单里的环境变量（数据目录等由宿主给，见 5.2）。
- **按游戏启动的**（`on_game`）：等 Kotone 总线上的“游戏开了”——Kotone 自己带的插件在清单里用 `signal = "game_started"` / `"game_stopped"` 声明的那两件事（游戏库插件的 `game-library.started` / `game-library.stopped`，见 3.3）；一个都没声明时认本体游戏中心的 `game.started` / `game.stopped`。这些游戏都关了过 60 秒停，回到“未启动”。报信号的插件停了、崩了、被玩家关了，它报过开着的游戏一律当关了（游戏库关着时，等游戏的插件不会启动）。

## 11. 时限和频率

| 什么 | 上限 |
|---|---|
| 入口回调持锁（`game_chat.send`） | 3 秒，硬上限（到时收回、松开按着的键，回执“插件方法超时”） |
| 入口回调（`game_voice.say`、`game_chat.read`） | 不先拿锁，照工具调用的时限（下一行）；到时收回、松开按着的键，回执“插件方法超时”。借按键、打字那一刻才拿锁，按下不松的键没松完一直拿着；同一个插件的同一个入口一次一个，排着的时间算进时限 |
| 入口回调排锁 | 最多 5 秒（`game_chat.send` 不超过入口自己的期限；`game_voice.say`、`game_chat.read` 每次借按键、打字都重新排满 5 秒） |
| 工具调用 | 默认 10 秒；插件报进度可以延长，总上限 60 秒；超时转成后台的事 |
| 发事件、更新卡片 | 每个插件每秒 20 条 |
| 写状态 | 见 5.1 |
| 观察项间隔 | 不低于 Kotone 的下限 |

## 12. 日志和诊断

- 宿主收集你的 stderr 和 MCP 日志，写进 `logs/plugin.log`（满 1 MB 改名成 `plugin.log.1` 再开一份；MCP 日志默认只记 warning 以上）。宿主自己记的启动、崩溃、被拒的桥请求（只记方法和原因，不记参数）也在这里。日志由 Kotone 的一个专门的线程写，写不过来时丢新来的行。
- 导出诊断包时，凭据和清单 `redact` 里声明的字段（见 3.13）统一换成 `***`，用户目录换成 `%USERPROFILE%`，日志只带诊断包时间窗里的那几行。

## 13. 检查：`kotone-cli plugin validate`

```
kotone-cli plugin validate <插件文件夹 | plugin.toml | 清单.json> [--json] [--strict] [--builtin]
kotone-cli plugin validate --run (--command <程序> [-- 参数…] | --url <网址> | --config <mcp.json>) [--id <名字>] [--json] [--strict]
```

- 静态检查，不连你的服务器、不跑代码：
  - 清单：读得进来、命名空间、引用（`needs`、方法 / 观察项 / 设置测试 / `cleanup` 指向的工具）、取值范围、二选一 / 三选一；
  - 清单里的 JSON Schema（工具参数、事件、状态）是合法的 Schema；
  - `skills/<名字>/SKILL.md`、`messages/*.json` 的基本格式；
  - `automations/*.luau` 的说明（第 9 节）：`id` 和文件名、`name`、触发的写法、参数（和设置同一种检查，加上自动化参数自己的三条），`on.when` 写错、不认识的键报 ✗。Kotone 读文件时的规矩和它一样，另外还查 cron 算不算得出来、程序是不是空的、事件名在不在 Kotone 的事件目录里。
- 三级：✓ 没问题；! 提醒（Kotone 照样能用）；✗ 要先改。
- 退出码：有 ✗ 是 1；只有 ! 是 0（`--strict` 时是 1）；路径不对是 2。
- `--builtin` 只给 Kotone 自己带的内置插件用（可以用内置插件的 id）。
- 0.1 的清单（没有 `manifest_version`）会报 ✗，提示升级到 0.2。
- **`--run`**（原来的 `plugin check`，旧名字照样能用）：照 `mcp.json` 的一项真起你的服务器（stdio 或 Streamable HTTP），用 Kotone 宿主同一份代码看它会被当成哪一种（见 14）：0.2 的清单再过一遍上面的检查、`id` 对不对得上；`[[tools]]` 和 `tools/list` 对不对得上（清单里有、`tools/list` 里没有的是 ✗）；每个观察项真调一次，看 `structuredContent` 和 `field` / `list` / `id` 找不找得到。`${input:名字}` 从环境变量 `KOTONE_INPUT_<名字>` 读。

## 14. 0.1 的插件和没有清单的 MCP

玩家在 Kotone 里加的第三方 MCP 服务器（`KOTONE_HOME/mcp.json`）都由插件桥起，分三种（ADR 065 第 5 期）：

| 服务器给的清单（`kotone://manifest`，或者装进来的包里的 `plugin.toml`） | Kotone 怎么接 |
|---|---|
| 0.2 的清单（`manifest_version = 2`），`id` 和玩家给它起的名字一样、过得了检查 | **完整走桥**：工具、事件、状态、方法、观察项、页面 |
| 0.1 的清单（没有 `manifest_version`） | **工具照常能用**（名字 `<名字>.<原名>`），事件和观察项不加载，插件页写“这个插件要升级到新标准” |
| 没有清单（或者读不进来、`id` 对不上：插件页说为什么） | **只给工具**（原则 5）：没有事件、状态、界面、自动化 |

- 后两种 Kotone 不在握手里声明 `experimental.kotone`，桥的请求一律拒绝。
- Kotone 只在第一次连上时才读得到清单：先按“只给工具”起，读到 0.2 清单就换成完整走桥（同一个名字，工具名不变），以后记在磁盘上。
- 0.1 清单登记的事件照样列在 Kotone 的事件目录里（玩家已存的自动化认得），标着“插件要升级到新标准”，不会发生。
- 0.2 清单的第三方插件登记的入口方法（`[[methods]]`）要玩家在说明或「设置 → 权限」里单独打开“接管这个游戏怎么发聊天 / 说到游戏语音”（默认关，不跟第二档绑；`game_chat.send`、`game_chat.read`、`game_voice.say` 一个开关）才进 Kotone 的方法表——打开以后这个游戏里谁（她、玩家写的自动化）发聊天、读聊天、说到游戏语音都经过它。没在说明里点过“好”的都不进。别的（工具、事件、状态、页面、观察项）照常。
- 0.1 的观察项搬到 0.2 清单的 `[[watches]]`；字段名改成 snake_case（`everySeconds` → `every_seconds`），`tool`、`event` 写全名。逐条对照见 [`docs/plugin-standard-0.1-to-0.2.md`](plugin-standard-0.1-to-0.2.md)。

## 15. 最小例子

两个能跑的插件，一个用 Rust SDK、一个不用；Kotone 的测试拿它们在真宿主里跑（ADR 065 第 4 期）。

### `hello`（用 Rust SDK）

[`crates/kotone-plugin/examples/hello/`](../crates/kotone-plugin/examples/hello/)：一个独立的 package，只依赖 `kotone-plugin` 的默认特性（`cargo tree -p hello` 里没有 Kotone 本体）。每样东西一个：

| 东西 | 在哪 |
|---|---|
| 工具 `hello.greet`：发事件、写状态 | `plugin.toml` 的 `[[tools]]`，`src/lib.rs` 的 `greet` |
| 事件 `hello.greeted` | `[[events]]` |
| 状态 | `[state]`，`bridge.state_put(...)` |
| 入口方法 `hello.chat`（`game_chat.send`，只给假游戏 `hello-game`）：借来的打字、按键 | `[[methods]]`，`send_chat` 里 `ctx.entry()` |
| 页面 `ui://hello/main` 和卡片 `ui://hello/cards/greeting`（同一份 HTML：跟宿主握手、跟着主题变、关前回 teardown、整页上“再打个招呼”调 `hello.greet`） | `[[pages]]`、`[[cards]]`，`app/greeting.html`，`PluginServer::app(...)` |
| 设置：`greeting`（文字）、`tone`（选项）、`token`（`secret`，分组“账号”）；读设置、`settings_changed` 记进状态、保存前测试 `hello.check_token`（口令 `wrong` 不让存，平时口令 `expired` 报失效）、第 1 版（布尔 `formal`）迁到第 2 版（`tone`）；收到的自带自动化开关记进状态（`automations`） | `[settings]`、`[settings.test]`，`bridge.settings()`、`on_settings_changed`、`ctx.settings_test()`、`bridge.settings_invalid(...)`、`on_migrate`、`on_automations_changed` |
| 自带的自动化 `greet-aloud`（ADR 067）：每打一次招呼（`hello.greeted`）照参数 `how`（选项：`say` 说出来 / `line` 只记一行）告诉你一声；Kotone 的测试拿它验实例、开关、调参数、升级迁移、改源码复制成普通自动化 | `automations/greet-aloud.luau` |
| 自带的自动化 `greet-card`（卡片带插件页面 `ui://hello/cards/greeting`）、`greet-chat`（第二档“发到游戏聊天”，默认关）、`greet-ask`（第二档“叫伙伴”，默认关）：Kotone 的测试拿它们验两档、每天的上限、卡片进聊天 | `automations/greet-*.luau` |

- 同一份代码两种跑法：`hello.exe`（`src/main.rs`，第三方那样独立进程）和编进 Kotone（宿主给内存里的一对管道）。Kotone 的 `crates/kotone-plugin/tests/hello.rs` 两种各跑一遍同一份测试。
- 插件自己的测试用**假宿主**（`kotone-plugin` 的 `testing` 特性，`kotone_plugin::testing::FakeHost`）：不起 Kotone，装上插件、调工具、调方法（借出假原语，不发任何系统输入）、读页面、发“停下”，看它发了什么事件、写了什么状态和日志。规矩和真宿主一样、不比它宽（默认按第三方插件；命名空间、登记、Schema、每秒 20 件、令牌只在这一次有效、持锁 3 秒、工具 10 / 60 秒、第三方问玩家回 `denied`，问玩家和键名的规矩是两边共用的同一份代码）；不得不不一样的（凭据在内存里、没有下载和登录小窗这些服务）写在 `src/testing.rs` 开头。见 `examples/hello/tests/hello.rs`。
- 开发时装进 Kotone：`docs/development.md`“开发时往插件桥里装插件”。

### Steam 插件（不用 SDK）

[`l1veIn/kotone-plugin-steam`](https://github.com/l1veIn/kotone-plugin-steam)：普通的 rmcp 服务器，不依赖 Kotone 的任何代码，用来验证“照这份标准写也能用”。

- 清单 `plugin.toml` 是唯一的一份：`kotone://manifest` 是它的 JSON，`tools/list` 也照它的 `[[tools]]` 生成（名字、说明、参数只写一遍，名字是全名 `steam.library`……）。
- 事件靠清单里的两个 `[[watches]]`（3.14）：Kotone 每 2 分钟调一次只读工具 `steam.recent`、`steam.achievements`，最近玩的时间变了、有新解锁的成就就替它发 `steam.recently_played` / `steam.achievement_unlocked`，结果写进它的状态（`watches.<事件>`）。插件自己不开循环、一个桥的请求都不发。
- 两个事件挂在数据开关 `activity` 上（`[[sources]]`，`enabled_by_default = false`）：玩家没打开时 Kotone 回 `source_off`。
- 它自己的测试扮一个假的 Kotone（rmcp 客户端，握手里带 `experimental.kotone`）：插件不发桥的请求；照观察项调工具、照 3.14 的算法算出事件数据，拿清单里的 Schema 查。Kotone 这边的测试把它以第三方方式装进新宿主，宿主照观察项发的事件触发一条 `on.event` 的自动化；它的 0.1 版（`main` 分支）照玩家的 `mcp.json` 起，工具能用、插件页提示升级（都是 `#[ignore]`，要本机有那个仓库：`KOTONE_STEAM_PLUGIN_DIR`、`KOTONE_STEAM_PLUGIN_01_DIR`，`scripts/prepush.mjs` 在 `target/kotone-plugin-steam` 存在时带上，0.1 版的 worktree 建在 `target/tmp/steam-0.1`）。

**不用 SDK 写的时候要留意的**（写 Steam 插件时碰到的）：

- `tools/list` 里的名字要和清单 `[[tools]]` 一字不差（全名），两边别各写一份：从 `plugin.toml` 生成。`plugin validate --run` 会核对两边（清单里有、`tools/list` 里没有的报 ✗）。
- 只对 Kotone 发桥的请求：先看握手里的 `experimental.kotone`。协议版本用 `2025-11-25`（Kotone 发的就是它；服务器主动发请求在更新的版本里不许了，见 5.2）。
- 桥的参数不认识的字段一律报错，字段名照 5.2 的表写（camelCase）；事件数据不合 Schema 的只在运行时被拒（`schema`），插件自己的测试最好拿清单里的 Schema 核对一遍要发的数据。
- 假宿主只有 Rust 的；别的语言的插件现在只能像 Steam 插件那样自己扮一个最小的“假 Kotone”来测。
