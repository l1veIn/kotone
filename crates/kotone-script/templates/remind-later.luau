--[[kotone
id = "remind-later"
name = "X 秒之后提醒我"
description = "过一会儿用语音和弹幕提醒你一句话，例如 300 秒后提醒“打小龙”。"

[[params]]
name = "delay_seconds"
label = "几秒之后"
description = "最多一天（86400 秒）"
type = "number"
min = 1
max = 86400
integer = true
default = 60

[[params]]
name = "text"
label = "提醒什么"
description = ""
type = "text"
maxLength = 100
default = "打小龙"
]]
say(args.text, { danmaku = true })
