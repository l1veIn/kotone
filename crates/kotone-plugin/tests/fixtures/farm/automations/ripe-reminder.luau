--[[kotone
id = "ripe-reminder"
name = "地熟了提醒"
description = "有地可以收了，说一句。"
on = { event = ["farm.ripe"] }
default_enabled = true

[[params]]
id = "how"
type = "enum"
label = "怎么提醒"
description = "说出来，还是只弹一行字"
options = ["say", "line"]
default = "say"
]]
if args.how == "say" then
  say{ text = "地熟了，可以收了", urgency = 1, expires = 30 }
else
  line{ text = "地熟了" }
end
