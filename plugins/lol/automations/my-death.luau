--[[kotone
id = "my-death"
name = "我阵亡时看对面装备"
description = "你阵亡时，聊天里放一张卡片：对面每个人的等级、KDA、装备（按装备总价排），上次你阵亡以后新出的标出来。一局一张，每次阵亡原地更新。不想要就关掉。"
on = { event = ["lol.my_death"], game = "lol" }
default_enabled = true
]]
-- 规则（可以改）：args 是英雄联盟插件报的“我阵亡了”：几秒后复活（respawn_seconds）、对面每个人（enemies）、你自己（my_stats）、
-- 装备总价算不算得出（gold_known）、这局的编号（game_id）、这局第几次阵亡（death_count）、游戏时间（frame）。卡片的 key 用这局的
-- 编号：一局一张，原地更新。
local frame = math.floor(args.frame or 0)
local seconds = frame % 60
local clock = math.floor(frame / 60) .. ":"
if seconds < 10 then
  clock = clock .. "0"
end
clock = clock .. seconds
local count = args.death_count or 1
local respawn = args.respawn_seconds or 0
card{
  summary = "你第 " .. count .. " 次阵亡（" .. clock .. "），" .. respawn .. " 秒后复活",
  key = "death:" .. tostring(args.game_id or 0),
  ui = {
    uri = "ui://lol/cards/enemy-build",
    data = {
      deaths = count,
      at = clock,
      respawn = respawn,
      me = args.my_stats,
      enemies = args.enemies,
      goldKnown = args.gold_known,
    },
  },
}
