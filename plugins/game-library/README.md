# 游戏库（game-library）

Kotone 自己带的插件（ADR 069）：“电脑里有什么游戏”。走插件桥（ADR 065），编进 Kotone、在 Kotone 进程里跑（进程内传输），一直开着、默认开。它只管“电脑里有哪些游戏与运行状态”，不放聊天键、频道、热词或复盘（这些由「语音输入」插件治理）。

| 有什么 | 是什么 |
|---|---|
| 工具 | `game-library.find`（找本机装了的游戏：Steam、英雄联盟国服、Riot、米哈游、Epic、WeGame、战网，带 `query` 时再查系统卸载列表）、`launch`（玩家填了启动路径的照它）、`close`、`focus`、`update`（Steam 读 `appmanifest` 看要不要更新；别的启动器打开那个启动器）、`state`（现在在玩什么、每个游戏最近的事）、`export`（一个游戏导出成小 JSON）、`import`（导入小 JSON 或旧的 `.kprofile`）；只给页面的：`games`、`save`、`remove`、`icon` |
| 游戏 | 自带的在 `data/games.json`（图标在 `data/icons/`）；玩家自己加的、自带游戏上玩家改了的几项在插件数据目录 `<KOTONE_HOME>/plugins/game-library/data/games.json`（图标在旁边的 `icons/`）。每个游戏：名字、进程名、启动路径、图标，加上地基照着做的 `needsElevatedInput`（提权提示）、`exclusiveFullscreen`（独占全屏保护）、`chatRegion`（读聊天时只识别的那一块） |
| 事件 | `game-library.started` / `stopped`（清单里声明成“游戏开了 / 关了”的信号，`on_game` 的插件照它们启动、停下）、`focused` / `unfocused`，都带游戏 id；先写状态表、再发事件（收到事件时状态表已经是新的） |
| 状态 | 状态表 `game-library`：`known`（认得的游戏：id、名字、进程名、`needsElevatedInput`、`exclusiveFullscreen`、`chatRegion`）、`running`（在运行的游戏）、`foreground`（前台的游戏）、`startedAt`（每个游戏开的时间，毫秒）；变化时 `state.patch`，不发心跳 |
| 技能 | `skills/game-library/SKILL.md` |

- 工具给她、自动化（热键也算）、外部 Agent（ADR 069 第 4 期下半删了本体的 `game.installed` / `launch` / `close` / `focus` / `state`，这一套接替；只给页面的照旧只给页面），外壳照清单分开给谁。
- 重启以后：游戏库重启（崩了自动重启，或者玩家在插件页关了又开）时不记得之前看到过什么，仍在跑的游戏会再报一次 `started`（状态表也重新写）。开始时间问的是游戏进程真正开始的时间（`GetProcessTimes`），所以 `startedAt`、`stopped` 里的 `playedSeconds` 还是真的这一局；问不到（进程打不开）才从重启那一刻算。
- 认游戏：每 2 秒看一次进程和前台窗口，对照游戏库认得的游戏（自带的加玩家自己加的，每轮读一次数据目录里的 `games.json`，玩家刚加的下一轮就认）。
- **唯一的来源**（ADR 069 第 2 期）：认游戏、启动、图标、玩家自己加的游戏只存在这里。
  - 运行时地基经插件桥：读状态表里声明了游戏信号的内置插件（就是游戏库）命名空间的 `known`（`kotone_core::known_games::games`），照标记做提权提示、独占全屏保护，热键的“只在游戏里”认前台。**游戏库关了、崩了，宿主清空命名空间，这些都不生效**（热键的“只在游戏里”不触发）。权限表按游戏的“不许”、读聊天的聊天区等仍可通过只读退路 `known_games::games_or_library` 认游戏。
- **升级到 0.2.0**（ADR 072）：Kotone 第一次启动时外壳调 `Library::import_old_profiles`，从旧的 `<KOTONE_HOME>/profiles` 搬玩家自己加的游戏（名字、进程名、启动路径、图标、聊天框区域）、自带游戏玩家改过的几项、删掉的自带游戏（不再认），只搬一次（`games.json` 里 `importedProfiles`），几笔记进 `upgrade-notes.json`。旧文件不动。聊天键、频道、热词由「语音输入」插件负责迁移。
- **升级：触发里的旧事件名**（ADR 069 第 4 期、ADR 072）：`src/upgrade.rs` 的 `RENAMED_EVENTS` 是游戏中心的 `game.started` / `stopped` / `focused` / `unfocused` 和这里的事件的对照表；外壳启动时照它改写一次玩家自动化的触发（标“已按新名字改写”），阶段、一局这些没有对应的不改、记一笔“这条触发不会再发生”。
- **导出的小 JSON**：`{"kotoneGame": 1, "id", "name", "processNames", "launchPath", "chatRegion"?}`。
- **导入**（小 JSON 或旧的 `.kprofile`）：读名字、进程名、启动路径、图标、聊天区（其余旧字段忽略）。游戏库里已经有这个 id 的（自带的也算）就是改这个游戏，不另加一个；新游戏照文件里的 id（第三方 `on_game` 插件写的就是这个 id），不合规的换一个新的；新游戏的进程名已经是别的游戏的拒掉（同一个进程不能认成两个游戏）；`generic` 留给通用设置，不能当游戏。
- 打开程序、切前台用插件桥的 `kotone/desktop.open`、`kotone/window.focus`（以玩家的普通权限打开、切前台归地基）；关窗口、读注册表、看进程、取图标在 `src/` 里自己做。
- 只依赖 `kotone-plugin`：`cargo tree -p kotone-plugin-game-library` 里没有 `kotone-core`、`kotone-platform-windows`。
- 测试：`cargo test -p kotone-plugin-game-library`（假宿主 + 假进程表，不起真游戏、不碰真注册表的部分用夹具）。
