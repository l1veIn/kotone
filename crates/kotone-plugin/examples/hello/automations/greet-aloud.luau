--[[kotone
id = "greet-aloud"
name = "打完招呼告诉你一声"
description = "hello 每打一次招呼，就照你选的方式告诉你一声（演示插件自带的自动化：能开关、能调参数）"
on = { event = ["hello.greeted"] }
default_enabled = true

[[params]]
id = "how"
type = "enum"
label = "怎么告诉你"
description = "say：说出来；line：只在聊天里记一行、悬浮窗显示一行，不出声"
options = ["say", "line"]
default = "say"
]]
if args.how == "line" then
  line("hello 打了个招呼")
else
  say("hello 打了个招呼")
end
