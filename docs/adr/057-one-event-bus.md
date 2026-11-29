# ADR 057：一条事件总线

落在：**地基**（事件总线）。把游戏中心的分发、给外部 Agent 的对外事件流、给界面的事件合成一条总线；对外事件改成从总线上筛出去（待办 1）。

状态：已采纳（2026-11-29）· 第 2 步第 2 期 · 依赖：ADR 055

## 玩家能看到什么变化

没有。自动化照样在游戏事件上触发，界面照样刷新。外部 Agent 能读到的事件变多了（游戏事件也能读到），玩家看不到区别。

## 现状（照代码核实，2026-11-29）

现在有四条线，互不相通：

1. **游戏中心**（`kotone-core/src/games.rs` + 外壳 `games.rs`）。事件 `GameEvent{id,type,game,match,time,gameTime,source,data}`（`:112-130`）。外壳的 `dispatch`（`:120-148`）一次做五件事：写日志、发界面 `kotone://game`、发进内部广播通道（容量 256，订阅的只有对局复盘 `recap.rs:43`）、`game.started` 时切游戏配置、直接调自动化 `run_on_event`（不走订阅）。第三方观察项走另一条 `push_third_party`（`:153-186`），只交给自动化。
2. **对外事件流** `kotone_tools::events::EventBus`：17 种事件（`app.*`、`user.request`、`agent.*`、`runtime.phase`、`automation.saved/deleted/finished`、`companion.check.*`、`model.download.*` 等），有界 1000 条，游标 `ev1.<实例>.<序号>`。游戏事件不在里面。`event.read` 的说明只写了其中 8 种（`catalog.rs:974`）。
3. **界面事件** `kotone://…`：后端用到 42 个名字，约 69 处 `.emit(`，其中编排器经 `Emitter` trait 转发（`events.rs:39-180`）。
4. **流程日志** `process_log`：`kotone://process` 事件经 `events.rs:176` 落盘到 `diagnostics/events.jsonl`，另有 8 处直接调 `record_activity`。
- **私有字段**：事件可以把字段标成 `private`（`games/catalog.rs:47-51`），只在 `game.state` 给伙伴时去掉。声明它的只有同传和语音输入。自动化 `ask()` 叫伙伴时整个事件原样附上，私有字段并没有去掉（`agent/relay.rs:149-153`）。
- 自动化程序本身不发事件；`automation.*` 三种是宿主在保存、删除、跑完时发的。

## 设计

### 一条总线，一个事件格式

`kotone-core::bus`，进程内只有一份：

```rust
pub struct Event {
    pub id: String,          // evt_…，全局唯一
    pub seq: u64,            // 本实例递增
    pub r#type: String,      // "<来源 id>.<名字>"，例如 lol.item、game-library.started、kotone.app.started
    pub version: u32,        // 主版本（ADR 065：同一主版本里只许加字段）
    pub source: Caller,      // 谁发的（见下“调用方只有一套”）
    pub time_ms: u64,
    pub game: Option<String>,
    pub r#match: Option<String>,
    pub data: serde_json::Value,
}
```

- `bus::publish(event)`：任何块都能发。发之前按事件目录检查类型是否登记过；开发模式下按 Schema 校验 `data`，不合格直接报错。
- **事件目录**在这一期建：现在的 `games/catalog.rs` 搬到 `kotone-core/src/catalog/events.rs`，每种事件记类型、主版本、Schema、来源、给不给外部 Agent、能不能触发自动化。ADR 058 的能力目录建在它旁边，两者合起来是“一份目录”。

### 调用方只有一套

总线是第一个要知道“谁发的”的地方，所以调用方在这一期定义，后面权限、输入锁、输出、用量都用它（ADR 058–067）：

```rust
pub enum Caller {
    Player,                                     // 玩家自己（按键、点页面）
    Kotone,                                     // 地基自己（例如“停下”、本机状态变化）
    Companion { background: bool },             // 伙伴；后台的事 background = true
    Automation { id: String, author: Author },  // Author = Player | Companion | Plugin(id) | ExternalAgent(name)
    Plugin { id: String },
    ExternalAgent { name: String },
}
```

替掉现在的四种写法：`Speaker`（`send_to_game.rs:63`）、`plugins::Caller`（`plugins.rs:715`）、`InputUser`（`input_lock.rs:27`）、执行记录里的 `sessionId`。事件类型的前缀就是来源 id：插件是 `<插件 id>.`，地基是 `kotone.`。
- `bus::subscribe(过滤)`：按类型前缀订阅，拿到一个有界的接收端。慢的订阅方被挤掉时记一条日志，**不阻塞发的一方**。
- 每个来源有频率上限（默认每秒 20 条，超了的丢掉并记日志），插件桥沿用这个上限（ADR 065）。

### 谁订阅

| 订阅方 | 拿什么 | 替掉 |
|---|---|---|
| 自动化的触发（`on`） | 全部可触发的事件 | 外壳 `dispatch` 里直接调 `run_on_event`、`push_third_party` |
| 界面出口 | 全部，转成一个 Tauri 事件 `kotone://bus` | `kotone://game` 和其它表示“某件事发生了”的 `kotone://…` |
| 对外筛子 | 能力目录里标了“给外部 Agent”的事件 | 工具服务自己的 `EventBus` 里的发送方 |
| 流程日志 | 白名单里的类型，只记元数据 | `kotone://process` → `record_process_event` |
| 对局复盘（ADR 069 之前） | `*.match_ended` | `games::subscribe` |

**伙伴不订阅**（原则 4）：她靠自动化的 `ask()` 被叫起来，或者用“现在的状态”工具（`game.state`）自己查最近的事。

### 对外事件流变成一个筛子

`kotone_tools::events::EventBus` 不再有自己的发送方，改成订阅总线、只留标了“给外部 Agent”的那些，其余照旧：有界 1000 条、游标 `ev1.<实例>.<序号>`、失效报错不跳过、`event.read` 和 `GET /v1/events` 接口不变。游戏事件从此也能读到（以前要用 `game.state` 的 `recent`）。`event.read` 的说明改成从事件目录生成，不再手写。

### 什么不进总线

- **高频的流**：音量、边说边出字、润色时的流式出字。它们不是“发生了一件事”，由“听”直接画到悬浮窗（锚点“流式内容由地基直接画，不经过脚本”），继续走它们自己的界面通道（`kotone://level`、`kotone://partial`……，改名归到 `kotone://hearing/*`）。
- **只是让某个页面刷新的信号**（例如 `kotone://automations-updated`）：如果它对应一件事（自动化保存了），就改发总线事件、页面订阅那个事件；如果只是界面内部的（主题切换），留在界面里。

### 私有字段删掉

`EventSpec.private`、`data_for_her`、`summary` 里的去字段逻辑一起删（锚点原则 4：伙伴能不能看某样东西由权限决定）。同传和语音输入清单里的 `private = […]` 跟着删。“别人说的原话”属于别人写的数据，按 ADR 059 的规矩标成“不可信”，伙伴读到时当数据对待。

### 游戏中心这一期只拆“转发”

`games.rs` 的进程轮询、阶段合成、切游戏配置这一期不动，只是 `dispatch` 改成 `bus::publish`，原来的五件事都变成订阅方。识别、启动、切换在 ADR 069 搬进游戏库插件，那时轮询的代码也跟着走。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-core/src/games.rs` 里的 `GameEvent`、广播 | `kotone-core/src/bus.rs`（新）；`games.rs` 只剩状态和阶段，ADR 069 搬走 |
| `kotone-core/src/games.rs` 的 `Triggers`（`for`、冷却、每局一次） | `kotone-core/src/automation/`（随 ADR 067 进 `kotone-script`） |
| `kotone-core/src/games/catalog.rs`（事件目录） | `kotone-core/src/catalog/events.rs`（ADR 058 在旁边加能力目录） |
| （新） | `kotone-core/src/catalog/caller.rs`（`Caller`） |
| `foundation/events.rs`（`TauriEmitter`） | `foundation/bus.rs`：界面出口 + 听的流 |
| `kotone-tools/src/events.rs` | 原地，改成订阅总线的筛子 |

## 分几期

1. 建 `bus`、事件目录、`Caller`，游戏中心的 `dispatch` 改发总线；自动化触发、界面、复盘改订阅。第三方观察项也发进总线（旧的“只交给自动化”作废，锚点待办 4）。
2. 对外事件流改成筛子；工具服务里原来直接发的 17 种改为发总线。
3. 界面里表示“发生了一件事”的 `kotone://…` 改成 `kotone://bus`；流程日志改订阅。
4. 删私有字段。

## 怎么验收

- 全仓库只有 `bus::publish` 一个发事件的口子：`grep` 不到 `broadcast::channel` 用来发领域事件，不到 `push_third_party`，工具服务里不到 `events.publish(`。
- 英雄联盟 / CS2 的回放测试里，同一串事件触发的自动化、界面卡片和以前一样。
- `kotone-cli tools call event.read '{"types":["lol.*"]}'` 在一局里能读到 `lol.item`。
- 事件目录里每一种事件都有 Schema，`event.read` 的说明和目录一致（测试比对）。

## 风险

- **顺序**：以前 `dispatch` 里先切游戏配置再跑自动化，变成订阅以后顺序不保证。依赖“切完配置再触发”的只有 `game.started`，第 1 期里切配置保持同步调用，ADR 069 再改。
- **订阅方掉事件**：有界接收端被挤掉会丢事件。自动化触发的接收端容量给大（1024），并在日志里记“丢了几条”；流程日志丢了无所谓。

## 玩家定的（2026-11-29，照建议）

✅ **宿主替自动化发的“生命周期”事件（`automation.saved` / `deleted` / `finished`）上不上总线。** 原则 4 说“自动化暂时不往总线上发事件，这样不会互相触发转圈”。这三种不是自动化程序自己发的，是 Kotone 在保存、删除、跑完一条自动化时发的，外部 Agent 现在靠它们知道自动化跑完了。
- **定了**：上总线（外部 Agent 还能收到），但在事件目录里标成“不能触发自动化”，自动化的 `on` 不能订阅 `automation.*`。这样不会转圈，原则 4 的用意守住了。
- 没采用：不上总线，只留在对外事件流里——那就又多了一条线，和“只有一条”冲突。
