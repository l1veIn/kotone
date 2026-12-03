--[[kotone
id = "channel-next"
name = "切换频道"
description = "把“语音输入”发到的频道切到下一个（队伍 → 所有人 → 队伍……），照现在在玩的游戏：游戏有自己的插件就由它切，没有的由游戏库切。只有一个频道的游戏不切。"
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
-- 规则（可以改）：地基照现在的游戏找到发聊天的那个插件，让它切频道（game_chat.channel_next）；切到哪个写在卡片上。
local r, why = tool("game_chat.channel_next")
if r == nil then
  card{ summary = clip("没切成：" .. tostring(why or "")), key = "voice-input.channel" }
elseif r.switched then
  card{ summary = clip("语音输入发到：" .. tostring(r.label or r.channel)), key = "voice-input.channel" }
else
  card{ summary = clip(tostring(r.reason or "这个游戏只有一个频道")), key = "voice-input.channel" }
end
