--[[kotone
id = "channel-next"
name = "切换频道"
description = "把“语音输入”发到的频道切到下一个（队伍 → 所有人 → 队伍……），照现在前台匹配的游戏方案。只有一个频道的游戏不切。"
hotkey = { press = "tap" }
default_enabled = true
]]
-- 卡片的一行字最多 40 个字：多出来的换成“…”
local function clip(text)
  local s = string.gsub(tostring(text or ""), "[\r\n]+", " ")
  local len = utf8.len(s)
  if len ~= nil and len > 40 then
    s = string.sub(s, 1, utf8.offset(s, 40) - 1) .. "…"
  end
  return s
end
-- 规则（可以改）：调用语音输入插件的 voice-input.channel.next 切到下一个频道；切到哪个写在卡片上。
local r, why = tool("voice-input.channel.next")
if r == nil then
  card{ summary = clip("没切成：" .. tostring(why or "")), key = "voice-input.channel" }
elseif r.switched then
  card{ summary = clip("语音输入发到：" .. tostring(r.label or r.channel)), key = "voice-input.channel" }
else
  card{ summary = clip(tostring(r.reason or "这个游戏只有一个频道")), key = "voice-input.channel" }
end
