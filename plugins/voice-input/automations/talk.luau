--[[kotone
id = "talk"
name = "语音输入"
description = "按住语音输入键说一句，处理一下（屏蔽词、润色、翻译照「文字处理」页），发到游戏聊天。没有 Key 也能用：只做屏蔽词。"
hotkey = { press = "hold", default_key = "CapsLock" }
default_enabled = true

[[params]]
id = "mode"
type = "enum"
label = "方式"
description = "按住说话：按住键说，松开就发。自动：点一下 = 说一句就走，按住超过一会儿 = 按住说话。说一句就走：说完自动发。录音笔：再按一下结束，先给你看要发的话，点“发”才发。一直听：说一句发一句，再按一下键停。"
options = ["按住说话", "自动", "说一句就走", "录音笔", "一直听"]
default = "按住说话"
tags = ["按住说话", "录音笔", "一直听", "方式"]

[[params]]
id = "channel"
type = "enum"
label = "发到哪个频道"
description = "照选的频道：“切换频道”切到的那个，没切过是游戏的默认频道（多半是队伍）。队伍、所有人：固定发到这个频道（游戏没有“所有人”频道时不发）。"
options = ["照选的频道", "队伍", "所有人"]
default = "照选的频道"
tags = ["频道", "队伍", "所有人"]

[[params]]
id = "process"
type = "boolean"
label = "文字处理"
description = "开着：发之前照下面选的处理一下（屏蔽词、润色、翻译），并记一条识别记录。关了：说的原话直接发，不记识别记录。“开关文字处理”那条自动化切的就是它。"
default = true
tags = ["文字处理", "屏蔽词", "润色", "翻译"]

[[params]]
id = "steps"
type = "enum"
label = "怎么处理"
description = "照设置：「文字处理」页里开着的几步。别的几种只做写着的几步（润色、翻译要 Key，没有 Key 时跳过）。“换一种处理”那条自动化按这个顺序换。"
options = ["照设置", "只屏蔽词", "屏蔽词 + 润色", "屏蔽词 + 翻译", "屏蔽词 + 润色 + 翻译"]
default = "照设置"
show_if = { field = "process", equals = true }
tags = ["文字处理", "润色", "翻译"]

[[params]]
id = "card"
type = "boolean"
label = "在聊天里留一张卡片"
description = "开着：发出去了、没发出去都在 Kotone 的聊天里留一张卡片，没发出去的卡片上能点“重发”。关了：只在悬浮窗上显示。"
default = true
tags = ["卡片"]

[[params]]
id = "tell_her"
type = "boolean"
label = "让{名字}知道我发了什么"
description = "开着：卡片上那一句也告诉{名字}（她下一轮看得到你发了什么）。关着（默认）：你自己说的话不告诉她。要先开着“在聊天里留一张卡片”。"
default = false
show_if = { field = "card", equals = true }
tags = ["卡片", "告诉她"]
]]
-- 规则（可以改）：听一句 → 文字处理 → （录音笔先问你发不发）→ 发到游戏聊天 → 记下发没发出去 → 卡片。
-- 悬浮窗上的“语音输入 · 在听 / 润色中 / 发送中 / 发出去了”是地基画的，不用写。

-- 方式 → listen 怎么结束（release 松开、auto 自动、silence 说完自动停、again 再按一下）
local untils = { ["按住说话"] = "release", ["自动"] = "auto", ["说一句就走"] = "silence", ["录音笔"] = "again", ["一直听"] = "silence" }
-- 发到哪个频道 → 显式指定的频道 id（“照选的频道”先调 voice-input.channel.current 取当前频道 id）
local channels = { ["队伍"] = "team", ["所有人"] = "all" }
local steps_of = {
  ["只屏蔽词"] = { "filter" },
  ["屏蔽词 + 润色"] = { "filter", "polish" },
  ["屏蔽词 + 翻译"] = { "filter", "translate" },
  ["屏蔽词 + 润色 + 翻译"] = { "filter", "polish", "translate" },
}

-- 一行、最多 n 个字（多出来的换成“…”）
local function clip(text, n)
  local s = string.gsub(tostring(text or ""), "[\r\n]+", " ")
  local len = utf8.len(s)
  if len ~= nil and len > n then
    s = string.sub(s, 1, utf8.offset(s, n) - 1) .. "…"
  end
  return s
end

-- 卡片：说一句发一句（不原地覆盖）；“让她知道”开着才带 tell_her；没发出去、有识别记录的带“重发”按钮的那一页
-- floating = false 时只记进主窗口聊天，不往右下角悬浮窗弹气泡（成功发出去不需要多余的右下角弹窗）
local function post(summary, failed, floating)
  if not args.card then
    return
  end
  local c = { summary = clip(summary, 40) }
  if floating == false then
    c.floating = false
  end
  if args.tell_her then
    c.tell_her = true
  end
  if failed ~= nil then
    c.ui = { uri = "ui://voice-input/cards/failed", data = failed }
  end
  card(c)
end

-- 说一句就走、一直听：照 0.1，一直不开口不自己收起（等到你开口，或者再按一下键；最多 10 分钟）
local keeps_waiting = { ["说一句就走"] = true, ["一直听"] = true }

-- 听一句、发一句。没听到（取消了、没说话）返回 false。
local function once()
  local opts = { eval = true }
  if keeps_waiting[args.mode] then
    opts.keep_waiting = true
    opts.timeout = 600
  end
  local heard = listen(untils[args.mode] or "release", opts)
  if heard.cancelled or heard.text == "" then
    return false
  end
  local text, record = heard.text, nil
  if args.process then
    local r, why = tool("voice-input.process", { text = heard.text, steps = steps_of[args.steps] })
    if r == nil then
      -- 要求成功的那一步没成（例如屏蔽词表读不了）：不发
      post("没发出去：" .. tostring(why or "文字处理没成"), nil)
      return true
    end
    text, record = r.text, r.record
  end
  if args.mode == "录音笔" then
    local shown = text
    if text ~= heard.text then
      shown = heard.text .. " → " .. text
    end
    if ask_player(clip(shown, 120), { choices = { "发", "不发" } }) ~= "发" then
      return true
    end
  end
  local opts = { raise = false }
  if args.channel == "照选的频道" then
    local cur = tool("voice-input.channel.current")
    if cur ~= nil and (cur.channel == "team" or cur.channel == "all") then
      opts.channel = cur.channel
    end
  else
    opts.channel = channels[args.channel]
  end
  local sent = chat(text, opts)
  if record ~= nil then
    tool("voice-input.mark", { record = record, result = sent.ok and "sent" or "failed", receipt = sent })
  end
  if sent.ok then
    -- 发送成功只记进主窗口聊天，不往右下角悬浮窗弹气泡
    post("发出去了：" .. text, nil, false)
  else
    local failed = nil
    if record ~= nil then
      failed = { record = record, text = text, reason = sent.reason }
    end
    post("没发出去：" .. tostring(sent.reason or ""), failed, true)
  end
  return true
end

if args.mode == "一直听" then
  -- 一直听：一句一句地发，再按一下键（pressed()）就停
  repeat
    local went = once()
  until not went or pressed()
else
  once()
end
