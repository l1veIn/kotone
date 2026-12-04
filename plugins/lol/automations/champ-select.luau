--[[kotone
id = "champ-select"
name = "选英雄时强度和出装"
description = "选英雄时，聊天里放一张卡片：峡谷是每个人这个位置的强度、可以禁的、阵容、你的英雄池、对线，和你这个英雄的符文、出装、召唤师技能（能一键导入）；海斗是我方 5 人的评级和胜率、备选席里比你现在高的、你这个英雄最好的海克斯和出装。同一次选英雄原地更新；结束、进了游戏时，卡片上那一行（你用什么英雄、胜率评级或分路强度、队友用什么）也给她。要“用网上的统计”开着（一项数据都没有时不放）。不想要就关掉。"
on = { event = ["lol.champ_select"], game = "lol" }
default_enabled = true

[[params]]
id = "tell_her"
type = "boolean"
label = "结束时告诉她"
description = "选英雄结束、进了游戏时，卡片上那一行也给她（不叫 AI，她之后在对话里看得到，你问起时她知道）。关掉只留卡片。"
default = true
tags = ["卡片", "她"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“选英雄”：这一次的 key（key）、到哪一步（state：started 开始 / changed 变了 / ended
-- 结束了）、模式（mode：mayhem 海斗 / rift 峡谷）、我方选了英雄的人（team：champion 英雄短名、me，和卡片上的数 winRate、grade、
-- lane、tier，没算出来时没有）、结束时进没进游戏（into_game）、有没有卡片数据（has_card：“用网上的统计”关着、一项数据都没有时
-- false，不放卡片、不告诉她）、这一次的第几件（seq）。卡片只带 {kind, key}（和这一行字：页面取不到时显示它；rev 是第几件：每次
-- 原地更新卡片数据都不一样，页面才重取），卡片的页面自己取；同一次选英雄一个 key，原地更新。卡片的一行字最多 40 个字，在下面照
-- 这些拼，想换说法就改这里。
if not args.has_card then
  return
end
local mayhem = args.mode == "mayhem"
local where = "峡谷"
if mayhem then
  where = "海斗"
end
local mine = nil
local mates = {}
for _, row in ipairs(args.team or {}) do
  if row.me then
    mine = row
  elseif row.champion ~= nil and row.champion ~= "" then
    table.insert(mates, row.champion)
  end
end
-- 你这个英雄的数：海斗是胜率、评级，峡谷是分路、强度
local function about(row)
  local facts = {}
  if mayhem then
    if row.winRate ~= nil then
      table.insert(facts, "海斗胜率 " .. string.format("%.1f", row.winRate * 100) .. "%")
    end
    if row.grade ~= nil then
      table.insert(facts, "评级 " .. row.grade)
    end
  else
    if row.lane ~= nil then
      table.insert(facts, row.lane)
    end
    if row.tier ~= nil then
      table.insert(facts, "强度 " .. row.tier)
    end
  end
  return facts
end
local function fits(s)
  local len = utf8.len(s)
  return len ~= nil and len <= 40
end
local function clip(s)
  if fits(s) then
    return s
  end
  return string.sub(s, 1, utf8.offset(s, 40) - 1) .. "…"
end
-- 几种从长到短，第一种放得下的：带上队友 → 不带队友 → 只写英雄
local function first_fit(ways)
  for _, way in ipairs(ways) do
    if fits(way) then
      return way
    end
  end
  return clip(ways[#ways])
end
local function lines(head)
  if mine == nil then
    return { head .. "我方 " .. table.concat(mates, "、") }
  end
  local name = mine.champion or ""
  local facts = about(mine)
  local full = name
  if #facts > 0 then
    full = name .. "（" .. table.concat(facts, "，") .. "）"
  end
  local ways = {}
  if #mates > 0 then
    table.insert(ways, head .. "你用" .. full .. "，队友 " .. table.concat(mates, "、"))
  end
  table.insert(ways, head .. "你用" .. full)
  table.insert(ways, head .. "你用" .. name)
  return ways
end
local text
local tell = false
if args.state == "ended" then
  if args.into_game == false then
    -- 被秒退、回到房间：卡片标成结束了，不给她
    text = "选英雄结束了（" .. where .. "），没进游戏"
  else
    text = first_fit(lines("选英雄结束了（" .. where .. "）："))
    tell = args.tell_her ~= false
  end
else
  text = first_fit(lines("选英雄（" .. where .. "）："))
end
card{
  summary = text,
  key = args.key,
  tell_her = tell,
  ui = { uri = "ui://lol/cards/champ-select", data = { kind = "champ_select", key = args.key, summary = text, rev = args.seq } },
}
