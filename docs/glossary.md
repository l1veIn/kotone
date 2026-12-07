# Kotone 术语表

产品文案、代码评审和架构说明的用词以这一页为准。Kotone 是什么、分哪几块，见 [锚点](what-is-kotone.md)，这里不另写定义。代码名保持原样；模型清单以 `kotone-stt::model` 为准，配置字段以 Rust 定义为准。

## 界面用语（v2，2026-11-23）

**所有给玩家看的字以这一节为准**：界面（`apps/desktop/messages/zh-CN/*.json`）、气泡、她念的固定的话、托盘、错误提示、设置说明（`crates/kotone-core/src/config/foundation.rs`）、给模型看的系统提示和工具说明（她会照着这些词跟玩家说话）、官网。下面几节的技术术语只用在代码、架构文档和评审里。

英文界面（`messages/en`）照最后一栏翻；玩家嘴里说的命令（退下、停下、可以 / 不要、唤醒词）是中文语音命令，英文界面里照写中文。

规则：一个概念一个说法；“不说”一栏反引号里的词是禁用词，`e2e/terminology.spec.ts` 会在上面这些地方查（注释、日志、测试不查）。调研和取舍在旧文档（git tag `docs-before-reset`）里。

| 说法 | 意思与边界 | 不说 | 代码名 | English |
| --- | --- | --- | --- | --- |
| 通话 | 玩家用嘴跟她说话的那段时间：她用 `say` 开口回答（一两句、不思考）。“通话里”取代以前“游戏里 / 游戏内”指入口的用法：她怎么回答只看这句话从哪来，和开没开游戏无关。呼叫以后的方式选了“一直听”就是通话（见“自动 / 按住说话 / 说一句就走 / 录音笔 / 一直听”）：按呼叫键、喊唤醒词、点聊天页的呼叫按钮、按快捷指令都会**接通**，她一直在听；说“退下”、再按一次呼叫键、或一阵子没人说话就**挂断**（ADR 033） | `游戏内 ·`、`游戏内交给`、`游戏里的思考`、`游戏里的话`、`语音入口`、`语音回合`、`快速模式`、`接着听` | `Entry::Call`、`call.rs`、`assistant.callIdleSeconds` | call (“in a call”, “Call {name}”, “Hang up”) |
| 聊天窗口 | 在 Kotone 窗口的聊天页里打字跟她说话。她写字回答，可以思考 | | `Entry::Chat` | chat window |
| 游戏里 | **只用字面意思**：在游戏窗口里、游戏进程里（“在游戏里按呼叫键”“往游戏里打字”“这个游戏里记下的东西”） | （见“通话”） | | in the game (literal only) |
| 呼叫 / 挂断 | 呼叫 = 叫她听你说（按呼叫键、喊唤醒词、点呼叫按钮、按快捷指令），选了“一直听”就是接通通话；挂断 = 结束通话 | | `assistant_call`、`call::end` | call / hang up |
| 自动 / 按住说话 / 说一句就走 / 录音笔 / 一直听（方式） | 说话键和呼叫键一套方式（ADR 054），呼叫键在角色页「唤醒」的“按下以后”里选，说话键在语音输入页选，每个键也能在「设置 → 热键」单独选。**自动**（新装的呼叫键默认）：点一下 = 说一句就走，按住超过一会儿 = 按住说话；**按住说话**：按住说，松开交出去（说话键的默认）；**说一句就走**：按一下，说完自动停，再按可以提前结束；**录音笔**：按一下开始，再按一下结束（语音输入先预览）；**一直听**：她是接通通话（见“通话”），语音输入是说一句发一句、再按停。唤醒词、呼叫按钮、快捷指令没有“按住”“再按一下”，照说一句就走。说一句就走、录音笔、自动、按住说话里她答完就安静，只有她这次最后一句以问号结尾才再听一会儿 | `对讲机`、`独奏模式` | `assistant.callMode`（`auto` / `hold` / `one-shot` / `dictation` / `call`）、`interactionMode`（`push-to-talk` / `dictation` / `one-shot` / `solo`）、`hotkeys.bindings[].mode`、`hotkey_options::VoiceKeyMode` | Auto / Hold to talk / One-shot / Recorder / Keep listening |
| 呼叫键 | 按一下（或按住）就呼叫；录音笔里再按 = 说完了，通话中再按 = 挂断。默认 `Ctrl + ~`，可以再加几个（比如鼠标侧键只在游戏里），见“只在游戏里” | `陪玩热键`、`呼叫热键` | `assistant.hotkey`（第一个键）、`hotkeys.bindings` | call key |
| 只在游戏里 / 只在《x》里 | 一个热键什么时候管用（ADR 054）：**一直**（默认）、**在游戏里**（认得的游戏窗口在最前面时）、**只在《x》里**（这个游戏）。不在游戏里时这个键原样给别的程序（鼠标侧键在桌面上还是“后退”）。同一个键只在两边会同时管用时才算冲突 | | `hotkeys.bindings[].when`（`always` / `game` / `game:<id>`）、`KeyWhen`、`KeyGate` | Always / In a game / Only in {game} |
| 她 / {名字} | 指角色时用“她”或当前角色的名字（界面里用 `{name}`，默认“琴音”）；“琴音”写死只用在产品名（Kotone 琴音）和默认角色上 | `琴音 Agent`、`陪玩模型`、`陪玩 AI 连接` | `agent.identity.name` | she / {name} |
| 角色 | 她的角色卡：名字、头像、性格、唤醒词；可以切换 | `人设` | `roles`、`role.json` | character |
| 游戏陪玩 | 侧栏分组名（ADR 028 D1，玩家定的），不当成名词指她 | | | Game companion |
| 角色页 | 左侧栏「游戏陪玩」里她那一项（显示她的名字）点开的页面。分页：角色 · 记忆 · 技能 · 唤醒 · 交互 · 权限 · 用量；聊天也在这一页。设置说明里的位置写成“琴音 → 唤醒 → 呼叫键”（第一段是她，界面上换成 `{name}`） | | `AssistantPage`、`AssistantSection` | her page (tabs: Character · Memory · Skills · Wake-up · Interaction · Permissions · Usage) |
| 唤醒 | 角色页的一个分页：呼叫键、按下以后（自动 / 按住说话 / 说一句就走 / 录音笔 / 一直听）、快捷指令、语音唤醒、聊天页的呼叫按钮。旧说法“怎么叫她”（2026-11-25 以前它是「设置」的一页） | `设置 → 怎么叫她` | 分页 ID `call` | Wake-up |
| 交互 | 角色页的一个分页：悬浮窗（显示悬浮窗、来卡片时弹出小窗、气泡 / 小窗停留多久、小窗宽度和最高、位置）、声音与弹幕（回答方式）（ADR 043 D6）。原来的“自动卡片”总开关去掉了（ADR 068 收尾连旧值也不读了）：插件的卡片由它自带的自动化放，在「自动化」页开关。旧说法“她怎么回答”（以前在「设置」里）。她用的模型不在这里，在聊天页输入框旁 | `设置 → 她怎么回答` | 分页 ID `reply` | Interaction |
| 她用的模型 | 聊天页输入框旁的小菜单：她用哪条 API 连接里的哪个模型（照 DeepSeek Harness 的输入框）。2026-11-21 挪进过设置，2026-11-25 玩家要放回聊天页 | （见“她”） | `assistant.connectionId`、连接的 `model` | Her model |
| 插件 | 装在她身上的一块本事：有自己的页面、工具和开关（英雄联盟、语音输入法、网易云音乐、开黑语音……，ADR 038）。照 MCP Apps：她只调用插件的工具或打开它的页面。“应用”在界面里指 Kotone 自己（“桌面应用”），所以插件不叫应用，也不叫 App；浏览器里装的叫“扩展”。每个插件有自己的 logo（原创，不用网易云、拳头这类别人的商标；第三方 MCP 服务器用它自己声明的图标，ADR 039） | | `plugins/<id>`、`kotone-plugin` | plugin |
| 第三方插件 | 玩家自己加进来的别人的 MCP 服务器（插件页上粘贴配置，或者从 Claude Desktop、VS Code 导入）。一个服务器就是一个插件，开关、卡片和内置的一样；它的工具名是 `<名字>.<工具>`，结果只当数据（别人写的），只在 Kotone 里用、不转给外部 Agent（MCP 方案第 2 期）。代码里叫远程插件 | | `kotone-remote-plugin`、`KOTONE_HOME/mcp.json` | third-party plugin |
| 插件市场 | 在「插件 → 插件市场」浏览、搜索、安装、更新和卸载第三方插件，或从 npm、Git 仓库与本地包直接安装；默认使用国内镜像源并可切换官方源 | | `market`、`market_cmd` | Plugin market |
| 信任（第三方插件） | 加第三方插件时的那一次确认：看清它会在你电脑上运行什么程序、或者连哪个网址，要哪些 Key。信任以后，它说只读的工具不再先问；配置改了要重新信任。没标只读的工具照样第一次先问，可以选“总是允许” | | `plugins.<id>.settings.trusted`、`third-party-action`、`third-party-read` | trust |
| 内置浏览器 / 网页 | 聊天页右侧栏的“网页”标签：你自己能上网，她在后台的事里也用它打开网页（ADR 031）。它留在本体，不是插件；“设置 → 浏览器”里有开关（默认开），关掉后右侧栏没有“网页”、她也不再打开网页（ADR 038） | | `browser.enabled`、`browser.*` | built-in browser / Web |
| 扩展 | 内置浏览器里装的 Chrome / Edge 扩展（已解压的扩展文件夹，例如去广告），在“设置 → 浏览器”里加、删、开关。“插件”只指她身上的本事，所以浏览器里的不叫插件 | `浏览器插件` | `browser.extensions` | extension |
| 外部 Agent | 经工具服务 / MCP 接进来的别的 Agent；界面上的“Agent”只指这个 | `AI 助手` | `assistant.route = agent` | external agent |
| 提醒助手 | 0.1.x 的旧页面名，2026-11-28 退掉了（ADR 052）：界面上只在“0.2.0 变了什么”那一页说一次它不再单独有（0.1 的升级欢迎页 ADR 056 删了）；提醒在「自动化」里 | | （已删） | Reminder assistant (0.1.x, retired) |
| 热键 | 全局按键组合的统称（语音输入热键、停下热键、快捷指令的热键）。呼叫键是唯一简称“键”的。玩家自己加的只有两种（ADR 063）：**叫{name}**（可以带一句话，就是快捷指令）和**运行一条自动化**（按一下 / 按住）；停下热键和 Esc 是**固定**的系统键（停下热键能改键、不能删）。「设置 → 热键」一页列出全部，标来源（Kotone / 插件名 / 自己加的），固定的标“固定”，冲突标红；**热键只在那一页改**，别的页面（唤醒、系统 → 停下、模型 → 语音识别、语音输入）只显示现在的键和“去「设置 → 热键」改”；游戏配置里的聊天键不是热键、不列在那里，但参与冲突检查（ADR 040） | `快捷键` | `*Hotkey`、`hotkey_table` | hotkey (Settings → Hotkeys) |
| 快捷指令 | 「设置 → 热键」里自己加的、按一下就替你跟她说一句预设的话的热键（选了通话时按了也会接通）：“加一个热键”里选“叫{name}”、带一句话。同一处还能加运行一条自动化的热键（按一下 / 按住，ADR 063）；这些都叫“自己加的” | `快捷消息`、`快捷短语` | `hotkeys.bindings[]` 的 `{command: "kotone.call", say}`（旧字段 `assistant.companion.quickMessages` 是镜像） | quick command |
| 后台的事 / 交给后台 | 她交出去慢慢做的复杂的事，聊天里是一张卡片，做完她说一句 | `子代理`、`子会话`、`后台任务` | `agent.start`、`Subagent` | background task / hand off to the background |
| 停下 | 停掉一切正在碰玩家的事（不挂断通话）：排着还没说的话也不说了，按着的键松开，她这一轮、交给后台的事和全部自动化停下（音乐在放、同传在听这类你自己开的不停，要停在它们自己的页面上停、或者跟她说，ADR 062 第 2 期）——正在跑的全停，还没开始、要操作游戏窗口的取消；还没到点的提醒留着，要取消在「自动化」页单条取消（ADR 045 D6、ADR 062）。停止热键、托盘、说“停下”（她操作游戏时按 Esc 只停那一批操作，不算停下，ADR 060） | `停止所有自动化`、`停止热键` | `kotone_core::stop`、`stop::stop_everything`、`automationStopHotkey` | Stop (stop everything); “stop hotkey” |
| 停止 / 取消 / 打断 | 停止 = 停一件具体的事（这个自动化、播放、本地语音识别）；取消 = 不做还没做的（对话框、下载、这次录音）；打断 = 她说话时被你打断 | | | stop / cancel / interrupt |
| 权限 | 一张表：谁在调用（她、你写的 / 她写的 / 插件带的自动化、外部 Agent）× 做什么（只读 / 动本机 / 动游戏 / 对外）→ 允许 / 先问我 / 禁止，加上按游戏、按网站的规则和外部 Agent 的完全信任（「设置 → 权限」，ADR 059；以前在角色页） | `授权`、`角色页 → 权限` | `kotone_core::permissions`（`Table`、`decide`）、`permissions.json`、她那一行存在 `agent.permissions` | permissions: Allow / Ask first / Block |
| 用量 | 今天 / 本月花了多少 token 和钱、命中缓存多少、对话多长整理成摘要（角色页 → 用量；以前在「设置」里）。本月还按来源分：{name}（对话 / 后台的事）、每个插件（它自己和它带的自动化）、你写的自动化、{name}写的自动化、每个外部 Agent、你自己（试听）、Kotone 自己；按来源记账以前的旧记录单独一组“以前的（没记来源）”，不猜是谁花的（ADR 067） | `设置 → 用量` | `usage.jsonl`（每一条的 `source`）、`agent.compactAtTokens` | usage; by source |
| 确认 | 她做某件事前问你一次（“这一步……，可以吗？”），回答是 允许 / 拒绝 / 这段对话都允许；通话里直接说“可以 / 不要”。热键上不再单独确认（ADR 063）：热键只叫她或者运行自动化，自动化调的工具在「自动化」页允许。自动化的程序调要问的工具时也一样：在「自动化」页点“允许”（编辑器里存的时候是“允许并保存”），没允许的标“等你确认”、允许之前不运行，运行时不再问，她运行它时也不再问一遍；改了程序要再允许一次（ADR 046 D3） | `授权`、`批准` | `Asker`、`PermissionRequest`；自动化的 `Automation.confirmed`、`automation_confirm`、`needsConfirm` | confirmation: Allow / Deny / Allow for this conversation |
| Key | 服务商给你的那串钥匙（“DeepSeek Key”） | `密钥`、`API Key`、`API 密钥`、`凭据` | `apiKey`、`SecretStore` | API key |
| API 连接 | 一个服务商的地址、模型和 Key（设置 → API 连接）；她用哪个连接、哪个模型在聊天页输入框旁的“她用的模型”里选 | `AI 连接`、`API连接` | `Connection`、`connectionId` | API connection |
| 服务商 | DeepSeek、阿里云百炼、火山等 | `提供商`、`厂商` | `provider` | provider |
| 回答方式 | 她的回答和提醒用 语音 / 弹幕 / 两种都用 | `提醒方式`、`播报方式`、`回复方式` | `output.defaultDelivery` | reply mode (voice / floating text) |
| 声音 / 语音合成 | 她的声音（音色、语速、音量）；只在角色页「交互 → 声音与弹幕」一处配：选服务商、就地填 Key、选声音（ADR 048）。“语音合成”只用在模型分类和工具上 | `TTS`、`朗读` | `tts*`、`SpeechOutput` | voice / text-to-speech |
| 语音识别 | 把说的话变成字（本地 / 在线）。只有一份，在本体：呼叫、语音输入法、同传都用它，同一个模型只加载一份（ADR 039 D2）。“语音输入”是另一件事：说的话直接打进游戏聊天框（插件「语音输入法」） | `ASR`、`转写`、`听写` | `stt*`、`asr*` | speech recognition |
| 同传 | 插件（ADR 021、038）：以事件驱动的插件自动化运行。首页（MCP App）支持扫描并点选运行中的游戏/语音软件进程、直控开关监听、实时保存译文语言与展示偏好，并展示实时双语字幕流。收到队友外语语音（`interpreter.heard`）时，由默认开启的自动化「队友外语同传」调用模型翻译、记录双语字幕，用气泡（默认，悬浮窗里一行）或弹幕显示，并记入聊天里一局一张的“这局的同传”卡片；开启默认关闭的「我的发言同传」后，也听你的麦克风并翻给队友，支持发到游戏聊天或通过「开黑语音」（`game-voice.say`）用她的声音说到游戏语音里。首页开始前写明识别能不能用；识别用本体的语音识别，停止本地语音识别时一起停 | | `plugins/interpreter`、`interpreter.*`、`automations/listen.luau`、`automations/speak.luau` | interpreter |
| 对话 | 和她的一段对话（对话列表里的一项）；“聊天”只用在聊天页、聊天窗口、游戏聊天框 | `会话` | `Conversation` | conversation (聊天 = chat) |
| 自动化 | 替你持续或稍后做事。每个自动化都是一段程序（ADR 045）：按键、点鼠标、看画面、发到游戏聊天的会**操作游戏窗口**（运行前要切到游戏，▶ 先倒数）；要告诉你就在程序里说一句、出弹幕、放一行字，要她看着办就交给她（**会叫她**，每运行一次花一次 AI 调用），程序里不写就安静。新建时先选一个样子：说一句 / 放一行字 / 让{name}做 / 空白程序，还有常用的提醒（X 秒之后提醒我）和按键连点类（连发、连点鼠标、按住一个键、连招、定时喊话、看到文字 / 颜色就按）；选了才生成一条你自己的，样子本身不在列表里。Kotone 自己不带任何自动化，插件带的在列表里按插件分组。以前的“播报”“让她做”两种动作已经没有了（旧的打开时转成程序），“让{name}做”只剩模板名。程序还能**调工具**（ADR 046）：`tool("名字", {…})`，名字直接写；往游戏里打字、按键的不调工具，用程序自己的写法；结果是别人写的字的工具只回一个状态。要问的工具要你在「自动化」页**允许**一次（见“确认”），没允许的标“等你确认”，调不了的（插件关着、权限里禁止）标“用不了” | `脚本` | `automation.*`、`ProgramUses`（`usesWindow` / `asks`）、`tool()`、`tools[]` / `needsConfirm` | automation |
| 网易云音乐 | 放歌插件的名字（ADR 034、038；2026-11-25 起，以前叫“音乐”）：从左侧栏“插件”的卡片点开，搜歌、每日推荐、私人 FM、我的歌单、播放条。插件 id、配置（`plugins.music`）、她的工具名是 `music.player`（0.2 以前叫 `music`）。“音乐”只说放歌这件事本身（音乐音量、她说话时音乐压低） | | `plugins/music`（页面是插件自己的 MCP App：`app/home.html`、`app/mini.html`） | NetEase Cloud Music |
| 放歌 / 正在放 | Kotone 自己放歌（不用浏览器）：你在网易云音乐的页面里点，或者她用 `music.player` 工具（以前叫 `music`）放；“正在放”是播放条和左侧栏小播放条上的那首 | | `music.player`、`Player` | play music / Now playing |
| 登录网易云音乐 | 点“登录网易云音乐”打开网易云官方登录页的窗口，用网易云音乐 App 扫码；第一次放歌要登录一次，登录信息交给 Windows 保管。她要放歌而你没登录时，聊天里来一张“要登录”卡片带这个按钮（她不自己弹窗，免得游戏里抢焦点；网易云自带的自动化“要登录提醒”放的，10 分钟里只一张）；登录过期了（以前登录过、网易云说要重新登录），聊天里来一张“登录过期”卡片带这个按钮（“登录过期提醒”放的）；登好了卡片原地变成“已登录”（ADR 043 D11、ADR 066）。音乐页上也有这个按钮 | | `music.login_start`、`music.login_needed`、`login.stage = needed` | Log in to NetEase Cloud Music |
| 每日推荐 / 私人 FM | 网易云按你的口味每天给的一组歌 / 一首接一首的电台 | | `daily`、`fm` | Daily picks / Personal FM |
| 我喜欢的音乐 / 红心 | 网易云里你红心过的歌（歌单里排第一）；红心 = 把这首加进去 | | `liked`、`like` | Liked songs / Like |
| 歌单 / 播放列表 | 歌单是网易云里的一组歌；播放列表是正在放的这一串 | | `Playlist`、`queue` | playlist / queue |
| 试听 | 要 VIP 的歌给没会员的账号只有 30–45 秒；她不放试听，改放能完整放的版本并说一声。也指先听一下一个声音或音效（声音与弹幕页声音旁的“试听”、「设置 → 声音」里的音效，ADR 048） | | `trial` | preview |
| VIP / 付费 / 无版权 | 放不了的三种：要会员、要单独买（付费专辑）、网易云没有版权；列表里灰掉并标出来 | | `Playable` | VIP / Paid / Unavailable |
| 音质 | 标准 / 极高 / 无损；默认极高（非 VIP 的上限），无损要 VIP | | `music.quality` | Quality: Standard / Very high / Lossless |
| 全部页面 / 恢复默认 | 左侧栏“⋯”打开：页面在组内上移下移、显示隐藏（设置、关于固定）；恢复默认 = 默认顺序、全部显示 | | `ui.sidebar` | All pages / Restore defaults |
| 游戏配置 | 一个游戏的聊天键、频道、词表等（ADR 069 起在侧栏「游戏库」里每个游戏那一页编辑） | `游戏设置`、`游戏档案` | `GameProfile` | game profile |
| 游戏库（侧栏） | 侧栏里游戏库插件的那一页：本机的游戏、启动、切到前台、每个游戏的聊天键和频道。2026-12-05 玩家定：侧栏入口和插件同名，都叫「游戏库」 | `游戏列表` | `shell_sidebar_game_list` | Game library |
| 悬浮窗 / 气泡 / 小窗 / 输入条 / 弹幕 | **悬浮窗**：游戏所在屏幕上的一个小窗（ADR 043 D6，2026-11-26 晚、2026-11-27 修订）。出来时角上一定是她的头像，头像外面一圈**进度条**（还剩多久，走完整个收起；默认气泡 3 秒、小窗 5 秒，设置里的“气泡停留”“小窗停留”可调；鼠标停在上面停住，她在听 / 在想 / 在说时不走）；头像旁边是**气泡**（简单的：她在听、在想、说了一句短话，卡片的一行字——最新的几行和她那一句放在一起）或**小窗**（全称**聊天小窗**；复杂的：弹出的卡片、她用了工具、长回答、她答了不止一轮——就是聊天里这段对话最近的几条，和聊天页同一种消息和卡片，新的在下面，滚到顶加载更早的；来了新卡片时弹出；卡片在里面不另外滚，太长的底部渐隐、在 Kotone 里看完整的）。不抢焦点，只有头像和旁边那一块挡鼠标（透明的地方点得到下面的游戏），可以关（×）、可以拖，拖到哪里下次就从哪里出现；游戏独占全屏时不显示；开关、位置和小窗的宽度、最高（占屏幕高度的百分比，连同头像不超出屏幕）在“角色 → 交互 → 悬浮窗”。原来的说话气泡和右下角的消息提示都并进了它。**输入条**（已删，ADR 056；语音输入重写时并进悬浮窗，ADR 070）：语音输入说话时显示识别进度、频道的小条（以前叫悬浮窗）。**弹幕**：从右往左飘的字（覆盖层穿透层上的一层，和屏幕标注同一个透明、点击穿透、不进截图的窗口；游戏独占全屏时看不到、退回语音，玩家换成无边框全屏就看得到，ADR 074） | `对话气泡`、`消息提示`、`右下角弹窗`、`通知弹窗` | `foundation/overlay/floating/mod.rs`、`output.bubble`、`agent.autoCards.popup`；弹幕是 `foundation/overlay/danmaku.rs`、`output.danmaku`；`output.overlay` 是覆盖层的避让区（ADR 074）；顶层 `overlay.*` 是 0.1.x 输入条的旧设置（读配置时挪进 `plugins.voice-input.settings`），`overlay.rs` 跟着输入条删了 | floating window (bubble / mini chat) / input bar / floating text |
| 卡片 / 一行字 | 不叫她、自己进聊天的一条：**卡片**（发进聊天，可以带插件的页面）或**一行字**（悬浮窗气泡里的一行，可以分几格，例如一格“对面寒冰”、一格“6 级了，有大招”；只有一格时是一整句，长了就折行；聊天里是一条小字记录）。可以带好坏（`tone`：好 / 可以 / 不好，第 11b 期），按它上色。谁放的写在上面：自动化（程序里的 `card{}` / `line()`，来源写“自动化 · 名字”）、插件自带的自动化（“插件名 · 自动化名”）、外部 Agent、她的后台、改设置的回执。不花对话的钱；带了 `tell_her` 时给她留一句很短的说明，之后的对话里她看得到。同一个 key 内容变了就在原地更新，不另发一条；要提醒你的更新（例如又阵亡了一次时对面的装备）挪到聊天最下面，还是只有一条。插件的卡片都由它自带的自动化放，在「自动化」页开关、调参数（ADR 067、ADR 068）。以前插件自己发的那一种（带语音）ADR 068 收尾删了，旧对话里的照样显示 | `自动卡片`、`事件卡片`、`推送` | `card` 输出（ADR 061）、`kotone_core::output::card`（`Post`、`Line`）、`kotone_agent::card_record`、`agent::post_card`；存盘的 Notice 字段名照旧叫 `push` | card / line |
| 风险和许可 | 每个插件一个弹窗（ADR 043 D8）：先是“风险”（每个有风险的数据开关，写明现在开着还是关着、风险是什么），再是“许可和出处”（数据和图片从哪来、按什么许可用）。只是告诉一声，从不拦开关、关掉它不改任何开关；第一次看到这个插件有风险的开关开着时自己弹一次，以后在插件的「设置」里点“风险和许可”再看。开关下面、卡片和页面底下不再各写一份风险 | | `PluginRiskDialog.svelte`、`[[notices]]`、`plugins.<id>.riskSeen` | Risks and licenses |
| 技能 | 她会的本事包（一个文件夹一个） | `Skill` | `SKILL.md`、`workspace` | skills |
| 本地 / 在线 | 在这台电脑上算 / 发给服务商算 | `离线`、`云端` | `asrLocal` | local / online |

## 架构里的叫法

只用在设计文档、ADR 和评审里；界面上的字照上一节。“意思”一栏照 [锚点](what-is-kotone.md)，“现在”一栏是代码现在的样子。两栏不一样的地方，就是锚点“现在和这张图还差什么”里要改的。

| 说法 | 意思 | 现在 | English |
| --- | --- | --- | --- |
| 伙伴（桌面伙伴） | 自主决策的那一块：想、聊、自己决定做什么，写自动化、派后台的事。文档里讲架构时用“伙伴”，不用“她”；界面上对玩家指角色时照上一节说“她 / {名字}” | `kotone-agent`（工具清单、权限、系统提示、工作区、角色）、`kotone-ai`（Agent 循环、对话存储、上下文压缩）、`apps/desktop/src-tauri/src/companion/agent/` | companion (the decision-maker) |
| 琴音 | 默认的那个角色。玩家可以换角色 | `roles`、`role.json` | Kotone (the character) |
| 自动化 | 肌肉记忆：条件一到就照写好的做，不判断人、不临场决策。每条是一段沙盒里的 Luau 程序，加上触发（立即 / 延迟 / 指定时刻 / 定时 / 热键 / 游戏事件 / 状态条件） | `kotone-script`（沙盒；库 `library`、调度 `schedule`、执行记录 `runs`、触发 `triggers`，ADR 067 第 1 期从 `kotone-core` 搬来）、`apps/desktop/src-tauri/src/automation/`。本体不内置任何自动化（ADR 067 第 5 期）：以前装的提醒、连发、连点这类常用程序现在是新建时选的“样子”（`kotone-script/templates/*.luau`，`library::templates`），选了才生成一条玩家写的；老用户库里那几条升级时处理一次（`upgrade::retire_builtin`） | automation |
| 插件 | 懂某个游戏或某件事：工具 + 事件 + 界面 + 自带的自动化。一个游戏一个插件 | 8 个内置插件在 `plugins/<id>`，清单是 `plugin.toml`，走插件桥（`kotone-plugin`，插件标准 0.2），经宿主服务用本体的能力；外壳里每个插件是插件表的一项（`plugins::PluginEntry`）。第三方插件是玩家 `mcp.json` 里的 MCP 服务器，由插件桥的新宿主起（`kotone_plugin::host::third_party`、外壳 `plugins/host/third_party.rs`，ADR 065 第 5 期）：0.2 清单的完整走桥（事件、状态、观察项由宿主替它轮询只读工具，事件只进自动化），0.1 清单的和没有清单的只给工具 | plugin |
| 插件自带的自动化 | 插件带进来的自动化：Lua 源码，玩家和伙伴都读得到；每条能开关、调参数 | ADR 067 第 2 期起：插件文件夹里的 `automations/<名字>.luau`（开头 `--[[kotone … ]]` 说明，`kotone_script::bundled` 读），玩家库里记成**实例**（`automations.json` 的 `instances`：插件、自动化、插件版本、改过的参数、开关；id `<插件>.<自动化>`），源码运行时从插件取；升级按名字迁移参数，类型变了重置并写一行字；改源码复制成普通自动化（`forkedFrom`）；伙伴用 `automation.set_params` 调参数。第 3 期：能用什么照权限表“插件带的自动化”那一行（`PluginAutomations`：两档、确认过的工具、叫伙伴每天的上限，次数在 `kotone_script::daily_asks`、`plugin-asks.json`）；第三方插件玩家在插件页弹出来的说明里点过“好”才跑，弹窗和「设置 → 权限」那一行是同一份（`automation::grants`）。第 5 期：清单里的 `[[automations]]` 去掉；还在旧插件表里的内置插件（英雄联盟两条：进加载界面播报突破口、这局打得特别好或特别差时她说几句）把 `automations/*.luau` 编译进插件交给宿主（`Plugin::automations`），外壳照同一套读成实例（`automation::bundled::builtin_bundles`） | plugin-bundled automation |
| 卡片（以前插件的那一种已拆完） | 锚点不要插件自己发东西的那个概念：事实变成事件，规则变成插件自带的自动化，说话、弹卡片走输出 | ADR 068 收尾（第 9b 期）删完：清单不再有那一节，插件契约不再有发卡片的入口，旧的开关 `plugins.<id>.pushes` 只给升级读（玩家关过的记进“变了什么”）。卡片只剩输出 `card`：自动化程序里的 `card{}` / `line(text)`、插件自带的自动化、外部 Agent 的 `card` 都经 `agent::post_card` 记进聊天（ADR 061）；给她的那句是 `summary` + `tell_her` | card (plugin-sent kind removed) |
| 本体 | 伙伴 + 地基 | 代码里没有单独的本体边界：地基的能力、伙伴的运行时、游戏中心都在 `kotone-core`、`kotone-agent`、`kotone-script`、`apps/desktop/src-tauri` 里 | core |
| 地基 | 伙伴、自动化、外部 Agent 共用的公共设施：事件总线、输出、听和看、权限。只放入口、原语和共享资源，不放任何和游戏有关的知识 | 还没有单独的模块，分散在下面各行列出的地方 | foundation |
| 事件总线 | 只有一条：谁都能往里发，谁要谁订阅；对外事件流从它上面筛出去 | `kotone_core::bus`（ADR 057）：`bus::publish` 发、`bus::subscribe` 按类型订阅（有界，慢的丢、不挡发的一方；插件这些外来来源每秒最多 20 条，Kotone 自己报的不限）；事件目录在 `kotone_core::catalog::events`，调用方是 `kotone_core::catalog::Caller`。外壳这一边在 `foundation/bus.rs`：装目录、界面出口（每件事转成 Tauri 事件 `kotone://bus`，前端 `lib/bus.ts` 按 `type` 挑）、流程日志（订阅白名单里的 `kotone.process`，只记元数据）。游戏中心、工具服务和地基替外部 Agent 报的事都发总线，对外事件流是总线上的筛子。“听”的高频流（录音状态、边说边出字、音量、判停）不进总线，走 `kotone://hearing/*`（`kotone_stt::hearing::streams`）；只是让界面刷新、没有对应的一件事的信号（`kotone://settings-changed`、`kotone://automations-updated` 里执行记录变了的那些……）留在界面里 | event bus |
| 对外事件流 | 给外部 Agent 的事件 | 工具服务里的有界事件流：`kotone_tools::events::EventBus`、`event.read`、`GET /v1/events`。它是事件总线上的筛子（ADR 057），只留事件目录里标了“给外部 Agent”的（`user.request`、`agent.*`、`say.*`、`hearing.status`、`app.*`、游戏事件……，完整列表见 [工具服务](tool-service.md)）；游标 `ev1.<实例>.<序号>` 只在本实例有效，失效报错、不跳过。代码名还叫 `EventBus` | outbound event stream |
| 输出 | 一套原子动作，每个只有一个名字：说一句、弹幕、卡片 / 一行字、发到游戏聊天、叫伙伴、问玩家。全 Kotone 只有一个说话队列 | 七个输出都登记在能力目录里，每个一个名字、一份说明和参数（`kotone_core::catalog::output`，ADR 061 第 2 期）：`say`（参数 `text`、`urgency`、`expires`、`fallback`；伙伴的回答另有 `written`）、`danmaku`、`card`（`summary`、`key`、`tell_her`；伙伴和外部 Agent 还有 `append` 追加一行、`floating` = false 不进悬浮窗，第 4 步 6b 审查）、`game_chat.send`、`game_voice.say`（第 4 步 3b 起伙伴、外部 Agent、自动化都能用，方法由插件经桥登记）、`ask`、`ask_player`；另有入口 `game_chat.read`（读游戏聊天，第 4 期由 `companion.read_chat` 改名，自动化也能用）。伙伴有 `say`、`danmaku`、`game_chat.send`（问玩家她用 `reply.ask`）；外部 Agent 有 `say`、`danmaku`、`card`、`game_chat.send`；自动化程序里是 `say()`、`danmaku()`、`card{}` / `line()`、`chat()`、`ask()`、`ask_player()`；覆盖层的屏幕标注 `overlay.draw` / `overlay.clear`（ADR 074 第 2 期，和弹幕同属第一档）给伙伴和外部 Agent，程序里是 `draw{}` / `clear()`；插件还是 `Host::say`（插件关着时拒绝，ADR 061 第 3 期；同期 `Host::synthesize` 只在入口回调里、`Host::player_says` 只在玩家刚在插件页面上点了的那一次里能用）、`Host::send_to_game`。说话已经只排一个队（`kotone_core::output::SpeechQueue` + `foundation/output/`，ADR 061 第 1 期：她的话、插件的话、自动化和外部 Agent 的话都进它） | output |
| 听和看 | 语音识别、唤醒、截屏、OCR | `kotone-stt`、`kotone-ocr`、`kotone-platform-windows`（截图、进程回环录音）、`kotone_stt::hearing`、`apps/desktop/src-tauri/src/foundation/hearing/` | hearing and sight |
| 入口 / 原语 / 方法 | 入口：地基给一件事起的名字，带权限、锁和回执，例如“发到游戏聊天”。原语：按键、打字、等待、检查前台。方法：插件提供的“这个游戏怎么做” | 三个入口（ADR 061 第 4 期）：`game_chat.send`（`kotone_core::output::game_chat`：`SendToGame`、`GameChat`；伙伴、外部 Agent、自动化的 `chat()` 都经它）、`game_chat.read`（以前的 `companion.read_chat`）、`game_voice.say`。方法登记在 `kotone_core::output::method`（`Method`、`MethodTable`：入口 + 游戏 + 场景，玩家给这个游戏选过的 > 专门插件 > 游戏库 > 内置默认，选中的失败只回执失败）；桌面端照现在的来源登记（`foundation/output/methods.rs`）：本体只剩截屏识别读聊天 `screen`；别的方法都由插件经桥登记（清单 `[[methods]]`，id 是 `<插件 id>/<方法短名>`）——游戏库的按键发聊天 `game-library.chat`（ADR 069 第 2 期起，本体的按键发法 `keys`、控制台通道 `console` 删了，升级时 `gameMethods` 里存过的换掉）、英雄联盟选人阶段经客户端聊天接口发的 `lol.chat_client`（id `lol/chat_client`；第 4 步 8d-2b 以前是旧插件表 `[[send_to_game]]` 的 `lol/client`，升级时 `gameMethods` 里存过的换成新的）、游戏语音的 `game-voice.say`（`game_voice.say` 入口）。玩家按游戏改的方法存在设置 `gameMethods`（只有数据，界面 ADR 069 定） | entry / primitive / method |
| 插件桥 | MCP 之上的一层薄库，插件进程经它发事件、读听和看、注册方法、声明共享资源 | 还没有 | plugin bridge |
| 游戏库 | 一个插件：找本机装了的游戏、启动、关闭、切到前台、更新、查现在在玩什么；发游戏开了 / 关了 / 前后台的事件；侧栏「游戏库」页归它（2026-12-05 以前侧栏入口叫「游戏列表」） | 内置插件 `plugins/game-library`（插件桥，ADR 068 / 069）：工具 `game-library.*`、事件 `game-library.started` / `stopped` / `focused` / `unfocused`、状态表 `game-library`、「游戏库」页（MCP App）；本体的 `game.*` 工具、游戏中心、游戏配置 ADR 069 第 4 期删了 | game library |
| 游戏中心 | 锚点要拆掉它：转发归事件总线，识别、启动、切换归游戏库 | ADR 069 第 4 期删了：转发归事件总线（`kotone_core::bus`），认游戏、启动、切换、游戏开了 / 关了的事件归游戏库插件；阶段和一局由各游戏插件自己发事件 | game hub (removed) |
| 外部 Agent | 从外面接进来的第四个调用方（Claude、Codex、DSH……），用 Kotone 干活，不给 Kotone 提供能力 | 工具服务 `kotone-tools`（默认关，`toolService.enabled`）、`kotone.exe mcp`、命令行。`assistant.route = agent` 时呼叫的话交给它（`user.request`） | external agent |
| 共享资源 / 管家 | 共享资源：全进程（或全屏、全机）只有一份、又有两个以上的用户要用的东西，例如热键、往游戏里输入、麦克风、扬声器、屏幕上的位置和前台、语音识别。管家：拥有它的那一处代码，“能不能用、谁先用”只写在那里 | 例如输入锁 `InputLock`、热键表 `hotkey_table` | shared resource / owner |
| 输入锁 | 往游戏里按键、打字的几路共用的一把锁：一条发言、一次 `game.act`、程序里的每一下各拿一次，后来的排队 | `InputLock`；占着的是谁用调用方 `Caller`、在做什么用 `InputUse`（`InputHolder`，ADR 057），宿主只有一份 | input lock |
| 命令 / 热键表 | 命令：能绑热键的一件事，`<来源>.<命令 id>`，现在只有 `kotone.call`、`kotone.stop`（插件按热键做的事是它自带的自动化，例如语音输入法的“语音输入”`voice-input.talk`，热键表里那一行是运行这条自动化；ADR 068 收尾删了清单里的命令登记）。热键表：每条是 键 + 命令，或者玩家自己加的（`command: kotone.call` + `say` 叫伙伴带一句话、`automation` 运行一条自动化，可选 `press: hold` 按住，ADR 063）。界面上不说“命令” | `hotkeys.bindings`；旧字段（`hotkey.key`、`channelCycleHotkey`……、`quickMessages`）是它的镜像 | command / hotkey table |
| 主会话 | 玩家唯一看得到的对话，语音和打字共用一段、共用一小套马上出结果的工具。界面上就叫“对话” | `kotone_agent::catalog::main_offers` | main conversation |
| 后台的事 | 主会话交出去的慢的、多步的事，聊天里是一张卡片。代码里叫子代理，界面上不这么说 | `agent.start`、`Subagent`、`kotone_agent::subagents`；它能用的命令和文件工具在 `kotone-exec` | background task |

## 语音和听

| 中文 / English | 代码名 | 含义与边界 |
| --- | --- | --- |
| 呼叫 / Call | `assistant_call`、`call_hotkey()`、`HK_ASSISTANT`、`call.rs` | 叫她听你说。触发：呼叫键、唤醒词、聊天页的呼叫按钮、快捷指令。默认呼叫键 `Ctrl+Backquote`（`DEFAULT_CALL_HOTKEY`）；新装的方式是自动（`CallMode::Auto`） |
| 语音输入法 / Voice input | `plugins/voice-input`、`Orchestrator`、`hotkey.key` | 说话，原话打进游戏聊天框，不经过她。默认键 `CapsLock`、按住说话。现在是一个插件，自己管文字处理、游戏方案、频道和自带的自动化 |
| 停下 / Stop | `kotone_core::stop`、`stop::stop_everything`、`automationStopHotkey` | 停掉一切正在碰玩家的事（ADR 062 的七件，照顺序）：说话队列清空、输入锁收回、自动化（运行中的全停，等待中绑了游戏窗口的取消，等待中的提醒留着）、她这一轮和后台的事、正在发的游戏聊天。标了“玩家开的”（`player_started`：玩家刚在插件页面上点了、或她处理玩家亲口的话时开的，宿主核对；同传 `agent.start` 带 `playerStarted`、音乐 `Host::mark_player_started`）的不停。外部 Agent 正在进行的调用返回 `STOPPED_BY_PLAYER`，总线发 `kotone.stopped`；正在执行的插件入口回调取消、插件的 `stop` 钩子调一遍（ADR 062 第 3 期） |
| 加载 / 卸下 / Load / Unload | `hearing::load` / `hearing::unload`（工具 `hearing.load` / `hearing.unload`）、`ui.autoStart` | 只和本地语音识别有关：把本地识别模型加载进内存 / 释放。托盘写“加载 / 卸下本地识别”；设置页的按钮这一期照旧写“启动 / 停止本地语音识别”（ADR 056 第 1 期）；启停的热键 ADR 063 第 2 期删了，只在托盘和「设置 → 模型」里点 |
| 听 / Hearing | `kotone_stt::hearing::Hearing`、`HearingStatus`、`LocalModelPhase`、`foundation/hearing/` | 地基的“听”（ADR 056）：麦克风、识别引擎注册表、识别会话。`ready` = 现在能听（在线识别有 Key / 本地模型加载了），呼叫、唤醒、追问、同传都只问它；`LocalModelPhase`（unloaded → loading → loaded → unloading）只描述本地模型，不管热键（热键一直登记着，没就绪时要听的键照常传给游戏、按了提示）。`HearingStatus.asrLocal` 区分本地 / 在线。以前叫“运行时”（`RuntimePhase`） |
| 识别会话 / Session | `Orchestrator`、`OrchestratorState`、`SttSession` | 一次采音、识别、处理和交付。取消后的迟到结果不能再交付 |
| 交互模式 / Interaction mode | `InteractionMode`、`HotkeyMode`、`VoiceKeyMode` | 语音输入怎样开始、结束、直接发还是预览。配置值 `push-to-talk`（按住说话）、`dictation`（录音笔，先只读预览再确认）、`one-shot`（说一句就走）、`solo`（一直听）。`HotkeyMode` 只说按住还是点按 |
| 助手交互模式 / Assistant interaction mode | `AssistantInteractionMode`、`assistant.interactionMode` | 0.1.x 提醒助手留下的兼容字段，只为旧版本能读保留，不要再用。呼叫以后怎么听看 `assistant.callMode` |
| 识别引擎 / STT engine | `SttEngine`、`EngineRegistry`、`engineId` | 执行识别的适配器，例如 `sherpa-streaming`、`sherpa-offline`。不是模型家族；旧 `sherpa-onnx-*` ID 只是兼容别名 |
| 模型 / Model | `ModelInfo`、`MultiFileModel`、`modelId`、`ModelRecipe` | 具体权重或在线服务条目及其加载配方。X-ASR、SenseVoice、FunASR-Nano 是模型；几个模型可以共用一个引擎 |
| 流式与本地 / Streaming and local | `ModelIo`、`EngineCapabilities` | `ModelIo::Offline` 表示非流式，`EngineCapabilities.offline` 表示不用远程服务，两者不混用 |
| 游戏配置 / Game profile | `GameProfile`、`ProfileChannel` | 前台程序匹配、聊天打开 / 发送键、频道、前缀、热词。不是 API 连接，也不是全局设置 |
| 后处理流水线 / Post-processing pipeline | `PostProcessPipeline`、`PipelineStepConfig`、`TextProcessor` | 有序的文字处理步骤（屏蔽词、润色、翻译）；`required` 失败就不交付，`best-effort` 失败保留上一步的字继续 |
| 识别原文与待交付文本 / Recognized and ready text | `RecognizedText`、`ReadyText` | 原文来自识别；待交付文本经过后处理。评测用识别原文 |
| 评测目标 / Evaluation target | `EvalTarget` | `engineId + modelId + sessionConfig` 的快照，见 [评测手册](eval-playbook.md) |
| 语音活动检测 / VAD | `Vad`、`VadConfig` | 找语音区间、静音判停、裁剪音频；不是语音转文字模型 |
| 语音合成 / Text to speech | `SpeechOutput`、`SpeechRequest`、`SpeechVoice` | 把字念出来：系统语音、Kokoro 本地、DeepSeek 等在线服务 |
| 弹幕 / Danmaku | `DeliveryKind::Danmaku`、`DanmakuPresentation`、输出 `danmaku`（程序里的 `danmaku()`，以前叫 `toast()`） | 从右往左滑的单行桌面文字，窗口透明、点击穿透；不保证盖得住独占全屏的游戏 |
| 提醒 / Reminder | `Reminder`、`ReminderIntent`、`schedule_reminder`、`automation::reminder_source` | “晚一会儿开始、只说一句”的自动化程序，本机保存，Kotone 开着时调度；不是系统闹钟 |
| 连接 / Connection | `Connection`、`connectionId`、`ResolvedConnection` | 服务地址、协议、模型和 Key 的引用。Key 单独存，不进配置导出和诊断包 |

## 本机工具服务

| 中文 / English | 代码名 | 含义与边界 |
| --- | --- | --- |
| 工具服务 / Tool service | `kotone-tools`、`toolService.enabled` | 桌面实例托管、默认关闭的 loopback HTTP 服务，给外部 Agent 调本机工具；独立于语音识别运行时 |
| 描述文件 / Descriptor | `Descriptor`、`tool-service-s<会话>.json` | 当前用户、当前 Windows 会话私有的发现文件：协议版本、实例 ID、PID、地址、会话凭证 |
| 能力清单 / Capabilities | `system.capabilities`、`GET /v1/capabilities` | 本实例真实实现的工具和它们的 schema、就绪状态、限制 |
| 窗口引用 / Window reference | `windowId`、`WindowIdentity` | 不透明 ID，绑定窗口句柄、PID 和进程创建时间，只在发它的实例里有效 |
| 前台可见客户区捕获 | `gdi-screen-foreground-client` | 目标在前台时复制它客户区里屏幕已合成的像素；盖在上面的窗口一起截进来，后台、最小化、隐藏窗口不支持，独占全屏可能是黑图 |
| 产物 / Artifact | `artifactId`、`ArtifactStore` | 不可变的内存 PNG 和元数据（SHA-256、尺寸、TTL、父 / 根产物、到根图的变换） |
| 帧 / Frame | `frameId` | 一次采集的标识；不同帧的坐标不能混用 |
| 预处理 / Preprocess | `image.preprocess` | 显式的缩放、灰度、反色、自动对比度、阈值，生成新产物；不是 OCR 必须的前一步 |
| 根变换 / Root transform | `rootTransform` | `rootPoint = offset + scale × point`：把派生产物里的像素映射回原始捕获 |
| OCR 后端 / OCR backend | `OcrBackend`、`local-ppocrv5-korean`、`deepseek-ocr` | 可插拔的文字识别，显式选择、互不降级；本地不外发，在线只上传所选图像 |
| 文字观测 / Observation | `observations[]`、`granularity` | OCR 返回的一段原文和它的几何（`line` / `block` / `page`） |
| 跟踪会话 / Tracking session | `chat.track.*` | 调用方命名的聊天跟踪状态；有容量和空闲 TTL |
| 消息 ID 与修订 | `messageId`、`revision` | 一行可见文字在代际内的稳定身份；OCR 改字时 ID 不变、revision + 1 |
| 代际 / Generation | `generation`、`chat.track.reset` | 新对局、重连、换区域等边界；重置后旧游标失效 |
| 游标 / Cursor | `cursor`、`newSince` | 聊天跟踪的读取位置，和对外事件流的游标是两回事 |
| 用户请求 / User request | `user.request`、`AgentRequests`、`areq_…` | `assistant.route = agent` 时玩家经 Kotone 发给外部 Agent 的原话；pending → claimed → replied / expired，十分钟有效 |
| 助手去向 / Assistant route | `AssistantRoute`、`assistant.route` | 呼叫的话交给谁：`reminders`（默认，交给她；旧值名字沿用）或 `agent` |
| 领取 / Claim | `agent.request.claim` | 外部 Agent 处理用户请求前声明归属，保证一条请求只处理一次 |
| Agent 回复 / Agent reply | `say`（和她、自动化同一份参数 `text`、`urgency`、`expires`、`fallback`，ADR 061）、`danmaku`、`card`、`deliveryId` | 外部 Agent 经 Kotone 对玩家说一句、出弹幕、放一张卡片（和她、自动化是同一套输出）；`say` 的结果以 `say.delivered` / `say.failed` 事件给出 |
| 桌面宿主 / App host | `AppHost`、`DesktopHost` | 工具服务调用应用级能力的端口；`kotone-tools` 不依赖 Tauri |
| 后台启动 / Background launch | `--background`、`kotone-cli app launch` | 只驻留托盘、不开窗口、不抢焦点，也不弹 UAC |
