--[[kotone
id = "opening"
name = "加载时双方战绩"
description = "进加载、10 个人的战绩查完（最多等 20 秒）时，聊天里放一张双方战绩的卡片；卡片上那一行（谁连胜连败、这个英雄最近没玩过 / 常玩、谁和谁开黑、隐藏了身份的、还在查的）也给她。不想要就关掉。"
on = { event = ["lol.scouted"], game = "lol" }
default_enabled = true

[[params]]
id = "tell_her"
type = "boolean"
label = "告诉她"
description = "卡片上那一行也给她（不叫 AI，她之后在对话里看得到，你问起时她知道）。关掉只留卡片。"
default = true
tags = ["卡片", "她"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“这局的战绩查完了”：这局的编号（game_id）、模式（mode）、还在查几个人（pending）、
-- 10 个人（players：哪边 team、英雄 champion、开黑分组 party、隐藏了身份 hidden，查到了的还有 games、streak、champGames、
-- firstTime、mainChampion；没有玩家名）。卡片只带 {kind, key}（和这一行字：页面取不到时显示它），卡片的页面自己取双方战绩；
-- 卡片的 key 用这局的编号。
-- 卡片的一行字（也是给她的那一句）最多 40 个字：照下面的顺序拼（模式在卡片上，这里不写），放不下时先省不要紧的（我方的、开黑、隐藏了身份），
-- 再从后往前省对面的人；“还在查”一直留着。想换说法就改这里。
local players = args.players or {}
local function words(p)
  local out = {}
  local streak = p.streak or 0
  if streak >= 3 then
    table.insert(out, streak .. " 连胜")
  elseif streak <= -3 then
    table.insert(out, (-streak) .. " 连败")
  end
  if p.firstTime then
    table.insert(out, "这个英雄最近没玩过")
  elseif p.mainChampion then
    table.insert(out, "这个英雄 " .. (p.champGames or 0) .. " 局")
  end
  return out
end
-- 一边谁有事可说（最多 3 个人）：“寒冰 5 连败”
local function facts(team)
  local out = {}
  for _, p in ipairs(players) do
    if p.team == team and (p.games or 0) > 0 and #out < 3 then
      local w = words(p)
      if #w > 0 then
        table.insert(out, (p.champion or "") .. " " .. table.concat(w, "、"))
      end
    end
  end
  return out
end
-- 开黑：同一边同一个分组的 2 个人以上（我方在前，同一边按分组的编号）
local function parties()
  local groups = {}
  local order = {}
  for _, p in ipairs(players) do
    if p.party ~= nil and p.party > 0 then
      local id = p.team .. ":" .. p.party
      if groups[id] == nil then
        groups[id] = { team = p.team, party = p.party, names = {} }
        table.insert(order, groups[id])
      end
      table.insert(groups[id].names, p.champion or "")
    end
  end
  table.sort(order, function(a, b)
    if a.team ~= b.team then
      return a.team == "ally"
    end
    return a.party < b.party
  end)
  local out = {}
  for _, g in ipairs(order) do
    if #g.names >= 2 then
      local side = "我方"
      if g.team == "enemy" then
        side = "对面"
      end
      table.insert(out, side .. " " .. table.concat(g.names, " + "))
    end
  end
  return out
end
local function hidden()
  local out = {}
  for _, side in ipairs({ { "ally", "我方" }, { "enemy", "对面" } }) do
    local n = 0
    for _, p in ipairs(players) do
      if p.team == side[1] and p.hidden then
        n = n + 1
      end
    end
    if n > 0 then
      table.insert(out, side[2] .. " " .. n .. " 人")
    end
  end
  return out
end
local enemy = facts("enemy")
local ally = facts("ally")
local party = parties()
local hid = hidden()
local waiting = args.pending or 0
-- 每一段：{要紧的程度（越大越先省，0 不省）, 这一段}
local function parts()
  local out = {}
  if #enemy > 0 then
    table.insert(out, { 1, "对面：" .. table.concat(enemy, "，") })
  end
  if #ally > 0 then
    table.insert(out, { 4, "我方：" .. table.concat(ally, "，") })
  end
  if #party > 0 then
    table.insert(out, { 3, "开黑：" .. table.concat(party, "；") })
  end
  if #hid > 0 then
    table.insert(out, { 2, "隐藏了身份：" .. table.concat(hid, "、") })
  end
  if waiting > 0 then
    table.insert(out, { 0, "还在查 " .. waiting .. " 人" })
  end
  return out
end
local function fits(s)
  local len = utf8.len(s)
  return len ~= nil and len <= 40
end
local function joined(list)
  local texts = {}
  for _, part in ipairs(list) do
    table.insert(texts, part[2])
  end
  return table.concat(texts, "。")
end
local list = parts()
while not fits(joined(list)) do
  local worst = nil
  for i, part in ipairs(list) do
    if part[1] > 1 and (worst == nil or part[1] > list[worst][1]) then
      worst = i
    end
  end
  if worst == nil then
    break
  end
  table.remove(list, worst)
end
-- 还放不下：对面的人从后往前省（至少留一个）
while not fits(joined(list)) and #enemy > 1 do
  table.remove(enemy)
  for _, part in ipairs(list) do
    if part[1] == 1 then
      part[2] = "对面：" .. table.concat(enemy, "，")
    end
  end
end
local text = joined(list)
if text == "" then
  text = "双方战绩查完了"
  if args.mode ~= nil and args.mode ~= "" then
    text = text .. "（" .. args.mode .. "）"
  end
end
-- 兜底：英雄名特别长时多出来的换成“…”（第 40 个字）
if not fits(text) then
  text = string.sub(text, 1, utf8.offset(text, 40) - 1) .. "…"
end
card{
  summary = text,
  key = "opening:" .. tostring(args.game_id or 0),
  tell_her = args.tell_her ~= false,
  ui = { uri = "ui://lol/cards/opening", data = { kind = "opening", key = args.game_id, summary = text } },
}
