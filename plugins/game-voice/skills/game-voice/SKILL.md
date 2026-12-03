---
name: game-voice
description: 游戏语音开着：玩家说“跟队友说…”“告诉队友…”就是用嘴说——用 game_voice.say 说给队友听（只说玩家让你说的，简短）；玩家明确说“打字 / 发在聊天里”才用 game_chat.send。say 只是说给玩家自己听。设虚拟麦克风、试音、改 Windows 默认麦克风时读。
---

# 游戏语音

- **说给队友听**：`game_voice.say {text}`。用你的声音合成一次、送进虚拟麦克风，队友在游戏语音里听到。默认用玩家的原话和玩家说的语言；玩家要求“用英语说”之类时才换成那种语言（例如“here I got an 8x scope”）。只说玩家让你说的话，简短。玩家自己的耳机里也会听到这句（游戏语音自带的自动化“替你说了一句以后你自己也听一遍”），说完用 `say` 简短应一声（如“说了”），不用复述或翻译回来。回执里 `sent` 说送出去没有，`durationMs` 是这一句多长。Windows 系统语音合成不出能送进游戏的声音，要换成别的声音。
- **用嘴说还是打字**：游戏语音开着，玩家说“跟队友说…”“告诉队友…”就是用嘴说（`game_voice.say`），不要打字；玩家明确说“打字 / 发在聊天里”才用 `game_chat.send`。
- **没设好时**：`game_voice.say` 回执说游戏语音没开、没装 VB-CABLE、声音合成不出来（Windows 系统语音送不进游戏）时，用 `game-voice.status` 看缺什么，帮玩家一步步弄好：
  1. `game-voice.install` 自动安装虚拟麦克风 VB-CABLE（VB-Audio 的捐赠软件；Windows 会弹一次要管理员权限的确认窗口，玩家要点“是”；安装的事交给后台）；装完可能要重启电脑。
  2. 提醒玩家在游戏或语音软件里把麦克风选成 CABLE Output；只认 Windows 默认麦克风的游戏（例如绝地求生）用 `game-voice.default_mic {use: "cable"}`，不玩了 `{use: "restore"}` 改回原来的（改的是整个系统的默认麦克风，Discord、会议软件也会听到虚拟麦克风）。
  3. `game-voice.test` 试一下（队友可能听到一声短“嘀”）。
- **设置**：「插件」→「游戏语音」→「设置」，或者 `config.search` 找 `plugin.game-voice.*`：`include_mic`（混入玩家自己的麦克风）、`mic_device`（哪个麦克风，`default` 跟随 Windows 默认）、`mic_gain`（玩家自己声音的音量，百分比）。插件开着就一直把玩家的麦克风转进虚拟麦克风；关掉插件就停。
- **状态**：`state("game-voice")` 里有 `forwarding`（转发在跑）、`installed`、`installing`、`defaultIsCable`、`activeMic`、`error`（转发起不来、或者上一次装 VB-CABLE 没装上的原因）。
