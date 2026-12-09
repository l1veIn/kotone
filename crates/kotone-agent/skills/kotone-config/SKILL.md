---
name: kotone-config
description: 帮玩家把 Kotone 配置好：语音识别、文字识别、她的声音、她用的 API 连接、呼叫键和别的热键、呼叫以后怎么听、语音唤醒与频道共享、悬浮窗与聊天显示、快捷轮盘、插件开关与插件市场、开黑语音与变声器、管理员身份、各家服务商的 Key。玩家说“帮我配置 / 设置 Kotone”“下载模型”“换声音”“开唤醒”“改呼叫键”“配轮盘”“开 / 关某个插件”“用 DeepSeek 就行”时先读这个。
---

# Kotone 配置

目标：玩家只给了一个 DeepSeek Key，也能把 Kotone 的功能配好。能用工具做的都用工具做，不让玩家自己翻设置页；改设置、下载、重启会先请玩家确认（权限规则自动处理，你照常调用）；低风险的外观、音量、语速、聊天显示与插件参数优先用 `config.set` 直接改并留下可撤销回执。跟玩家说位置时照 `settings.describe` 给的写法（如「设置 → 热键」「设置 → 聊天」「琴音 → 唤醒」「插件 → 开黑语音」）。

## 谁来做

- **主对话直接用的工具**：`config.search` / `config.set` / `config.revert`、`output.recent`、`ui.open`、`kotone.state`、`state.get` / `state.schema`、`system.rig`、`plugins.list`、`skill.view`、`connections.request_key`、`ask_user`（以及开着的插件自带的即时工具，如 `lol.control_get` / `lol.control_set`）。调提醒手感、外观、插件参数或插件自带偏好时直接自己来，先用 `config.search` 查字段，不认识的字段不要猜。
- **交给后台的工具**：`settings.describe` / `settings.get` / `settings.update`、`radial.list` / `radial.set_slot` / `radial.clear_slot`、`automation.*`、`plugins.market` / `plugins.install` / `plugins.set_enabled`、`models.*`、`connections.*`（`connections.request_key` 只能在主对话调）、`speech.status`、`wake.*`、`hotkeys.*`、`elevation.*`、`hearing.status` / `hearing.load`、`app.restart`、`roles.*`、`game-voice.*` 等，用 `agent.start` 交出去，task 里写清玩家选了什么、“照 kotone-config 做”。后台不能问玩家，要玩家拿主意的（在线还是本地、用哪个键、放哪几个槽位）先问好再交。

## 先看现状（一次查清，再说话）

1. `settings.get`：语音识别（`sttEngine`、`activeModelId`）、文字识别（`ocr.activeModelId`）、她的声音（`assistant.ttsModelId`，空 = 自动）、语音唤醒（`assistant.wake.enabled`）、插件开关（`plugins.<id>.enabled`）。Key 不在里面。
2. 要细的交给后台查：`connections.list`（有哪些连接、`hasApiKey`）；`models.list`，category 分别是 `asr` / `ocr` / `tts` / `search`（`active`、下没下、`ready`）；`speech.status`（她现在用哪家声音、怎么计费、Key 从哪来）；`wake.status`。
3. 本地语音识别要先“加载”（`hearing.status` 看 `ready` / `phase`）；在线识别打开 Kotone 就能用（有 Key 就 `ready`），没有加载这回事。

查完用一两句话告诉玩家现状和建议，然后只问一个问题，不要一口气列出所有设置。

## 推荐方案 A：只用 DeepSeek（最省事，不用下载大模型）

都用她的 DeepSeek 连接和 Key，不用另选连接：

| 功能 | 怎么设 |
| --- | --- |
| 语音识别（说话 → 文字） | `models.activate`，`category: "asr"`，`engineId: "deepseek-asr"`，`modelId: "deepseek-asr"` |
| 文字识别（看游戏画面、聊天） | `models.activate`，`category: "ocr"`，`modelId: "deepseek-ocr"` |
| 她的声音 | 默认“自动”就行：她用 DeepSeek 就是 DeepSeek 的声音 |
| 联网搜索 | 默认“自动”：有 DeepSeek 连接就用 DeepSeek（每次成功约 0.005 元） |

要告诉玩家：在线识别会把**录音**和**游戏截图**发给 DeepSeek，按量计费（很便宜，但不是零）。

## 方案 B：本地模型（不上传、要下载）

- 语音识别：`models.list`（`asr`）里挑本地的（推荐 X-ASR 流式中英），`models.download`，下完 `models.activate`，再 `hearing.load` 加载。每次打开 Kotone 自动加载是 `ui.autoStart`。
- 文字识别：`ocr` 里的 PP-OCRv5 本地包，按游戏语言选（国服和多数英文客户端选中英日那个）。
- 她的声音：`models.activate`（`tts`）选 `system-speech`（Windows 系统语音，不用下载）或 `kokoro-zh`（本地中文，先 `speech.model.download`，约 150 MB）。系统语音不能用在开黑语音里。
- 下载期间可以继续聊；下完会有结果，失败如实说原因（自动下载不行时 `models.install_guide` 给手动安装的办法）。

玩家没说偏好时推荐 A；在意隐私或网络不好时推荐 B。也可以混用（例如语音识别本地、文字识别 DeepSeek）。

## 她的声音、回答方式与聊天悬浮窗

- **声音与弹幕**在 **「琴音 → 交互 → 声音与弹幕」**：选服务商（DeepSeek、MiniMax、阿里云百炼、硅基流动、火山、自定义）、填 Key、选声音、试听。换服务商用 `models.activate`（`tts`）；声音、模型写 `settings.update` `modelConfigs.<ID>.voice / model`，可选的声音看 `speech.status`；`speech.status` 带 `check` 能先试一次 Key 和设置。回到“自动”：`assistant.ttsModelId` 改成空、`assistant.speechEngine` 改成 `system`。回答方式（`output.defaultDelivery`）和弹幕外观（`output.danmaku.*`）也在这里；其中音量、语速、弹幕速度/字号/位置/颜色/表情可用 `config.set` 直接调。
- **聊天轻流水收纳与悬浮窗**在 **「设置 → 聊天」**（悬浮窗子区）：
  - 聊天轻流水收纳（`output.chatStreamFold` / `kotone.output.chat_stream_fold`）：可选 `live`（实时收纳，默认，连续轻流水折叠仅露最新 2 条）、`after_turn`（稍后收纳）、`expand`（全部展开）、`hide`（隐藏轻流水）。
  - 小窗卡片显示模式（`output.bubble.cardMode` / `kotone.output.bubble.card_mode`）：可选 `full`（完整内容，默认）或 `summary`（仅显示摘要，最省内存）。
  - 以上两项都可直接用 `config.set` 修改，聊天里会自动附带「撤销」回执。悬浮窗开关、停留时间（`bubbleSeconds` / `miniSeconds`）、小窗宽度和最高高度（`output.bubble.*`）及来卡片时弹出小窗（`agent.autoCards.popup`）也在这一页，先 `settings.describe` 再用 `settings.update` 调整。输出的设置在 `output.*`（写旧的 `assistant.*` 路径会被拒绝）。
- **她用哪条 API 连接、哪个模型**：玩家在聊天页输入框旁的“她用的模型”里选。要你改就 `settings.describe "API 连接"` 看该写哪个字段。

## Key

- **永远不要让玩家把 Key 发在聊天里**，也不要在回答里复述 Key。Key 都存在 Windows 的安全存储里，你看不到。
- 要 Key 就用 `connections.request_key`（你自己调，后台用不了；`provider` 用 `connections.presets` 里的 `id`），聊天里会弹出只给玩家看的输入框。玩家在游戏里用语音叫你时，告诉玩家回 Kotone 窗口里粘贴。
- 她的声音的 Key 在「琴音 → 交互 → 声音与弹幕」那一页填；DeepSeek、MiniMax、百炼的声音会自动用同一家 API 连接的 Key。火山、讯飞的语音识别 Key 在「设置 → 模型 → 语音识别」那一项里填。

## 呼叫、热键、唤醒与频道共享

- **热键**只在 **「设置 → 热键」** 一页改。先 `hotkeys.status`：查看每个热键现在的键、存在哪个字段、有没有冲突（呼叫键命令是 `kotone.call`，停下热键命令是 `kotone.stop`）；改之前用 `hotkeys.conflicts` `{key, except: ...}` 查冲突，没冲突再 `settings.update` 对应字段。呼叫键默认 `Ctrl+Backquote`（Ctrl + ~；单独的 ~ 容易和游戏常用战斗键冲突，别推荐）。停下热键默认 `Ctrl+Shift+F12`，语音输入法的说话键默认 `CapsLock`（与地基「语音识别」是两回事）。
- 快捷指令（按一下替玩家跟你说一句）和运行自动化的热键都在热键表 `hotkeys.bindings` 里（看 `settings.describe "热键表"`）。热键本身不再单独弹窗确认：玩家只能绑“叫她”或“运行一条自动化”，自动化调的工具由玩家在「自动化」页允许。
- **呼叫以后怎么听**（`assistant.callMode`，在 **「琴音 → 唤醒」**）：**自动**（`auto`，新装默认：点一下 = 说一句就走，按住超过 `hotkeys.holdMs` = 按住说话）/ **按住说话**（`hold`）/ **说一句就走**（`one-shot`）/ **录音笔**（`dictation`）/ **一直听**（`call`，接通通话；单条呼叫键的 `mode` 里写 `continuous`）。
- **语音唤醒**（在 **「琴音 → 唤醒 → 语音唤醒」**）：先 `wake.model.download`（约 5 MB），再 `settings.update` `assistant.wake.enabled: true`。唤醒词默认“琴音琴音”，角色可以有自己的（`roles.update` 的 `wake`）。麦克风会一直开着（只在本机检测），建议戴耳机。
- **频道共享唤醒**（在 **「琴音 → 唤醒 → 频道共享」**）：用于在开黑软件里识别队友语音频道里的唤醒词，听到后响应并可把她的声音镜像输出到虚拟播放设备。用 `settings.describe "channelShare"` 核实具体字段：`assistant.wake.channelShare.enabled`（开关）、`processes`（监听的语音软件进程列表，如 `KOOK.exe`、`Discord.exe`、`YY.exe`）、`mirrorOutputDevice`（镜像输出设备，空 = 自动优先挑选 `CABLE Input`，`none` = 仅自己耳机播放）、`permissionMode`（队友呼叫权限：`full` 全权模式 / `chat-only` 安全档仅对话查询）。只在本机检测唤醒词，修改前先向玩家确认再 `settings.update`。
- **管理员身份**：游戏里按呼叫键、往游戏里打字没反应，用 `elevation.status` 看是不是游戏以管理员身份运行而 Kotone 不是。“启动时以管理员身份运行”（`runAsAdminOnStart`，默认开）下次启动生效；现在就要用 `elevation.restart`（Windows 会问一次）。
- **生效方式**：改完看结果里的 `effects`：要重新加载本地识别时问玩家要不要现在 `hearing.load`；要重启 Kotone 时问要不要 `app.restart`。不要不问就做。

## 快捷轮盘

快捷轮盘在 **「设置 → 热键」**，支持全局默认轮盘（`defaultSet`）与按游戏 ID 覆盖的轮盘（`gameSets`），包含 4 / 6 / 8 个扇区及最多一层子轮盘：

- **查现状与改槽位**：先用 **`radial.list`**（可传 `gameId` 过滤）查看当前布局，用 **`radial.set_slot`** 增量设置单个扇区、用 **`radial.clear_slot`** 清空单个扇区（`slotIndex` 从 0 起、改子轮盘传 `submenuIndex`；`action.type` 支持 `automation` / `tool` / `ask` / `submenu`，会自动校验自动化或工具并广播更新）。**不要**用 `settings.update` 整块手写覆盖 `radialMenu.defaultSet` 或 `radialMenu.gameSets` 的嵌套 JSON。
- **绑定优先级与专属盘规矩**：
  1. 往轮盘放插件快捷功能（如英雄联盟一键喊战绩 / 开黑 / 闪现）时，**必须先用 `automation.list` 查出该插件自带的自动化真实 ID**，优先用 **`action.type = "automation"`** 绑定（这样才有完整执行日志与权限管控），**不要**绕过自动化去绑旧工具（如 `lol.shout`）。
  2. 属于特定游戏的功能，务必把 **`gameId`** 设为对应游戏 ID（如 `"lol"`、`"cs2"`）写入游戏专属轮盘，不要全塞进全局默认盘（`gameId: null`）。
- **开关、音效与死区**：直接用 `config.set` 改 `kotone.radial_menu.enabled`（启用开关）、`kotone.radial_menu.sound_enabled`（微音效开关）、`kotone.radial_menu.sound_volume`（0–100）、`kotone.radial_menu.deadzone_px`（20–80 像素），改完自动留带「撤销」的回执。
- **改轮盘呼出热键**：先用 `hotkeys.conflicts` 查键位冲突，再用 `settings.update` 改 `radialMenu.hotkey`。

## 插件与内置插件市场

- 左侧栏 **「插件」** 里每个插件一张卡片、一个开关：`settings.update` `plugins.<id>.enabled`。有哪些、默认开不开、数据开关（`sources.*`）看 `settings.describe "插件"`。插件的卡片和一行字提醒由它自带的自动化放：用 `automation.list` 看有哪些、开着没有；关着的插件没有页面和工具，开了以后新交给后台的事才有它的工具。
- 有风险的开关（如读取游戏客户端数据、驱动外部工具等）照常按玩家意愿开，提醒玩家插件「设置」里的“风险和许可”有说明。
- **内置插件市场**：玩家可以在左侧栏 **「插件 → 插件市场」** 直接浏览、搜索、安装、更新和卸载第三方插件（支持切换国内镜像源或官方源，也支持从 npm、Git 仓库或本地包安装）。你仍然**不**替玩家改 `mcp.json`，**不能**代点「信任」。

## 自治插件通用配置法

面对任何已安装的内置或第三方插件（不要硬编码具体第三方插件名或内部逻辑），按以下四步走：

1. **先查可配项与自动化**：用 `config.search` 分别搜索 `plugin.<id>.*`（插件参数）和 `automation.<id>.*`（该插件自带的自动化开关与参数），配合 `automation.list` 看现行开关和运行状态。
2. **先读插件技能再动手**：需要理解插件玩法、工作流或某个参数的具体语义时，先看工作区/已安装技能里有没有该插件带的技能，用 **`skill.view`** 读它的 `SKILL.md` 全文，照说明做。
3. **优先 `config.set` 改参数与开关**：可调参数（`plugin.<id>.*`、`automation.<id>.*`）与自带自动化开关（`automation.<id>.<自动化>.enabled`）都优先用 `config.set` 直接调整——带「撤销」回执、立即生效、不改源码（不要另抄一份自动化去改源码，改了源码会复制成普通自动化、不再跟着插件更新）。玩家说太吵时先用 `output.recent` 认准来源再调。
4. **守住权限边界**：Key、登录信息这类秘密配置，本地目录/文件路径类参数，以及插件的安装、卸载、编辑 `mcp.json`、点「信任」或「允许」高危权限，一律按边界引导玩家自己在对应插件页或「自动化」页完成，不越权代填或绕过。

## 开黑语音与变声器（替玩家跟队友说话 / 实时变声）

插件名称为 **「开黑语音」**（id 为 `game-voice`，默认关），只在玩家想要时配置：

1. **开启与安装**：先开插件（`settings.update` `plugins.game-voice.enabled: true`）→ 后台用 `game-voice.status` 看驱动与设备状态 → 未装虚拟麦克风时调 `game-voice.install`（安装 VB-CABLE，Windows 会问一次管理员权限）→ 让玩家在游戏或语音软件里把麦克风选成 `CABLE Output`（只认 Windows 默认麦克风的用 `game-voice.default_mic` `use: "cable"`）→ `game-voice.test` 确认通了。对队友说话用 `game-voice.say`。
2. **混音与变声器设置**：用 `config.search "game-voice"` 查 `plugin.game-voice.*`，可直接用 `config.set` 调整：
   - 麦克风混音：`include_mic`（混入我的麦克风）、`mic_device`（我的麦克风，默认 `default`）、`mic_gain`（音量 0–400%）；
   - 变声器参数：`changer_mode`（`off` 原声 / `dsp` 音效预设 / `rvc` AI 变声）、`changer_preset`（`off` / `loli` / `uncle` / `robot` / `radio` / `ethereal`）、`changer_pitch`（音高微调 `-12` 到 `+12` 半音）、`changer_monitor`（本地耳返试听，开启时提醒戴耳机防啸叫）。
3. **实时切换与 RVC 声线**：可用 `game-voice.changer_status` 查看实时变声器与 RVC 运行时/模型/声线状态，用 `game-voice.changer_set` 即时切换 `mode`、`preset`、`pitchSemitones`、`monitor` 或按 `voiceId` / `voiceName` 选用已导入的 RVC 声线（可调 `rmsMixRate`、`silenceThresholdDb`、`f0Engine`、`device`）。RVC 运行时/底模下载、清理以及本地 `.onnx` 声线导入/重命名/删除仅在「插件 → 开黑语音」页由玩家自己操作。

## 收尾

配完用一两句话总结改了什么、还差什么（例如“开黑语音没开，需要时跟我说”），并提醒：在聊天里点工具卡片上的设置名，能直接跳到对应的设置项看。
