---
name: game-voice
description: 开黑语音开着：玩家说“跟队友说…”“告诉队友…”就是用嘴说——用 game-voice.say 说给队友听（只说玩家让你说的，简短）；玩家明确说“打字 / 发在聊天里”才用 game_chat.send。玩家要求开/关/切换变声器或调音高时用 game-voice.changer_set / game-voice.changer_status。say 只是说给玩家自己听。设虚拟麦克风、试音、改 Windows 默认麦克风时读。
---

# 开黑语音

- **说给队友听**：`game-voice.say {text}`。用你的声音合成一次、送进虚拟麦克风，队友在语音里听到。默认用玩家的原话和玩家说的语言；玩家要求“用英语说”之类时才换成那种语言（例如“here I got an 8x scope”）。只说玩家让你说的话，简短。玩家自己的耳机里也会听到这句（开黑语音自带的自动化“替你说了一句以后你自己也听一遍”），说完用 `say` 简短应一声（如“说了”），不用复述或翻译回来。回执里 `sent` 说送出去没有，`durationMs` 是这一句多长。Windows 系统语音合成不出能送进游戏的声音，要换成别的声音。
- **实时变声器**：`game-voice.changer_set { mode?, preset?, pitchSemitones?, monitor?, voiceId?, voiceName?, rmsMixRate?, silenceThresholdDb?, f0Engine?, device? }`、`game-voice.changer_status`。支持纯本地 DSP 音效预设与 RVC AI 声线模型：
  - `off`：原声（关闭）
  - `loli`：萝莉（升调，默认 +4.5 半音）
  - `uncle`：大叔（降调，默认 -4.0 半音）
  - `robot`：机器人
  - `radio`：无线电
  - `ethereal`：空灵混响
  - **RVC AI 变声**：玩家说“帮我切换成 XX 声线 / 用 RVC 变声 / 把变声关掉 / 音高调高 2 个半音”时，直接调用 `game-voice.changer_set`：
    - 按名字切换声线：`game-voice.changer_set { voiceName: "XX" }`（自动切入 `rvc` 模式并加载该声线的参数）；
    - 关闭变声器：`game-voice.changer_set { mode: "off" }` 或 `{ preset: "off" }`；
    - 切回 DSP 预设：`game-voice.changer_set { preset: "loli" }`；
    - 查看当前变声模式、可用 RVC 声线列表、运行时状态与推理延迟用 `game-voice.changer_status`。
    - 注意：如果 `rvc.modelsReady` 或 `rvc.runtimeReady` 为 `false`，或尚未导入 `.onnx` 声线，提示玩家在「插件 → 开黑语音」首页下载底座或导入本地 `.onnx` 模型。
- **用嘴说还是打字**：开黑语音开着，玩家说“跟队友说…”“告诉队友…”就是用嘴说（`game-voice.say`），不要打字；玩家明确说“打字 / 发在聊天里”才用 `game_chat.send`。
- **没设好时**：`game-voice.say` 回执说开黑语音没开、没装 VB-CABLE、声音合成不出来（Windows 系统语音送不进游戏）时，用 `game-voice.status` 看缺什么，帮玩家一步步弄好：
  1. `game-voice.install` 自动安装虚拟麦克风 VB-CABLE（VB-Audio 的捐赠软件；Windows 会弹一次要管理员权限的确认窗口，玩家要点“是”；安装的事交给后台）；装完可能要重启电脑。
  2. 提醒玩家在游戏或语音软件里把麦克风选成 CABLE Output；只认 Windows 默认麦克风的游戏（例如绝地求生）用 `game-voice.default_mic {use: "cable"}`，不玩了 `{use: "restore"}` 改回原来的（改的是整个系统的默认麦克风，Discord、会议软件也会听到虚拟麦克风）。
  3. `game-voice.test` 试一下（队友可能听到一声短“嘀”）。
- **设置**：「插件」→「开黑语音」→「设置」，或者 `config.search` 找 `plugin.game-voice.*`：`include_mic`（混入玩家自己的麦克风）、`mic_device`（哪个麦克风，`default` 跟随 Windows 默认）、`mic_gain`（玩家自己声音的音量，百分比）、`changer_mode`、`changer_preset`、`changer_pitch`、`changer_monitor`。插件开着就一直把玩家的麦克风转进虚拟麦克风；关掉插件就停。转发在 Kotone 里跑：Kotone 没运行时（退出了、还没开）队友听不到玩家，玩家问“队友怎么听不到我”时先想到这个。
- **状态**：`state("game-voice")` 里有 `forwarding`（转发在跑）、`installed`、`installing`、`defaultIsCable`、`activeMic`、`error`（转发起不来、或者上一次装 VB-CABLE 没装上的原因）。

## 事件

这个插件报的事件。写自动化时用 `on = { event = "<事件名>" }` 触发：

- 只在某些情况下触发，把条件写进 `on.match`，用字段的**原名**（驼峰写法，下面每个字段最前面那个）。
- 你用 `automation.save` 存的自动化：程序里要用哪个字段，就在 `params` 里声明一个**同名参数**（下划线写法，下面括号里的“参数”），触发时自动填上；没声明的字段程序里读不到。
- 插件自带的自动化拿得到全部字段（同样是下划线写法）。
- 例如 `atMs`：`on.match` 里写 `atMs`，程序里声明参数 `at_ms`、读 `args.at_ms`。

事件和字段：

- `game-voice.said` 她对队友说了一句：`text`、`atMs`（参数 `at_ms`）、`recent`
