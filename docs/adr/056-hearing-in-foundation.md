# ADR 056：“听”归地基，删掉语音输入，自动化能“听一句”

落在：**地基**（听和看）。把语音识别从语音输入的流水线里拆出来，变成呼叫、唤醒、同传和以后的语音输入都用的一份公共设施；然后删掉语音输入插件和它的悬浮条（待办 7 的前半），最后补上“听一句”这个能力。

状态：已采纳（2026-11-29）· 第 2 步第 1 期 · 依赖：ADR 055 · 第 4 期依赖 ADR 058、063

## 玩家能看到什么变化

- 呼叫键、唤醒词、通话、聊天页的呼叫按钮照常能用。
- **CapsLock 按住说话暂时没有了**，语音输入页、识别记录页和屏幕上的输入条也不见了。它们在第 4 步重写回来（ADR 070），0.2.0 正式版里都在。
- 用本地识别时，托盘里的“启动 / 停止本地语音识别”改叫“加载 / 卸下本地识别”。用在线识别的玩家托盘里本来就没有这一项。
- 0.1.x 升上来、一直只用语音输入的玩家，不再有单独的“只用语音输入”样子（侧栏写“游戏适配”、角色页只有三个分页）；0.2.0 起大家看到的是同一个 Kotone（ADR 072）。

## 现状（照代码核实，2026-11-29）

- **“运行时”其实是语音输入的编排器。** `runtime.rs`（977 行）的启动依次做：检查模型 → 把模型载入内存（`engine.warmup`，`:647-654`）→ 打开识别入口（`activate_runtime_settings`，`:711-713`）→ 注册主键和所有要听的热键（`:715-723`）→ 显示输入条（`:729-758`）→ 进 Running。停止反过来，还会卸载全部引擎（`:836-844`）。
- **呼叫和唤醒拴在 Running 上。** `call.rs:102-108` 不在 Running 就不接通；`wake.rs:267-291` 只在 Running 时监听；呼叫、唤醒、追问、语音提问都走 `orchestrator` 的同一个入口开关（`orchestrator/mod.rs:140,333-360`，关着时报“运行时已停止”）。快捷指令也只在 Running 时登记（`hotkey_run.rs:73-77`）。
- **在线识别打开 Kotone 就自动启动**（`runtime.rs:375-377`，`lib.rs:429-436`），它的 `warmup` 是空的；本地模型要开了 `ui.autoStart` 或手动启动才加载。在线识别不许手动停（`:479-481`、`tool_service.rs:184-194`）。
- **识别会话不在插件里**，在 `kotone-core/src/orchestrator/`（10 个文件，3195 行）。语音输入插件只实现了 `AfterHearing`（“听到以后”的缝，`plugins/voice-input/src/lib.rs:273-295`）。同一个编排器用 `SessionPurpose::Assistant` / `::Dictation` 区分呼叫和说话。
- **依赖 Running 或运行时的地方**：外壳里 19 个文件，包括 `call.rs`、`wake.rs`、`hotkey.rs`（`:299-327,408-447,548-553`）、`voice_listen.rs:115-130`（同传用本地模型时先启动运行时）、`tray.rs`、`assistant.rs:1449-1473`、`agent/context.rs:208-223`。工具 `runtime.status/start/stop`（`kotone-tools/src/catalog.rs:31-33`），伙伴能用 `runtime.status`。
- **删掉语音输入会断的**：
  - Cargo：根 `Cargo.toml:29`、`apps/desktop/src-tauri/Cargo.toml:34`、`kotone-cli/Cargo.toml:28`（`listen` 子命令）、`kotone-core/Cargo.toml:26`（测试 `tests/orchestrator.rs`，3836 行；锚点没写到这一条）。
  - 本体里写死的语音输入部分：`hotkey_bindings.rs:35-105`（命令常量、旧字段对照）、桌面 `hotkey.rs:29-41,342-363,462-466,511`、`capture/trial.rs:31`、`runtime_cmd.rs:45-70`（试说、确认发送）、`settings_guide.rs:100-124`、`remote_plugins.rs:1115`。
  - 只给语音输入用的设置字段 11 个（`settings.rs:30,62,66,77-89,112,124,127,139,377`）。
  - 前端 18 个文件，桌面 e2e 有 24 个 spec 引用它。
- **“只用语音输入”的老用户模式**：`LegacyUpgrade` / `voice_input_only()`（`settings.rs:337-363`），Rust 里 27 处、15 个文件；前端 `legacyVoiceOnly`、`usesLegacyVoiceInput`（11 个文件），3 个 e2e spec。
- **现成的“听一句”没有。** 最接近的是 `voice_ask::ask`（先说问题再听，返回文字，`voice_ask.rs:88-150`），它靠截下伙伴入口收到的那句话实现。

## 设计

### “听”是一份公共设施，不是一个能启停的流水线

`kotone-stt` 里新增 `Hearing`（地基·听），拥有麦克风、识别引擎注册表和识别会话（编排器从 `kotone-core` 搬进来）。它对外只有两件事：

1. **就绪状态**：在线识别有 Key 就一直就绪；本地模型“加载以后”就绪。锚点说本地模型要先加载才能用，所以保留“加载 / 卸下”这一步，但它**只管模型在不在内存里**：
   - 不再注册热键（热键一直登记着，归 ADR 063 的热键表）；
   - 不再显示输入条（输入条删掉）；
   - 不再有“入口开关”。呼叫、唤醒、同传都只问 `Hearing::ready()`，没就绪时呼叫键照旧给出“先加载本地识别”的提示。
2. **听**：
   - `listen_once(请求)`：听一句，返回文字（第 4 期，见下）；
   - `listen_app(程序)`：录某个程序的声音、切句、识别，一句一句交出来（现在的 `voice_listen.rs` 原样搬进来，同传和伙伴的“耳朵”都用它，ADR 071 在上面重做同传）；
   - 唤醒词监听（`wake.rs` 搬进 `foundation/hearing/`，条件从“Running 且开了唤醒”改成“就绪且开了唤醒”）。

`RuntimePhase`（stopped → starting → running → stopping）改名 `LocalModelPhase`，只描述本地模型的加载。工具 `runtime.status/start/stop` 改成 `hearing.status/load/unload`（名字进 ADR 058 的能力目录）。对外事件 `runtime.phase` 改成 `hearing.status`。

### 删掉语音输入

整块删掉，不留兼容开关：

- `plugins/voice-input/` 整个目录、外壳的 `overlay.rs`、`overlay_window.rs`、`history_cmd.rs`、`runtime_cmd.rs` 里的试说和确认发送（同一个文件里运行时的三个命令留下改名）、前端 `routes/overlay/`、`OverlayBar.svelte`、`tauri.conf.json` 里的 overlay 窗口。
- 编排器里的 `SessionPurpose::Dictation` 和 `AfterHearing` 缝。ADR 070 重写语音输入时不用这条缝，改用“听一句”。
- 本体里写死的 `voice-input.*` 命令、`HK_HINT_VOICE_INPUT`、主键 `MAIN_ID`、旧字段对照表里语音输入那几行。
- 只给语音输入用的 11 个设置字段：代码里不再读写；配置文件里留着的值由 ADR 072 在升级时处理（能搬的搬进新的语音输入插件，其余丢掉）。
- `kotone-cli listen` 改成调 `Hearing::listen_once`，不再依赖插件；`kotone-core/tests/orchestrator.rs` 跟着编排器搬进 `kotone-stt`，用测试里的假“听到以后”代替语音输入插件。
- **`kotone-core::history`、`kotone-core::postprocess`、`kotone-postprocess` 这一步不删**：它们是文字处理和识别记录，ADR 070 把它们搬进新的语音输入插件。这段时间里 `postprocess.*` 工具照常能用。

### 删掉“只用语音输入”的老用户模式

语音输入插件没了，这个模式就没有意义。删掉 `LegacyUpgrade`、`voice_input_only()` 和前端的 `legacyVoiceOnly` / `usesLegacyVoiceInput`。0.1.x 升上来的玩家怎么办由 ADR 072 定（锚点：不单独处理，0.2.0 带着重写好的语音输入一起发）。

### “听一句”（第 4 期）

给自动化用的能力，也是 ADR 070 语音输入的第一步：

```
listen("release" | "silence" | "again" | "auto", { timeout = 秒, hotwords = {…} }) → { text, cancelled, durationMs, reason }
```

- 第一个参数是方式，不写是 `"silence"`。（`until` 是 Lua 的关键字，`listen{until = …}` 是语法错误，所以方式直接写成第一个参数。✅ 玩家 2026-12-01 定）
- `"release"`：热键按住期间一直听，松开结束（要 ADR 063 的按住 / 松开）。`"silence"`：说完自动停（说一句就走）。`"again"`：再按一次同一个键结束（录音笔）。`"auto"`：点一下照“说一句就走”，按住超过一会儿照“按住说话”——现在呼叫键的“自动”方式（`VoiceKeyMode::Auto`、`hotkey_options::auto_release_ends`）的判断原样搬进来。`"release"` / `"again"` / `"auto"` 要热键触发（`"release"` 要按住的热键），否则程序出错。
- 听的进度（在听、音量、边说边出字）由地基直接画在伙伴的悬浮窗里，不经过脚本（锚点“悬浮条并进伙伴的悬浮窗”）。悬浮窗上写明是谁在听（“自动化：语音输入”）。
- 和呼叫抢麦克风时（✅ 玩家 2026-12-01 定）：
  - 伙伴的会话在进行，`listen` 等它结束再听；玩家按着呼叫键时，`listen` 直接返回 `cancelled`。
  - **呼叫优先**：自动化在听时玩家按呼叫键（或点呼叫按钮），取消自动化这一句（返回 `cancelled`），照常开伙伴的会话。自动化在听时唤醒词不接。
  - 没有热键的 `listen`（定时、游戏事件触发的，▶ 手动运行、伙伴或外部 Agent 运行的）等说话队列空了再开麦，不掐伙伴正在说的话；热键触发的照呼叫键那样，开麦就掐。
- 权限：读麦克风算“只读”。不另加限制，但“谁在听”一定显示在悬浮窗上（锚点：谁在听都显示在这同一个地方）；游戏独占全屏或演示模式时悬浮窗不出来，退回弹幕提示“自动化在听”（✅ 玩家 2026-12-01 定，代码待做）；第三方插件带的自动化要用 `listen`，装插件的弹窗里列出来（ADR 067）。
- 名字和参数登记进 ADR 058 的能力目录，Lua 里是全局函数 `listen(…)`。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-core/src/orchestrator/`、`interaction.rs`、`vad.rs`、`audio.rs`、`stt.rs`、`runtime.rs`、`eval.rs` | `kotone-stt/src/hearing/` 等（`kotone-core` 里只留端口类型的话也搬过去） |
| `foundation/runtime.rs`、`wake.rs`、`voice_listen.rs` | `foundation/hearing/{mod,wake,app_audio}.rs` |
| `plugins/voice-input/`、`overlay.rs`、`overlay_window.rs`、`history_cmd.rs` | 删除 |
| `runtime_cmd.rs` | 试说（`voice_input_trial`）、确认发送（`confirm_send`）删掉；`get_runtime_status` / `start_runtime` / `stop_runtime` 改名 `hearing_status` / `hearing_load` / `hearing_unload`，进 `foundation/hearing/commands.rs` |
| `kotone-core/tests/orchestrator.rs` | `kotone-stt/tests/hearing.rs` |

## 分几期

1. **拆出“听”**：编排器搬进 `kotone-stt`，加 `Hearing`；呼叫、唤醒、追问、同传改问 `ready()`；热键注册从运行时里挪出来（一直登记）；托盘和工具改名。语音输入这时还在，挂在 `AfterHearing` 上照常工作。
2. **删语音输入**：照上面的清单删；e2e 里引用语音输入的 24 个 spec 改掉或删掉。
3. **删老用户模式**。
4. **“听一句”**：在 ADR 058 的能力目录和 ADR 063 的按住 / 松开做好以后做。

## 怎么验收

- 第 1 期以后：在线识别下打开 Kotone 不按任何按钮，呼叫键、唤醒词、聊天页呼叫按钮都能接通；本地识别下，没加载时按呼叫键有提示，加载后能接通；“卸下”以后内存回落。语音输入照常（这一期它还在）。
- 第 2 期以后：`cargo tree -i kotone-plugin-voice-input` 找不到；`grep -r voice.input crates/ apps/` 只剩 ADR 070 要用的 `history` / `postprocess`；呼叫、唤醒、同传的 e2e 和真机都过。
- 第 4 期以后：一条热键触发的自动化 `local t = listen("release"); log(t.text)`，按住说话、松开后日志里有原话，悬浮窗显示“自动化：……在听”。

## 风险

- **呼叫和唤醒回归**：这是第 2 步里最容易出事的一期，呼叫键现在的五种方式（自动 / 按住说话 / 说一句就走 / 录音笔 / 一直听，`VoiceKeyMode`）都要在真机上过一遍。所以拆“听”和删语音输入分成两期，第 1 期结束时语音输入还在，出了问题能对比。
- **本地模型常驻内存**：以前停止运行时会卸模型，现在只有“卸下”和换成在线识别会（在线识别时托盘里没有“卸下”，不卸的话模型一直占着内存。✅ 玩家 2026-12-01 定）。默认行为不变（打开 Kotone 时不加载本地模型，除非开了“打开 Kotone 时加载”），只是不再因为“停止语音输入”而顺带卸掉。
- **第 2 步到第 4 步之间没有语音输入**：只在开发分支上，不发给玩家（锚点：8 件全部做完再发）。

## 施工后修订（玩家 2026-12-05 定，第 11g 期）

玩家定的 1 上半（第 4 步小结；锚点第二层“听和看”已写“OCR 统一调度：同窗口短窗帧复用、限并发按需运行、无插件调用即零开销”）。这一页讲的是“听”，“看”这一半补在这里，原来的决定文字不改：

1. **短窗帧复用**：Kotone 自己的取景（`foundation/screen.rs` 的 `view`：游戏会话、`game.look`、自动化的看屏幕和 `ocr()`、插件截字、开口那一刻、读游戏聊天）都经同一个帧缓存。同一个前台窗口、窗口现在的客户区和取景和截到的那一帧自己的一样（第三批复审后照实写：比的是客户区和取景，身份用查到的那一份）、离上一次截不到 200 毫秒（`FRAME_REUSE`），就给上一帧的副本，各自裁自己那块；换了窗口、尺寸或位置变了、不在前台了、过了时窗、Kotone 自己发了按键鼠标（`computer::session::WindowsInject`），就重新截。同时来的只截一次（排在截屏那把锁后面，轮到时先看前一个刚截的）；截屏时不拿着留帧的那把锁，Kotone 发按键鼠标只给锁外的代数加一、不等任何锁（第三批审查），截屏过程中发了按键的话截完的那一帧不留；复用时比的是截到的那一帧自己的客户区和取景。截失败的不留。外部 Agent 的 `screen.capture` 不经它（照旧严格、每次真截）。
2. **本地识别排一个队**（`foundation/ocr_queue.rs`）：本地包的后端都套着它，谁调都一样（她、自动化、插件、外部 Agent 的 `ocr.recognize`）。同一时间只跑一次（ONNX Runtime 一次已经用 4 个线程），轮到的那一次在调用线程上用“低于正常”的优先级；排着的最多 4 个，再来就丢掉等得最久的那个（它拿到“忙”，外部 Agent 那边是 `BUSY`、可以再试）；调用方取消或过了截止时间，排着的当场出队。每一路都能取消（第三批审查后接齐）：插件截字、`game.look`、读游戏聊天（含开口那一刻的预识别）是这次调用被丢下（她的这一轮被停、超时）时取消；例外是 `game.act` 做完后再看的那一眼，不单独取消：操作已经做完了，最多排一次识别（第三批复审：接这一次操作的停止标记的话，那个标记在看之前已经由收尾置位，这一眼一上来就是取消的），外部 Agent 的 `ocr.recognize` 照工具服务原来的取消，自动化的 `ocr()` 跟着程序的停止（排着时每 50 毫秒查一次）。在线识别不排这个队。
3. **零开销**：没人截、没人识别时什么都不做——没有常驻线程、没有循环；帧最多留 200 毫秒，到点由一个一次性的小线程放掉（不留大图）。
4. **不变的**：结果和格式（坐标照 ADR 074 的游戏窗口坐标）、截不到 Kotone 自己的覆盖层、只截前台窗口、管理员身份这些照旧；截屏的 API 和识别引擎、模型都没改。本地模型照旧第一次识别时载入、之后一直留在内存里（这一期不改，报告里写了现状和建议）。
