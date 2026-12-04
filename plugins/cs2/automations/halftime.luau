--[[kotone
id = "halftime"
name = "半场"
description = "CS2 半场换边（加时的半场也算）：她说一句“半场了，7 比 5”，显示一行比分。不想要就关掉。"
on = { event = ["cs2.halftime"], game = "cs2" }
default_enabled = true
]]
-- 规则（可以改）：args 是 CS2 插件报的事实：两边的比分（知道你在哪边时还有你这边、对面的）。一行字和她说的话在下面照这些拼，
-- 想换说法就改这里。
local score, numbers
if args.my_score ~= nil and args.enemy_score ~= nil then
  score = "我们 " .. args.my_score .. " : " .. args.enemy_score .. " 对面"
  numbers = args.my_score .. " 比 " .. args.enemy_score
else
  score = "CT " .. args.ct_score .. " : " .. args.t_score .. " T"
  numbers = "CT " .. args.ct_score .. " 比 " .. args.t_score
end
line("半场 · " .. score)
-- 几种说法轮着用：照这是插件这次收到的第几张图（match_number）加上比分挑，下一张图、加时的下一个半场换一种
local ways = { "半场了，" .. numbers, "半场换边，" .. numbers }
local turn = (args.match_number or 0) + args.ct_score + args.t_score
say(ways[(turn % #ways) + 1], { urgency = 0, expires = 5, fallback = false })
