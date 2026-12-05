---
name: game-library
description: 用游戏库的工具找本机的游戏、启动、切到前台、关掉、去更新，查现在在玩什么，给没有专门插件的游戏切聊天频道。玩家说“开一下某某游戏”“切到游戏”“游戏要不要更新”“切到所有人频道”时读。
---

# 游戏库

- **在哪改**：玩家要改一个游戏怎么认（进程名）、启动路径、图标、两个兼容标记（可能以管理员身份运行、可能用独占全屏）、聊天键、频道、热词，或者导入、导出游戏，都在侧栏「游戏库」页（每个游戏一页；游戏库关着时那一页只有一句“去插件页打开它”）。下面这些工具要是你那里还没有（这一版先给了自动化和这个页面），就照这句告诉玩家去页面上做，别说做过了。
- **现在在玩什么**：`game-library.state`。`running` 是在跑的游戏（按进程认的），`foreground` 是在前台的那个，`recent` 是每个游戏最近开、关、切前后台的事。只想要一个字段时，交给后台的事和自动化也能读状态表 `game-library`（`running`、`foreground`、`startedAt`）。
- **装了哪些游戏**：`game-library.find`，玩家说的名字对不上时带 `query` 再找一次（会去系统卸载列表里按名字找）。结果里的 `id`（`steam:570`、`tencent:lol`、`battlenet:prometheus`……）可以直接给下面几个工具。
- **启动**：`game-library.launch {game}`。`game` 是游戏库认得的游戏 id（自带的 `lol`、`cs2`、`dota2`、`genshin`、`zzz`，加上玩家自己加的，`state` 的 `known` 里都有）或 `find` 给的 id。玩家填了启动路径的照它打开（`via` 是 `launchPath`）。已经开着的不会再开一次（`alreadyRunning`）。有反作弊的游戏走它的启动器，可能弹 Windows 的管理员确认——告诉玩家点一下。
- **切到前台**：`game-library.focus {game}`；游戏没开、Windows 不让切时会说没做成，别假装切过去了。
- **关掉**：`game-library.close {game}` 只是像点窗口的 X 一样请它关，游戏可能会问要不要保存。关游戏前先问玩家。
- **更新**：`game-library.update {game}`。Steam 游戏会先看要不要更新（`needsUpdate`），要更新才打开 Steam 的这个游戏页；别的启动器直接打开那个启动器（看不出要不要更新，`needsUpdate` 是 null），跟玩家说“在启动器里点更新”。
- **游戏库重启以后**（崩了自动重启，或者玩家在插件页关了又开）：它不记得之前看到过什么，还开着的游戏会再报一次 `game-library.started`。按 `started` 计次数的自动化别当成又开了一局。时长不受影响：`stopped` 的 `startedAt` 是游戏进程真正开始的时间，`playedSeconds` 从它算（读不到进程的开始时间时才从重启那一刻算）。
- **对局复盘**：游戏库自带一条自动化“游戏关了就整理这一局”（`match-recap`）：一局够长（参数“至少打了几分钟才整理”，默认 3）、这局有记录时叫你整理复盘。玩家嫌它花钱、太短的局也要整理，用 `config.search` 找 `automation.game-library.match-recap.min_minutes` 调，或者在游戏库的插件页 / 「自动化」页关掉这一条。
- **导出 / 导入游戏**：`game-library.export {game}` 给这个游戏的一小段 JSON（怎么认它、怎么启动），玩家存成文件带到别的电脑；`game-library.import {path}` 导入这种文件，或者旧版 Kotone 的游戏配置包（`.kprofile`），能认的（名字、进程名、启动路径、图标，聊天键、频道、热词、聊天区）读进来；按键不对（等待太长、键名不认得）的整个不导入，照它说的告诉玩家。导出的 JSON 也带着聊天键和热词。游戏库里已经有这个游戏（同一个 id，自带的也算）就是改它，不会多出一个；新游戏的进程名已经是别的游戏的会被拒，跟玩家说清是哪个游戏。
- **切聊天频道**（没有专门插件的游戏）：`game-library.channel.next {game?}` 切到这个游戏的下一个频道，回 `{game, switched, channel, label}`；只有一个频道的游戏不切（`switched` 是 false）。切到的频道记在状态表 `game-library` 的 `channel.<游戏 id>`，自动化发聊天时把它当频道带上（`chat(text, {channel = state("game-library.channel.dota2")})` 这样）；游戏库的默认频道不变。不给 `game` 是前台的游戏。
- **发聊天的按键**：没有专门插件的游戏怎么发聊天（开框键、等待、频道）是游戏库的数据，Kotone 照着按。要是说“没有发这个游戏聊天的方法”，告诉玩家在插件页看看游戏库是不是开着、有没有出错。

## 事件

这个插件报的事件。写自动化时用 `on = { event = "<事件名>" }` 触发：

- 只在某些情况下触发，把条件写进 `on.match`，用字段的**原名**（驼峰写法，下面每个字段最前面那个）。
- 你用 `automation.save` 存的自动化：程序里要用哪个字段，就在 `params` 里声明一个**同名参数**（下划线写法，下面括号里的“参数”），触发时自动填上；没声明的字段程序里读不到。
- 插件自带的自动化拿得到全部字段（同样是下划线写法）。
- 例如 `playedSeconds`：`on.match` 里写 `playedSeconds`，程序里声明参数 `played_seconds`、读 `args.played_seconds`。

事件和字段：

- `game-library.started` 游戏开了：`game`、`name`
- `game-library.stopped` 游戏关了：`game`、`name`、`playedSeconds`（参数 `played_seconds`）、`elapsedSeconds`（参数 `elapsed_seconds`）、`startedAt`（参数 `started_at`）
- `game-library.focused` 游戏切到了前台：`game`
- `game-library.unfocused` 游戏切到了后台：`game`
