---
name: interpreter
description: 同传：玩家说“帮我跑同传 / 翻译队友 / 翻我说的话 / 停止同传”时先读这个技能——直接调用 interpreter.speaker.start、interpreter.mic.start、interpreter.stop 或 interpreter.status，翻译与显示由插件自带的自动化自动完成。不要用 hearing.listen_app 当同传。
---

# 同传

同传现在由事件驱动的插件自动化在收到声音后自动完成翻译、展示与发送；在当前对话里直接调用 `interpreter.*` 开关听路即可（立即返回，无需另起后台）。

## 直接控制

- **听队友**：玩家说“帮我跑同传 / 帮我盯着队友说的话 / 翻译队友”时，直接调用 `interpreter.speaker.start`（`apps` 可选，写进程名列表；不传则照同传设置 `prefs.app` 或当前在玩的游戏）。`online` 为 true 时每句会发给在线识别计费。
- **翻我说的话**：玩家说“翻我说的话”时，直接调用 `interpreter.mic.start`。玩家按着呼叫键、说话键或正在通话时，这几句会自动让开不收。
- **停听**：玩家说“停止同传 / 别听了 / 别翻了”时，直接调用 `interpreter.stop`（不传 `session` 停全部；只停一路时传对应 `session`）。
- **查状态**：调用 `interpreter.status` 查看在听哪几路、同传偏好（`prefs`）以及最近识别到的队友语言（`detectedTeammateLanguage`）。

## 自动翻译与输出

- 听到声音后，插件自带的自动化会自动翻译、记录双语字幕并输出：
  - **队友外语同传**（默认开启）：收到 `interpreter.heard`（`source = "speaker"`）后自动翻译，用悬浮窗气泡或弹幕显示，并原地更新聊天里的「这局的同传」卡片。
  - **我的发言同传**（默认关闭）：收到 `interpreter.heard`（`source = "mic"`）后自动翻译成队友语言，支持发到游戏聊天（`chat`）或通过 `game-voice.say` 说到游戏语音里（在同传首页或插件设置里切换；启用前需先打开该自动化及对应的输出权限）。

## 注意事项

- 不要用 `hearing.listen_app` 当同传（同传固定使用上面的 `interpreter.*`）。
- 如果模型 Key 缺失或无效，提醒玩家到「设置 → API 连接」配置连接和 Key。
- 如果工具返回“插件关着”或“插件没在运行”，说明同传插件已被关闭、录音已经停了，回一句“同传停了：同传插件关着”并结束，**不要重试**。

## 事件参考

- `interpreter.heard`：听到一句（`text`、`source`、`app`、`language`、`session`、`atMs`、`history`、`recent`）。
- `interpreter.stopped`：任一路停听（`session`、`source`、`reason`、`apps`）。
