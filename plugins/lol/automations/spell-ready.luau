--[[kotone
id = "spell-ready"
name = "召唤师技能转好"
description = "你或她记下的召唤师技能转好了（对局里说“对面中单闪了”她就会记）：她说一句“中单闪现好了”，显示一行。不想要就关掉。"
on = { event = ["lol.spell_ready"], game = "lol" }
default_enabled = true
]]
-- 规则（可以改）：args 是英雄联盟插件报的“记下的召唤师技能转好了”：谁（champion、分路 position：峡谷是 TOP / JUNGLE / MIDDLE /
-- BOTTOM / UTILITY，大乱斗、海斗是 NONE）、哪个技能（spell）、几点好的（ready_at，游戏时间）、这局第几件（seq）。峡谷里按分路叫，别的按英雄。
local POSITIONS = { TOP = "上单", JUNGLE = "打野", MIDDLE = "中单", BOTTOM = "下路", UTILITY = "辅助" }
local who = POSITIONS[string.upper(args.position or "")] or args.champion or ""
local spell = args.spell or ""
-- 一行字的颜色（和以前推送的一格一样）：ok
line(who .. spell .. " · 好了", { tone = "ok" })
local ways = { who .. spell .. "好了", who .. "的" .. spell .. "好了", who .. spell .. "转好了" }
local fit = {}
for _, way in ipairs(ways) do
  if (utf8.len(way) or #way) <= 20 then
    table.insert(fit, way)
  end
end
if #fit > 0 then
  -- 几种说法轮着用：照这局第几件挑
  say(fit[((args.seq or 1) - 1) % #fit + 1], { urgency = 1, expires = 5 })
end
