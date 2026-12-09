--[[kotone
id = "enemy-ult"
name = "对面大招好了"
description = "你、双方有全图或远距离大招的英雄（卡牌、梦魇、潘森、慎、死歌、寒冰、EZ……）或峡谷里你的对线对手到 6 级，双方的卡萨丁、天使、蒙多到 16 级、船长到 13 级时，她说一句“我方卡牌 6 级了”“对面卡萨丁 16 级了”，显示一行。不想要就关掉。"
on = { event = ["lol.level"], game = "lol", match = { spike = ["ult", "power"] } }
default_enabled = true

[[params]]
id = "whose"
type = "enum"
label = "报谁"
description = "all：你、队友、对面的都报（以前就是这样）；enemy：只报对面的。"
options = ["all", "enemy"]
default = "all"
tags = ["等级", "大招", "语音"]

[[params]]
id = "opponent"
type = "boolean"
label = "对线对手到 6 级也报"
description = "峡谷里你的对线对手（同一路的对面那个人）到 6 级时也报，哪怕他的大招不是全图的。关掉只报全图 / 远距离大招的英雄和你自己。"
default = true
tags = ["等级", "对线"]

[[params]]
id = "power_spikes"
type = "boolean"
label = "卡萨丁、天使、蒙多 16 级，船长 13 级也报"
description = "这几个英雄到了那一级会强很多，双方的都报。关掉只报 6 级有大招。"
default = true
tags = ["等级"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“有人升级了”（每升一级一件）：哪边（team）、英雄（champion，有外号时
-- champion_nickname）、几级（level）、是不是你（me）、这一级是不是关键等级（spike：ult 6 级有大招 / power 到了关键等级 / 空）、
-- 是不是你的对线对手（lane_opponent）、是不是远距离大招的英雄（long_ult）、分路（position，只在峡谷）、这局第几件（seq）。
-- 一行字和她说的话在下面照这些拼，想换说法就改这里。
local spike = args.spike
if spike ~= "ult" and spike ~= "power" then
  return
end
local enemy = args.team == "enemy"
if not enemy and args.whose == "enemy" then
  return
end
if spike == "power" and args.power_spikes == false then
  return
end
-- 6 级只因为是对线对手才报的（不是远距离大招、不是你）：看参数
local only_lane = spike == "ult" and args.lane_opponent == true and args.long_ult ~= true and args.me ~= true
if only_lane and args.opponent == false then
  return
end
local level = args.level
if spike == "ult" then
  level = 6
end

local POSITIONS = { TOP = "上单", JUNGLE = "打野", MIDDLE = "中单", BOTTOM = "下路", UTILITY = "辅助" }
local function chars(s)
  return utf8.len(s) or #s
end
-- 前 n 个字
local function take(s, n)
  if chars(s) <= n then
    return s
  end
  return string.sub(s, 1, utf8.offset(s, n + 1) - 1)
end
-- 说的时候怎么叫这个人：有外号的用外号，否则用英雄的短名；6 级的对线对手没有外号时按分路叫（“对面中单”）
local name = args.champion or ""
if args.champion_nickname ~= nil and args.champion_nickname ~= "" then
  name = args.champion_nickname
end
if enemy and level == 6 and only_lane then
  name = POSITIONS[string.upper(args.position or "")] or name
end

local cells = {}
local ways = {}
local ult = level == 6
if enemy then
  table.insert(cells, take("对面" .. name, 12))
  table.insert(ways, "对面" .. name .. " " .. level .. " 级了")
  if ult then
    table.insert(ways, "对面" .. name .. "有大招了")
  end
  table.insert(ways, name .. "到 " .. level .. " 级了")
else
  local who = "我方" .. name
  if args.me == true then
    who = "你"
  end
  table.insert(cells, take(who, 12))
  table.insert(ways, who .. " " .. level .. " 级了")
  if ult then
    table.insert(ways, who .. "有大招了")
  end
  table.insert(ways, who .. "到 " .. level .. " 级了")
end
if ult then
  table.insert(cells, "6 级了，有大招")
else
  table.insert(cells, level .. " 级了")
end
-- 一行字的颜色（和以前推送的一格一样）：对面的是 bad，你和队友的是 good
local tone = "good"
if enemy then
  tone = "bad"
end
line(table.concat(cells, " · "), { tone = tone })
-- 太长的说法（超过 20 个字）不用；几种说法轮着用（下面照这局第几件挑）
local fit = {}
for _, way in ipairs(ways) do
  if chars(way) <= 20 then
    table.insert(fit, way)
  end
end
if #fit > 0 then
  -- 几种说法轮着用：照这局第几件挑
  say(fit[((args.seq or 1) - 1) % #fit + 1], { urgency = 1, expires = 5 })
end
