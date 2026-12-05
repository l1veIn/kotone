# ADR 068：所有插件在桥上重做，推送改成自带的自动化

落在：**插件**。英雄联盟、CS2、原神、音乐、游戏语音、同传、游戏库、语音输入一律按“工具 + 事件 + 界面 + 技能 + 自带的自动化”在插件桥上重做，不留旧的私有接口（待办 5）；推送全部拆成“事实 → 事件、规则 → 自带的自动化、说话弹卡片 → 输出”（待办 8，照锚点“例子：成装提醒”）。

这份讲统一的做法和顺序，并覆盖 CS2、原神、音乐、游戏语音、英雄联盟五个插件；游戏库、语音输入、同传各有一份（ADR 069、070、071）。

状态：已采纳（2026-11-29）· 第 4 步 · 依赖：第 3 步全部（ADR 065–067）

## 玩家能看到什么变化

- 每做完一个插件出一个 rc 给你试。
- 插件页的“推送开关”变成“这个插件带的自动化”：每条照样能开关，还多了参数。例如英雄联盟的“对面出装提醒”能选“只报关键装备 / 每件成装都报”“只报对面 / 所有人”。想改说法，可以跟她说，或者在「自动化」页复制一份自己改。
- 英雄联盟的 4 个一键喊话（闪现、战绩……）变成英雄联盟自带的自动化，你绑过的键照旧能用。
- 插件只在需要时启动：CS2、原神插件等对应的游戏开了才起来；网易云、游戏语音第一次用到时才起来。英雄联盟插件照旧一直开着（选英雄、房间里的卡片要它在客户端阶段就在）。（第 4 步实际：游戏语音、网易云、原神、CS2 也都是插件开着就起（`always`），原因见下面“启动时机”的注；第 4 步 9e-2 补注。）
- 插件的页面和卡片样子基本不变（改成 MCP App 以后可能有细微差别，每个 rc 里请看一眼）。

## 现状（照代码核实，2026-11-29）

| 插件 | 直接依赖的本体 crate | Rust 行数 | 工具 | 事件 | 推送 | 命令 |
|---|---|---|---|---|---|---|
| 英雄联盟 | core、mcp | 26 589 | 14 | 14 | 11 | 4 |
| CS2 | platform-windows | 3 489 | 4 | 9 | 5 | 0 |
| 原神 | core、platform-windows | 4 232 | 5 | 2 | 1 | 0 |
| 网易云音乐 | core | 4 858 | 12 | 0 | 1 | 0 |
| 游戏语音 | core、platform-windows | 2 037 | 5 | 1 | 1 | 0 |

（同传、语音输入见 ADR 071、070；游戏库还不是插件，见 ADR 069。所有插件还经 `kotone-plugin-api` 间接依赖 `kotone-core`。）

- **推送**都写在插件的 Rust 里：英雄联盟 `opening`（加载时双方战绩）、`summary`（结算总结）、`today`（今日胜负）、`champ-select`（选英雄时强度出装）、`augment-pick`（海斗三选一）、`enemy-ult`（大招英雄到 6 级）、`enemy-item`（成装 / 水银 / 重伤）、`spell-ready`（召唤师技能转好）、`objective`（资源刷新前 30 秒）、`enemies-down`（对面阵亡 3 个以上）、`my-death`（我阵亡时对面装备）；CS2 `bomb`、`bomb-ten`、`match-point`、`halftime`、`match-end`；原神 `runs`；网易云 `login`；游戏语音 `said`。只能整条开关（`plugins.<id>.pushes`）。
- **语音推送的避让**由 `VoiceArbiter` 做（ADR 061 已并进说话队列）。
- **英雄联盟的 4 个命令**都是带固定参数调 `lol.shout`。
- **往外写、碰外部的**：CS2 往游戏目录写 `gamestate_integration_kotone.cfg`（先备份同名文件）并在本机开 GSI 服务；原神改 BetterGI 配置里的 webhook（备份最近 5 份）并开 webhook 服务；游戏语音以管理员装 VB-CABLE、改 Windows 默认录音设备；英雄联盟从进程命令行读 LCU 令牌、经 `kotone-mcp` 连 OP.GG；网易云自己播放，靠 `she_is_audible` 压低音乐，读登录窗的 Cookie。
- **反向依赖**：`kotone-cli` 依赖网易云（`src/music.rs`，冒烟测试）；`kotone-agent` 测试依赖游戏语音；外壳 `agent/push.rs:559` 引用英雄联盟的页面常量。
- 插件写给伙伴的话在清单 `[agent] overview / rule`，经 `PluginText` 进系统提示。

## 设计

### 每个插件重做成同一个样子

```
plugins/<id>/
  plugin.toml            清单（ADR 065）：工具、事件、方法、资源、启动时机、界面、设置
  automations/*.luau     自带的自动化（ADR 067）——原来的推送和命令都在这里
  skills/<id>/SKILL.md   技能——原来的 [agent] overview / rule 并进来
  app/                   MCP App 页面（ADR 066）——原来的 ui/*.svelte
  src/                   插件进程：只依赖 kotone-plugin
  messages/  e2e/  README.md  design/
```

- **只依赖 `kotone-plugin`**（文件夹规矩 2）。现在用到的 `kotone-core` / `kotone-platform-windows` 的东西，要么换成桥的宿主服务（凭据、数据目录、下载、登录窗、合成、伙伴在不在出声），要么把那一小段平台代码搬进插件自己的 `src/`（例如 CS2 找 Steam 安装目录、游戏语音操作音频设备）。
- **插件自己的命令行和测试搬进插件文件夹**：`kotone-cli music` → `plugins/music/examples/smoke.rs`；`kotone-agent` 用到游戏语音的测试改用假插件。
- **往外写的东西**登记进清单的 `external_writes`，提供 `cleanup` 工具（CS2 删 cfg 并恢复备份；原神恢复 BetterGI 配置）。游戏语音装 VB-CABLE 由宿主弹 UAC，不让插件进程提权（ADR 065）。
- **启动时机**：CS2、原神 `on_game`；音乐、游戏语音 `on_demand`；英雄联盟 `always`（它要在客户端阶段——房间、选英雄——就发事件、走客户端接口发聊天，而游戏库的“游戏开了”看的是对局进程，现在的游戏配置里英雄联盟的进程名只有 `League of Legends.exe`）。（第 4 步实际：游戏语音、网易云、原神、CS2 都是 `always`——游戏语音要一直转发麦克风（3b 待定 1）；网易云启动就查登录过期（4a 待定 1）；原神由 BetterGI 自己开原神，原神关着时也要能启动 BetterGI、收“跑完了”（5a 待定 1）；CS2 只在启动时读 cfg，`on_game` 起来再写，第一局收不到数据（7a 待定 1）。只管某个游戏的写清单的可选 `games`（第 4 步 9e-1）。这几条待玩家定，见进度日志；第 4 步 9e-2 补注。）

### 推送怎么拆（每一条都照这三层）

1. **插件只给事实**：一条事件，字段写清楚（JSON Schema，ADR 065）。“哪些装备算关键”这类关于游戏里东西的固定规则归插件，写成事件里的字段（例如 `lol.item` 的 `kind`：成装 / 关键 / 重伤）。
2. **报不报、怎么报，由插件自带的自动化决定**，带参数。
3. **避让归地基的说话队列**：自动化只说明“多要紧”（`urgency`）、“多久以后就不用说了”（`expires`）；排队、高紧急度打断与低紧急度合并由队列自己做（ADR 061）。

| 原来的推送 | 事件（新增的标 ✚） | 自带的自动化（默认开关）| 输出 |
|---|---|---|---|
| 英雄联盟 `opening` | ✚ `lol.loading`（10 人战绩查完）（第 4 步实际：`lol.scouted`，10 人战绩查完时报，和旧推送同一时机；`lol.loading` 是进加载那一刻，给下面“报突破口”那条。第 8a 期定，9e-2 补注） | 加载时双方战绩（开） | `card`（战绩页） |
| 英雄联盟 `summary` | `lol.game_end` | 这局总结（开） | `card` |
| 英雄联盟 `today` | ✚ `lol.lobby` | 今日胜负（开） | `card` |
| 英雄联盟 `champ-select` | ✚ `lol.champ_select` | 选英雄时强度和出装（开） | `card` |
| 英雄联盟 `augment-pick` | ✚ `lol.augment_offer` | 海斗三选一（开） | `card` + `say` |
| 英雄联盟 `enemy-ult` | `lol.level` | 对面大招好了（开）；参数：哪些英雄、几级 | `say` + `line` |
| 英雄联盟 `enemy-item` | `lol.item`（加 `kind`） | 出装提醒（开）；参数：范围、报谁 | `say` + `line` |
| 英雄联盟 `spell-ready` | ✚ `lol.spell_ready` | 召唤师技能转好（开） | `say` + `line` |
| 英雄联盟 `objective` | ✚ `lol.objective_soon` | 资源刷新提醒（开）；参数：提前几秒 | `say` + `line` |
| 英雄联盟 `enemies-down` | ✚ `lol.enemies_down` | 对面倒了一片（开）；参数：几个 | `say` + `line` |
| 英雄联盟 `my-death` | `lol.my_death` | 我阵亡时看对面装备（开） | `card` |
| 本体的 `builtin-lol-scout-on-loading` | ✚ `lol.loading` | 进加载时让{名字}报突破口（关，第二档：叫伙伴） | `ask` |
| 英雄联盟 `builtin-lol-game-end-cheer` | `lol.game_end` | 打得好或连败时{名字}说两句（照现在） | `ask` |
| 英雄联盟 4 个 `shout-*` 命令 | — | 一键喊话 ×4（热键触发，绑过的键照搬） | `game_chat.send` |
| CS2 `bomb` / `bomb-ten` | `cs2.bomb_planted` | 下包倒数（开）；参数：剩几秒时提醒 | `card` + `say` |
| CS2 `match-point` / `halftime` / `match-end` | `cs2.match_point` / `halftime` / `match_ended` | 各一条（开） | `say` / `card` |
| 原神 `runs` | `genshin.run_finished` / `run_failed`（✚ `run_started`） | BetterGI 任务进度（开） | `card` |
| 网易云 `login` | ✚ `music.login_expired` | 登录过期提醒（开） | `card`（带“登录”按钮） |
| 游戏语音 `said` | `game-voice.said` | 替你说了一句以后留一张卡片（开） | `card` |

- 每条自动化的说法（文案）写在 `.luau` 里，玩家能看能改（改了就复制成普通自动化）。
- **说话像真人**（旧的“推送语音 = 预设的几个说法轮着用、按固定规则”）这个做法保留在自动化的源码里：几个说法放在一张 Lua 表里轮着用。
- **“这条推送内容变了就原地更新”**：卡片带一个 `key`，同一个 `key` 的卡片原地更新（ADR 066）。

### 每个插件要特别处理的

- **英雄联盟**：
  - 选人阶段发聊天走客户端接口 → 登记成 `game_chat.send` 的方法（场景：选人阶段）。对局中的聊天键、频道（现在在本体游戏配置里）挪进清单的 `[[methods]]` 按键数据（ADR 069 讲游戏配置怎么拆）。
  - 热词挪进清单（ADR 069）。
  - 12 个页面改成 MCP App，量最大，放在最后做（锚点）。
  - 读 LCU 令牌要读进程命令行：内置插件编进 Kotone、在 Kotone 进程里跑（ADR 065），和现在一样读得到。读不到时（例如客户端没开）报 `source.status("client", 不可用, 原因)`，伙伴和插件页都看得到，免得她编战绩。
- **CS2**：GSI 服务和 cfg 文件都在插件自己的进程里，照旧；`cleanup` 删 cfg 并恢复备份。
- **有频道的游戏插件**（英雄联盟、CS2）提供 `<id>.channel.next`（切到下一个频道），语音输入的“切换频道”自动化调它（ADR 070）。
- **原神**：BetterGI 的 webhook 照旧；`cleanup` 恢复配置。
- **网易云音乐**：登录窗、Cookie、凭据、下载走桥的宿主服务；“她出声时压低音乐”读桥的“伙伴在不在出声”；侧栏小播放条用 ADR 066 的固定位置；放歌标“玩家开的”，“停下”不停它（ADR 062）。
- **游戏语音**：提供 `game_voice.say` 的方法，入口回调里用桥的“用当前角色的声音合成”，把 PCM 送进虚拟麦克风；不再自己调 `Host::speak` 给玩家放一遍（要的话由它自带的自动化 `say`）。

### 收尾（英雄联盟做完以后）

- 删 `kotone-plugin-api`、外壳里内置插件的静态表、`DesktopHost`。
- 删推送这个概念：`PushSpec`、`[[pushes]]`、`Host::push`、`plugins.<id>.pushes`、插件页的 `PluginPushes`、`agent/push.rs` 里推送开关的判断、术语表里的“推送”。
- 删插件 `[[commands]]`（ADR 063）。
- 删清单的 `[agent]` 段和 `PluginText`。
- `crates/` 不再依赖任何插件（文件夹规矩 5；原写“规矩 6”，锚点里这一条是第 5 条，第 4 步 9e-2 改）：`cargo tree` 检查。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `plugins/<id>/ui/` | `plugins/<id>/app/` |
| 各插件 `src/pushes*.rs`、`watcher/auto_cards.rs`（英雄联盟） | 推送规则改写成 `automations/*.luau`；`src/` 只留发事件的部分 |
| 清单 `[agent]` | `skills/<id>/SKILL.md` |
| `crates/kotone-cli/src/music.rs` | `plugins/music/examples/smoke.rs` |
| `kotone-core/src/profile.rs` 里英雄联盟 / CS2 / 原神的聊天键、频道、热词 | 各插件清单（ADR 069） |
| `crates/kotone-plugin-api/` | 删除 |

## 分几期

第 4 步按这个顺序，每个做完出一个 rc：

1. 游戏库（ADR 069）——别的游戏插件靠它的事件启动，要先有。
2. 语音输入（ADR 070）——让 CapsLock 尽早回来。
3. 游戏语音
4. 网易云音乐
5. 原神
6. 同传（ADR 071）
7. CS2
8. 英雄联盟——最大，放最后（锚点）。
9. 收尾。

## 怎么验收

每个插件：

- `cargo tree -p kotone-plugin-<id>` 里没有 `kotone-core`、`kotone-platform-windows`。
- 它原来的每条推送，在回放测试里由对应的自带自动化产生同样的卡片 / 语音 / 一行字（英雄联盟、CS2 有现成的回放夹具）。
- 关掉某条自带的自动化，对应的卡片不再出现；调参数（例如“每件成装都报”）后行为跟着变。
- 插件页显示状态；对应的游戏没开时插件是“未启动”。（第 4 步实际：8 个内置插件现在都是 `always`，插件开着就起，没有“游戏没开所以未启动”的情况；原神、CS2 改成 `always` 的原因见 5a 待定 1、7a 待定 1，别的见上面“启动时机”的注。第 4 步 9e-2 审查补注）
- 卸载 CS2 插件：游戏目录里的 cfg 被删、备份恢复。

收尾以后：`grep` 不到 `PushSpec`、`Host::push`、`kotone_plugin_api`；`cargo tree -i` 对每个插件，依赖它的只有外壳。

## 风险

- **英雄联盟的工作量**：26 589 行、12 个页面、11 条推送。放最后，前面 7 个插件把标准和 SDK 磨好；英雄联盟内部再按“事件 → 自动化 → 页面”分几个提交。
- **语音推送的说法变生硬**：原来写在 Rust 里的几套说法要原样搬进 `.luau`，回放测试比对文案。
- **内置插件的平台代码搬进插件**：CS2、原神、游戏语音现在直接用 `kotone-platform-windows`，搬过去的那几段要带上测试，免得两份各自漂移。

## 施工后修订（玩家 2026-12-05 定，第 11f 期）

玩家定的 1 下半（第 4 步小结附录 A“英雄联盟”组“自动化关着插件照样干活”）。原来的决定文字不改，补：英雄联盟照插件桥的自带自动化开关通知（ADR 065 本期修订）按需停采，**只改这两样**：

1. **“海斗三选一”（`augment-pick`）关着**：不截屏、不做 OCR，没有本地模型时也不问要不要下载，不报 `lol.augment_offer`（`pushes::watch_augments` 多一个条件；插件设置“三选一时看画面”、“用网上的统计”照旧也管它）。
2. **“选英雄时强度和出装”（`champ-select`）关着**：选英雄时不去网上拉统计、不算卡片数据（`pushes::champ_select_stats`）；`lol.champ_select` 照报（本机客户端的事实，`hasCard` 是 false）。
3. 开着时和以前一样；重新打开后下一轮（三选一 1–2 秒、选英雄 2 秒）就照常。她主动调的工具（查强度、出装、对局……）不受开关影响：开关只管后台为那条自动化做的采集。宿主没说过（还没通知到）时当开着。
4. 还有几样后台采集也是“自动化关着照样做”，这一期没改（报告里列了，待玩家定）：进加载时查 10 个人的战绩（`lol.scouted`，“开局战绩”“加载时双方战绩”用）、结算时读这局详情（`lol.game_end`，“这局总结”“赢了 / 输了说一句”用）、进房间时读自己的战绩（`lol.lobby`，“今日胜负”用），都只读本机客户端，不连网、不截屏。
