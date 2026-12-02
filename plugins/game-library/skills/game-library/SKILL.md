---
name: game-library
description: 用游戏库的工具找本机的游戏、启动、切到前台、关掉、去更新，查现在在玩什么。玩家说“开一下某某游戏”“切到游戏”“游戏要不要更新”时读。
---

# 游戏库

- **现在在玩什么**：`game-library.state`。`running` 是在跑的游戏（按进程认的），`foreground` 是在前台的那个，`recent` 是每个游戏最近开、关、切前后台的事。只想要一个字段时，后台任务和自动化也能读状态表 `game-library`（`running`、`foreground`、`startedAt`）。
- **装了哪些游戏**：`game-library.find`，玩家说的名字对不上时带 `query` 再找一次（会去系统卸载列表里按名字找）。结果里的 `id`（`steam:570`、`tencent:lol`、`battlenet:prometheus`……）可以直接给下面几个工具。
- **启动**：`game-library.launch {game}`。`game` 是游戏库认得的游戏 id（自带的 `lol`、`cs2`、`dota2`、`genshin`、`zzz`，加上玩家自己加的，`state` 的 `known` 里都有）或 `find` 给的 id。玩家填了启动路径的照它打开（`via` 是 `launchPath`）。已经开着的不会再开一次（`alreadyRunning`）。有反作弊的游戏走它的启动器，可能弹管理员授权——告诉玩家点一下。
- **切到前台**：`game-library.focus {game}`；游戏没开、Windows 不让切时会说没做成，别假装切过去了。
- **关掉**：`game-library.close {game}` 只是像点窗口的 X 一样请它关，游戏可能会问要不要保存。关游戏前先问玩家。
- **更新**：`game-library.update {game}`。Steam 游戏会先看要不要更新（`needsUpdate`），要更新才打开 Steam 的这个游戏页；别的启动器直接打开那个启动器（看不出要不要更新，`needsUpdate` 是 null），跟玩家说“在启动器里点更新”。
- **游戏库重启以后**（崩了自动重启，或者玩家在插件页关了又开）：它不记得之前看到过什么，还开着的游戏会再报一次 `game-library.started`，之后 `stopped` 的 `playedSeconds` 从重启那一刻算，比实际玩的短。按 `started` 计次数、算时长的自动化别当成又开了一局。
- **导出 / 导入游戏**：`game-library.export {game}` 给这个游戏的一小段 JSON（怎么认它、怎么启动），玩家存成文件带到别的电脑；`game-library.import {path}` 导入这种文件，或者旧版 Kotone 的游戏配置包（`.kprofile`），能认的（名字、进程名、启动路径、图标）读进来，聊天键、热词下一期（1c）才读。游戏库里已经有这个游戏（同一个 id，自带的也算）就是改它，不会多出一个；新游戏的进程名已经是别的游戏的会被拒，跟玩家说清是哪个游戏。
