--[[kotone
id = "said"
name = "替你说了一句以后留一张卡片"
description = "她（或外部 Agent）用游戏语音替你对队友说了一句，聊天里留一张卡片“她对队友说了”，一句一行：凡是以你的名义对队友说的话都留一条。上一句说完不久接着说的并进同一张。不想要就关掉。"
on = { event = ["game-voice.said"] }
default_enabled = true

[[params]]
id = "merge_seconds"
type = "number"
label = "隔多久以内并进同一张（秒）"
description = "和上一句隔不到这么多秒的，并进上一句那张卡片（同一张原地多一行）；隔得更久另起一张。0 = 每句一张。"
default = 120
min = 0
max = 300
tags = ["卡片", "合并"]

[[params]]
id = "max_lines"
type = "number"
label = "一张最多几句"
description = "一张卡片并满这么多句就另起一张。"
default = 20
min = 1
max = 20
tags = ["卡片"]
]]
-- 规则（可以改）：args.recent 是这一串连着的话（和上一句隔不到 5 分钟），总是从这一串的第一句起到这一句（最多 40 句，满了
-- 另起一串），所以从头分组每次分得一样。从头往后分组：和上一句隔了超过 merge_seconds 秒、或者这一组已经满了 max_lines 句，
-- 就另起一组；这一句所在的那组就是这张卡片。同一组用同一个 key（第一句的时间），同一个 key 的卡片原地更新，不另发一张。
local merge_ms = (args.merge_seconds or 120) * 1000
local max_lines = args.max_lines or 20
local group = {}
local last = nil
for _, line in ipairs(args.recent or {}) do
  if last == nil or line.atMs - last > merge_ms or #group >= max_lines then
    group = {}
  end
  table.insert(group, { text = line.text, atMs = line.atMs })
  last = line.atMs
end
if #group == 0 then
  group = { { text = args.text, atMs = args.at_ms } }
end
-- 卡片的一行字最多 40 个字（悬浮窗、游戏里看到的就是它）：带上最新的那一句，多出来的换成“…”
local function clip(text)
  local s = string.gsub(tostring(text or ""), "[\r\n]+", " ")
  local len = utf8.len(s)
  if len ~= nil and len > 40 then
    s = string.sub(s, 1, utf8.offset(s, 40) - 1) .. "…"
  end
  return s
end
card{
  summary = clip("她对队友说了：" .. tostring(group[#group].text or "")),
  key = string.format("said:%d", group[1].atMs),
  ui = { uri = "ui://game-voice/cards/said", data = { lines = group } },
}
