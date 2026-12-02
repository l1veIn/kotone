# 游戏库（game-library）

Kotone 自己带的插件（ADR 069）：“电脑里有什么游戏”。走插件桥（ADR 065），编进 Kotone、在 Kotone 进程里跑（进程内传输），一直开着、默认开。

| 有什么 | 是什么 |
|---|---|
| 工具 | `game-library.find`（找本机装了的游戏：Steam、英雄联盟国服、Riot、米哈游、Epic、WeGame、战网，带 `query` 时再查系统卸载列表）、`launch`、`close`、`focus`、`update`（Steam 读 `appmanifest` 看要不要更新；别的启动器打开那个启动器）、`state`（现在在玩什么、每个游戏最近的事） |
| 事件 | `game-library.started` / `stopped`（清单里声明成“游戏开了 / 关了”的信号，`on_game` 的插件照它们启动、停下）、`focused` / `unfocused`，都带游戏 id；先写状态表、再发事件（收到事件时状态表已经是新的） |
| 状态 | 状态表 `game-library`：`running`（在运行的游戏）、`foreground`（前台的游戏）、`startedAt`（每个游戏开的时间，毫秒）；变化时 `state.patch`，不发心跳 |
| 技能 | `skills/game-library/SKILL.md` |

- 工具现在只给自动化（清单 `visible_to = ["automation"]`，热键也算自动化）：她和外部 Agent 还在用本体的 `game.installed` / `launch` / `close` / `focus` / `state`，两套一起给会重复。第 1d 期删掉本体那一套时，六个工具的 `visible_to` 改成 `["companion", "automation", "external"]`，外壳照清单分开给谁，不用另改。
- 重启以后：游戏库重启（崩了自动重启，或者玩家在插件页关了又开）时不记得之前看到过什么，仍在跑的游戏会再报一次 `started`（状态表也重新写），`stopped` 里的 `playedSeconds` 从重启那一刻算起。
- 认游戏：每 2 秒看一次进程和前台窗口，进程名在 `data/games.json`（第 1 期照本体内置的 5 份游戏配置抄的；第 2 期游戏配置拆散时搬全）。玩家自己加的游戏配置这一期还由本体的游戏中心认（发 `game.*`），游戏库不认。
- 打开程序、切前台用插件桥的 `kotone/desktop.open`、`kotone/window.focus`（以玩家的普通权限打开、切前台归地基）；关窗口、读注册表、看进程、取图标在 `src/` 里自己做。
- 只依赖 `kotone-plugin`：`cargo tree -p kotone-plugin-game-library` 里没有 `kotone-core`、`kotone-platform-windows`。
- 测试：`cargo test -p kotone-plugin-game-library`（假宿主 + 假进程表，不起真游戏、不碰真注册表的部分用夹具）。
