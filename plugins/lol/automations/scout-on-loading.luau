--[[kotone
id = "scout-on-loading"
name = "英雄联盟进加载界面播报突破口"
description = "进加载界面时她查一下这局 10 个人的战绩，用一句话告诉你对面谁是突破口。每次花一次 AI 调用，默认关。"
on = { event = ["game.phase_changed"], game = "lol", match = { to = "loading" }, once_per_match = true }
default_enabled = false
]]
ask("这局进加载界面了。用 lol.scout 看看对面谁是突破口，用一句话告诉我原因（说成信息，不贴标签）。")
