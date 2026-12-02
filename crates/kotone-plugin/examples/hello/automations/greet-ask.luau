--[[kotone
id = "greet-ask"
name = "打完招呼叫她说一句"
description = "演示第二档“叫她”：hello 每打一次招呼，叫她看着说一句（会花钱，每天有上限）。第三方插件默认关，要你单独打开"
on = { event = ["hello.greeted"] }
default_enabled = false
]]
ask("hello 刚打了个招呼，你看着说一句")
