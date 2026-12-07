--[[kotone
id = "resend-last"
name = "重发最近一条"
description = "把语音输入法最近一条有字的识别记录再发一次到现在的游戏聊天（照它原来的频道）。"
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
-- 规则（可以改）：程序里不能直接调替玩家打字的工具（voice-input.resend 是给卡片上的“重发”按钮和她用的），所以这里读最近一条
-- 识别记录、用 chat() 发、再记下发没发出去。
local list = tool("voice-input.records", { limit = 20 })
local last = nil
if list ~= nil then
  for _, r in ipairs(list.records or {}) do
    if (r.finalText or "") ~= "" then
      last = r
      break
    end
  end
end
if last == nil then
  card{ summary = clip("还没有能重发的识别记录"), key = "voice-input.last" }
  return
end
local opts = { raise = false }
-- 上次发去的频道（chat 只认队伍、所有人；别的照默认频道）
if last.channel ~= nil and (last.channel.id == "team" or last.channel.id == "all") then
  opts.channel = last.channel.id
end
local sent = chat(last.finalText, opts)
tool("voice-input.mark", { record = last.sessionId, result = sent.ok and "sent" or "failed", receipt = sent })
if sent.ok then
  card{ summary = clip("重发了：" .. last.finalText), key = "voice-input.last" }
else
  card{ summary = clip("没重发出去：" .. tostring(sent.reason or "")), key = "voice-input.last" }
end
