--[[kotone
id = "enemy-item"
name = "出装提醒"
description = "选好要关注的英雄和装备，按同一种方式提醒。每条提醒都会保存在聊天记录里。"
on = { event = ["lol.item"], game = "lol" }
default_enabled = true
update = { from = ["0.2.0"], note = "出装提醒支持只报首件和自定义简称。默认称呼改为“多米尼克”，提醒你自己的主动装备时会顺带提醒换格。" }

[[params]]
id = "scope"
type = "enum"
label = "范围"
description = "选每位英雄的第一件成装时，重伤小件不算。选所有成装或仅关键装备时，也会报第一次出重伤。关键装备包括复活甲、中娅、水银等。"
options = ["every", "first", "key"]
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
id = "remind_slot"
type = "boolean"
label = "主动装备换格提醒"
description = "提醒你自己的主动装备时，顺带提醒你换到顺手的格子。关闭“自己”后不提醒。"
default = true
tags = ["装备", "主动", "格子", "位置"]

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

[[params]]
id = "item_aliases"
type = "string"
label = "装备简称"
description = "填原简称、装备全名或编号，再填等号和新叫法，例如 多米尼克=大穿甲，帽子=大帽。多项用逗号分开，每个新叫法最多 12 个字。留空用默认叫法。"
default = ""
tags = ["装备", "简称", "叫法", "播报"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“有人出了关键装备 / 成装”（一人一件）：哪边（team）、英雄（champion，有外号时
-- champion_nickname）、是不是你（me）、哪种（kind：completed 成装 / key 关键装备 / grievous 第一次有重伤）、装备的名字（item，
-- 默认叫法在 item_short、编号 item_id）、是不是这人第一件成装（first_completed）、这局第几件（seq）。
local kind = args.kind
if not args.team or not args.champion or not kind then
  error("出装提醒缺少队伍、英雄或装备类型，请检查事件参数。")
end
if args.scope == "first" and args.first_completed ~= true then
  return
end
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
  return ((s or ""):gsub("^%s+", ""):gsub("%s+$", ""))
end
-- 只有自带的出装提醒换称呼，旧副本依赖的事件简称保持不变。新旧简称均可用于自定义。
local id = args.item_id or 0
local base = if id >= 100000 then id % 10000 else id
local short = if base == 3036 then "多米尼克" else args.item_short
-- 只按原名、原简称或编号逐项精确匹配，绝不把玩家输入当模式或替换表达式。
local function custom_name()
  if not args.item_aliases or args.item_aliases == "" then
    return nil
  end
  local entries = args.item_aliases:gsub("，", ","):gsub("；", ","):gsub("＝", "=")
  for pair in entries:gmatch("[^,;\r\n]+") do
    local original, value = pair:match("^([^=]+)=([^=]+)$")
    original, value = trim(original), trim(value)
    if original ~= "" and value ~= "" and chars(value) <= 12
        and (original == short or original == args.item_short or original == trim(args.item)
          or (base == 3036 and original == "大米")
          or (id > 0 and (original == tostring(id) or original == tostring(base)))) then
      return value
    end
  end
  return nil
end

local what
if kind == "grievous" and args.scope ~= "first" then
  what = "重伤"
elseif short ~= nil and short ~= "" then
  what = short
elseif trim(args.item) ~= "" then
  what = trim(args.item)
else
  what = "成装"
end
what = custom_name() or what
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
local adjust_slot = args.me == true and args.team == "ally" and args.has_active == true and args.remind_slot ~= false
if adjust_slot then
  text = text .. "，记得换到顺手的格子"
end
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
if adjust_slot then
  -- 语音限 20 字，12 字的自定义简称也能保留换格提示。只发原本那一条。
  ways = { if chars(text) <= 20 then text else "你出了" .. take(what, 12) .. "，调下格子" }
elseif enemy then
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
