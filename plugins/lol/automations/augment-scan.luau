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
local r, why = tool("lol.augment_scan", {})
if r == nil then
  say("海克斯识别没成：" .. tostring(why or "出错了"), { urgency = 1, expires = 4 })
  return
end
if r.status == "ocr_missing" then
  say("海克斯评分要先下载本地文字识别模型，在聊天里点一下下载就行", { urgency = 1, expires = 5 })
  return
end
if r.status ~= "ok" then
  say(tostring(r.reason or "当前画面没有看到海克斯三选一"), { urgency = 1, expires = 4 })
  return
end
card{
  summary = tostring(r.text or "海克斯推荐"),
  key = "augment-scan:" .. tostring(r.championId or "lol"),
  ui = {
    uri = "ui://lol/cards/augment-pick",
    data = r.card,
  },
}
if args.speak ~= false and r.speak ~= nil and r.speak ~= "" then
  say(tostring(r.speak), { urgency = 2, expires = 5 })
end
