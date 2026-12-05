--[[kotone
id = "enemy-item"
name = "出装提醒"
description = "有人出了一件成装（无尽、帽子、中娅……）、复活甲、中娅、水银、女妖、巨蛇之牙这类关键装备，或者第一次有了重伤装备（小件也算）时提醒：对面出的成装和谁出的关键装备、重伤，她说一句（“对面亚索出了无尽”）、显示一行；队友和你自己出的成装只显示一行。不想要就关掉。"
on = { event = ["lol.item"], game = "lol" }
default_enabled = true

[[params]]
id = "scope"
type = "enum"
label = "范围"
description = "every：每件成装都报，还有关键装备和第一次出重伤（以前就是这样）；key：只报复活甲、中娅、水银、女妖、巨蛇之牙这类关键装备和第一次出重伤。"
options = ["every", "key"]
default = "every"
tags = ["装备", "提醒"]

[[params]]
id = "whose"
type = "enum"
label = "报谁"
description = "all：双方都报（队友和你自己的成装只显示一行，不说；以前就是这样）；enemy：只报对面的。"
options = ["all", "enemy"]
default = "all"
tags = ["装备", "提醒"]

[[params]]
id = "delivery"
type = "enum"
label = "怎么提醒"
description = "要说的那些怎么提醒。say：她说一句、显示一行（以前就是这样）；danmaku：只出一条弹幕，不说、不留一行；line：只显示一行，不说。队友和你自己出的成装不管选哪个都只显示一行。"
options = ["say", "danmaku", "line"]
default = "say"
tags = ["装备", "语音", "弹幕"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“有人出了关键装备 / 成装”（一人一件）：哪边（team）、英雄（champion，有外号时
-- champion_nickname）、是不是你（me）、哪种（kind：completed 成装 / key 关键装备 / grievous 第一次有重伤）、装备的名字（item，
-- 玩家的叫法在 item_short）、这局第几件（seq）。一行字和她说的话在下面照这些拼，想换说法就改这里。
local kind = args.kind
if args.scope == "key" and kind == "completed" then
  return
end
local enemy = args.team == "enemy"
if not enemy and args.whose == "enemy" then
  return
end

local function chars(s)
  return utf8.len(s) or #s
end
local function take(s, n)
  if chars(s) <= n then
    return s
  end
  return string.sub(s, 1, utf8.offset(s, n + 1) - 1)
end
local function trim(s)
  return (string.gsub(s or "", "^%s*(.-)%s*$", "%1"))
end
-- 出了什么：重伤就说“重伤”；有玩家的叫法用叫法（“无尽”），没有用装备的名字
local what = "成装"
if kind == "grievous" then
  what = "重伤"
elseif args.item_short ~= nil and args.item_short ~= "" then
  what = args.item_short
elseif trim(args.item) ~= "" then
  what = trim(args.item)
end
-- 谁：你、我方 X、对面的 X（有外号用外号）
local name = args.champion or ""
if args.champion_nickname ~= nil and args.champion_nickname ~= "" then
  name = args.champion_nickname
end
local who = name
if args.me == true then
  who = "你"
elseif not enemy then
  who = "我方" .. name
end
local side = ""
if enemy then
  side = "对面"
end
local text = take(side .. who .. "出了" .. what, 40)
-- 说出来的：对面的、关键装备、重伤；队友和你自己别的成装只显示一行
local voiced = kind == "key" or kind == "grievous" or enemy
local ways
if enemy then
  ways = { "对面" .. who .. "出了" .. what, who .. "出了" .. what, "对面" .. who .. "有" .. what .. "了" }
else
  ways = { who .. "出了" .. what, who .. "出" .. what .. "了", who .. "有" .. what .. "了" }
end
local fit = {}
for _, way in ipairs(ways) do
  if chars(way) <= 20 then
    table.insert(fit, way)
  end
end

-- 一行字的颜色（和以前推送的一格一样）：对面的是 bad，你和队友的是 good
local tone = "good"
if enemy then
  tone = "bad"
end
-- 不出声的（队友和你自己的成装）不管怎么提醒都只显示一行；要说的那些照“怎么提醒”
if not voiced then
  line(text, { tone = tone })
  return
end
if args.delivery == "danmaku" then
  danmaku(text)
  return
end
line(text, { tone = tone })
if args.delivery == "line" or #fit == 0 then
  return
end
-- 多要紧：关键装备（复活甲、中娅、水银……）和第一次出重伤是 2（要紧，能打断正在念的不那么要紧的提醒，不等着合并）；
-- 普通成装是 0（不急，扎堆时和别的合并成一句）
local urgency = 0
if kind == "key" or kind == "grievous" then
  urgency = 2
end
-- 几种说法轮着用：照这局第几件挑
say(fit[((args.seq or 1) - 1) % #fit + 1], { urgency = urgency, expires = 5 })
