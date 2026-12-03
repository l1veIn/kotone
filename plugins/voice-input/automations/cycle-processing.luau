--[[kotone
id = "cycle-processing"
name = "换一种处理"
description = "把“语音输入”的“怎么处理”换成下一种（照设置 → 只屏蔽词 → 屏蔽词 + 润色 → 屏蔽词 + 翻译 → 屏蔽词 + 润色 + 翻译 → 照设置……），文字处理关着时顺便打开。聊天里的回执能撤销。"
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
-- 规则（可以改）：读“语音输入”现在的参数（config.search），换成下一种写回去（config.set：记进变更历史，聊天里出一张能撤销的回执）。
local order = { "照设置", "只屏蔽词", "屏蔽词 + 润色", "屏蔽词 + 翻译", "屏蔽词 + 润色 + 翻译" }
local prefix = "automation.voice-input.talk."
local found = tool("config.search", { scope = prefix })
local now, on = "照设置", true
if found ~= nil then
  for _, f in ipairs(found.fields or {}) do
    if f.key == prefix .. "steps" and f.value ~= nil then
      now = f.value
    elseif f.key == prefix .. "process" and f.value ~= nil then
      on = f.value
    end
  end
end
local next = order[1]
for i, name in ipairs(order) do
  if name == now then
    next = order[i % #order + 1]
  end
end
local changes = { { key = prefix .. "steps", value = next } }
if not on then
  table.insert(changes, { key = prefix .. "process", value = true })
end
local r, why = tool("config.set", { changes = changes, reason = "按了“换一种处理”" })
if r == nil then
  card{ summary = clip("没换成：" .. tostring(why or "")), key = "voice-input.processing" }
end
