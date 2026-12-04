--[[kotone
id = "match-end"
name = "比赛结束"
description = "CS2 这张图打完了：聊天里放一张卡片——地图、模式、比分、赢了还是输了、你的击杀 / 死亡 / 助攻和 MVP 次数、每回合谁赢的；卡片上那一句也给她（不叫 AI，你问起时她知道）。不想要就关掉。"
on = { event = ["cs2.match_ended"], game = "cs2" }
default_enabled = true
]]
-- 规则（可以改）：args.match 是这一张图的全部（CS2 插件报的事实：地图、模式、比分、每回合、你的数据），卡片的 key 用这张图的
-- 编号。卡片的一行字（也是给她的那一句）在下面照这些拼，想换说法就改这里。
local match = args.match
if match == nil or match.matchId == nil then
  return
end
local function label(name, raw)
  if name ~= nil and name ~= "" then
    return name
  end
  return raw or ""
end
local RESULTS = { win = "赢了", loss = "输了", tie = "平了" }
-- 卡片的一行字（悬浮窗、游戏里看到的就是它，给她的也是这一句）最多 40 个字：拼一句紧凑的事实——地图（模式）、比分、输赢、
-- 击杀 / 死亡 / 助攻，放得下再加 MVP。卡片的来源已经写了 CS2，不再写“CS2 这张图打完了”。比分照你这边、对面的自己拼
-- （“13:9”，你这边在前；不知道你在哪边时“CT 13:9 T”）。每回合谁赢、你的全部数据在卡片里
local score
if match.myScore ~= nil and match.enemyScore ~= nil then
  score = match.myScore .. ":" .. match.enemyScore
else
  score = "CT " .. match.ctScore .. ":" .. match.tScore .. " T"
end
local text = label(match.mapName, match.map) .. "（" .. label(match.modeName, match.mode) .. "）" .. score
if RESULTS[match.result] ~= nil then
  text = text .. " " .. RESULTS[match.result]
end
local function fits(s)
  local len = utf8.len(s)
  return len ~= nil and len <= 40
end
if match.stats ~= nil then
  local s = match.stats
  text = text .. "，" .. s.kills .. " 杀 " .. s.deaths .. " 死 " .. s.assists .. " 助攻"
  local mvp = text .. "，MVP " .. s.mvps .. " 次"
  if fits(mvp) then
    text = mvp
  end
end
-- 兜底：地图名、模式名特别长时多出来的换成“…”（第 40 个字）
local function clip(s)
  if fits(s) then
    return s
  end
  return string.sub(s, 1, utf8.offset(s, 40) - 1) .. "…"
end
card{
  summary = clip(text),
  key = "match-end:" .. string.sub(match.matchId, -40),
  tell_her = true,
  ui = { uri = "ui://cs2/cards/match", data = match },
}
