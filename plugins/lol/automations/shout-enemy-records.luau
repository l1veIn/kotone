--[[kotone
id = "shout-enemy-records"
name = "喊对面战绩"
description = "按一下绑的键：把对面每个人的段位、近 20 局胜负、KDA、连胜连败发到队伍聊天（一人一行）。只写英雄（还没选英雄的写分路、几楼），不写玩家名；没东西可喊、没发出去时说一句为什么。在「设置 → 热键」里“加一个热键 → 运行一条自动化”给它绑键。"
hotkey = { press = "tap" }
default_enabled = true
requires = ["voice-input"]
]]
-- 规则（可以改）：英雄联盟插件照这局已有的数据现生成几行（lol.shout_text，只看不发），再用 chat() 发到队伍聊天
-- （对局里按聊天键发）。发出去了弹幕一行“发了：……”，没发出去说一句原因。
local NAME = "「喊对面战绩」"
-- 弹幕那一行最多 60 个字：多出来的换成“…”
local function clip(text)
  local s = string.gsub(tostring(text or ""), "[\r\n]+", " ")
  local len = utf8.len(s)
  if len ~= nil and len > 60 then
    s = string.sub(s, 1, utf8.offset(s, 61) - 1) .. "…"
  end
  return s
end
local r, why = tool("lol.shout_text", { what = "records", side = "enemy" })
if r == nil or r.lines == nil or #r.lines == 0 then
  say(NAME .. "没成：" .. tostring(why or "这次没有能喊的"))
  return
end
local sent = chat(table.concat(r.lines, "\n"), { channel = "team", raise = false })
if sent.ok then
  danmaku(NAME .. "：" .. clip("发了：" .. table.concat(r.lines, " / ")))
else
  say(NAME .. "没成：" .. tostring(sent.reason or "没发出去"))
end
