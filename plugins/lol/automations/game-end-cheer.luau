--[[kotone
id = "game-end-cheer"
name = "英雄联盟这局打得特别好或特别差时她说几句"
description = "一局结束时，赢了而且伤害全队第一、拿了五杀，或者今天已经三连败，她接着这局总结卡片上那句再说一两句。只在这样的局才叫她，每次花一次 AI 调用；不想要就关掉。"
on = { event = ["lol.game_end"], game = "lol" }
default_enabled = true
]]
-- 这局打得特别好或特别差才叫她（args.* 由“这局结算了”自动填上）。下面的数字可以改
local LOSS_STREAK = 3 -- 今天连败到几局算“特别差”
local great = (args.win and args.damage_rank == 1) or args.penta_kill
local rough = (args.today_loss_streak or 0) >= LOSS_STREAK -- 读不到今天的战绩时没有这一项，当 0
if not (great or rough) then
  return
end
-- 这局总结的卡片上那句预置的话：和自带的“这局总结”（summary.luau）同一张表、同一条规矩自己挑一遍（两条自动化同一件事触发，
-- 谁先跑不一定：不靠卡片先放出来，第 4 步 8b-2 审查后）。表要和 summary.luau 的一样（插件的测试逐档对照 messages）。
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
local index = math.fmod(args.game_id or 0, #lines)
local last = args.last_cheer
if last ~= nil and last.tier == tier and last.index == index then
  index = math.fmod(index + 1, #lines)
end
local cheer = lines[index + 1]
ask("这局刚结束，这局总结的卡片上那句预置的话是“" .. cheer .. "”（玩家关了“这局总结”时没有这张卡片）。这局的结果看附上的游戏事件。用你的口气说一两句给玩家情绪价值的话，可以接着那句说，别重复它。没什么特别想说的就不说：不调用 say、也不写字，直接结束。")
