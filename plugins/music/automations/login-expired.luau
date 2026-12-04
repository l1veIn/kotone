--[[kotone
id = "login-expired"
name = "登录过期提醒"
description = "网易云的登录过期了（以前登录过，网易云说要重新登录），聊天里留一张“登录过期”卡片，上面有“登录网易云音乐”按钮（打开网易云官方的登录页，用网易云音乐 App 扫码）；同一次过期只有一张，登好了这张卡片原地变成“已登录”。不想要就关掉（她要放歌时照旧会说要登录）。"
on = { event = ["music.login_expired", "music.logged_in"] }
default_enabled = true
]]
-- 规则（可以改）：args.expired_at 是这一次过期的编号（插件记着，Kotone 重启以后还是它），卡片的 key 用它：同一次过期只有一张，
-- 同一个 key 的卡片原地更新。过期以后登好了（music.logged_in 带着那一次的编号）：同一张原地变成“已登录”；不是过期以后重新登的
-- （没有编号）什么都不做。
local at = args.expired_at
if at == nil then
  return
end
-- 变量别叫 key：程序里单写一个 key 会被当成按键函数（要绑游戏窗口）
local card_key = string.format("login:%d", at)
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
    summary = "网易云音乐登录过期了：点卡片上的“登录网易云音乐”，用 App 扫码",
    key = card_key,
    ui = { uri = "ui://music/cards/login", data = { stage = "expired" } },
  }
end
