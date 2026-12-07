--[[kotone
id = "try-say"
name = "试说一句"
description = "开黑语音首页上点“说一句”就跑这一条（算你自己点的）：用她的声音对队友说一句，听听虚拟麦克风通不通。说什么可以改；不想让首页能说话就关掉。"
default_enabled = true

[[params]]
id = "text"
type = "string"
label = "说什么"
description = "点“说一句”时她对队友说的话。"
default = "这是开黑语音测试。"
]]
-- 规则（可以改）：调用开黑语音工具说到语音里
local r, why = tool("game-voice.say", { text = args.text or "这是开黑语音测试。" })
if r == nil then
  error("没说成：" .. tostring(why or ""))
end
