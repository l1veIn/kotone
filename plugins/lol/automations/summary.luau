--[[kotone
id = "summary"
name = "这局总结"
description = "结算、拿到这局的结果时，聊天里放一张这局总结的卡片（单局详情；海斗、斗魂竞技场还列出对面每个人的海克斯；卡片上带一句预置的话，如“C麻了”）；卡片上那一行（输赢、你的英雄和 KDA、伤害排第几、卡片上那句话）也给她。不想要就关掉。"
on = { event = ["lol.game_end"], game = "lol" }
default_enabled = true

[[params]]
id = "tell_her"
type = "boolean"
label = "告诉她"
description = "卡片上那一行也给她（不叫 AI，她之后在对话里看得到，你问起时她知道；自带的“英雄联盟这局打得特别好或特别差时她说几句”靠它知道卡片上已经写了哪句）。关掉只留卡片。"
default = true
tags = ["卡片", "她"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“这局结算了”：赢没赢（win）、模式（queue）、多少秒（duration_seconds）、我用的英雄
-- （champion）、击杀 / 死亡 / 助攻（kills、deaths、assists）、伤害在我们队排第几（damage_rank）、有没有五杀（penta_kill）、
-- 这局的编号（game_id）、上一局挑的那句（last_cheer）。卡片只带 {kind, key}（和这一行字：页面取不到时显示它），卡片的页面自己取
-- 单局详情；卡片的 key 用这局的编号。自带的“英雄联盟这局打得特别好或特别差时她说几句”（game-end-cheer.luau）照同一张表、同一条规矩挑同一句，两边要一起改。
--
-- 卡片上那句预置的话（插件的页面上也照这条规矩挑同一句）：档按这局的事实从上往下第一条对得上的——五杀；赢了、伤害全队第一、
-- (击杀 + 助攻) / 死亡 到 5；赢了；输了、伤害全队第一；输了。第几句 = 这局的编号对这一档的句数取模，和上一局同一档同一句时换下一句。
local LINES = {
  penta = { "五杀！！名场面", "五杀，截图了没", "一个人收了五个", "五杀！手是热的", "这五杀我能吹一周", "五杀到手，帅", "全场都是你的", "五杀，太顶了" },
  carry = { "C麻了", "这把你一个人带飞", "伤害第一，稳稳的", "大腿，抱紧了", "这把是你的局", "秀，接着秀", "打得太舒服了", "全场最佳没跑了" },
  win = { "舒服，下一把", "赢了，漂亮", "拿下！", "稳稳拿下", "又一把胜利", "赢了就是好局", "这把打得顺", "好耶，赢了" },
  lost_top = { "尽力了，伤害第一还输", "伤害第一，你尽力了", "输了，但你打得不差", "数据摆在这，打得好", "输了也是全队最猛", "这把你已经很拼了", "可惜了，差一点", "伤害打满了，可惜" },
  loss = { "没事，下把再来", "输一把而已", "下一把赢回来", "稳住，再来一把", "这把就当热身", "换个心情，再开", "输了不慌", "小输一把，问题不大" },
}
local kills = args.kills or 0
local deaths = args.deaths or 0
local assists = args.assists or 0
local rank = args.damage_rank or 1
local tier
if args.penta_kill == true then
  tier = "penta"
elseif args.win and rank == 1 and (kills + assists) / math.max(deaths, 1) >= 5 then
  tier = "carry"
elseif args.win then
  tier = "win"
elseif rank == 1 then
  tier = "lost_top"
else
  tier = "loss"
end
local lines = LINES[tier]
local game = args.game_id or 0
local index = math.fmod(game, #lines)
local last = args.last_cheer
if last ~= nil and last.tier == tier and last.index == index then
  index = math.fmod(index + 1, #lines)
end
local cheer = lines[index + 1]

-- 卡片的一行字（也是给她的那一句）最多 40 个字：照下面几种从长到短，第一种放得下的
local RANKS = { "第一", "第二", "第三", "第四", "第五" }
local place = RANKS[rank] or ("第 " .. rank)
local champion = args.champion
if champion == nil or champion == "" then
  champion = "英雄"
end
local result = "输"
if args.win then
  result = "赢"
end
local seconds = args.duration_seconds or 0
local length = math.floor(seconds / 60) .. " 分 " .. math.fmod(seconds, 60) .. " 秒"
local kda = kills .. "/" .. deaths .. "/" .. assists
local quoted = "卡片上写了：“" .. cheer .. "”"
local ways = {
  "这局" .. result .. "了（" .. (args.queue or "") .. "，" .. length .. "）。你用" .. champion .. " " .. kda .. "，伤害全队" .. place .. "。" .. quoted,
  "这局" .. result .. "了。你用" .. champion .. " " .. kda .. "，伤害全队" .. place .. "。" .. quoted,
  result .. "了，" .. champion .. " " .. kda .. "，伤害全队" .. place .. "。" .. quoted,
  result .. "了，" .. champion .. " " .. kda .. "，伤害" .. place .. "。“" .. cheer .. "”",
}
local function fits(s)
  local len = utf8.len(s)
  return len ~= nil and len <= 40
end
local text = nil
for _, way in ipairs(ways) do
  if text == nil and fits(way) then
    text = way
  end
end
-- 兜底：英雄名特别长时多出来的换成“…”（第 40 个字）
if text == nil then
  text = ways[#ways]
  text = string.sub(text, 1, utf8.offset(text, 40) - 1) .. "…"
end
card{
  summary = text,
  key = "summary:" .. tostring(game),
  tell_her = args.tell_her ~= false,
  ui = { uri = "ui://lol/cards/summary", data = { kind = "summary", key = game, summary = text } },
}
