--[[kotone
id = "text-then-key"
name = "看到某段文字就点它或按键"
description = "盯着画面上的一块区域，认出这段文字就点它（或按一个键），例如“接受”出现就点接受。每隔一会儿识别一次文字；用在线文字识别会按次计费。"

[[params]]
name = "text"
label = "等哪段文字"
description = ""
type = "text"
maxLength = 40
default = "接受"

[[params]]
name = "area"
label = "在哪里找"
description = "框小一点识别更快"
type = "region"
default = { x = 0.0, y = 0.0, w = 1.0, h = 1.0 }

[[params]]
name = "click_it"
label = "看到后点它"
description = "关掉就按下面的键"
type = "boolean"
default = true

[[params]]
name = "key"
label = "按哪个键"
description = "例如 Q、F、Space、Ctrl+1"
type = "key"
default = "Enter"

[[params]]
name = "check_ms"
label = "每隔几毫秒看一次"
description = ""
type = "number"
min = 500
max = 60000
integer = true
default = 1500

[[params]]
name = "minutes"
label = "最多等几分钟"
description = ""
type = "number"
min = 1
max = 30
integer = true
default = 10
]]
local done = false
every(args.check_ms, function()
  local x, y = find_text(args.area, args.text)
  if x then
    if args.click_it then
      click(x, y)
    else
      key(args.key)
    end
    done = true
    return false
  end
end, { for_ms = args.minutes * 60000 })
if not done then
  danmaku("没等到：" .. args.text)
end
