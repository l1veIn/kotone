--[[kotone
id = "login-needed"
name = "要登录提醒"
description = "她要放歌，网易云还没登录（从没登录过，或者你退出了）：聊天里留一张“要登录”卡片，上面有“登录网易云音乐”按钮（打开网易云官方的登录页，用网易云音乐 App 扫码）；10 分钟里她再要放歌还是这一张，登好了这张卡片原地变成“已登录”。不想要就关掉（她要放歌时照旧会说要登录）。"
on = { event = ["music.login_needed", "music.logged_in"] }
default_enabled = true
]]
-- 规则（可以改）：args.needed_at 是这一回“要登录”的编号（插件防抖：10 分钟以内她再要放歌不再发，还是这一回），卡片的 key
-- 用它：一回只有一张，同一个 key 的卡片原地更新。登好了（music.logged_in 带着那一回的编号）：同一张原地变成“已登录”；
-- 不是“要登录”以后登的（没有编号）什么都不做。登录过期的是另一条（“登录过期提醒”）。
local at = args.needed_at
if at == nil then
  return
end
-- 变量别叫 key：程序里单写一个 key 会被当成按键函数（要绑游戏窗口）
local card_key = string.format("needed:%d", at)
-- 卡片的一行字最多 40 个字（悬浮窗、游戏里看到的就是它）：昵称太长的，多出来的换成“…”
local function clip(text)
  local s = string.gsub(tostring(text or ""), "%s+", " ")
  local len = utf8.len(s)
  if len ~= nil and len > 40 then
    s = string.sub(s, 1, utf8.offset(s, 40) - 1) .. "…"
  end
  return s
end
if args.nickname ~= nil then
  card{
    summary = clip("网易云音乐登录好了：" .. tostring(args.nickname)),
    key = card_key,
    ui = { uri = "ui://music/cards/login", data = { stage = "done", nickname = args.nickname } },
  }
else
  card{
    summary = "她要放歌，网易云还没登录：点卡片上的“登录网易云音乐”，用 App 扫码",
    key = card_key,
    ui = { uri = "ui://music/cards/login", data = { stage = "needed" } },
  }
end
