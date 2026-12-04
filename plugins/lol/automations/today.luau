--[[kotone
id = "today"
name = "今日胜负"
description = "进房间或排队时（今天打过才有），聊天里放一张今天的状态的卡片：今天几胜几负、现在几连胜 / 连败、今天输了 2 局以上的英雄；三连胜 / 三连败以上、或打了 3 局以上胜多负少 / 负多胜少时，卡片上带一句预置的话。一天一张，打完一局回到房间时原地更新；不给她（一天里一直在变）。不想要就关掉。"
on = { event = ["lol.lobby"], game = "lol" }
default_enabled = true

[[params]]
id = "min_games"
type = "number"
label = "今天打了几局以上才放"
description = "今天打了这么多局以上才放卡片。以前是 1（今天打过就放）。"
default = 1
min = 1
max = 20
tags = ["卡片"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“进房间了”：今天的日期（date）、今天几局（games）、赢几局（wins）、输几局（losses）、
-- 现在几连胜（streak 正数）/ 几连败（负数）、客户端给的最近几局全是今天的（capped：今天可能还有更早的，games 是少算的）。
-- 卡片只带 {kind, key}（和这一行字：页面取不到时显示它；rev 是今天几局：又打了一局时卡片数据变了，页面才重取），卡片的页面自己
-- 取今天的战绩；卡片的 key 用日期：一天一张，原地更新。卡片的一行字在下面照这些拼。
local games = args.games or 0
if games < math.max(args.min_games or 1, 1) then
  return
end
local text = "今天 " .. (args.wins or 0) .. " 胜 " .. (args.losses or 0) .. " 负"
if args.capped then
  text = "今天至少 " .. games .. " 局，" .. (args.wins or 0) .. " 胜 " .. (args.losses or 0) .. " 负"
end
local streak = args.streak or 0
if streak >= 2 then
  text = text .. "，现在 " .. streak .. " 连胜"
elseif streak <= -2 then
  text = text .. "，现在 " .. (-streak) .. " 连败"
end
card{
  summary = text,
  key = "today:" .. (args.date or ""),
  ui = { uri = "ui://lol/cards/today", data = { kind = "today", key = args.date, summary = text, rev = games } },
}
