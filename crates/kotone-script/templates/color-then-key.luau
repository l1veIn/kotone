--[[kotone
id = "color-then-key"
name = "看到某个颜色就按键"
description = "盯着一块区域的颜色（例如血条），这个颜色出现（或消失）时按一个键（例如喝药），按完歇一会儿再看。"

[[params]]
name = "area"
label = "看哪里"
description = "框住血条之类的一小块"
type = "region"
default = { x = 0.05, y = 0.9, w = 0.2, h = 0.04 }

[[params]]
name = "color"
label = "什么颜色"
description = ""
type = "color"
default = { r = 200, g = 30, b = 30 }

[[params]]
name = "when"
label = "什么时候按"
description = ""
type = "choice"
options = ["颜色消失时", "颜色出现时"]
default = "颜色消失时"

[[params]]
name = "key"
label = "按哪个键"
description = "例如 Q、F、Space、Ctrl+1"
type = "key"
default = "1"

[[params]]
name = "variation"
label = "颜色容差"
description = "0 = 完全一样，越大越宽松"
type = "number"
min = 0
max = 255
integer = true
default = 30

[[params]]
name = "check_ms"
label = "每隔几毫秒看一次"
description = ""
type = "number"
min = 100
max = 10000
integer = true
default = 500

[[params]]
name = "cooldown_ms"
label = "按完歇几毫秒"
description = ""
type = "number"
min = 0
max = 60000
integer = true
default = 3000

[[params]]
name = "minutes"
label = "一共盯几分钟"
description = "最长 30 分钟"
type = "number"
min = 1
max = 30
integer = true
default = 30
]]
local want_present = args.when == "颜色出现时"
every(args.check_ms, function()
  local x = find_color(args.area, args.color, { variation = args.variation })
  local present = x ~= nil
  if present == want_present then
    key(args.key)
    if args.cooldown_ms > 0 then
      wait(args.cooldown_ms)
    end
  end
end, { for_ms = args.minutes * 60000 })
