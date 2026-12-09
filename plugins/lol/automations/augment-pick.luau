--[[kotone
id = "augment-pick"
name = "海斗三选一"
description = "海斗对局里三选一（有时是四选一）出现、每次刷新时，聊天里放一张卡片：三张（四选一时四张）从左到右各一个判断——首选 / 可选 / 可刷新（照 AramHex 的规则），刷新了原地更新；卡片刚出现、最好的那张变了时她说一句“选第二个”。要用本地文字识别（看不看画面在插件设置“三选一时看画面”）：没装时放一张问要不要下载的卡片，用不了时一行说清楚原因。不想要就关掉。"
on = { event = ["lol.augment_offer"], game = "lol" }
default_enabled = true

[[params]]
id = "speak"
type = "boolean"
label = "说选第几个"
description = "卡片刚出现、最好的那张变了时她说一句（“选第二个”“都一般，可以刷新”）。关掉只放卡片。"
default = true
tags = ["语音", "提醒"]
]]
-- 规则（可以改）：args 是英雄联盟插件报的“海克斯三选一”：到哪一步（state：offered 出现了 / changed 刷新了、认出的变了 / done 选好了
-- / ocr_missing 没装本地文字识别模型 / ocr_failed 用不了）、这一次的 key（key）、我的英雄（champion_id、champion）、几张（count）、
-- 从左到右每一张（slots：名字、稀有度、评级、判断 best / ok / reroll / noData）、首选是第几张（best，从 0 数）、是不是都不好（weak）、
-- 数据的来源和版本（source、patch）、上一张的首选和都不好（previous_best、previous_weak）、这局第几件（seq）；没装模型时模型的名字和
-- 大小（model、size_mb），用不了时的原因（reason）。卡片的数据就是这些事实；同一次三选一一个 key，原地更新。
local ORDINALS = { "第一个", "第二个", "第三个", "第四个" }
local function fits(s)
  local len = utf8.len(s)
  return len ~= nil and len <= 40
end
local function clip(s)
  if fits(s) then
    return s
  end
  return string.sub(s, 1, utf8.offset(s, 40) - 1) .. "…"
end

if args.state == "ocr_missing" then
  -- 问要不要下载：卡片上的按钮调插件的工具 lol.augment_ocr（下载 / 不用），下载的进度由卡片的页面自己问
  card{
    summary = "海克斯评分要用本地文字识别模型（约 " .. (args.size_mb or 0) .. " MB），要下载吗",
    key = "augment-ocr",
    ui = {
      uri = "ui://lol/cards/augment-ocr",
      data = { state = "ask", model = args.model, sizeMb = args.size_mb },
    },
  }
  return
end
if args.state == "ocr_failed" then
  local REASONS = {
    no_model = "没有本地文字识别模型",
    download_failed = "识别模型没下成",
    fullscreen = "游戏要改成无边框",
    stats_failed = "海克斯数据没拉下来（检查网络）",
    failed = "文字识别出错",
  }
  -- 一行字的颜色（和以前推送的一格一样）：用不了是 bad
  line("海克斯评分用不了 · " .. (REASONS[args.reason] or "文字识别出错"), { tone = "bad" })
  return
end
if args.state ~= "offered" and args.state ~= "changed" and args.state ~= "done" then
  return
end

local slots = args.slots or {}
local best = args.best
local nth = nil
local best_name = nil
if best ~= nil then
  nth = ORDINALS[math.min(best + 1, #ORDINALS)]
  local slot = slots[best + 1]
  if slot ~= nil then
    best_name = slot.name
  end
end
-- 卡片的一行字：首选是第几张、叫什么；都不好时说可以刷新
local text
if args.weak then
  text = "都一般，可以刷新"
  if nth ~= nil then
    text = text .. "，不然选" .. nth
  end
elseif nth ~= nil then
  text = nth .. "最好"
  if best_name ~= nil and best_name ~= "" then
    text = text .. "：" .. best_name
  end
else
  text = "这几张都没有数据"
end
card{
  summary = clip(text),
  key = args.key,
  ui = {
    uri = "ui://lol/cards/augment-pick",
    data = {
      champion = { id = args.champion_id, short = args.champion },
      count = args.count,
      slots = slots,
      best = best,
      weak = args.weak,
      source = args.source,
      patch = args.patch,
      ended = args.state == "done",
    },
  },
}

-- 她说一句：卡片刚出现、或者刷新后首选 / 都不好变了（选好了不说）。几种说法轮着用：照这局第几件挑
if args.speak == false or nth == nil or args.state == "done" then
  return
end
if args.state == "changed" and args.previous_best == best and args.previous_weak == args.weak then
  return
end
local ways
if args.weak then
  ways = { "都一般，可以刷新", "这几张都不太好，刷新吧，不然选" .. nth }
else
  ways = { "选" .. nth, nth .. "最好", "拿" .. nth }
end
say(ways[((args.seq or 1) - 1) % #ways + 1], { urgency = 2, expires = 5 })
