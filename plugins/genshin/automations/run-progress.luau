--[[kotone
id = "run-progress"
name = "BetterGI 任务进度"
description = "BetterGI 跑一条龙、配置组或计划时（Kotone 启动的，或者你在 BetterGI 里自己点的），聊天里留一张卡片：跑的是什么、现在怎样；开始跑、跑到哪、跑完、出错都在同一张上原地更新，跑完或出错时告诉她一句。跑完要 BetterGI 的通知 Webhook 指向 Kotone（原神插件页可以一键填好）。不想要就关掉。"
on = { event = ["genshin.run_started", "genshin.run_updated", "genshin.run_finished", "genshin.run_failed"] }
default_enabled = true

[[params]]
id = "tell_her"
type = "boolean"
label = "跑完告诉她"
description = "跑完、出错（或者等太久不知道结果）时，卡片上那一句也给她（不叫 AI，她之后在对话里看得到，你问起时她知道）。关掉只留卡片。"
default = true
tags = ["卡片", "她"]

[[params]]
id = "show_steps"
type = "boolean"
label = "跑的中间也更新卡片"
description = "开着：开始跑、跑到下一个配置组、中途报错时卡片原地更新。关掉：卡片只在启动和结束时更新。"
default = true
tags = ["卡片", "进度"]

[[params]]
id = "player_runs"
type = "boolean"
label = "我在 BetterGI 里自己点的也留卡片"
description = "开着：你在 BetterGI 里自己点开始的一条龙、配置组也留一张卡片。关掉：只给 Kotone 启动的留。"
default = true
tags = ["卡片"]
]]
-- 规则（可以改）：args.run 是这次运行的全部数据（原神插件报的事实：是什么、现在怎样、BetterGI 的原话），卡片的 key 用 run.key：
-- 同一次运行只有一张，同一个 key 的卡片原地更新。卡片的一行字（跑完、出错、不知道结果时也是告诉她的那一句）在下面照这些事实拼，
-- 想换说法就改这里。
local run = args.run
if run == nil or run.key == nil then
  return
end
if args.player_runs == false and run.byKotone ~= true then
  return
end
-- 另起的（genshin.run_started，只有它带 byKotone）总放；结束了的（跑完、部分没成、取消、出错、不知道结果）总更新；中间的
-- （run_updated 里还在跑的）照 show_steps
local ENDED = { succeeded = true, partial = true, cancelled = true, failed = true, unknown = true }
local started = args.by_kotone ~= nil
local ended = ENDED[run.status] == true
if not started and not ended and args.show_steps == false then
  return
end
local LABELS = { dragon = "一条龙", group = "配置组", plan = "计划", task = "任务" }
local what = "BetterGI 的" .. (LABELS[run.kind] or "任务")
if run.name ~= nil and run.name ~= "" then
  what = what .. "「" .. run.name .. "」"
end
-- BetterGI 说的话接在后面（没说就不接）
local function said(text)
  if text ~= nil and text ~= "" then
    return "：" .. text
  end
  return ""
end
local summary
if run.status == "succeeded" then
  summary = what .. "跑完了" .. said(run.message)
elseif run.status == "partial" then
  summary = what .. "跑完了，有一部分没成" .. said(run.message)
elseif run.status == "cancelled" then
  summary = what .. "取消了"
elseif run.status == "failed" then
  local reason = run.message
  if reason == nil or reason == "" then
    reason = run.error
  end
  summary = what .. "出错了" .. said(reason)
elseif run.status == "unknown" then
  -- 等太久收起的（run.timeout）：start = 一直没开始，finish = 跑了 12 小时还没结束
  if run.timeout == "start" and run.kind == "plan" then
    summary = what .. "不知道结果：15 分钟没看到这个计划开始"
  elseif run.timeout == "start" then
    summary = what .. "不知道结果：15 分钟没收到 BetterGI 的通知：看看它的通知 Webhook 有没有指向 Kotone"
  elseif run.timeout == "finish" then
    summary = what .. "不知道结果：12 小时还没结束，不再等了"
  else
    summary = what .. "不知道结果" .. said(run.message)
  end
elseif run.status == "starting" then
  summary = what .. "正在启动"
else
  summary = what .. "正在跑"
  if run.step ~= nil and run.step ~= "" then
    summary = summary .. "：" .. run.step
  end
end
-- 卡片的一行字最多 40 个字（悬浮窗、游戏里看到的就是它）：多出来的换成“…”。完整的原因在卡片里（run.message、run.error），
-- 她要原因调 genshin.status
local function clip(text)
  local s = string.gsub(tostring(text or ""), "%s+", " ")
  local len = utf8.len(s)
  if len ~= nil and len > 40 then
    s = string.sub(s, 1, utf8.offset(s, 40) - 1) .. "…"
  end
  return s
end
card{
  summary = clip(summary),
  key = run.key,
  tell_her = ended and args.tell_her ~= false,
  ui = { uri = "ui://genshin/cards/run", data = run },
}
