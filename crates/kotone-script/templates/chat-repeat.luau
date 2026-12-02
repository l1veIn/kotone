--[[kotone
id = "chat-repeat"
name = "每隔几秒在聊天里发一句"
description = "定时喊话：往游戏聊天里发一句（聊天键和频道用游戏配置里的），隔一会儿再发，发够次数为止。别刷屏。"

[[params]]
name = "text"
label = "发什么"
description = ""
type = "text"
maxLength = 100
default = "组队来人"

[[params]]
name = "interval_seconds"
label = "每隔几秒"
description = ""
type = "number"
min = 5
max = 1800
integer = true
default = 60

[[params]]
name = "times"
label = "发几次"
description = ""
type = "number"
min = 1
max = 20
integer = true
default = 3
]]
for i = 1, args.times do
  chat(args.text)
  if i < args.times then
    wait(args.interval_seconds * 1000)
  end
end
