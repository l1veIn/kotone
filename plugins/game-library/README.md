# 游戏库（game-library）

Kotone 自己带的插件（ADR 069）：“电脑里有什么游戏”。走插件桥（ADR 065），编进 Kotone、在 Kotone 进程里跑（进程内传输），一直开着、默认开。

| 有什么 | 是什么 |
|---|---|
| 工具 | `game-library.find`（找本机装了的游戏：Steam、英雄联盟国服、Riot、米哈游、Epic、WeGame、战网，带 `query` 时再查系统卸载列表）、`launch`（玩家填了启动路径的照它）、`close`、`focus`、`update`（Steam 读 `appmanifest` 看要不要更新；别的启动器打开那个启动器）、`state`（现在在玩什么、每个游戏最近的事）、`export`（一个游戏导出成小 JSON）、`import`（导入小 JSON 或旧的 `.kprofile`）、`channel.next`（没有专门插件的游戏切到下一个频道）；`hotwords`（识别时的热词，谁都不给，宿主问） |
| 游戏 | 自带的在 `data/games.json`（图标在 `data/icons/`）；玩家自己加的、自带游戏上玩家改了的几项在插件数据目录 `<KOTONE_HOME>/plugins/game-library/data/games.json`（图标在旁边的 `icons/`）。每个游戏：名字、进程名、启动路径、图标，加上地基照着做的 `needsElevatedInput`（提权提示）、`exclusiveFullscreen`（独占全屏保护）、`chatRegion`（读聊天时只识别的那一块） |
| 发聊天 | 没有专门插件的游戏怎么发聊天（ADR 069 第 2 期下半，原则 6）：自带的在 `data/chat.json`（`*` 是没对上游戏时那一份：回车 → 打字 → 回车），每个游戏一段插件标准的按键数据（开框键、发送键、三个等待、粘贴、频道、控制台通道）；玩家改的存在数据目录的 `games.json`。清单 `[[methods]] keys_in_state = "chat"`：游戏库把每个游戏的按键数据写进状态表 `chat`，宿主照着给每个游戏登记一个 `game_chat.send` 的方法，地基照着按。**地基自己没有按键数据**。游戏库关了、崩了、还没起来时（过渡，**锚点第 68 行与原则 6 的取舍待玩家定**，定之前“玩家看到的不变”）：外壳经“游戏库关着时的数据退路”（见下）直接读这份数据，登记同 id 的方法，发聊天照旧；这条退路留不留和锚点那一条一起待玩家定 |
| 热词 | 自带的在 `data/hotwords/<游戏 id>.txt`，玩家加的、删的自带词存在数据目录。清单 `[hotwords] tool = "game-library.hotwords"`：“听”开始识别时宿主按现在在玩的游戏问开着的插件要热词（各插件一起问，每个最多等 1 秒）；游戏库没在跑时同样经“游戏库关着时的数据退路”读（留不留待玩家定，见下） |
| 事件 | `game-library.started` / `stopped`（清单里声明成“游戏开了 / 关了”的信号，`on_game` 的插件照它们启动、停下）、`focused` / `unfocused`，都带游戏 id；先写状态表、再发事件（收到事件时状态表已经是新的） |
| 状态 | 状态表 `game-library`：`known`（认得的游戏：id、名字、进程名、`needsElevatedInput`、`exclusiveFullscreen`）、`running`（在运行的游戏）、`foreground`（前台的游戏）、`startedAt`（每个游戏开的时间，毫秒）、`chat`（每个游戏的按键数据）、`channel`（`channel.next` 切到的频道：游戏 id → 频道 id）；变化时 `state.patch`，不发心跳 |
| 自带的自动化 | `automations/match-recap.luau`（对局复盘，ADR 069 第 3 期）：`game-library.stopped` 时，一局至少 `min_minutes` 分钟（参数，默认 3）、这段时间有记录（`companion.activity` 只数条数）才 `ask(...)` 叫她整理：她用 `memory.match_log` 读这段时间的记录、在聊天里写复盘、用 `memory` 更新这个游戏的记忆。默认开，“叫她”是第二档（会花钱，每天有上限）。编进 Kotone：crate 的 `AUTOMATIONS` 由外壳交给宿主（`PluginHost::embed_automations`），和第三方插件文件夹里的同一套读法、实例、升级 |
| 技能 | `skills/game-library/SKILL.md` |

- 工具给她、自动化（热键也算）、外部 Agent（ADR 069 第 4 期下半删了本体的 `game.installed` / `launch` / `close` / `focus` / `state`，这一套接替；只给页面的照旧只给页面），外壳照清单分开给谁。
- 重启以后：游戏库重启（崩了自动重启，或者玩家在插件页关了又开）时不记得之前看到过什么，仍在跑的游戏会再报一次 `started`（状态表也重新写）。开始时间问的是游戏进程真正开始的时间（`GetProcessTimes`，ADR 069 第 3 期），所以 `startedAt`、`stopped` 里的 `playedSeconds` 还是真的这一局；问不到（进程打不开）才从重启那一刻算。
- 认游戏：每 2 秒看一次进程和前台窗口，对照游戏库认得的游戏（自带的加玩家自己加的，每轮读一次数据目录里的 `games.json`，玩家刚加的下一轮就认）。
- **唯一的来源**（ADR 069 第 2 期）：认游戏、启动、图标、玩家自己加的游戏只存在这里。
  - 运行时地基经插件桥：读状态表里声明了游戏信号的内置插件（就是游戏库）命名空间的 `known`（`kotone_core::known_games::games`），照标记做提权提示、独占全屏保护，热键的“只在游戏里”认前台。**游戏库关了、崩了，宿主清空命名空间，这些都不生效**（热键的“只在游戏里”不触发）。权限表按游戏的“不许”、发聊天、热词、读聊天的聊天区、热键冲突里的游戏按键不跟着失效：游戏库没在跑时经“游戏库关着时的数据退路”认游戏（`known_games::games_or_library`；现在在玩哪个游戏按前台进程对，`known_games::current_game`）。这条退路留不留待玩家定（见下）。
  - 游戏库关着时的数据退路（锚点第 68 行的取舍，留不留待玩家定）：外壳经这个 crate 只读同一份数据（`apps/desktop/src-tauri/src/plugins/game_library/library.rs` 的 `DataFallback`），只给发聊天、热词、聊天区、热键冲突、`game.act` 认游戏、认现在在玩的游戏（按前台进程）这几样用；ADR 069 第 4 期删了旧的游戏配置、游戏中心、`game.*` 旧工具，写穿那条路也一起删了。
- **升级到 0.2.0**（ADR 072）：Kotone 第一次启动时外壳调 `Library::import_old_profiles`，从旧的 `<KOTONE_HOME>/profiles` 搬玩家自己加的游戏（名字、进程名、启动路径、图标）、自带游戏玩家改过的几项、删掉的自带游戏（不再认），只搬一次（`games.json` 里 `importedProfiles`），几笔记进 `upgrade-notes.json`。旧文件不动。
- **升级：聊天键和热词**（ADR 072 搬迁表，第 1c 期）：Kotone 第一次启动时外壳再调 `Library::import_old_chat`，从旧的 `profiles/*.json` 搬每个游戏的聊天键、频道、控制台通道、三个等待、粘贴、热词（玩家加的、删的自带词）、聊天区，“通用”那一份进 `*`；和自带的一样的不另存；超过现在上限的等待（每个 2000 毫秒、三个加起来少于 3000 毫秒）收到上限、不对的频道丢掉，各记一笔；只搬一次（`games.json` 里 `importedChat`）。旧文件不动。陪玩说明不归游戏库：外壳（伙伴那一块）搬进她的游戏记忆 `memory/games/<id>.md` 最前面一条。
- **升级：触发里的旧事件名**（ADR 069 第 4 期、ADR 072）：`src/upgrade.rs` 的 `RENAMED_EVENTS` 是游戏中心的 `game.started` / `stopped` / `focused` / `unfocused` 和这里的事件的对照表；外壳启动时照它改写一次玩家自动化的触发（标“已按新名字改写”），阶段、一局这些没有对应的不改、记一笔“这条触发不会再发生”。
- **英雄联盟、CS2、原神**：这三个游戏的数据在各自插件重做时从游戏库搬进插件设置。在那以前它们的聊天键、热词也在游戏库里（英雄联盟选人阶段照旧走英雄联盟插件的客户端发法）。
- **切频道**（`game-library.channel.next {game?}`）：按这个游戏声明的频道顺序（从默认那个往后）切到下一个，记在状态表 `channel.<游戏 id>`，自动化发聊天时自己带上；游戏库的默认频道不变。不给 `game` 是前台的游戏，没有就是最早开的那个。
- **导出的小 JSON**：`{"kotoneGame": 1, "id", "name", "processNames", "launchPath", "chat", "hotwords", "chatRegion"}`（`chat` 是插件标准的按键数据，`hotwords` 是生效的整张表）。
- **导入**（小 JSON 或旧的 `.kprofile`）：读名字、进程名、启动路径、图标，聊天键、频道、热词、聊天区（旧包里的也读；按键先照插件标准的规矩查，不对的不导入、说清楚）。游戏库里已经有这个 id 的（自带的也算）就是改这个游戏，不另加一个；新游戏照文件里的 id（第三方 `on_game` 插件写的就是这个 id），不合规的换一个新的；新游戏的进程名已经是别的游戏的拒掉（同一个进程不能认成两个游戏）；`generic` 留给通用设置，不能当游戏。
- 升级搬迁时旧文件里带路径的进程名（`C:\Games\x.exe`）取文件名，空的丢掉；旧文件不删（数据照留）。
- 打开程序、切前台用插件桥的 `kotone/desktop.open`、`kotone/window.focus`（以玩家的普通权限打开、切前台归地基）；关窗口、读注册表、看进程、取图标在 `src/` 里自己做。
- 只依赖 `kotone-plugin`：`cargo tree -p kotone-plugin-game-library` 里没有 `kotone-core`、`kotone-platform-windows`。
- 测试：`cargo test -p kotone-plugin-game-library`（假宿主 + 假进程表，不起真游戏、不碰真注册表的部分用夹具）。
