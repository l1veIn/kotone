--[[kotone
id = "auto-click"
name = "连点鼠标"
description = "连点器：每隔一段时间在指定位置点一下鼠标（位置取区域的中心），点到时间为止。"

[[params]]
name = "area"
label = "点哪里"
description = "在游戏窗口里框一块，点它的中心"
type = "region"
default = { x = 0.45, y = 0.45, w = 0.1, h = 0.1 }

[[params]]
name = "button"
label = "哪个键"
description = ""
type = "choice"
options = ["左键", "右键"]
default = "左键"

[[params]]
name = "interval_ms"
label = "每隔几毫秒"
description = "最快 50 毫秒"
type = "number"
min = 50
max = 60000
integer = true
default = 200

[[params]]
name = "seconds"
label = "一共点多少秒"
description = "最长 30 分钟"
type = "number"
min = 1
max = 1800
integer = true
default = 10
]]
local x = args.area.x + args.area.w / 2
local y = args.area.y + args.area.h / 2
local button = "left"
if args.button == "右键" then button = "right" end
every(args.interval_ms, function()
  click(x, y, { button = button })
end, { for_ms = args.seconds * 1000 })
