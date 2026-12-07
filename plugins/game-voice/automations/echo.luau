--[[kotone
id = "echo"
name = "替你说了一句以后你自己也听一遍"
description = "她（或外部 Agent）用开黑语音替你对队友说了一句以后，你这边也用她的声音念一遍（和她平常说的话排同一个队：她正在说就排在后面，念不出来改成弹幕）。不想在耳机里再听一遍就关掉。"
on = { event = ["game-voice.said"] }
default_enabled = true
]]
-- 规则（可以改）：念一遍她刚对队友说的那句
say(args.text)
