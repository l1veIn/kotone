--[[kotone
id = "key-sequence"
name = "按一串键（连招）"
description = "按顺序按一串键，键之间等一会儿，可以重复几遍（例如 Q W E R 连招）。"

[[params]]
name = "keys"
label = "按哪些键"
description = "用空格隔开，例如 Q W E R"
type = "text"
maxLength = 100
default = "Q W E R"

[[params]]
name = "interval_ms"
label = "每个键之间等几毫秒"
description = ""
type = "number"
min = 50
max = 10000
integer = true
default = 150

[[params]]
name = "times"
label = "重复几遍"
description = ""
type = "number"
min = 1
max = 100
integer = true
default = 1
]]
for round = 1, args.times do
  for k in string.gmatch(args.keys, "%S+") do
    key(k)
    wait(args.interval_ms)
  end
end
