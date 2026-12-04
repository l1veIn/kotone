--[[kotone
id = "bomb-countdown"
name = "下包倒数"
description = "CS2 这一回合炸弹下了：聊天里放一张从 40 秒倒数的卡片（照游戏里炸弹的时间；观战时用游戏给的倒数），拆了、炸了、回合结束时原地更新；还剩几秒时她说一句“包还有十秒”、显示一行。不想要就关掉。"
on = { event = ["cs2.bomb_planted"], game = "cs2" }
default_enabled = true

[[params]]
id = "remind_seconds"
type = "number"
label = "还剩几秒时提醒"
description = "炸弹还剩这么多秒、还没拆也没炸时，她说一句（例如“包还有十秒”）、显示一行“炸弹还剩 10 秒”。自己打时按 40 秒从下包那一刻算。调大了提醒得早；0 = 不提醒，只留卡片。"
default = 10
min = 0
max = 39
tags = ["炸弹", "提醒", "语音"]
]]
-- 规则（可以改）：args.bomb 是这颗包（CS2 插件报的事实：第几回合、什么时候下的、约什么时候炸）。卡片的 key 用这张图的编号和
-- 回合：同一颗包只有一张，原地更新。之后拆了、炸了、回合结束、观战时照游戏的倒数改了爆炸时间都写在状态表的 cs2.bomb 里：这里
-- 每 250 毫秒看一眼，照它更新卡片、到点说一句；不是这颗包了（新的一回合、断了）就结束。
local bomb = args.bomb
if bomb == nil or bomb.matchId == nil then
  return
end
-- 卡片的 key 最多 64 个字：这张图的编号很长时只留后面（后面是开始的毫秒，分得开）。变量别叫 key：程序里单写一个 key 会被当成
-- 按键函数（要绑游戏窗口）
local card_key = "bomb:" .. string.sub(bomb.matchId, -40) .. ":" .. bomb.round
-- 卡片的一行字（悬浮窗、游戏里看到的就是它）：只说事实。还剩几秒照放卡片这一刻算（观战时照游戏的倒数改了爆炸时间，
-- 从下包算就不对了）
local function summary(b)
  if b.state == "defused" then
    return "第 " .. b.round .. " 回合的包拆了"
  elseif b.state == "exploded" then
    return "第 " .. b.round .. " 回合的包炸了"
  elseif b.state == "over" then
    return "第 " .. b.round .. " 回合下了包，回合已经结束"
  end
  local seconds = math.max(0, math.floor(((b.explodesAtMs - b.plantedAtMs) - now()) / 1000 + 0.5))
  return "第 " .. b.round .. " 回合下了包，约 " .. seconds .. " 秒后爆炸"
end
local function post(b)
  card{ summary = summary(b), key = card_key, ui = { uri = "ui://cs2/cards/bomb", data = b } }
end
-- 几秒的中文说法（十、十五、二十、三十九……），她念的那句用
local DIGITS = { "一", "二", "三", "四", "五", "六", "七", "八", "九" }
local function chinese(n)
  if n < 10 then
    return DIGITS[n]
  end
  local tens = math.floor(n / 10)
  local ones = n % 10
  local text = (tens == 1 and "" or DIGITS[tens]) .. "十"
  if ones > 0 then
    text = text .. DIGITS[ones]
  end
  return text
end

post(bomb)
local remind = math.floor(args.remind_seconds or 10)
local said = remind <= 0
local shown = bomb
-- 从下包那一刻到现在：这段程序是收到“下了”就跑的，now() 从这里算起
local total = bomb.explodesAtMs - bomb.plantedAtMs
while true do
  wait(250)
  local b = state("cs2.bomb")
  if b == nil or b.matchId ~= bomb.matchId or b.round ~= bomb.round then
    return
  end
  if b.state ~= "planted" then
    post(b)
    return
  end
  if b.explodesAtMs ~= shown.explodesAtMs then
    -- 观战时照游戏的倒数改了爆炸时间：卡片跟着改
    post(b)
    shown = b
  end
  local left = (b.explodesAtMs - b.plantedAtMs) - now()
  if not said and left <= remind * 1000 then
    said = true
    -- 说实际还剩的：平常是刚到提醒的秒数；观战时游戏给的倒数比提醒的秒数还少（刚看到就只剩几秒）时说剩下的，不到 1 秒不说
    local seconds = remind
    if left <= (remind - 1) * 1000 then
      seconds = math.floor(left / 1000)
    end
    if left > 0 and seconds >= 1 then
      -- 先说（几种说法轮着用：照回合挑，下一颗包换一种），再显示一行：卡片之间至少隔 1 秒，刚更新过卡片时那一行要等一会儿，
      -- 话不跟着晚
      local n = chinese(seconds)
      local ways = { "包还有" .. n .. "秒", "还剩" .. n .. "秒", n .. "秒后爆炸" }
      say(ways[(bomb.round % #ways) + 1], { urgency = 2, expires = 5, fallback = false })
      line("炸弹还剩 " .. seconds .. " 秒")
    end
  end
  -- 早就该炸了还没消息（收不到数据又没断）：不等了
  if now() > total + 60000 then
    return
  end
end
