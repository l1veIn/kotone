--[[kotone
id = "listen"
name = "开始听队友"
description = "同传首页上点“开始”就跑这一条（算你自己点的）：叫她在后台听你选的程序里队友说的话，一句一句翻成你的语言显示出来。每次叫她花一次 AI 调用，之后她每翻一句也用她的模型（会花钱，记在「用量」的“同传”名下）。不想让首页能开同传就关掉。"
default_enabled = true
]]
-- 规则（可以改）：照同传首页上设的（译成什么、怎么显示）叫她跑同传。听哪个程序不写进这句话：她照 interpreter.status 的 prefs.app
-- 去听（那是设置里的数据，不是玩家说的话）
local status = tool("interpreter.status")
local prefs = (status and status.prefs) or {}
local target = prefs.target or "中文"
local how = "气泡"
if prefs.display == "danmaku" then
  how = "弹幕"
end
local sent, why = ask("帮我跑同传：听队友说的话（听哪个程序照同传设置），每句外语翻成" .. target .. "，用" .. how .. "显示。")
if not sent and why ~= nil then
  error("没叫上她：" .. tostring(why))
end
