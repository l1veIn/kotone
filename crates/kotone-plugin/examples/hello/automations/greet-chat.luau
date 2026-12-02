--[[kotone
id = "greet-chat"
name = "打完招呼在游戏聊天里说一声"
description = "演示第二档“发到游戏聊天”：hello 每打一次招呼，往游戏聊天里发一句。第三方插件默认关，要你在插件页或「设置 → 权限」里打开"
on = { event = ["hello.greeted"] }
default_enabled = false
]]
chat("hello 打了个招呼")
