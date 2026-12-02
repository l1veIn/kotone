--[[kotone
id = "greet-card"
name = "打完招呼放一张卡片"
description = "hello 每打一次招呼，在聊天里放一张招呼卡片（插件自己的页面，聊天里能看到全貌；悬浮窗里只显示一句话）"
on = { event = ["hello.greeted"] }
default_enabled = true
]]
card{
  summary = "hello 打了个招呼",
  ui = {
    uri = "ui://hello/cards/greeting",
    data = { name = args.name, count = args.count, text = "跟 " .. args.name .. " 打了个招呼" },
  },
}
