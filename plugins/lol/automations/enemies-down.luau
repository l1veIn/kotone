--[[kotone
id = "enemies-down"
name = "对面倒了一片"
description = "对面阵亡、还要 30 秒以上才复活的到了 3 个时（个数可以调；一波团战只说一次）：她说一句“对面死了 3 个，最快 35 秒复活”，显示一行。不想要就关掉。"
on = { event = ["lol.enemies_down"], game = "lol" }
default_enabled = true

[[params]]
id = "min_count"
type = "number"
label = "倒了几个时说"
description = "对面还要 30 秒以上才复活的到了这么多个、之前 60 秒（游戏时间）里没到过时说一句（一波团战说一次，和以前一样）。以前是 3。"
default = 3
min = 1
max = 5
tags = ["阵亡", "提醒", "语音"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“对面又倒了人”（每多倒一个报一件）：现在倒着几个（count）、上一份几个（previous_count）、
-- 其中还要 30 秒以上才复活的现在几个（long_count）、上一份几个（previous_long_count）、这些人里最快的几秒复活
-- （soonest_long_respawn_seconds）、这一份之前 60 秒里最多到过几个（recent_max_long_count）、这局第几件（seq）。
-- 到了 min_count、之前 60 秒里没到过才说（一波团战说一次）；一行字和她说的话在下面照这些拼，想换说法就改这里。
local at = args.min_count or 3
local n = args.long_count or 0
if n < at or (args.recent_max_long_count or 0) >= at then
  return
end
local soonest = args.soonest_long_respawn_seconds or 0
-- 一行字的颜色（和以前推送的一格一样）：对面倒了是好事，good
line("对面死了 " .. n .. " 个 · 最快 " .. soonest .. " 秒复活", { tone = "good" })
local ways = {
  "对面死了 " .. n .. " 个，最快 " .. soonest .. " 秒复活",
  "对面倒了 " .. n .. " 个，最快 " .. soonest .. " 秒回来",
}
-- 几种说法轮着用：照这局第几件挑
say(ways[((args.seq or 1) - 1) % #ways + 1], { urgency = 2, expires = 5 })
