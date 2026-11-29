# ADR 069：游戏库插件，拆掉游戏中心，拆散游戏配置

落在：**插件**（游戏库）。“电脑里有什么游戏”是一件具体的事，做成一个插件：找游戏、启动、关闭、切到前台、更新、查现在在玩什么，发游戏开了 / 关了 / 前后台的事件；「游戏列表」页归它；对局复盘是它自带的自动化。游戏中心从本体里拆掉（待办 3），游戏配置拆散到该去的地方。

状态：已采纳（2026-11-29）· 第 4 步第 1 个插件 · 依赖：ADR 057、065–067

## 玩家能看到什么变化

- 侧栏的「游戏列表」变成「游戏库」插件的页面，内容差不多：本机装了的游戏、启动、切到前台。多了**战网**的游戏和**更新**（Steam 游戏能看出要不要更新；其他启动器点“更新”会打开对应的启动器）。
- 每个游戏原来的“游戏配置”拆开了：
  - 怎么认这个游戏、启动路径 → 游戏库里这个游戏的一页；
  - 聊天键、频道、热词 → 有专门插件的游戏在那个插件的设置里（英雄联盟、CS2、原神），没有专门插件的游戏在游戏库里这个游戏的一页；
  - “允许自动化输入”“让{名字}操作” → 「设置 → 权限」（ADR 059 已经挪了）；
  - 写给她的这个游戏的说明 → 她的记忆（角色页「记忆」里这个游戏那一份）。
- **对局复盘**变成游戏库自带的一条自动化“游戏关了就整理这一局”：默认开，会花钱，在游戏库的插件页或「自动化」页能关。
  - 现在是“一局结束”就复盘，以后是“游戏关了”才复盘：英雄联盟每打完一局对局进程就关，照样一局一次；CS2、原神这类开一次游戏打好几局的，关游戏时整理一次。
  - 复盘以后是她自己跑一轮（能用工具、口吻和平时一样），比现在多花一点钱，「用量」里记在“游戏库”名下。
- `.kprofile` 游戏配置文件的导入导出没有了。游戏库里每个游戏能导出成一个小文件；旧的 `.kprofile` 还能导入，能认的部分读进来。
- 关掉游戏库插件：靠“游戏开了 / 关了”触发的东西（复盘、游戏插件按需启动、热键的“只在游戏里”）就不触发了，其他功能不受影响。

## 现状（照代码核实，2026-11-29）

- **游戏中心**：外壳 `games.rs`（519 行）每 2 秒看一次进程和前台窗口（只看有 `processNames` 的游戏配置），加上插件报的阶段（英雄联盟、CS2 会认领阶段），合成每个游戏的 8 种阶段，变化时发事件；`game.started` 时把设置里的 `activeProfileId` 切到这个游戏。纯逻辑在 `kotone-core/src/games.rs`（`Hub`，每个游戏留最近 50 件事）。ADR 057 已把它的“转发”换成总线。
- **工具**：`game.list`、`game.focus`、`game.launch`、`game.installed`、`game.close`（`game_tools.rs`）、`game.state`（`games.rs:327`）、`game.recap`（`recap.rs:371`）。**没有 `game.update`**，代码里也没有检查更新。
- **找本机的游戏**：`kotone-platform-windows/src/games.rs`（849 行），来源有 Steam、英雄联盟国服、Riot、米哈游、Epic、WeGame、系统卸载列表。**没有战网**。
- **游戏配置** `GameProfile`（`kotone-core/src/profile.rs:129-176`，20 个字段，文件 2432 行），存 `~/.kotone/profiles`，内置 6 份（lol、dota2、cs2、genshin、zzz、generic）。字段和用的地方：
  - 认游戏：`process_names`（9 处读）、`window_title_patterns`（运行时没人读）
  - 发聊天：`open_chat_key`、`send_key`、三个延时、`prefer_clipboard_paste`、`channels`、`console_chat`
  - 听：`hotwords`、`removed_builtin_hotwords`
  - 给伙伴：`companion_notes`（只有 lol 带）、`chat_region`（没有代码会写它）
  - 权限：`allow_automation_input`、`computer_use`（ADR 059 已挪走）
  - 其他：`launch_path`、`icon`
  - 导入导出：`.kprofile`（ZIP，`profile.json` + 图标），`profiles_cmd.rs` 11 个命令，工具 `profiles.list/save/delete`。
- `compatibility.rs` 里也写死了 dota2 / cs2 / 原神的配置（UIPI、全屏浮窗保护）。
- **对局复盘**（`recap.rs`，423 行）：订阅 `game.match_ended`，一局至少 180 秒；收集这段时间的会话消息和自动化执行记录（最多 3 万字，没有就跳过）；用伙伴的连接调一次模型（不带工具）；要求回 `{recap, memory}`；记忆写进 `memory/games/<id>.md`（截到 3800 字），复盘发进聊天。开关 `agent.matchRecap` 默认开。
- **前端**：`GamePage.svelte`（921 行）、`InstalledGamesSection.svelte`（158 行）、`gameEvents.ts`（187 行）；侧栏名字在“游戏列表 / 游戏适配”之间按老用户模式切换。

## 设计

### 游戏库插件

`plugins/game-library/`，照 ADR 068 的统一样子，`activation = "always"`，默认开。

- **工具**：
  - `game-library.find`：扫本机装了的游戏（Steam、WeGame、Epic、战网、Riot、米哈游、独立启动器，现在的代码搬进来，加上战网）
  - `game-library.launch` / `close` / `focus`
  - `game-library.update`：Steam 游戏读 `appmanifest` 的状态看要不要更新、要就打开 Steam 去更新；其他启动器打开对应启动器（锚点：“检查更新，打开对应启动器去更新”）
  - `game-library.state`：现在在玩什么、每个游戏最近的事（替掉 `game.state`）。插件状态、数据源可不可用在地基的 `kotone.state` 里（ADR 058）
  - `game-library.channel.next`：没有专门插件的游戏切到下一个频道（有专门插件的游戏由那个插件的 `<id>.channel.next` 做，ADR 068）
- **事件**：`game-library.started`、`stopped`、`focused`、`unfocused`（带游戏 id）。别的游戏插件报的阶段（例如英雄联盟的“进加载”）由那个插件自己发事件，游戏库不再“合成阶段”、不再让插件“认领”阶段。
- **界面**：现在的「游戏列表」页挪进来，成为游戏库的 MCP App。每个游戏一页：怎么认它、启动路径、图标，没有专门插件的游戏还有聊天键、频道、热词。
- **自带的自动化**：对局复盘（见下）。
- **谁在听它的事件**：复盘、热键的“只在游戏里”（ADR 063 的 `when`）、游戏插件的按需启动（ADR 065 的 `on_game`）、玩家写的自动化。

### 游戏配置拆散（锚点“开工前查漏”定的）

| 字段 | 去哪 |
|---|---|
| `process_names`、`window_title_patterns`、`launch_path`、`icon` | 游戏库里这个游戏的数据（`window_title_patterns` 没人读，删掉） |
| `open_chat_key`、`send_key`、延时、`prefer_clipboard_paste`、`channels`、`console_chat` | 有专门插件的游戏：那个插件清单里 `game_chat.send` 的方法（按键顺序数据），玩家改的值存在插件设置里。没有专门插件的游戏：游戏库里这个游戏的方法数据（默认“回车 → 打字 → 回车”也只是游戏库里的一份数据，原则 6） |
| `hotwords`、`removed_builtin_hotwords` | 有专门插件的游戏：插件清单（内置热词）+ 插件设置（玩家加删的）。其他游戏：游戏库。识别时“听”按当前游戏向游戏库和插件要热词（经桥，ADR 065） |
| `chat_region` | 有专门插件的游戏：插件给 `game_chat.read` 的方法（聊天区位置）；其他游戏：游戏库。没有代码会写它的问题照旧，等真机用到时再定由谁来量 |
| `companion_notes` | 伙伴的记忆：并进 `memory/games/<id>.md` 开头一段（升级时搬，ADR 072） |
| `allow_automation_input`、`computer_use` | 已在 ADR 059 进权限表 |

- **“游戏配置”这个概念不要了**，`GameProfile`、`profiles_cmd.rs`、`profiles.*` 工具、`activeProfileId`（“当前游戏配置”）一起删。“当前在玩哪个游戏”由游戏库的 `state` 回答。
- **`.kprofile` 导入导出**：删掉。游戏库里每个游戏的数据能导出成一个小 JSON（只含认游戏、启动、聊天方法、热词）；导入旧 `.kprofile` 时游戏库把能认的字段读进来，其余忽略。
- `compatibility.rs` 里写死的 dota2 / cs2 / 原神配置：UIPI、全屏浮窗保护这些是地基的事，但“哪个游戏要这样”是游戏的知识，挪进游戏库里那几个游戏的数据（一个 `needs_elevated_input`、`exclusive_fullscreen` 之类的标记），地基照标记做。

### 对局复盘是游戏库自带的自动化

```lua
--[[kotone
id = "match-recap"
name = "游戏关了就整理这一局"
description = "一局打完，让{名字}把这局的对话、提醒和自动化整理成复盘，记进这个游戏的记忆。会花钱。"
on = { event = ["game-library.stopped"] }
default_enabled = true
[[params]]
id = "min_minutes"; type = "number"; default = 3; label = "至少打了几分钟才整理"
]]
```

- 规则写在源码里：一局至少 `min_minutes` 分钟，这段时间没有记录就不叫。
- 触发从现在的“一局结束”（`game.match_ended`）改成锚点说的“游戏关了”（`game-library.stopped`）。英雄联盟一局打完时对局进程会退出（客户端还开着），游戏库看的是对局进程，所以照样一局一次；只开客户端不打的不算一局（不到 `min_minutes`）。
- 叫伙伴（`ask`）是第二档，游戏库是内置插件，这一条默认开，授权弹窗和插件页写明“会花钱”（ADR 067）。每天的上限照 ADR 067。
- **伙伴那一边**：她被叫起来以后照现在的提示词整理复盘、写游戏记忆（她用 `memory` 工具写 `games/<id>`）。原来 `recap.rs` 里“收集会话消息和执行记录、拼成 3 万字”的那一段，变成伙伴自己的一个工具 `memory.match_log{game, since}`（只给她），复盘时她自己去读。
- 现在“复盘不带工具、单次调用”变成“她跑一轮、能用工具”：多花一点钱，但复盘和平时说话是同一个她（记忆、口吻一致）。用量记在“游戏库”名下。
- `agent.matchRecap` 删掉，开关就是这条自动化的开关。升级到 0.2.0 时恢复默认（开），“变了什么”那一页写明（ADR 072）。

### 本体里删掉的

游戏中心整块：外壳 `games.rs`、`game_tools.rs`、`profiles_cmd.rs`、`recap.rs`；`kotone-core` 的 `games.rs`（`Hub`、阶段）、`profile.rs`、内置的 6 份游戏配置；`kotone-platform-windows/src/games.rs`（搬进插件）；工具 `game.*`、`profiles.*`；前端 `GamePage.svelte`、`InstalledGamesSection.svelte`、`gameEvents.ts`。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-platform-windows/src/games.rs` | `plugins/game-library/src/find/` |
| `plugins/game_library/{games,game_tools,recap}.rs`（ADR 055 暂放的） | `plugins/game-library/src/`；`recap.rs` 的收集部分变成伙伴的 `memory.match_log`（`kotone-agent`） |
| `plugins/game_library/profiles_cmd.rs`、`kotone-core/src/profile.rs`、`resources/profiles/*.json` | 拆进游戏库和各游戏插件的数据；本体里删掉 |
| `kotone-core/src/games.rs` | 删掉（分发早已在 `bus`，触发在 `kotone-script`） |
| `foundation/compatibility.rs` 里的游戏列表 | 游戏库数据里的标记 |
| `apps/desktop/src/routes/settings/pages/GamePage.svelte`、`InstalledGamesSection.svelte` | `plugins/game-library/app/` |

## 分几期

1. 建插件：工具、事件、找游戏（加战网）、更新；游戏中心的进程轮询搬进来。
2. 游戏配置拆散：认游戏和启动进游戏库；聊天方法、热词进游戏库（没有专门插件的游戏）；英雄联盟、CS2、原神的这几项先由游戏库代管，等那几个插件重做时（ADR 068）再挪进它们自己的清单。
3. 对局复盘改成自带的自动化，伙伴加 `memory.match_log`。
4. 界面挪进插件；删本体里的游戏中心和游戏配置。

## 怎么验收

- `grep` 不到 `GameProfile`、`activeProfileId`、`games::Hub`；`crates/` 和 `apps/desktop/` 里不再有任何游戏 id（`lol`、`cs2`……）的字符串（测试扫描，插件和 e2e 除外）。
- 打开英雄联盟：总线上有 `game-library.started{game:"lol"}`，英雄联盟插件从“未启动”变成“运行中”。
- 关掉游戏库插件：打开英雄联盟，英雄联盟插件不启动，复盘不触发；呼叫、聊天、自动化的定时触发照常。
- 打一局 4 分钟的训练模式退出：她发一条复盘，`memory/games/lol.md` 更新；把“至少打了几分钟”调到 5，再打 4 分钟，不复盘。
- 战网装了的游戏在列表里出现。

## 风险

- **游戏库关着时游戏插件起不来**：这是锚点要的（游戏库默认开）。插件页上，`on_game` 的插件在游戏库关着时写明“要先打开游戏库”。
- **复盘变贵**：从单次调用变成她跑一轮。用量按来源能看到；默认上限照 ADR 067。
- **聊天方法的数据搬错**：英雄联盟、CS2、原神有专门插件，搬的时候逐个字段比对，回放“发到游戏聊天”的测试。
