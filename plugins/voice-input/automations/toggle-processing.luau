--[[kotone
id = "toggle-processing"
name = "开关文字处理"
description = "打开或关掉“语音输入”的文字处理（关了说的原话直接发）。改的是“语音输入”那条自动化的“文字处理”参数，聊天里的回执能撤销。"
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
-- 规则（可以改）：读“语音输入”现在的参数（config.search），反过来写回去（config.set：记进变更历史，聊天里出一张能撤销的回执）。
-- 变量别叫 key：程序里单写一个 key 会被当成按键函数（要绑游戏窗口）
local param_key = "automation.voice-input.talk.process"
local found = tool("config.search", { scope = param_key })
local now = true
if found ~= nil and found.fields ~= nil and found.fields[1] ~= nil and found.fields[1].value ~= nil then
  now = found.fields[1].value
end
local r, why = tool("config.set", {
  changes = { { key = param_key, value = not now } },
  reason = "按了“开关文字处理”",
})
if r == nil then
  card{ summary = clip("文字处理没切成：" .. tostring(why or "")), key = "voice-input.processing" }
end
