# ADR 075：共享世界状态表与 `on.when` 边沿触发

落在：**地基**（状态表）+ **自动化**（边沿触发器）。把“此刻世界长什么样”（`State`，电平）和“刚才一瞬间发生了什么”（`Event`，边沿，ADR 057）做成对偶双轨：插件把全量结构化快照静默写进地基内存状态表（不上事件总线、零噪音）；自动化既能零延迟读取任意命名空间的实时状态，也能声明 `on.when` 条件由地基自动做 `false → true` 边沿触发（带持续时间防抖与迟滞回差），彻底解决“未预设事件的长尾需求”。

状态：已采纳（2026-12-01）· 第 3 步第 5 期（ADR 073 之后、第 4 步重写现有插件之前）· 依赖：ADR 057、058、065、067

## 玩家能看到什么变化

- 你可以提出任何游戏接口里有数据、但插件没提前写专门事件的新规则，例如“我存款超过 3000 块还没回家时提醒我”“对面打野补刀超 150 告诉我”“活着只语音报成装、黑屏阵亡才弹卡片”，伙伴看一眼该游戏的状态说明就能直接写出自动化并生效，不需要等插件发新版。
- 这类状态规则天然只会在条件刚成立的那一瞬触发一次（不会每秒重复播报），也能设置“持续满几秒再提醒”。

## 现状（照代码核实，2026-12-01）

- `crates/kotone-core/src/catalog/state.rs`（253 行）已有 `kotone.state`：地基靠监听总线上的 `game.*` 事件维护 `Board`（`playing`），宿主拼上 `hearing`、`working`、`plugins`，只读、四出口都有。
- **缺口**：
  1. `kotone.state` 只覆盖 Kotone 自身的顶层运行态，**没有按插件命名空间隔离的共享世界状态表**；游戏细节只能靠每次跨进程/异步调插件工具（如 `game-library.state`、`lol.*`）现查；
  2. 自动化只支持 `on.event`（离散事件）、`schedule`（定时）、`hotkey`（热键），**没有基于状态快照的边沿触发器（`on.when`）**——遇到插件没预设事件的字段（金币、补刀、血量、对局时间），自动化要么写不了，要么只能定时轮询并自己手写防重标志位；
  3. 常规事件触发的自动化（例如 `lol.item`）无法零延迟读到“玩家此刻是不是阵亡黑屏”，难以按当前存活/阶段动态切换呈现方式。

## 设计

### 理论模型：State（电平）与 Event（边沿）双轨

照 FRP（Signal vs Event）与 Home Assistant / Prometheus 的经典做法，地基同时提供两套互补原语：

| 原语 | 管什么 | 走不走事件总线 | 典型例子 |
|---|---|---|---|
| **Event（ADR 057）** | 刚才一瞬间发生了什么（离散边沿） | 走总线（低延迟、广播、有流水） | 热键按下、语音出字、`lol.death`、`lol.item`、`cs2.bomb_planted` |
| **State（本 ADR）** | 此刻世界长什么样（连续电平快照） | **不上总线**（纯内存表覆写，零总线噪音） | `kotone`、`lol`（`phase`/`game_time`/`me.alive`/`me.gold`/`players`…）、`cs2`、`music` |

- **1Hz 轮询插件绝不把心跳塞进事件总线**：轮询型插件（如英雄联盟）照旧按自己的 1Hz 节拍拉全量数据，直接调桥的 `state.put` 覆写地基里自己的内存快照；推送型插件（CS2 / 游戏库 / 音乐）收到变化时调 `state.patch`。

### 一张共享状态表（`kotone-core::state::StateStore`）

- **命名空间隔离**：每个命名空间由拥有者独家写入：
  - `kotone`：地基自己维护（兼容并收敛现有 `kotone-core/src/catalog/state.rs` 的 `playing`、`hearing`、`working`、`plugins`）；
  - `<plugin_id>`：只允许对应插件进程经桥写（第三方插件不能写 `kotone` 或其他插件的命名空间）。
- **清单声明 Schema（接 ADR 065）**：插件可在 `plugin.toml` 的 `[state]` 段声明自己暴露的状态 JSON Schema（含字段含义与单位，如 `me.gold: 当前金币`）。伙伴调用 `state.schema{namespace}` 即可知晓全部可用字段，不再盲猜（第 3 步只有伙伴写自动化的那条后台的路能用，主会话暂不开，见“能力目录”）。
- **生命周期自动清理（无需心跳保活）**：插件进入「未启动 / 已停止 / 出错」或数据源报不可用（ADR 065）时，宿主立刻清空该 `<plugin_id>` 命名空间并重置依赖它的 `on.when` 边沿状态，绝不留“游戏已关还显示活着”的僵尸状态。
- **大小与频率上限**：单命名空间快照 JSON 上限（256 KB，只收 JSON 对象）。写入频率：每个插件每秒直接写 10 次，超了先回 ok、放进待写槽**尾沿合并**写最新一次（不丢最新态；到点写时校验不过只记插件日志，命名空间被清空时丢掉待写槽）。读永远是最新值；给订阅者的帧每命名空间每秒最多 10 帧，超频合并发最新，清空立刻发。
- **第三方插件的命名空间按不可信处理**：给伙伴的（`state.get` / `state.schema` 的结果）标不可信、包成数据块；给程序的（Lua `state(...)`、自动化调 `state.get`）只留它 `[state]` Schema 声明过的键、字符串值换成 `nil`，没 Schema 就什么都不留。`kotone` 命名空间里提到第三方插件时，名字换成插件 id、出错原因只留固定文案。`kotone` 和 Kotone 自带的插件不标。
- **与普通 MCP 的 `[[watches]]` 统一**：ADR 065 里给无事件普通 MCP 设计的 `[[watches]]`（宿主定时调只读工具），拉回的结果可以直接写进该插件的 `StateStore` 命名空间，从而自动复用同一套 `state.get` 和 `on.when` 边沿触发。

### 能力目录（登记进 ADR 058，只读）

| 能力 | 影响 | 出口 | 说明 |
|---|---|---|---|
| `state.get{namespace, path?}` | 只读 | 四出口 | 零延迟读内存状态表（Lua 里提供全局简写 `state("lol.me.alive")` 或 `state("lol")`，和 `state.get` 同一个函数、同一套权限）；路径支持带引号的方括号（`watches["farm.ripe"].x`）；不跨进程调用插件 |
| `state.schema{namespace?}` | 只读 | 伙伴、外部 Agent（标 `not_for_programs`：自动化、热键调不了） | 返回已注册命名空间列表或指定命名空间的字段 Schema 与说明，供伙伴按需编写 `on.when` 自动化 |
| `kotone.state` | 只读 | 四出口 | 保持兼容，底层改为直接读 `StateStore` 的 `kotone` 命名空间 |

**伙伴主会话暂不开 `state.get` / `state.schema`**（玩家 2026-12-02 定）：照 `kotone.state` 只给后台任务，伙伴写自动化那条后台的路能用 `state.schema` 查字段。第 4 步英雄联盟开始往状态表写实局数据时，连同 `kotone.state` 一起评估开给主会话（纯内存只读）。

插件桥侧新增两项宿主服务（仅 `Exits::Plugin`，且只能写自身 `<id>` 命名空间）：
- `state.put(value)`：整块覆盖更新本插件状态快照；
- `state.patch(partial)`：局部字段合并更新本插件状态快照。

### 自动化第四种触发器：`on.when`（状态边沿触发）

在 ADR 067 的自动化头注释中，除 `on.event`、`schedule`、`hotkey` 外，新增 `on.when`：

```lua
--[[kotone
id = "gold-reminder"
name = "存款超 3000 提醒回家"
on = { state = "lol", when = "me.gold >= 3000 and me.alive", for_secs = 3, reset_when = "me.gold < 2500" }
]]
say{ text = "身上有三千多块了，找机会回城补装备", urgency = 1, expires = 10 }
```

- **触发机制**：
  1. **定向评估**：只在 `state = "<namespace>"` 实际收到更新（且至少有一条启用的 `on.when` 订阅它）时求值；没开游戏或无人订阅时 **零 CPU 开销**；
  2. **边沿语义（`false → true`）**：地基/自动化引擎为每条 `on.when` 维护 `{ was_true: bool, true_since: Option<Instant> }`。只有条件从 `false` 变为 `true`（并持续满足 `for_secs`，默认 `0`；`for_secs` 有自己的到点时间，不靠下一帧）那一瞬间触发一次自动化，之后条件一直保持 `true` 不会重复触发。**保存时条件已经成立不算“刚成立”**：按保存那一刻的快照定初始状态，要先变假再变真才触发（照 Home Assistant，不然一保存就响一次）；
  3. **迟滞回差（`reset_when`，可选）**：提供 `reset_when` 时，触发后必须等到 `reset_when` 为真才把 `was_true` 置回 `false`（防止金币在 2999–3001 或血量在 19%–21% 反复横跳刷屏）；放开以后同样要先变假再变真才再触发。不提供时，条件本身变为 `false` 即重置；
  4. **纯只读沙盒求值**：`when` / `reset_when` 表达式在受限的纯只读求值器里运行（只能读传入的快照字段与基础比较/逻辑/集合运算，**禁止任何 IO、工具调用、副作用**，单条求值带微秒级指令上限），确保 1Hz 跑几十条条件总耗时 `< 1ms`。每批另有总时限；**一条条件连续 5 次跑超限就先停掉**（只停这一条，写日志，下次保存时提醒），超时过的排在批尾。
- **复位**：命名空间清空（插件停了、崩了、数据源不可用）、开局（`game.match_started`）、退出游戏（`game.stopped`）时，该命名空间下全部 `on.when` 的 `was_true` 自动复位，不把上一局的触发状态带进下一局；开局 / 退出游戏管哪些命名空间按插件清单的 `games` 认。**一局结束（`game.match_ended`）不复位**：局后结算的快照多半还满足条件，复位了局后会多报一次。
- **`on.when` 触发的 `ask()` 次数**：按（自动化，命名空间）计，管游戏的命名空间每局 3 次，不分局的（`kotone`、音乐这类）每小时 3 次；被挡时写进这次执行的日志。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-core/src/catalog/state.rs`（只管 `kotone.state`） | `kotone-core/src/state/{mod,store,schema,eval}.rs`（共享状态表、Schema 注册、只读条件求值器的**接口**）；`catalog/state.rs` 保留 `kotone.state` 能力定义并读 `StateStore["kotone"]` |
| （新） | 求值器的 Luau 实现 `kotone-script/src/when.rs`（`kotone-core` 不依赖 mlua） |
| `kotone-script/src/triggers.rs`（ADR 067 搬入） | 扩展支持 `on.when` 边沿状态机（`was_true`、`for_secs`、`reset_when`，`triggers/state.rs`）及 Lua 全局函数 `state(path)`；桌面端 `automation/on_when.rs` 接上 |
| `kotone-plugin`（ADR 065） | 桥新增 `state.put` / `state.patch`（写入频率 `src/state_writes.rs`，真假宿主共用），清单新增可选 `[state]` Schema 段，生命周期停/崩自动清理命名空间 |

## 分几期

1. **地基状态表**：建 `kotone-core::state`（`StateStore`、命名空间隔离、Schema 注册、大小与频控、只读表达式求值器）；把现有 `kotone.state` 收进 `kotone` 命名空间；`state.get` / `state.schema` 登记进 ADR 058 能力目录。
2. **接入插件桥（ADR 065）**：桥暴露 `state.put` / `state.patch`，清单支持 `[state]` Schema，插件停止/崩溃/数据源不可用自动清空对应命名空间，`[[watches]]` 结果接入状态表。
3. **接入自动化（ADR 067）**：`kotone-script` 实现 `on.when`（`state`、`when`、`for_secs`、`reset_when` 边沿触发）与 Lua `state(...)` 读取函数；用 `hello` 插件和模拟 1Hz 快照跑通端到端验证（第 4 步重写游戏库、CS2、英雄联盟等插件时直接按此标准上报状态）。

## 怎么验收

- 单元测试：
  - 1Hz 连续写入 100 次 `me.gold = 3050, 3100, ...`，`on.when = "me.gold >= 3000"` 只触发 **1 次**；加 `reset_when = "me.gold < 2500"` 后，金币跌到 2700 再涨回 3100 不再触发，跌到 2400 再涨回 3000 才触发第 2 次；
  - `for_secs = 3` 时，条件只满足 2 秒就变假不触发，连续满足满 3 秒才触发 1 次；
  - `state.put` 不会往 `kotone-core::bus` 产生任何事件（总线事件数为 0）；
  - 插件停止或崩溃后，`state.get("<id>")` 返回空，依赖它的 `on.when` 状态位复位；
  - 第三方插件试图写 `kotone` 或其他插件的命名空间被拒绝；`when` 里试图调用副作用/死循环被求值器拒绝或超时中止。
- 端到端测试：模拟 1Hz 状态快照 + 一条事件自动化在源码里读 `state(...)` 分流语音/卡片 + 一条伙伴新写的 `on.when` 自动化（存款超 3000 提醒），全部按预期触发。第 3 步用 `hello`（经插件桥每秒写状态）和测试插件 `farm` 代替英雄联盟：本体代码里不能写插件的事件名，英雄联盟第 4 步才上插件桥。

## 风险

- **状态快照被滥塞大二进制数据（如整张截图）**：限定单命名空间 256 KB 上限且仅允许结构化 JSON；图片/音频永远走产物 id（`screen.capture`）和流式地基，不进状态表。
- **`when` 表达式语法与 Lua 差异让伙伴写错**：求值器直接复用极简只读 Luau 表达式沙盒（注入快照表为只读环境、零全局副作用函数、严格指令步数上限），这样伙伴写 `when` 和写自动化本体用完全同一种语法，几乎零出错率。

## 第 3 步施工后修订（2026-12-02，玩家已定）

照第 3 步施工的实际做法和玩家 2026-12-02 的决定改了上面几处文字，决定方向不变：

1. **求值器放哪**：接口在 `kotone-core::state::eval`，Luau 实现在 `kotone-script/src/when.rs`（`kotone-core` 不依赖 mlua），“文件挪到哪”表跟着改。
2. **写入频率上限**：原文“每秒 10 次，超频节流只留最新一帧”。实际是每插件每秒直接写 10 次、超了尾沿合并写最新一次（不丢最新态）；给订阅者的帧另限每命名空间每秒最多 10 帧。
3. **`state.schema` 只给伙伴和外部 Agent**：照能力表，为此加了 `not_for_programs` 标记，自动化、热键调不了。
4. **第三方命名空间**：给伙伴标不可信、包成数据块；给程序只留 `[state]` Schema 声明过的键、字符串换成 `nil`。
5. **路径**：支持带引号的方括号（`watches["farm.ripe"].x`），观察项的事件全名带点。
6. **`on.when` 的语义**：保存时已成立不算刚成立；`reset_when` 放开后要先变假再变真；清空 / 开局 / 退出游戏复位（按插件清单 `games` 认），一局结束不复位；连续 5 次超限的条件先停掉。
7. **`on.when` 触发的 `ask()`**：管游戏的命名空间每局 3 次，不分局的每小时 3 次。
8. **端到端验收**：用 `hello`（经插件桥）和测试插件 `farm` 代替英雄联盟。
9. **伙伴主会话暂不开 `state.get` / `state.schema`**（玩家新定）：第 4 步英雄联盟开始往状态表写实局数据时，连同 `kotone.state` 一起评估开给主会话（纯内存只读）。
