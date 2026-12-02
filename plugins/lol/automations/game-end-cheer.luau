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
ask("这局刚结束，这局总结的卡片上已经有一句预置的话了（给你的说明里写着）。这局的结果看附上的游戏事件。用你的口气说一两句给玩家情绪价值的话，可以接着卡片上那句说，别重复它。没什么特别想说的就不说：不调用 say、也不写字，直接结束。")
