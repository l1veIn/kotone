--[[kotone
id = "hold-key"
name = "按住一个键几秒"
description = "按住不放（例如自动往前跑、蓄力），到时间松开；中途停止也会松开。"

[[params]]
name = "key"
label = "按哪个键"
description = "例如 Q、F、Space、Ctrl+1"
type = "key"
default = "W"

[[params]]
name = "seconds"
label = "按住几秒"
description = "最长 30 分钟"
type = "number"
min = 1
max = 1800
integer = true
default = 10
]]
key_down(args.key)
wait(args.seconds * 1000)
key_up(args.key)
