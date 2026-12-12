--[[kotone
id = "augment-scan"
name = "识别海斗海克斯"
description = "海斗弹出海克斯三选一（或四选一）时，按一下热键或从快捷轮盘触发：只截这一次画面用本地文字识别打出推荐（首选 / 可选 / 可刷新），聊天里放卡片并口头报“选第几个”，平时零后台截屏。在「设置 → 热键」里绑键或加进英雄联盟快捷轮盘即可。"
hotkey = { press = "tap" }
default_enabled = true

[[params]]
id = "speak"
type = "boolean"
label = "说选第几个"
description = "识别出三选一时她说一句（“选第二个”“都一般，可以刷新”）。关掉只放卡片。"
default = true
tags = ["语音", "提醒"]
]]
-- 文字提示先于语音。没有语音许可、关掉播报或语音过期，也能在聊天里看到原因。
local function brief(text)
  local s = string.gsub(tostring(text), "[\r\n]+", " ")
  if utf8.len(s) > 40 then
    return string.sub(s, 1, utf8.offset(s, 40) - 1) .. "…"
  end
  return s
end
local function failed(reason)
  local text = brief(reason)
  line(text, { tone = "bad" })
  if args.speak ~= false then
    say(text, { urgency = 1, expires = 5 })
  end
end
local r, why = tool("lol.augment_scan", {})
if r == nil then
  failed("海克斯识别没成：" .. tostring(why or "出错了"))
  return
end
if r.status == "ocr_missing" then
  failed("海克斯评分需要本地文字识别模型，请先下载模型")
  return
end
if r.status ~= "ok" then
  failed(r.reason or "当前画面没有看到海克斯三选一")
  return
end
card{
  summary = brief(r.text or "海克斯推荐"),
  key = "augment-scan:" .. tostring(r.championId or "lol"),
  ui = {
    uri = "ui://lol/cards/augment-pick",
    data = r.card,
  },
}
if args.speak ~= false and r.speak ~= nil and r.speak ~= "" then
  say(tostring(r.speak), { urgency = 2, expires = 5 })
end
