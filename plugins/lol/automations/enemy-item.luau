--[[kotone
id = "enemy-item"
name = "出装提醒"
description = "选好要关注的英雄和装备，按同一种方式提醒。每条提醒都会保存在聊天记录里。"
on = { event = ["lol.item"], game = "lol" }
default_enabled = true

[[params]]
id = "scope"
type = "enum"
label = "范围"
description = "可以报每件成装，也可以只报复活甲、中娅、水银等关键装备。两种范围都报第一次出重伤，包括重伤小件。"
options = ["every", "key"]
default = "every"
tags = ["装备", "提醒"]

[[params]]
id = "include_allies"
type = "boolean"
label = "己方队友"
description = "提醒队友的出装，不包括你自己。"
default = true
from_choice = { field = "whose", equals = "all" }
tags = ["装备", "提醒"]

[[params]]
id = "include_self"
type = "boolean"
label = "自己"
description = "提醒你自己的出装。"
default = true
from_choice = { field = "whose", equals = "all" }
tags = ["装备", "提醒"]

[[params]]
id = "include_enemies"
type = "boolean"
label = "敌方"
description = "提醒敌方英雄的出装。"
default = true
tags = ["装备", "提醒"]

[[params]]
id = "delivery"
type = "enum"
label = "怎么提醒"
description = "跟随全局时使用当前的默认回答方式。仅语音时播放失败也不会改发弹幕。仅聊天记录时不会在游戏上显示提醒。"
options = ["default", "say", "danmaku", "both", "line"]
default = "default"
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
if (enemy and not args.include_enemies)
  or (not enemy and args.me and not args.include_self)
  or (not enemy and not args.me and not args.include_allies) then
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
-- 聊天始终留一条，避免悬浮行和弹幕重复显示。
local tone = "good"
if enemy then
  tone = "bad"
end
card({ summary = text, tone = tone, floating = false })

local voice = args.delivery == "say" or args.delivery == "both"
local overlay = args.delivery == "danmaku" or args.delivery == "both"
if args.delivery == "default" then
  voice, overlay = default_delivery()
end
if not voice then
  if overlay then
    danmaku(text)
  end
  return
end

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

-- 多要紧：关键装备（复活甲、中娅、水银……）和第一次出重伤是 2（要紧，能打断正在念的不那么要紧的提醒，不等着合并）；
-- 普通成装是 0（不急，扎堆时和别的合并成一句）
local urgency = 0
if kind == "key" or kind == "grievous" then
  urgency = 2
end
-- 几种说法轮着用：照这局第几件挑
local phrase = text
if #fit > 0 then
  phrase = fit[((args.seq or 1) - 1) % #fit + 1]
end
say(phrase, { urgency = urgency, expires = 5, fallback = false, danmaku = overlay })
