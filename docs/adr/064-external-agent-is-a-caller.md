# ADR 064：外部 Agent 是第四个调用方

落在：**外部 Agent**（经出口接进来）。外部 Agent 只是又一个调用方：照权限表先问（ADR 059），抢键盘、抢说话、抢麦克风由地基统一安排，干活时往总线上发一个事件；呼叫只给伙伴，删掉“把呼叫转给外部 Agent”。

状态：已采纳（2026-11-29）· 第 2 步第 10 期 · 依赖：ADR 057、058、059、062

## 玩家能看到什么变化

- 外部 Agent 要做有影响的事会先问你（ADR 059），可以设成完全信任。
- “把呼叫交给外部 Agent”这个设置没有了：呼叫键、唤醒词、快捷指令听到的话一律交给她。这个设置界面上本来就没有开关（只能用命令行或外部 Agent 改配置），用过的玩家升级后会回到“交给她”，升级说明里写一句。
- 「停下」也会停外部 Agent 正在做的事（ADR 062）。

## 现状（照代码核实，2026-11-29）

- **出口**：工具服务（`kotone-tools`，loopback HTTP，`toolService.enabled` 默认关，只在启动时读）；描述文件 `~/.kotone/run/tool-service-s<会话号>.json`；MCP 服务端 `kotone.exe mcp`，实际代码在 `kotone-cli/src/mcp.rs`（848 行），锚点的目标是放在 `kotone-mcp`（现在只有客户端）；命令行 `kotone-cli`。
- **呼叫转给外部 Agent**：`assistant.route = agent` 时（`kotone-core/src/assistant.rs:31-46`），呼叫、快捷指令的原话变成 `user.request`（`companion/assistant.rs:200-282`、`companion.rs:501-518`），外部 Agent 用 `agent.requests` / `agent.request.claim` / `agent.reply` / `assistant.submit` 处理（`kotone-tools/src/agent_requests.rs`，286 行；`service_app.rs:175-186,534-600`）。前端没有设置控件。外部仓库 `dsh-game-communicate` 靠 `user.request` 把玩家的话投进 DSH（`docs/tool-service.md` 第 10 节）。
- **权限**：工具服务不做任何检查（ADR 059 处理）。
- **“外部 Agent 正在干活”**：没有这个信号，只有输入锁被占时的一句说明（`input_lock.rs:42`）。
- **对外事件**：工具服务自己的事件流，游戏事件不在里面（ADR 057 处理）。
- **调用方身份**：执行记录里只有 `sessionId = tool-service`，分不出是哪个外部 Agent。
- `integrations/skills/kotone/SKILL.md`（105 行）写着“不受琴音的权限规则约束”。

## 设计

### 身份

- 每个外部 Agent 连上来时报一个名字：MCP 用握手里的 `clientInfo.name`；HTTP 用请求头 `X-Kotone-Agent`；命令行用 `--agent <名字>`，不给就是 `cli`。
- 它就是 ADR 058 的 `Caller::ExternalAgent{name}`，权限表里一个名字一行（ADR 059），用量按它记（ADR 067），卡片和说话的来源写它。

### 呼叫只给伙伴

删掉 `AssistantRoute::Agent`、`user.request`、`agent.request.*` 事件、`agent.requests` / `agent.request.claim` / `agent.reply` / `assistant.submit` 四个工具、`agent_requests.rs`。外部 Agent 要对玩家说话，用地基的输出（`say` / `danmaku` / `card`，ADR 061）；要知道玩家在做什么，读总线上的事件。

伙伴把事派给外部 Agent（锚点：“伙伴可以把事派给外部 Agent，当作一件后台的事”）不在 0.2.0 里做，见下面“需要你定的”。

### 干活时发事件

- 新能力 `agent.working{doing, until?}` / `agent.idle`（只给外部 Agent 出口），往总线发 `kotone.agent.working{name, doing}` / `kotone.agent.idle{name}`（地基发的，来源是 `kotone`）。外部 Agent 开始一件会碰到玩家的事之前调一次，做完调 `agent.idle`；超过 `until`（默认 60 秒）没续就当它闲了。
- 外部 Agent 拿着输入锁时，地基自动当它在干活，不用它自己报。
- **伙伴怎么“看到”**：她不订阅总线（原则 4），也不往她的上下文里每轮塞这件事。地基维护一份“现在谁在干活”的状态，放进“现在的状态”工具 `kotone.state`（ADR 058）；她要操作游戏、说话之前用它查，或者在拿输入锁被拒时，回执里写明“Claude 正在操作游戏”，她据此不去抢。
- 抢键盘、说话、麦克风本来就由地基排（输入锁、说话队列、听），这个事件只是让伙伴知道，不是锁。

### 出口挪到锚点的位置

- MCP 服务端从 `kotone-cli/src/mcp.rs` 搬进 `kotone-mcp/src/server.rs`。`kotone.exe mcp` 和 `kotone-cli mcp` 调它。
- `kotone-tools` 只做工具服务（HTTP 协议、描述文件、事件筛子、限额）；工具列表从能力目录生成（ADR 058）。
- `integrations/skills/kotone/SKILL.md` 重写：照权限表、怎么处理 `PERMISSION_DENIED` 和 `STOPPED_BY_PLAYER`、干活时报 `agent.working`、事件从总线来。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-cli/src/mcp.rs` | `kotone-mcp/src/server.rs` |
| `kotone-tools/src/agent_requests.rs`、`service_app.rs` 里的请求和回复 | 删掉 |
| `companion/assistant.rs` 的 `RoutingHandler` 分流、`companion.rs` 里快捷指令转交 | 删掉 |
| `kotone-core/src/assistant.rs` 的 `AssistantRoute` | 删掉（配置里的 `assistant.route` 由 ADR 072 在升级时去掉） |

## 分几期

1. 身份：三种出口都带上名字，执行记录和用量里能看到。
2. 删呼叫路由和那四个工具；`docs/tool-service.md` 第 10 节、`SKILL.md`、术语表跟着改。
3. `agent.working` / `agent.idle` 和“现在谁在干活”的状态，放进 `kotone.state`；输入锁被占时的回执写明是谁。
4. MCP 服务端搬进 `kotone-mcp`。

## 怎么验收

- 用两个不同名字的 MCP 客户端连上来，权限页里出现两行；一个设成完全信任，另一个调 `game.act` 仍然要问。
- `grep` 不到 `user.request`、`AssistantRoute`、`agent.reply`。
- 外部 Agent 调 `agent.working{doing="帮你挂机刷本"}` 以后，玩家按呼叫键问“Claude 在干嘛”，她查 `kotone.state` 后回答它在挂机；她这时调 `game.act` 拿不到锁，回执写明 Claude 在操作。
- `cargo tree -p kotone-cli` 里 MCP 服务端来自 `kotone-mcp`。

## 风险

- **DSH 的 `dsh-game-communicate` 插件会断**：它靠 `user.request` 把玩家的话投进 DSH。0.2.0 起这条路没有了。DSH 那边要改成：玩家在 DSH 里跟它说话，它用 Kotone 的输出和工具干活。升级说明里写明。
- **名字是外部 Agent 自己报的**：本机的程序能读到描述文件，就能冒充别的名字拿到“完全信任”。这和现在“拿到描述文件就什么都能做”比是收紧了；更严的办法（每个外部 Agent 一个单独的凭证）等真有人用多个外部 Agent 时再做。

## 玩家定的（2026-11-29，照建议）

✅ **“伙伴把事派给外部 Agent”在不在 0.2.0 里做。** 锚点“开工前查漏”里写了“伙伴可以把事派给外部 Agent，当作一件后台的事”，但没有列进待办 1–8，第 2–4 步里也没有它。做它要定“派过去的事怎么回报、怎么停、花谁的钱”，是一件独立的事。
- **定了**：0.2.0 只删呼叫路由，不做派活；以后要做时单写一份 ADR。
- 没采用：0.2.0 一起做，那就在第 2 步末尾加一期，派活走 MCP 的任务（或 ACP），我再写一份 ADR。
