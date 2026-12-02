--[[kotone
id = "key-repeat"
name = "每隔几毫秒按一个键"
description = "连发：每隔一段时间按一次同一个键，按到时间为止（例如每 500 毫秒按一次 F 拾取）。"

[[params]]
name = "key"
label = "按哪个键"
description = "例如 Q、F、Space、Ctrl+1"
type = "key"
default = "F"

[[params]]
name = "interval_ms"
label = "每隔几毫秒"
description = "最快 50 毫秒"
type = "number"
min = 50
max = 60000
integer = true
default = 500

[[params]]
name = "seconds"
label = "一共按多少秒"
description = "最长 30 分钟"
type = "number"
min = 1
max = 1800
integer = true
default = 60
]]
every(args.interval_ms, function()
  key(args.key)
end, { for_ms = args.seconds * 1000 })
