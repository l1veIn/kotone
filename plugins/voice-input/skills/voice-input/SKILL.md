---
name: voice-input
description: 用语音输入法插件的工具处理一句话（屏蔽脏话、润色、翻译）、切换或查询发言频道、按游戏方案发送或重发游戏聊天、看和删识别记录、说明文字处理现在怎么设的。玩家说“帮我把这句翻成英文”“润色一下”“切到所有人频道”“我刚才语音说了什么”“删掉识别记录”“为什么没翻译”时读。
---

# 语音输入法

- **单独用一步**：`voice-input.filter {text}` 屏蔽脏话（本地，不用 Key，回 `{text, changed}`）；`voice-input.polish {text, style?}` 润色（风格：少改去口癖、队友短讯、猫娘可爱、诗人、严谨学术、商务正式、幽默段子、改写成英文 / 日文 / 韩文、只纠错，不给是设置里选的）；`voice-input.translate {text, to?}` 翻译（英文、日文、韩文或别的语言名，不给是设置里选的；中→英照英雄联盟的叫法翻术语）。润色、翻译用你的模型（同一个 Key），会把这句话发给那家服务商；没有 Key 时它们报错，照它说的告诉玩家去「设置」→「API 连接」。
- **照设置处理一遍**：`voice-input.process {text, steps?}` 按设置里开着的步骤（屏蔽词 → 润色 → 翻译）跑，记一条识别记录，回 `{text, sourceText, record, steps, skipped}`。设成“停止，不发送”的那步失败了整次失败（这句别发）；“继续使用上一步结果”的失败了用上一步的结果。没有 Key 时润色、翻译跳过（在 `skipped` 里）。发到游戏聊天以后用 `voice-input.mark {record, result: sent|failed, receipt?}` 记下发没发出去（`receipt` 就是发聊天的回执）。只想看看效果、不记录：`voice-input.try {text, steps?}`。
- **游戏方案、热词与频道**：插件内置通用方案（`*`）及主流游戏预置（`lol`、`dota2`、`cs2`、`genshin`、`zzz`），在「插件」→「语音输入法」→「游戏方案」页管理进程名、开框键、发送键、延时、剪贴板粘贴、频道与热词；前台切到对应游戏时会自动把该方案的热词同步给地基语音识别。切换频道用 `voice-input.channel.next {profile?}`，查当前频道用 `voice-input.channel.current {profile?}`（状态表在 `voice-input.activeProfile` / `voice-input.channel`）。
- **发到游戏聊天与重发**：`voice-input.send {text, channel?, send?, window?, asPlayer?, deadlineMs?}` 按当前前台游戏方案发到游戏聊天（非玩家发起时拒绝 Kotone 自身窗口、桌面及未知非游戏窗口；不给 `channel` 时用该方案默认频道，不会误发到所有人）；`voice-input.resend {record?}` 重发某条（或最近一条有字的）识别记录。
- **现在怎么设的**：`voice-input.status` 回每一步开没开、失败时怎么办、用的哪份屏蔽词表、润色风格、翻译成什么、有没有 Key（`keyReady`）、识别记录记几条。玩家问“为什么没翻译 / 没润色”先看这个：多半是没开或者没 Key。
- **改设置**：在「插件」→「语音输入法」→「设置」，或者 `config.search` 找 `plugin.voice-input.*`（`filter`、`blocklist`、`polish`、`polish_style`、`polish_on_error`、`translate`、`translate_to`、`translate_on_error`、`records`、`records_max`、`records_audio`）。自己的屏蔽词表是一个 CSV（两列：屏蔽词,替换词），「文字处理」页能导出默认那份当模板。
- **识别记录**：`voice-input.records {limit?}` 新的在前（原话 `sourceText`、处理后 `finalText`、结果 `outcome`、发到哪个游戏和频道）。这是玩家说过的话，只在这台电脑上，别往外发。删一条 `voice-input.records.delete {sessionId, ts}`，全清 `voice-input.records.clear`：删之前问玩家。
