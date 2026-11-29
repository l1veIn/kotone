# ADR 071：重新设计同传

落在：**插件**（「同传」插件）。同传只提供两类清楚的工具——听扬声器（别人说的）、听麦克风（你说的），再加一个技能，教伙伴派一件后台的事去跑同传（待办 6）。

状态：已采纳（2026-11-29）· 第 4 步第 6 个插件 · 依赖：ADR 056（听）、061、062、065–067

## 玩家能看到什么变化

- **听队友**（和现在一样）：在同传页点“开始”，或者跟她说“帮我盯着队友在说什么”，她在后台听你选的程序（游戏、Discord、KOOK……）里队友说的话，一句一句翻成你的语言，显示在悬浮窗里一行，并记进聊天里一局一张的“这局的同传”卡片。
- **新：翻你说的话**：你说中文，她翻成队友的语言，发到游戏聊天（或者说到游戏语音里）。这一项默认关，要在同传的设置里打开。
- 按“停下”不再把同传停掉：同传是你自己开的，要在同传页点“停止”或者跟她说“别听了”。
- 用在线识别时队友的每一句照旧按句计费；翻译用她的模型，花多少在「用量」里记在“同传”名下。

## 现状（照代码核实，2026-11-29）

- 插件本身（859 行）**不录音、不识别**。页面上点“开始” = `Host::player_says` 替玩家说一句“帮我盯着队友……”（`plugins/interpreter/src/lib.rs:149-155`）；伙伴照清单 `[agent].rule` 开一个后台会话 `tongchuan`，再调她自己的 `voice.listen.start`。
- 录音和识别在外壳 `voice_listen.rs`（ADR 056 以后在 `foundation/hearing/app_audio.rs`）：按进程回环录指定程序 → Silero VAD 切句 → `kotone_stt::listen` 识别；你选的识别听得懂外语就用它，否则用本地 SenseVoice。听到的一句交给发起的那个会话，同时发对外事件 `voice.heard`。
- 显示：后台会话每翻好一句调 `interpreter.show`，它推送 `lines`（气泡一行 + “这局的同传”卡片），并发 `interpreter.line` 事件（`text`、`heard` 是私有字段）。玩家选了弹幕时由她另调 `danmaku`。
- 插件的 4 个工具：`interpreter.show`、`status` 等；`status` 的“在听什么”来自 `Host::listening`。
- “停下”会把同传一起停掉（它是一件后台的事）。
- 同传用本地识别时，以前要先启动语音识别运行时（ADR 056 已去掉这层）。

## 设计

### 两类工具

| 工具 | 做什么 |
|---|---|
| `interpreter.speaker.start{apps, language?}` | 开始听这几个程序的声音（经桥的 `listen_app`，地基的“听”），返回一个会话 id |
| `interpreter.speaker.read{session, wait_ms?}` | 取新听到的几句（原文、语种、哪个程序）；没有新的就等最多 `wait_ms` |
| `interpreter.mic.start{language?}` | 开始听麦克风（你说的），一句一句切开 |
| `interpreter.mic.read{session, wait_ms?}` | 取新听到的几句 |
| `interpreter.stop{session}`、`interpreter.status` | 停、看现在在听什么 |

- 两类工具只管“听到了什么”，**不翻译、不显示**。翻译和显示是伙伴的事（她用自己的模型翻，或者调语音输入插件的 `voice-input.translate`），显示用地基的输出（`line`、`card`），发给队友用 `game_chat.send` / `game_voice.say`。
- 读取是拉的（`read`），不是推给伙伴：伙伴不订阅总线（原则 4），她的后台的事用工具自己去取。
- 听到的每一句也作为事件 `interpreter.heard{app, text, language, source: speaker|mic}` 发到总线上，给玩家自己写的自动化用。原文是别人写的字，标成不可信。
- 识别选哪个照现在的规则（听得懂外语的识别优先，否则本地 SenseVoice），这个判断在地基的“听”里，同传不管。
- 麦克风和呼叫、语音输入抢同一个麦克风：地基的“听”排（ADR 056）。玩家按着呼叫键或说话键时，`mic` 那一路这几句不收。

### 一个技能

`plugins/interpreter/skills/interpreter/SKILL.md`：教伙伴怎么跑同传——

- 派一件后台的事（标“玩家开的”，ADR 062），在里面：`speaker.start` → 循环 `speaker.read` → 翻成玩家的语言 → `line{…}` 显示一行、`card{key = "interpreter.match", …}` 原地更新“这局的同传”卡片 → 游戏关了（她用 `game-library.state` 看）或者玩家让她停时 `stop`。
- 翻你说的话：`mic.start` → `mic.read` → 翻成队友的语言 → `game_chat.send` 或 `game_voice.say`。
- 每句话怎么翻（口语、游戏术语）、什么时候合并几句、听不清时怎么办，都写在技能里。
- 技能平时不在她的上下文里，她要跑同传时才读（ADR 065）。

### 页面上的“开始”

- 同传页的“开始 / 停止”按钮跑同传自带的两条自动化：“开始听队友”“开始翻我说的话”。页面经桥只能跑自己插件的自动化，宿主把这次运行记为玩家发起的（ADR 066），替掉 `Host::player_says`。
- 这两条自动化做的事就是 `ask("帮我跑同传：听 Discord，翻成中文")`——叫伙伴，第二档，同传是内置插件，默认开，弹窗写明“会花钱”（ADR 067）。
- “翻我说的话”这条自动化默认关，因为它会发到游戏聊天（第二档）。

### 删掉的

`interpreter.show`、`lines` 推送、`interpreter.line` 事件和它的私有字段、清单 `[agent].rule`（并进技能）、`Host::listening` / `background_task_listeners`（状态由 `interpreter.status` 给）、伙伴自己的 `voice.listen.start/stop` 工具（并进地基的 `hearing.listen_app`，同传和伙伴都经它；伙伴直接要“听某个程序”时也调它）。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `plugins/interpreter/src/pushes.rs` | 删掉；显示由伙伴的输出做 |
| `plugins/interpreter/plugin.toml` 的 `[agent]` | `plugins/interpreter/skills/interpreter/SKILL.md` |
| `plugins/interpreter/ui/` | `plugins/interpreter/app/` |
| 伙伴的 `voice.listen.*`（`companion/agent/host.rs:87`） | 地基的 `hearing.listen_app`（能力目录，给伙伴和插件两个出口） |

## 分几期

1. 两类工具（扬声器、麦克风）和 `interpreter.heard` 事件。
2. 技能；页面按钮改跑自带的自动化；“玩家开的”标记接上（停下不停它）。
3. 删旧的 `show`、推送和私有字段。

## 怎么验收

- 开一个 Discord 语音、放一段英文：同传页点“开始”，悬浮窗一句一句出中文，“这局的同传”卡片原地更新；按“停下”，同传还在跑；点“停止”才停。
- 打开“翻我说的话”，对着麦克风说“我去拿龙”，游戏聊天里出现英文。没打开时这条自动化不跑。
- 关掉同传插件：后台那件事的工具调用返回“插件没在运行”，她说一声同传停了。
- 「用量」里翻译的花费记在“同传”名下。

## 风险

- **翻译全靠伙伴的模型**：和现在一样（现在也是后台会话翻）。没填 Key 时，技能里写明她要告诉玩家“同传要先填 Key”。
- **拉取的延迟**：`read` 用长轮询（`wait_ms` 默认 3 秒），一有新句子就返回，和现在“推给会话”差不多快。
