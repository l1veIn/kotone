--[[kotone
id = "objective"
name = "资源刷新提醒"
description = "峡谷里小龙、远古龙、虚空巢虫、峡谷先锋、大龙快刷新时（照这个赛季的刷新时间；刷新时间和峡谷不一样的模式不报）：她说一句“小龙 12 分 30 秒刷新”（说的是游戏里的时间），显示一行；等的时候这局结束了就不说。不想要就关掉。"
on = { event = ["lol.objective_soon"], game = "lol" }
default_enabled = true

[[params]]
id = "lead_seconds"
type = "number"
label = "提前几秒"
description = "刷新前这么多秒提醒（以前是 30 秒）。最多 60：插件在刷新前 60 秒报这件事，这里等到你设的那一刻再说；刚连上、已经不到这么多秒的马上说。"
default = 30
min = 0
max = 60
tags = ["资源", "提醒", "语音"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“峡谷资源快刷了”：哪种（objective）、几点刷（spawn_at，游戏时间，秒）、还有几秒
-- （seconds_left，最多 60）、这局的编号（game_id）、这局第几件（seq）。等到还剩 lead_seconds 秒时说：等完看一眼插件的状态表
-- （state("lol")，插件每秒写一份：phase、game_id、game_time）还是不是这一局、现在几点（暂停过的照现在的游戏时间再等），这局
-- 结束了就不说；一行字和她说的话在下面照这些拼，想换说法就改这里。
local NAMES = { dragon = "小龙", elder = "远古龙", grubs = "虚空巢虫", herald = "峡谷先锋", baron = "大龙" }
local name = NAMES[args.objective]
if name == nil then
  return
end
local spawn = args.spawn_at or 0
local left = args.seconds_left or 0
local lead = args.lead_seconds or 30
-- 最多看三次（每次照现在的游戏时间再等剩下的；暂停太久就不等了）
local looks = 0
while left > lead do
  if looks >= 3 then
    return
  end
  looks = looks + 1
  wait((left - lead) * 1000)
  local now = state("lol")
  if now == nil or now.phase ~= "in_match" or now.game_id ~= args.game_id then
    return
  end
  left = spawn - (now.game_time or 0)
  if left <= 0 then
    return
  end
end
local at = math.floor(spawn + 0.5)
local minutes = math.floor(at / 60)
local seconds = at % 60
-- 说的时候的游戏时间：“12 分 30 秒”，整分是“20 分”
local spoken = minutes .. " 分"
if seconds ~= 0 then
  spoken = spoken .. " " .. seconds .. " 秒"
end
local pad = tostring(seconds)
if seconds < 10 then
  pad = "0" .. pad
end
-- 一行字的颜色（和以前推送的一格一样）：ok
line(name .. " · " .. minutes .. ":" .. pad .. " 刷新", { tone = "ok" })
local ways = { name .. " " .. spoken .. "刷新", spoken .. "刷" .. name, name .. "快刷了，" .. spoken }
local fit = {}
for _, way in ipairs(ways) do
  if (utf8.len(way) or #way) <= 20 then
    table.insert(fit, way)
  end
end
if #fit > 0 then
  -- 几种说法轮着用：照这局第几件挑
  say(fit[((args.seq or 1) - 1) % #fit + 1], { urgency = 1, expires = 5 })
end
