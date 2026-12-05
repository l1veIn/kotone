# ADR 061：输出是一套原子动作，只有一个说话队列

落在：**地基**（输出、当前会话）。伙伴、自动化、插件、外部 Agent 碰到玩家的方式只有一套、每个一个名字；全 Kotone 只排一个说话队列；“发到游戏聊天”这类事由地基给入口、插件给方法（待办 2 的后半，加上“堵上插件绕过开关的口子”）。

状态：已采纳（2026-11-29）· 第 2 步第 6 期 · 依赖：ADR 058、059、060

## 玩家能看到什么变化

- **同一时刻只有一句话在说。** 插件、自动化、外部 Agent 要说的话都和她排同一个队：她在说话时先等着；你按着呼叫键时不插嘴；等太久就不说了（会改成弹幕的照旧改成弹幕）。以前只有插件的语音推送这么排，现在所有说话都这样。
- 卡片上除了写哪个插件，还写**哪条自动化**发的。
- 自己写自动化的玩家：程序里多了 `ask_player("…")`（问你一句，等你点或说“可以 / 不要”）；`toast` 改叫 `danmaku`，`push` 改叫 `line`（升级时自动改写）。
- 其余不变：她的声音、头像、弹幕样子、悬浮窗都照旧，设置还在角色页「交互」里。

## 现状（照代码核实，2026-11-29）

- **说话没有统一的队列。** 只有一把“播报锁”（`assistant.rs:30-31` 的 `output_lock`），先来后到，没有优先级。所有出声最后都落在 `SpeechOutput::speak_if_current`（`kotone-core/src/speech.rs:89`）。
  - **不拿锁的**：`speak_now`（`reply.ask`、唤醒应答，`assistant.rs:360-387`，先掐掉正在播的）、`voice_reply` 的 `show_danmaku`。
  - **优先级、冷却、过期只有插件的语音推送有**：`VoiceArbiter`（`kotone-agent/src/push_voice.rs:20-25`）300 毫秒内只说最要紧的、冷却 20 秒、排 5 秒没轮到就不说。它的注释写明 `Host::speak` 和她自己的话不归它管。
  - **“玩家在说话时不插嘴”**只看麦克风开着没有（`active_captures`），在五处各自检查；只出弹幕时不等。
  - “停下”只取消正在播的那一条，排着的不清（`assistant.rs:62-63`）。
- **说一句有四个入口**：伙伴 `speak` → `deliver_voice_reply`；自动化 `say()` → `deliver_text_with`；外部 Agent `agent.reply` → `deliver_text`（最多积压 8 条）；插件 `Host::speak` → `speak_in_turn`（没有期限）。另有 8 处直接调 `deliver_text`。
- **插件绕过开关的口子**：
  - `Host::speak` 什么都不查，插件后台循环也能直接让她开口（`plugins.rs:490-494`，现在的调用方是游戏语音的 `echo_to_player`）。对比 `send_to_game` 查内置、开关、调用者，`push` 查清单和开关。
  - `Host::synthesize` 不查（`voice_chat.say` 靠它往虚拟麦克风送声音）。
  - `Host::player_says` 不查调用者，以“玩家亲口说的”名义发起她的一轮、会花钱（同传用它开始和停止）。
  - 第三方插件三样都用默认实现，一律拒绝。
- **卡片和一行字**：记进当前主会话（`when_free.rs:290-303` 选对话），她忙时排在“桌子”上。推送那条是 `Notice`，不发给模型；带了 `note` 才另追加一条消息给她（`kotone-agent/src/push.rs:117-141`）。卡片 `PushCard` 只有 `title/uri/params/data`，没有文字摘要（`kotone-plugin-api/src/push.rs:102-115`）。来源有 `plugin`、`pluginName`、`trigger`；自动化的一律显示成“自动化”。
- **当前会话**：全局只有一个 `index.current`（`kotone-ai/src/agent/store.rs:443-457`）。对话没有角色字段，换角色就新开一段（`roles.rs:197-209`）。声音取当前角色的（`roles::cached_voice`），头像取全局设置；所有输出都用她的声音，`Host::speak` 和 `synthesize` 也是。
- **输出的样子挂在伙伴的设置下**：`default_delivery`、弹幕的速度字号位置颜色、气泡都在 `AssistantConfig`（`kotone-core/src/assistant.rs:49-104`）。
- **发到游戏聊天**已经只有一个入口 `GameChat::send`（`send_to_game.rs`），`Speaker` 四种、回执 `ChatOutcome`、失败原因 21 种。方法：英雄联盟插件的客户端接口（清单 `[[send_to_game]]`）；没登记的游戏用本体的按键发法，读游戏配置的聊天键、延时、频道；Source 2 控制台通道写 cfg 再按 F23。`chat()` 没有次数上限。
- **读游戏聊天**没有入口：`companion.read_chat`（截前台、有 `chat_region` 就只识别那块）、`chat.track.*`、`screen.at_speech`。`chat_region` 代码里没有任何地方会把它设成有值。自动化不能读。
- **问玩家**：自动化的 `ask()` 是叫伙伴，不是问玩家；自动化没有问玩家的函数。外部 Agent 和 MCP elicitation 都没有。

## 设计

### 七个输出，一个名字

| 输出 | 名字（四个出口都用） | 影响 | 说明 |
|---|---|---|---|
| 说一句 | `say` | 动本机 | 用当前会话的角色的声音念出来；参数 `text`、`urgency`（0–3，默认 1）、`expires`（多少秒以后就不用说了，默认 10）、`fallback`（念不出来时改弹幕，默认是） |
| 弹幕 | `danmaku` | 动本机 | 从右往左飘的字（现在的样子） |
| 卡片 / 一行字 | `card` | 动本机 | 落进当前会话，悬浮窗按规则弹出。必带 `summary`（一句文字摘要）；可带界面（ADR 066 的 MCP Apps 页面）；可带 `key`：同一个 `key` 的卡片原地更新，不另发一张（现在推送就是这样）。只有 `summary` 的卡片就是“一行字”，Lua 里 `line("…")` 是它的简写 |
| 发到游戏聊天 | `game_chat.send` | 对外 | 入口，方法由插件给（见下） |
| 说到游戏语音里 | `game_voice.say` | 对外 | 入口，方法由游戏语音插件给 |
| 叫伙伴 | `ask` | 对外（会花钱） | 往当前会话放一条带来源的消息，让伙伴跑一轮（现在自动化的 `ask()`） |
| 问玩家 | `ask_player` | 只读 | `ask_player{text, choices?, timeout?}`：问一句，等玩家回答——卡片上的按钮（默认“可以 / 不要”，`choices` 可以换），或者通话里说出来；返回选中的那一项，超时返回空 |

（“影响”一列是能力目录里的分级。说一句、弹幕、卡片、问玩家对谁默认都允许，见 ADR 059。）

- 伙伴的 `speak` 工具改名 `say`（边生成边念照旧，是 `say` 的流式版本）；`reply.ask` 是 `ask_player` 在通话里的样子。外部 Agent 的 `agent.reply` 删掉，改用 `say` / `danmaku` / `card`。
- 每个输出都带调用方（ADR 058 的 `Caller`），卡片上照它标来源：“英雄联盟 · 成装提醒”“自动化 · 连败安慰”“外部 Agent · Claude”。

### 当前会话

- **当前会话 = 玩家在前台的那个会话**，就是现在的 `index.current`。语音、打字、卡片都进它。
- 输出用当前会话的角色的声音和头像。现在一段会话只属于一个角色（换角色就新开），所以“当前会话的角色”就是当前角色，行为和现在一样；地基从会话取角色，而不是从全局设置取，以后一个会话一个角色时不用再改。
- **进不进伙伴的上下文**：卡片是给玩家看的，不进。只有调用方标了 `tell_her = true`，卡片的 `summary` 才作为一条消息进她的上下文（替掉现在推送的 `note`）。
- 输出的设置从 `assistant.*` 挪到 `output.*`（`defaultDelivery`、弹幕、气泡），界面位置不变。升级到 0.2.0 时这几项怎么迁移由 ADR 072 决定（第 2 步开发分支上暂时把旧值迁过来，玩家看到的不变；0.2.0 发版时照 ADR 072 和锚点“其余配置恢复默认”的规矩办。✅ 玩家 2026-12-01 定：这句交给 072）。

### 一个说话队列

`kotone-core::output::SpeechQueue`（纯逻辑）+ `foundation/output/`（桌面那一半）。所有出声都进它，没有例外（`speak_now`、流式念、唤醒应答、插件、推送语音、外部 Agent 都进）。规则照锚点“避让归地基里的‘说一句’”：

1. **同一时刻只说一句，高紧急度可打断低紧急度**：排着的按 `urgency` 选最要紧的；同样要紧的先来先说。新到一条的 `urgency` 严格高于正在念的、且达到可打断门槛（默认 `urgency >= 2`，可配置）时，可以掐掉正在念的低紧急度语音（伙伴自己的回答除外）；被掐掉的那句不再重念，`fallback` 为真则改为弹幕。
2. **伙伴在说话时先排着。** 伙伴自己的话排在最前面，不被普通提醒打断，也不掐掉正在念的那一句。照现在保留两个例外：唤醒应答和通话里的追问（现在的 `speak_now`）会掐掉正在念的话，被掐掉的那句不再念。
3. **玩家在说话时不开口**：玩家按着呼叫键或说话键、麦克风正在收音时，排着等。“麦克风在收音”的判断照现在（`active_captures`），只是从五处各查一次变成队列里查一次；通话里她自己的回答照现在的规则不受这一条挡。
4. **过时就不说**：过了 `expires` 还没轮到，就丢掉（`fallback` 是真的改成弹幕）。
5. **不做硬冷却丢弃，低紧急度扎堆时排队或合并播报（玩家 2026-11-30 定）**：去掉原来 `VoiceArbiter` 按插件 20 秒硬冷却直接丢信息的做法（免得真实关键信息因冷却漏报）。不那么紧急的信息在短窗口（`merge_window_ms`，默认 300 毫秒）或排队期间积压多条时，进队列一条一条播，或按规则把多条合并成一句简短播报（`merge_max_items` 默认 3 条、队列上限 `queue_max_len` 默认 8 条），过时由 `expires` 兜底降级为弹幕。**接缝（ADR 073）**：可打断紧急度门槛、合并窗口、合并上限、队列上限抽成 `SpeechQueueConfig` 结构体（不写死字面量），同时保留轻量内存环形缓冲记录最近输出与过期/打断记录，供 ADR 073 注册进统一配置目录与 `output.recent`。
6. **“停下”清空整个队列**（ADR 062）。

`VoiceArbiter` 并进这个队列后删掉。弹幕不排队（它不出声），但全局只有一个弹幕位置，照现在；**接缝（ADR 074）**：弹幕是未来「覆盖层」地基的第一个视觉原语，桌面实现拆进 `foundation/output/danmaku.rs` 时保持无业务耦合、暴露显式清屏函数，方便 ADR 074 收拢进 `foundation/overlay/`。

### 入口和方法

原则 6：地基管入口（一个名字、一套权限、一把输入锁、一份回执）和原语，“这个游戏怎么做”是插件提供的方法。这一期先把三个入口立起来，方法照现在的来源接上；插件桥做好以后（ADR 065），方法改由插件经桥注册。

| 入口 | 方法（第 2 步） | 方法（第 4 步以后） |
|---|---|---|
| `game_chat.send(text, channel)` | 英雄联盟客户端接口（选人阶段）；本体按键发法（读游戏配置）；Source 2 控制台通道 | 各游戏插件清单里的按键顺序或工具；没有专门插件的游戏用游戏库里的一份数据（默认“回车 → 打字 → 回车”） |
| `game_chat.read()` | `companion.read_chat` 的做法：截前台，有 `chat_region` 就只识别那块 | 各游戏插件给聊天区位置或工具（英雄联盟选人阶段走客户端接口） |
| `game_voice.say(text)` | 游戏语音插件的 `voice_chat.say` | 游戏语音插件经桥注册的方法 |

- **同一个入口有几个方法时**：专门插件 > 游戏库 > 内置默认，玩家可以按游戏改（「设置 → 权限」里那个游戏的一行旁边，或者游戏库的页面，ADR 069 定位置）。选中的方法失败了只回执失败，不自动换下一个方法重发（锚点“开工前查漏”）。
- 方法登记成“入口 + 游戏 + 场景（选人阶段 / 对局中）”。
- `game_chat.read` 返回的聊天内容是别人写的字，标成不可信，伙伴当数据对待。自动化也能用它（影响：只读）。

### 堵上插件绕过开关的口子（第 2 步就做，不等桥）

- `Host::speak` 改成 `say` 加 `Caller::Plugin{id}`：插件没开就拒绝；进同一个说话队列；记来源。
- `Host::synthesize` 只在入口回调（`game_voice.say` 的方法）里能用，其余时候拒绝。
- `Host::player_says` 只在“玩家刚在这个插件的页面上点了”的那一次调用里能用（宿主记下这次点击，3 秒内有效），其余时候拒绝。
- 这三个方法在 ADR 068 所有插件重做完以后从桥上消失。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `companion/assistant.rs` 里的交付：`deliver_text*`、`queue_speech`、`speak_in_turn`、`speak_push`、`speak_now`、`present_danmaku_active`、`output_lock`、`active_captures` | `foundation/output/{speech,danmaku,deliver}.rs`；`assistant.rs` 只剩伙伴的入口 |
| `kotone-agent/src/push_voice.rs` | `kotone-core/src/output/queue.rs` |
| `kotone-agent/src/push.rs` 里卡片的纯逻辑（原地更新、挪到底部） | `kotone-core/src/output/card.rs`；推送清单 `PushSpec` 留到 ADR 068 删 |
| `companion/agent/push.rs` | 卡片落进会话的那一半留在伙伴（它拥有会话），改名 `companion/agent/cards.rs`；推送开关的判断留到 ADR 068 删 |
| `kotone-core/src/send_to_game.rs`、`send_to_game/provider.rs` | `kotone-core/src/output/game_chat.rs`、`output/method.rs`（方法登记，三个入口共用） |
| `companion/companion.rs` 的 `read_chat` | `foundation/output/game_chat_read.rs` |
| `kotone-core/src/assistant.rs` 里的输出设置 | `kotone-core/src/output/settings.rs`（`output.*`） |

## 分几期

1. **一个说话队列**：所有出声改进队列，`VoiceArbiter` 并进来；“玩家在说话时不插嘴”只在队列里判断一处。
2. **七个输出登记进能力目录**，改名（`speak`→`say`、`toast`→`danmaku`、`push`→`line`/`card`、删 `agent.reply`）；Lua 加 `ask_player`、`line`、`card`；卡片加 `summary`、`tell_her`、来源里加自动化名字。
3. **堵口子**：`Host::speak` / `synthesize` / `player_says` 照上面改。
4. **入口和方法**：方法登记、优先级、按游戏改；`game_chat.read`、`game_voice.say` 两个入口。
5. **输出设置挪到 `output.*`**，地基从当前会话取角色。

## 怎么验收

- 非测试代码里只有 `SpeechQueue` 一处调 `speak_if_current`（`grep`，trait 默认实现和测试不算）；没有 `output_lock`、`VoiceArbiter`、`speak_now`。例外：`kotone-tts` 边生成边念的那一路也直接调 `speak_if_current`，但它用的票据是在队列放行这一轮之后领的，算同一处（✅ 玩家 2026-12-01 定）。
- 表驱动测试：伙伴在说话时自动化 `say` 等着；玩家按着呼叫键时插件的话不出声；`expires = 3` 的一句排了 4 秒被丢掉并改成弹幕；高紧急度（`urgency >= 2`）可以打断正在念的低紧急度提醒，被掐掉的按 `fallback` 改弹幕；多条低紧急度提醒扎堆时排队或合并播报，不因硬冷却丢弃；“停下”以后队列为空。
- 游戏语音插件的后台循环调 `Host::speak`，插件关着时被拒绝；同传页面点“开始”能发起她的一轮，插件后台自己调 `player_says` 被拒绝。
- 一条自动化 `card{summary="对面打野 6 级了", tell_her=true}`：卡片标“自动化 · 名字”，她下一轮能看到这句摘要；不带 `tell_her` 时她看不到。

## 风险

- **玩家写的自动化说话变慢**：以前 `say()` 拿锁就念，现在要让她先说完、要等玩家松开呼叫键。这是锚点要的避让；如果有人写的是“每 2 秒报一次”的程序，可能会因为过期被丢掉。`expires` 默认 10 秒，玩家可以在程序里改。
- **她的回答被排着的话耽误**：她的话排在最前，最多等正在念的那一句念完。

## 玩家定的（2026-11-30）

✅ **取消同插件 20 秒硬冷却，改为“高紧急度打断低紧急度 + 低紧急度扎堆排队/合并播报”。** 真实战场信息因冷却漏报很违和；紧急度 `urgency` 主要管排序和覆盖打断，低紧急度扎堆时进队列依次或合并播报，过时由 `expires` 兜底。

## 施工后修订（玩家 2026-12-05 定，第 11b 期）

玩家看了第 4 步小结第 3 节第 7 条（一行字和卡片没有颜色：CS2“我们赛点”绿 / “对面赛点”红在 7a 搬家时丢了），定为给 `line` / `card` 加可选的 `tone`。锚点第二层已经写着“卡片/一行字（`card`/`line`，可选 `tone`）”。上面的决定文字不改，只补这几条：

1. **参数**：`card` 多一个可选参数 `tone`，取值 `good`（好）/ `ok`（可以）/ `bad`（不好），和以前推送一格的颜色同一套（`kotone_core::output::card::Tone`，9b 从 `PushTone` 改名过来），不另起一套；不填就和以前一模一样。规矩只写一次（`kotone_core::output::args::tone` / `parse_card`，目录里 `card` 的 Schema 多一个 `tone`）：伙伴的工具、外部 Agent 的 `card`、程序里的 `card{tone = …}` 和 `line(text, {tone = …})` / `line{text = …, tone = …}`、插件带的自动化（经插件桥的宿主跑的同一个程序）四个出口都有。
2. **存盘只加不改**：一行字的颜色写在那一格里（`line.cells[0].tone`，和以前推送的一格同一个格式，旧版本本来就认得）；带页面的卡片在记录里多一个 `tone`（摘要上色）。没带的一个字节都不变，旧对话、旧卡片照旧显示。
3. **界面**：一行字整行按 tone 上色（聊天里、悬浮窗的气泡里，照以前推送一格的样子）；带页面的卡片是摘要的字和卡片左边一道。颜色用现有的语义色（好 success、可以 info、不好 warning；悬浮窗的气泡一直是深底，照以前那三种），插件不能自己选颜色。第一批审查后：亮色主题里“不好”的字只把亮度压到 0.5 以下（同一个色相，`app.css` 的 `tone-text-bad`），原来照 shadcn 的 12 套亮色和白底不到 2:1。
4. **照以前恢复的颜色**（只恢复“以前有、搬家时丢了”的，不新加）：CS2 赛点（我们 good、对面 bad、不知道在哪边不上色）；英雄联盟对局中的一行字——关键等级、出装提醒（对面的 bad，你和队友的 good）、对面阵亡（good）、资源刷新和技能转好（ok）、海斗三选一“用不了”那一行（bad）。以前一行分几格、只有前面一格上色，现在一行是一整句、整句一个颜色；以前几个人并成一条、颜色不一样的（并成一行的那条以前不上色），现在一人一行、各按自己那边上色。
5. 卡片的“再提醒一次”（`alert`）还是待定，这一次不加。
