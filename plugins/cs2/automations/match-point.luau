--[[kotone
id = "match-point"
name = "赛点"
description = "CS2 竞技、优先、搭档模式里，一方再赢一回合就赢下这张图（照这个模式的回合数，竞技和优先的加时也算）：她说一句“我们赛点了”或“对面赛点了”，显示一行比分。不想要就关掉。"
on = { event = ["cs2.match_point"], game = "cs2" }
default_enabled = true
]]
-- 规则（可以改）：args 是 CS2 插件报的事实：哪边赛点（team）、是不是你这边（ours，不知道你在哪边时没有）、比分。一行字和她说的
-- 话在下面照这些拼，想换说法就改这里。
local score
if args.my_score ~= nil and args.enemy_score ~= nil then
  score = "我们 " .. args.my_score .. " : " .. args.enemy_score .. " 对面"
else
  score = "CT " .. args.ct_score .. " : " .. args.t_score .. " T"
end
local ways
if args.ours == true then
  ways = { "我们赛点了", "我们拿到赛点了" }
elseif args.ours == false then
  ways = { "对面赛点了", "对面拿到赛点了" }
else
  ways = { args.team .. " 赛点了" }
end
-- 一行字的颜色（和以前推送的一样）：我们赛点是 good（绿），对面赛点是 bad；不知道你在哪边时不上色
local tone = nil
if args.ours == true then
  tone = "good"
elseif args.ours == false then
  tone = "bad"
end
line("赛点 · " .. score, { tone = tone })
-- 几种说法轮着用：照这是插件这次收到的第几张图（match_number）加上比分挑，下一张图、下一次赛点换一种
local turn = (args.match_number or 0) + args.ct_score + args.t_score
say(ways[(turn % #ways) + 1], { urgency = 1, expires = 5, fallback = false })
