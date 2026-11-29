# ADR 070：语音输入重写成一条自动化

落在：**插件**（「语音输入」插件，和它自带的那条自动化）。说话键和呼叫键前半段一样，都是“听一句”；说话键的后半段是“处理一下，发到游戏聊天”（肌肉记忆）。所以语音输入重写成「语音输入」插件自带的一条自动化：`听一句 → 文字处理 → 发到游戏聊天`（锚点“语音输入是一条自动化”，待办 7 的后半）。

状态：已采纳（2026-11-29）· 第 4 步第 2 个插件 · 依赖：ADR 056（听一句）、061（入口和方法）、063（按住 / 松开）、067、069（频道归游戏插件）

## 玩家能看到什么变化

- **CapsLock 按住说话回来了**，用起来和 0.1 一样：按住说、松开发；四种方式（按住说话 / 说一句就走 / 录音笔 / 一直听）照旧，录音笔照旧先给你看一眼再发。
- **屏幕上只剩一个 Kotone 的位置**：原来那条输入条没有了，说话时的“在听、音量、边说边出字、润色中、发送中、发出去了 / 没发出去”都显示在她的悬浮窗里，写明是“语音输入”。
- 「自动化」页里多了一条“语音输入”，能看到它是怎么做的，参数（方式、默认频道、要不要润色 / 翻译）在这里或者插件页都能调。
- 屏蔽词、润色、翻译、识别记录页和设置页都在「语音输入」插件里。她和同传也能用这几个文字处理。
- 频道和每个游戏的聊天键在对应的游戏插件里（没有专门插件的游戏在游戏库里），切换频道的键照旧。
- 不用填 Key 也能用（只听、发，不润色、不翻译时）。
- 你用语音输入发了什么，她默认不再知道（以前每发一句都给她留一句说明）；想让她知道，在这条自动化的参数里打开“让{名字}知道我发了什么”。

## 现状（照代码核实，2026-11-29）

ADR 056 已经删掉旧的语音输入插件和输入条。删之前它是这样的（供重写时对照）：

- 插件 `plugins/voice-input/`（3359 行 Rust、15 个界面文件）只实现编排器的 `AfterHearing`；识别会话在本体 `kotone-core/src/orchestrator/`（现在在 `kotone-stt`）。
- 5 个命令：`talk`（按住说话）、`channel-cycle`、`resend-last`、`post-process-toggle`、`post-process-cycle`；默认键 CapsLock 绑 `talk`。
- 方式 `interactionMode`：`push-to-talk` / `dictation`（只读预览再确认）/ `one-shot` / `solo`；“自动”只存在热键表那一条上。
- 文字处理：`kotone-core::postprocess`（711 行，端口）+ `kotone-postprocess`（1657 行，屏蔽词、润色、翻译的实现），流水线 `PostProcessPipeline`，`required` 失败就不发，`best-effort` 失败保留上一步继续。
- 识别记录 `kotone-core::history`（869 行），页面是语音输入插件的。
- 2 条推送：`sent`（发出去一句 → 卡片，并给伙伴留一句说明）、`failed`（没发出去 → 带“重发”的卡片）；2 个事件 `voice-input.sent`（`text` 私有）、`voice-input.failed`。
- 频道和聊天键在本体的游戏配置里（ADR 069 已拆走）。
- 11 个设置字段（`hotkey`、`interactionMode`、`vadSilenceMs`、频道切换等四个热键、`history`、`overlay`、`soundFeedback`、`postProcessing`、`ui.startPage = "voiceInput"`）。

## 设计

### 插件里有什么

`plugins/voice-input/`，照 ADR 068 的统一样子：

- **工具**（伙伴、自动化、同传都能用）：
  - `voice-input.filter(text)`：屏蔽词
  - `voice-input.polish(text, style)`：润色（要 Key）
  - `voice-input.translate(text, to)`：翻译（要 Key）
  - `voice-input.process(text, steps)`：按设置里的流水线依次跑，`required` / `best-effort` 照旧；顺带记一条识别记录（原话、处理后的字）
  - `voice-input.mark(record, sent | failed, receipt)`：把发没发出去记到那条记录上
  - `voice-input.resend(record?)`：把最近一条（或指定的一条）再发一次
- 润色、翻译时的流式出字由工具经桥上报进度，地基直接画到悬浮窗（锚点：进度按来源分三处）。
- **界面**：识别记录页、设置页（流水线、屏蔽词表、润色风格、翻译目标语言）。
- **自带的自动化**：见下。

### 自带的自动化

```lua
--[[kotone
id = "talk"
name = "语音输入"
description = "按住说话键说一句，处理一下，发到游戏聊天。"
hotkey = { press = "hold", default_key = "CapsLock" }
default_enabled = true
[[params]]
id = "mode"; type = "enum"; options = ["auto", "hold", "one-shot", "dictation", "continuous"]; default = "hold"; label = "方式"
[[params]]
id = "channel"; type = "string"; default = ""; label = "默认频道（空 = 游戏插件的默认）"
[[params]]
id = "card"; type = "boolean"; default = true; label = "发出去以后在聊天里留一张卡片"
[[params]]
id = "tell_her"; type = "boolean"; default = false; label = "让{名字}知道我发了什么"
]]
local until_ = ({ auto = "auto", hold = "release", ["one-shot"] = "silence", dictation = "again", continuous = "silence" })[args.mode]
repeat
  local heard = listen{ until = until_ }
  if heard.cancelled or heard.text == "" then return end
  local r = tool("voice-input.process", { text = heard.text })
  if args.mode == "dictation" and ask_player{ text = r.text, choices = {"发", "不发"} } ~= "发" then return end   -- ADR 061
  local sent = chat(r.text, args.channel)            -- game_chat.send
  tool("voice-input.mark", { record = r.record, result = sent.ok and "sent" or "failed", receipt = sent })
  if args.card then card{ summary = sent.ok and ("发出去了：" .. r.text) or ("没发出去：" .. sent.reason), key = "voice-input.last", tell_her = args.tell_her } end
until args.mode ~= "continuous" or pressed()      -- ADR 063：一直听时再按一下就停
```

（示意，具体写法在实现时定。）

- 新装时 CapsLock 默认绑到这条自动化（`hold`），冲突照旧由热键表统一检查（ADR 063）。
- 方式里的“自动”（点一下 = 说一句就走，按住超过一会儿 = 按住说话）由 `listen` 支持：`until = "auto"`（ADR 056），按住时长的判断在地基（现在呼叫键“自动”方式的判断原样搬过去，ADR 056）。
- “发出去了 / 没发出去”的卡片：原来的 `sent` 推送给伙伴留了一句说明，现在默认不告诉她（玩家自己说的话不用告诉她）；参数“让{名字}知道我发了什么”打开以后才带 `tell_her`。原来 `failed` 的“重发”按钮是卡片上的一个按钮，调 `voice-input.resend`。
- 原来的 `voice-input.sent` / `failed` 事件删掉：自动化不往总线上发事件（原则 4）。

### 另外几个热键也是它自带的自动化

| 原来的命令 | 之后 |
|---|---|
| `channel-cycle`（切换频道） | 自动化“切换频道”：调当前游戏插件的 `<游戏>.channel.next`；没有专门插件的游戏调 `game-library.channel.next` |
| `resend-last`（重发最近一条） | 自动化“重发最近一条”：`voice-input.resend` |
| `post-process-toggle` / `cycle` | 自动化“开关文字处理” / “换一种处理”：改这条“语音输入”自动化的参数 |

玩家原来绑的键照搬（ADR 072）。

### 频道归各个游戏插件

频道切换、每个游戏的聊天键和频道配置，在 ADR 069 已经挪进游戏插件和游戏库，作为 `game_chat.send` 方法的数据。语音输入只说“发到游戏聊天，频道 = X”，不知道这个游戏怎么切频道。

### 悬浮窗里的进度

三个来源，画在伙伴悬浮窗的同一个位置，写明是“语音输入”在用：

| 进度 | 谁报 |
|---|---|
| 在听、音量、边说边出字 | 地基的“听”自带（`listen`） |
| 润色、翻译时的流式出字 | 文字处理工具经桥上报 |
| 发送中、成功、失败 | `game_chat.send` 的回执 |

谁在听都显示在这里（呼叫、语音输入、别的自动化）。流式内容由地基直接画，不经过脚本。

### 不用 Key

只“听 → 屏蔽词 → 发”这条链不需要 DeepSeek Key（锚点“开工前查漏”）。润色、翻译要 Key，没有 Key 时这两步跳过并在设置页写明。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `crates/kotone-postprocess/` | `plugins/voice-input/src/process/` |
| `kotone-core/src/postprocess.rs`、`history.rs` | `plugins/voice-input/src/{pipeline,records}.rs` |
| 外壳 `connections_cmd.rs` 里文字处理的测试命令、工具 `postprocess.processors/test` | 语音输入插件的工具 |
| `apps/desktop/src/routes/overlay/`、`OverlayBar.svelte`（ADR 056 已删） | 不再需要 |
| 旧插件 `ui/` 里的识别记录页、设置页（ADR 056 已删，从 git 历史取） | `plugins/voice-input/app/` |

## 分几期

1. 插件骨架：文字处理工具（搬 `kotone-postprocess`、`postprocess`、`history`）、识别记录页、设置页。
2. “语音输入”自动化和三个附带的自动化；CapsLock 默认绑定；悬浮窗里的三种进度。
3. 四种方式加“自动”在真机上逐个过；升级搬迁接上（ADR 072）。

## 怎么验收

- 新装 Kotone，不填 Key：在英雄联盟对局里按住 CapsLock 说一句，松开后发进游戏聊天；悬浮窗显示“语音输入 · 在听 → 发出去了”。
- 四种方式和“自动”在真机上各过一遍（和现在呼叫键的五种方式对照）。
- 录音笔：说完先在悬浮窗看到原话，点“发”才发。
- 关掉「语音输入」插件：CapsLock 不再触发，「自动化」页里那几条变灰。
- `crates/` 里 `grep` 不到 `postprocess`、`history`。
- 0.1.x 的配置升级上来：说话键和它的方式还在（热键照搬）；屏蔽词表、润色风格恢复默认，“变了什么”那一页写明（ADR 072）。

## 风险

- **延迟**：以前是编排器里直接接着处理、发送，现在多了“自动化 → 工具 → 入口”几跳。都在进程内，量级是毫秒；真机上量一次从松开到出现在聊天框的时间，和 0.1 比。
- **按住时长的判断搬家**：现在的“自动”判断（`hotkey_options::auto_release_ends`、按着时静音判停不算数）要整段搬进地基的 `listen`，测试一起搬。
