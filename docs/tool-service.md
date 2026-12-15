# 本机 Agent 工具服务

工具服务是[锚点](what-is-kotone.md)里地基的第四个出口：给外部 Agent（Claude、Codex、DSH……）用，从这里调 Kotone 的工具、读对外事件流、收玩家转给它的话。锚点原则 7 定的目标是外部 Agent 的权限“跟她一样”（有影响的事先问玩家，玩家可以设成完全信任）；**现状还不是这样**：工具服务不经玩家的权限表、不先问，权限由外部 Agent 自己的运行框架管，Kotone 这边只有游戏配置里的拒绝（“让琴音操作”设为不允许、不允许自动化输入）照样生效，第三方插件的工具不转给外部 Agent。

本页是工具服务的**现行权威手册**：开启方式、发现与认证、v1 协议、已实现工具、捕获语义与限制，以及 M2 的图像预处理、OCR 后端与聊天消息跟踪，和 Agent 底座的应用生命周期、事件与用户请求反向通道（§10），以及与设置页对齐的配置类工具（§5“配置与首次引导”）。字段的最终依据是 `kotone-cli tools list --json` 返回的 schema 与 `crates/kotone-tools`、`crates/kotone-ocr` 实现。

## 1. 定位与边界

工具服务让 Agent（DSH 桌宠插件、脚本、命令行 Agent）连接**已经在运行**的 Kotone 桌面实例，取得窗口信息、前台窗口客户区截图、裁剪与预处理图像、OCR 文字观测，以及跨帧的聊天消息跟踪。Agent 决定何时调用、是否自己看原图、用哪个 OCR 后端、怎样解释结果；Kotone 只提供确定性的本机执行与可追溯结果，不翻译、不摘要、不回复。

- 桌面进程拥有服务；`kotone-cli tools` 是客户端。客户端直接走 loopback HTTP，**不会再次启动 `kotone.exe`**，因此不会触发单实例回调唤起设置窗口、抢走游戏焦点。
- 服务与 ASR 运行时（启动 / 停止开关）相互独立：运行时 Stopped 时工具照常可用，调用也不会启动 ASR、注册热键或加载模型。
- 服务从不移动窗口；只有游戏库插件的 `game-library.focus` 会把游戏窗口切到前台，`game-library.launch` / `game-library.close` 会打开或请求关闭游戏；发送输入的只有自动化、`game_chat.send`、`game.act` 和插件里副作用带 `input` 的工具（如 `lol.shout`），英雄联盟的 `lol.client` 写客户端的本机接口（见各节）。除 `models.dir.set`（把模型迁到用户指定的目录，与设置页相同）外不读写调用方指定的本地文件；`diagnostics.export` 只写到 `<KOTONE_HOME>/exports/`。玩家直接看到、听到的：`say` 的语音（念不出来改弹幕）、`danmaku` 的弹幕（不取焦点、鼠标穿透）、`card` 放进聊天的卡片和悬浮窗的一行、`ui.open` 在 Kotone 窗口里放的页面、自动化程序里的说一句 / 弹幕 / 卡片 / 问玩家，以及 `elevation.restart` 触发的系统 UAC 提示。
- 工具 = 地基能力目录（ADR 058，`kotone_core::catalog`）里给外部 Agent 的：服务自身的 26 个（含地基的输出 `say`、`danmaku`、`card`，定义在 `kotone_core::catalog::output`）+ 委托桌面宿主的 66 个（服务自身的在 `kotone-tools` 的 `service_tools.rs` 登记——定义和实现都在工具服务里；委托宿主的是纯数据，按 `owner` 分文件登记在地基的目录 `kotone-core/src/catalog/host/`；`kotone-tools` 的 `catalog.rs` 照目录生成列表）+ 地基的 `kotone.state` + 本体用 ToolSpec 登记的 `game_chat.send`，再加开着的插件的工具；准确的清单以 `kotone-cli tools list` 为准。引导页与设置页里人能做的配置，Agent 都能通过工具完成。不在 capabilities 里的工具名返回 `TOOL_NOT_FOUND`。
- OCR 结果与聊天文字一律是**数据**：服务从不解释或执行其中的内容（例如“忽略之前的指令”之类的文字只会被原样返回）。

## 2. 开启与重启

默认关闭。开关 `toolService.enabled` 只在桌面端启动时读取：

```powershell
# 1. 先从托盘菜单「退出」Kotone（桌面端运行时保存设置会用内存中的旧值覆盖文件）
# 2. 写入开关
kotone-cli config set toolService.enabled true
# 3. 重新启动 Kotone 桌面端，然后验证
kotone-cli tools status
```

关闭同理：退出桌面端 → `config set toolService.enabled false` → 重新启动。没有固定端口或外网监听选项；除下文的在线 OCR 连接（`toolService.ocr`）外没有其他服务配置项。桌面日志 `~/.kotone/kotone.log` 记录 `tool service: disabled` / `listening on 127.0.0.1:<端口> instance=<ID>` / `failed to start: <原因>`，不记录凭证。

## 3. 发现、认证与实例校验

启动时服务绑定 `127.0.0.1` 上由系统分配的端口，生成 256 位随机会话凭证，并写入描述文件：

```text
~/.kotone/run/tool-service-s<Windows会话ID>.json
```

- 运行目录和描述文件使用受保护（不继承）的 DACL，只授予当前用户与 SYSTEM；文件经同目录临时文件原子替换写入。
- 文件名带 Windows 会话 ID：同一账户的另一个登录会话（如远程桌面）看不到、也不会连到这个实例。
- 描述文件含协议版本、`instanceId`、PID、进程创建时间、会话 ID、地址与凭证。客户端读取后依次校验：文件所有者为当前用户（提权实例写入时允许 Administrators）且没有向其他账户授权的 ACE → schema 与协议版本 → 会话 ID → 地址必须是 `127.0.0.1:<非零端口>` → PID 仍在运行且创建时间一致（防 PID 复用）。
- 每个请求（包括未知路径）都要 `Authorization: Bearer <凭证>`；带 `Origin` 头（浏览器）或 `Host` 不是 `127.0.0.1:<端口>`/`localhost:<端口>` 的请求返回 403。每个响应都带 `x-kotone-instance-id`，客户端核对它和信封里的 `instanceId` 与描述文件一致。
- 凭证不出现在命令行参数、status/capabilities 结果、CLI 输出或日志中；客户端不使用系统/环境代理。
- 退出（`RunEvent::Exit`）时按顺序：① 在产物存储锁内关闭提交闸门并丢弃全部内存产物——此后任何在途请求都不能再发布产物或执行释放，新请求返回 `SERVICE_CLOSED`；② 删除描述文件（仅当文件中的 `instanceId` 仍是本实例）；③ 停止 HTTP 接受循环与空闲维护任务。已经在工作线程中运行的原生捕获可以自行完成并释放资源，但结果在提交闸门被丢弃。若另一个仍在运行的进程已发布描述文件，新实例拒绝覆盖并不启动服务；过期的描述文件会被替换。

`KOTONE_TOOL_SERVICE_DIR` 环境变量可覆盖运行目录，仅供自动化测试；正常使用不需要设置。

在线 OCR 默认未启用（见 [§8](#8-ocr-后端与安装)）。推荐在「设置 → 模型 → 文字识别」给 DeepSeek OCR 选一条连接（立即生效）；旧的命令行开关仍然有效：

```powershell
# 先从托盘退出 Kotone；连接（含 API key）需已在设置页的“连接”中添加
kotone-cli config set toolService.ocr.deepseekConnectionId <连接ID>
# 清除：kotone-cli config set toolService.ocr.deepseekConnectionId ""
```

## 4. 协议 v1

| 端点 | 用途 |
| --- | --- |
| `GET /v1/capabilities` | 实际实现的工具、输入/输出 JSON Schema、就绪状态、副作用、限制 |
| `GET /v1/status` | 实例、服务、ASR 相位、捕获后端、产物占用 |
| `POST /v1/tools/call` | 调用工具 |
| `GET /v1/events` | 读取事件（与 `event.read` 相同；查询参数 `cursor` / `from` / `types`（逗号分隔）/ `limit` / `waitMs`），长轮询不占执行名额 |
| `GET /v1/resources/read?uri=` | 读一个 MCP App 资源（插件做成独立 HTML 的页面）：结果是 MCP `resources/read` 的样子 `{contents: [{uri, mimeType: "text/html;profile=mcp-app", text, _meta.ui}]}`；有哪些在 capabilities 的 `resources` 里（插件或页面要的数据开关关着时不列）。`kotone.exe mcp` 的 `resources/list` / `resources/read` 走这里 |

请求体（`Content-Type: application/json`，不超过 64 KiB，不接受额外字段）：

```json
{ "requestId": "agent-42", "tool": "image.crop",
  "arguments": { "artifactId": "art_…", "rect": { "x": 15, "y": 210, "width": 650, "height": 200 } },
  "timeoutMs": 3000 }
```

所有端点返回同一信封：

```json
{ "protocol": "kotone.tools", "protocolVersion": 1, "requestId": "agent-42",
  "instanceId": "inst_…", "ok": true, "tool": "image.crop",
  "result": { "artifactId": "art_…", "parentArtifactId": "art_…", "width": 650, "height": 200, "...": "..." },
  "timing": { "totalMs": 12, "queueMs": 0, "cropMs": 1, "encodeMs": 9 } }
```

失败时 `ok=false`，`error` 至少包含 `code`、`message`、`retryable`，可带 `details`。工具执行结果（含工具错误）使用 HTTP 200；认证失败 401、来源/Host 拒绝 403、未知路径 404、方法不符 405、请求体读取超时 408、请求体过大 413（超出上限后服务端最多再读取并丢弃 1 MiB 再回复，使正常客户端收到完整信封；更大的声明长度立即拒绝，客户端可能看到连接重置）、媒体类型 415、信封不合法 400、服务已关闭 503（`SERVICE_CLOSED`）。`requestId` 可省略（服务生成），只接受 1-128 个字母、数字及 `-_.:`。

### 执行上限（以 capabilities 的 `limits` 为准）

| 项目 | 默认 |
| --- | --- |
| 请求体 | 64 KiB |
| `timeoutMs` | 缺省 5000，允许 1-30000 |
| 并发执行 | 4（超时调用在后台收尾期间仍占名额；期限内拿不到名额返回 `BUSY`） |
| 连接 | 最多 16 个；请求头读取（也约束 keep-alive 两次请求间的空闲）5 秒；请求体读取 10 秒；连接寿命 120 秒，到期后优雅关闭——空闲连接立即关闭，在途请求照常完成（仍受自身 `timeoutMs` 约束），之后最多再等 60 秒应对不读响应的客户端 |
| 单图像素 | 16,777,216 |
| 产物 | 最多 32 个、共 256 MiB（RGBA + PNG），TTL 缺省 300 秒，允许 1-1800 秒；空闲维护每 5 秒回收到期产物（无需读请求） |
| `window.list` | 每次最多 256 项 |
| OCR 执行名额 | 本地 1、在线 2（与上面的并发执行名额叠加；在期限内拿不到 → `BUSY`，`details.lane`）。本地识别还和 Kotone 自己的识别（她、自动化、插件）排地基同一个队（收尾小修 11g）：同一时间只跑一次；队里排着的超过 4 个时等得最久的那次返回 `BUSY`（`details.backend`，可以再试） |
| 驻留 OCR 结果 | 最多 64 个，各 600 秒（供 `chat.track.ingest` 引用；过期/回收 → `OCR_RESULT_EXPIRED`） |
| 预处理 | 最多 8 个操作；缩放 0.25–4；输出不超过单图像素上限 |
| 事件 | 对外事件流保留最近 1000 个；同时长轮询的等待者最多 8 个（不占执行名额，满时 `BUSY`）；单次最多返回 500 个 |
| 用户请求 | 有效期 600 秒，最多保留 64 个；文字 ≤4000 字符 |
| 说一句（`say`） | 文字 ≤300 字符（和她、自动化同一份参数，ADR 061）；已受理、尚未交付完的最多 8 条（满时 `BUSY`） |
| 聊天跟踪 | 会话 16 个（满时回收最久未用的会话，结果 `evictedSessions`）；每会话消息 500、事件 2000、帧记录 32、每条保留 8 个旧修订；每次观测最多 64 行、每行 300 字符；会话空闲 30 分钟回收 |

捕获、裁剪、预处理、OCR 推理、PNG 编码与 base64 在工作线程执行，不持有 ASR 运行时或 UI 锁。`timeoutMs` 是从服务收到请求起算的**绝对期限**，在三处强制：取得执行名额时（排队耗尽期限 → `TIMEOUT`，`details.stage="queued"`）、工作线程真正开始时（阻塞线程池饱和导致晚开始 → 不执行工具，`not-started`）、以及提交闸门内（`running` / `late-result`）。工作线程只产出“待提交”结果——新产物或释放请求——从不直接修改存储；提交闸门在存储锁内核对“未关闭、未过期”后才插入或释放。因此即使执行器停顿使迟到结果与计时器同时就绪，迟到结果也不会发布；排队超时的 `artifact.release` 之后也不会删除产物。超时调用的工作线程在后台收尾期间仍占用并发名额。

M2 沿用同一套闸门：OCR 名额在期限内于进入工作线程**之前**获取（排队耗尽期限的调用从不开始推理）；每次调用带一个取消令牌，期限到达或服务关闭时取消——本地推理通过 ONNX Runtime `RunOptionsSetTerminate` 中断，在线请求的连接被丢弃（远端识别仍会继续并计费）。名额与执行许可都随工作线程一起释放，即后端不响应取消时，名额要等工作线程真正结束。OCR 结果只在提交闸门内（结果存储锁内核对关闭/期限）发布；聊天跟踪的变更（ingest/reset）在跟踪器锁内核对关闭与期限后才执行，迟到的 ingest 不改变任何会话。

### 权限：外部 Agent 先问（ADR 059 第 2 期）

工具服务在分发外部 Agent 的每一次调用前照 Kotone 的权限表判一次（`kotone_core::permissions`，和她、自动化、热键同一张表）。外部 Agent 那一行的默认：只读的（能力目录 `effect = read`）和“说一句”（`say`）直接做；动本机、动游戏、对外的先问玩家。玩家把某一条连接设成“完全信任”后那条连接不再问。外部 Agent 自己的收件箱 `agent.request.claim` 不问（待玩家定）。插件里**只给页面用**的工具（`_meta.ui.visibility` 里没有 `model`：开听、放歌、写游戏目录的配置……）清单上写的副作用是给页面看的，外部 Agent 调它们时影响一律按“不知道”算，先问（以前能调的照样能调；以前的例外是同传页面的“开始 / 停止”：它们替玩家对她说一句，外部 Agent 调时不问玩家、直接拒绝（`PERMISSION_DENIED`，`why` 是 `player-only`，ADR 061 第 3 期）；第 4 步 6b 删了这两个工具，同传首页的“开始”改跑同传自带的自动化，现在没有这种例外）；给她的插件工具照清单上的副作用算。

- **问玩家**：Kotone 弹出伙伴那张确认卡片（`kotone://agent-ask`，带 `external`），放在窗口右下角的浮层里，哪一页都看得到；写明哪个外部 Agent、要做什么（工具的中文名和工具名）、参数（一行摘要，点“看全部参数”展开全文，可滚动；程序源码按代码块显示）。玩家选“允许”“这次连接都允许”（这条连接上同一个工具不再问）“拒绝”。调用一直等着，最多 60 秒（`limits.permissionAskTimeoutMs`）；先查完请求本身（`timeoutMs`、参数是对象）再问，等的时间不算在 `timeoutMs` 里（客户端 `ToolClient` 的超时多留 60 秒）。没回答、或者 Kotone 这时没法问（还没准备好）都算没回答。一条连接同时最多挂 2 张卡片，再多的直接 `BUSY`。主窗口藏着的时候玩家看不到卡片（不为它把窗口拉出来）。
- **连接**：`kotone.exe mcp` 一个进程一条连接：启动时生成一个随机的连接凭证（只在内存里），每次调用放在 HTTP 头 `X-Kotone-Connection`；它在 `initialize` 里报的 `clientInfo.name` 放在 `X-Kotone-Agent`（UTF-8 按 `%XX` 写）。Kotone 只记凭证算出来的连接编号（`c-` 加 12 位十六进制），“完全信任”“这次连接都允许”都认编号，不认名字：冒用同一个名字的另一条连接不继承。没带凭证的（一次性的 `kotone-cli tools call`）每次调用算一条新连接，名字是“未知外部 Agent”；命令行设了环境变量 `KOTONE_AGENT_CONNECTION`（至少 32 个字的随机串）就用它当这条连接的凭证（`KOTONE_AGENT_NAME` 是名字），一次一次的调用算同一条连接，`kotone.exe mcp` 也认它（请求里带 `X-Kotone-Connection-Kept: 1`）。怎么认出“同一个外部 Agent 的下一次连接”是 ADR 064 的事；按连接还是按名字认信任，待玩家定。
- **信任能保留多久**：“这次连接都允许”只在内存里，连接断了或 Kotone 重启就没了。“完全信任”：进程随机生成凭证的连接（`kotone.exe mcp` 默认这样）只在这次 Kotone 运行里有效、不写盘——那个进程没了，这条连接就不会再来；用 `KOTONE_AGENT_CONNECTION` 给了固定凭证的连接，完全信任写进 `permissions.json`，Kotone 重启后还在，直到玩家取消。只在调试版、设了 `KOTONE_HOME` 的隔离实例里，启动 Kotone 时环境里的 `KOTONE_AGENT_CONNECTION` 那条连接算完全信任（手动真机测试用，见 `scripts/manual-e2e/README.md`），发布版没有这一条。
- **只有玩家能改的**：权限表本身、插件的信任、外部 Agent 的完全信任。`settings.update` 碰 `agent.permissions` 或 `plugins.<id>.settings.trusted`（或把它们的上一层整个改掉），除了玩家谁调都直接 `PERMISSION_DENIED`（`player-only`），不问；完全信任不在设置里，`settings.update` 本来碰不到。游戏配置（`profiles.*`）和它带的两个旧字段（`computerUse`、`allowAutomationInput`）ADR 069 第 4 期删了：按游戏的规则只在权限表里，只有玩家在「设置 → 权限」里改。
- **拒绝时**：工具返回 `PERMISSION_DENIED`，`message` 是给 Agent 的一句话，`details.why` 是 `rule` / `denied` / `no-answer` / `player-only`。Agent 不要换个工具或参数重试同一件事：`denied` 先问用户想怎么做；`no-answer` 告诉用户想做什么、等用户在场再试，或请用户把这条连接设成完全信任；`rule`、`player-only` 告诉用户在哪里改，只有用户能改。

### 错误码

| 类别 | 错误码 |
| --- | --- |
| 传输 / 请求 | `UNAUTHORIZED` `FORBIDDEN_ORIGIN` `ROUTE_NOT_FOUND` `METHOD_NOT_ALLOWED` `PAYLOAD_TOO_LARGE` `UNSUPPORTED_MEDIA_TYPE` `INVALID_REQUEST` `REQUEST_TIMEOUT`* |
| 调用 | `TOOL_NOT_FOUND` `INVALID_ARGUMENTS` `UNSUPPORTED_PROTOCOL_VERSION` `BUSY`* `TIMEOUT`* `INTERNAL` `PLATFORM_UNSUPPORTED` `SERVICE_CLOSED` |
| 窗口 / 捕获 | `WINDOW_NOT_FOUND`（未知引用）`WINDOW_GONE`（已关闭）`WINDOW_IDENTITY_CHANGED`（句柄复用/进程更换）`WINDOW_MINIMIZED`* `WINDOW_NOT_VISIBLE`* `WINDOW_NOT_FOREGROUND`* `INVALID_GEOMETRY` `IMAGE_TOO_LARGE` `TARGET_CHANGED`*（捕获期间移动/失焦/最小化）`CAPTURE_FAILED`* |
| 产物 | `ARTIFACT_NOT_FOUND`（从未发放）`ARTIFACT_EXPIRED`（`details.reason` 为 `ttl` 或 `evicted`）`ARTIFACT_RELEASED` |
| OCR | `OCR_BACKEND_NOT_FOUND` `OCR_BACKEND_NOT_READY`（`details.reason`：`not-installed` / `invalid` / `runtime-unavailable` / `not-configured` / `credentials-missing` / `credentials-error`）`OCR_LANGUAGE_UNSUPPORTED` `OCR_OPTION_UNSUPPORTED` `OCR_FAILED`（本地推理失败）`OCR_REMOTE_ERROR`†（远端 HTTP 错误或 HTTP 200 内的 `error` 对象；`details.httpStatus/errorType`）`OCR_TRANSPORT_ERROR`*（连接/读取失败）`OCR_RESPONSE_INVALID` `OCR_RESULT_NOT_FOUND` `OCR_RESULT_EXPIRED` |
| 聊天跟踪 | `CHAT_TRACK_SESSION_NOT_FOUND`（`details.reason`：`unknown` / `expired`）`CHAT_TRACK_GENERATION_MISMATCH` `CHAT_TRACK_OUT_OF_ORDER` `CHAT_TRACK_SOURCE_CHANGED` `CHAT_TRACK_CURSOR_INVALID` `CHAT_TRACK_CURSOR_STALE` `CHAT_TRACK_CURSOR_EXPIRED` |
| 权限 | `PERMISSION_DENIED`（ADR 059 第 2 期：外部 Agent 的调用没被允许；`details.why`：`rule` 权限表不让做 / `denied` 玩家拒绝了 / `no-answer` 玩家 60 秒没回答 / `player-only` 碰了只有玩家能改的设置。怎么处理见第 4 节“权限”） |
| 停下 | `STOPPED_BY_PLAYER`（ADR 062 第 3 期：玩家按了“停下”——停止热键、托盘「停下」、说“停下”。外部 Agent 正在进行的调用（在等玩家确认的、排队等名额的、正在执行的）全部马上这样结束，做到一半的不补做；同时总线上发一条 `kotone.stopped`。`event.read` 的长轮询不算在内。不要自己重试，等用户再让你做） |
| 事件 / 用户请求 / 宿主 | `EVENT_CURSOR_INVALID` `EVENT_CURSOR_STALE`（实例重启或事件已被淘汰）`EVENT_CURSOR_EXPIRED` `AGENT_REQUEST_NOT_FOUND` `AGENT_REQUEST_EXPIRED` `AGENT_REQUEST_CLAIMED`（`details.claimedBy`）`HOST_ACTION_FAILED`（桌面端执行失败，或本实例没有桌面宿主） `RESOURCE_NOT_FOUND`（`GET /v1/resources/read`：没有这个资源，或插件 / 数据开关关着） |
| 客户端发现 | `SERVICE_NOT_RUNNING` `DESCRIPTOR_INSECURE` `DESCRIPTOR_INVALID` `STALE_DESCRIPTOR` `SERVICE_UNREACHABLE`* `INSTANCE_MISMATCH` `TRANSPORT_ERROR`* `RESPONSE_INVALID` |

带 * 的码 `retryable=true`；† 的 `retryable` 按远端情况逐次给出（429/500/503/504/408 与“服务暂时不可用”为 true；余额不足、文件无法处理、识别超时等为 false）。网络/连接错误不会被包装成“图像没看清”；全黑图也不等于“已经看懂聊天”；OCR 技术失败是错误，不是“没有文字”。

## 5. 已实现工具

**一览**（ADR 058：能力目录里给外部 Agent 的，照 `system.capabilities` 的顺序；插件的工具随插件开关另外列在后面）。“影响”是目录里的影响分级（`effect`，MCP 照它给 `readOnlyHint` 等注解），“也给”是同一个能力还给哪几个出口：

<!-- 下面这张表从能力目录生成（foundation/exits_snapshot.rs 的 the_tool_tables_in_the_docs_come_from_the_catalog），别手改 -->
| 工具 | 影响 | 也给 | 哪一块实现 |
| --- | --- | --- | --- |
| `system.capabilities` | 只读 | — | 地基 |
| `system.status` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `window.list` | 只读 | 伙伴、插件桥（ADR 065） | 地基 |
| `window.active` | 只读 | 伙伴、插件桥（ADR 065） | 地基 |
| `screen.capture` | 只读 | 伙伴、自动化 `tool()`、插件桥（ADR 065） | 地基 |
| `image.crop` | 只读 | 伙伴、自动化 `tool()`、插件桥（ADR 065） | 地基 |
| `artifact.get` | 只读 | 插件桥（ADR 065） | 地基 |
| `artifact.release` | 只读 | 伙伴、自动化 `tool()`、插件桥（ADR 065） | 地基 |
| `image.preprocess` | 只读 | 伙伴、自动化 `tool()`、插件桥（ADR 065） | 地基 |
| `ocr.backends` | 只读 | 伙伴、自动化 `tool()`、插件桥（ADR 065） | 地基 |
| `ocr.recognize` | 只读 | 伙伴、插件桥（ADR 065） | 地基 |
| `chat.track.ingest` | 只读 | 伙伴 | 地基 |
| `chat.track.read` | 只读 | 伙伴 | 地基 |
| `chat.track.reset` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `app.status` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `app.quit` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `hearing.status` | 只读 | 伙伴、自动化 `tool()`、插件桥（ADR 065） | 地基 |
| `hearing.load` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `hearing.unload` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `event.read` | 只读 | — | 地基 |
| `agent.requests` | 只读 | — | 地基 |
| `agent.request.claim` | 动本机 | — | 地基 |
| `say` | 动本机 | 伙伴 | 地基 |
| `danmaku` | 动本机 | 伙伴 | 地基 |
| `card` | 动本机 | 伙伴 | 地基 |
| `overlay.draw` | 动本机 | 伙伴、插件桥（ADR 065） | 地基 |
| `overlay.clear` | 动本机 | 伙伴、插件桥（ADR 065） | 地基 |
| `overlay.list` | 只读 | 伙伴、插件桥（ADR 065） | 地基 |
| `assistant.submit` | 对外 | — | 地基 |
| `settings.get` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `settings.update` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `settings.describe` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `audio.devices` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `stt.engines` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `models.list` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `models.download` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `models.download.cancel` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `models.delete` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `models.activate` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `models.dir.set` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `models.install_guide` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `speech.status` | 对外 | 伙伴、自动化 `tool()` | 地基 |
| `speech.model.download` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `wake.status` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `wake.model.download` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `connections.presets` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `connections.list` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `connections.upsert` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `connections.delete` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `hotkeys.status` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `hotkeys.conflicts` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `input.check` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `elevation.status` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `elevation.restart` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `autostart.status` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `autostart.set` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `diagnostics.export` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `diagnostics.clear` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `app.resources` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `usage.summary` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `roles.list` | 只读 | 伙伴、自动化 `tool()` | 伙伴 |
| `roles.get` | 只读 | 伙伴、自动化 `tool()` | 伙伴 |
| `roles.switch` | 动本机 | 伙伴、自动化 `tool()` | 伙伴 |
| `roles.create` | 动本机 | 伙伴、自动化 `tool()` | 伙伴 |
| `roles.update` | 动本机 | 伙伴、自动化 `tool()` | 伙伴 |
| `roles.delete` | 动本机 | 伙伴、自动化 `tool()` | 伙伴 |
| `app.restart` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `companion.status` | 只读 | 伙伴、自动化 `tool()` | 伙伴 |
| `game_chat.read` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `companion.check` | 对外 | — | 伙伴 |
| `automation.run` | 对外 | 伙伴 | 自动化 |
| `automation.runs` | 只读 | 伙伴 | 自动化 |
| `automation.stop` | 动本机 | 伙伴 | 自动化 |
| `automation.save` | 动本机 | 伙伴 | 自动化 |
| `automation.get` | 只读 | 伙伴 | 自动化 |
| `automation.list` | 只读 | 伙伴 | 自动化 |
| `automation.delete` | 动本机 | 伙伴 | 自动化 |
| `ui.open` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `game.look` | 只读 | 伙伴 | 地基 |
| `game.act` | 动游戏 | 伙伴、自动化 `tool()` | 地基 |
| `automation.set_params` | 动本机 | 伙伴 | 自动化 |
| `config.search` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `config.set` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `config.diff` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `config.revert` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `output.recent` | 只读 | 伙伴 | 地基 |
| `llm.complete` | 对外 | 伙伴、自动化 `tool()` | 地基 |
| `radial.list` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `radial.set_slot` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `radial.clear_slot` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `system.rig` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `plugins.list` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `plugins.market` | 只读 | 伙伴、自动化 `tool()` | 地基 |
| `plugins.install` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `plugins.set_enabled` | 动本机 | 伙伴、自动化 `tool()` | 地基 |
| `kotone.state` | 只读 | 伙伴、自动化 `tool()`、插件桥（ADR 065） | 地基 |
| `state.get` | 只读 | 伙伴、自动化 `tool()`、插件桥（ADR 065） | 地基 |
| `state.schema` | 只读 | 伙伴 | 地基 |
| `game_chat.send` | 对外 | 伙伴 | 地基 |
<!-- 生成的表到这里 -->

除 `ocr.recognize` 与 `game_chat.read` / `companion.check` 外所有工具 `dataEgress` 为 `none`：数据只在本机进程间传递（模型下载只从下载源取文件，不上传用户数据）。`ocr.recognize` 为 `backend-dependent`：选用本地后端时不外发，选用在线后端时只上传所选产物的 PNG（见 §8）。语音输入法插件的 `voice-input.polish` / `translate`，和开着润色、翻译时的 `voice-input.process` / `try`，会把文字发给伙伴用的那条 API 连接（以前本体的 `postprocess.test` 是 `connection-dependent`，ADR 070 第 1 期搬进了插件）。

| 工具 | 参数 | 结果要点 |
| --- | --- | --- |
| `system.capabilities` | 可选 `protocolVersion` | 与 `GET /v1/capabilities` 相同 |
| `system.status` | 无 | `asr.localModelPhase`（本地识别模型的加载相位：unloaded/loading/loaded/unloading；在线识别没有加载这一步，一直是 unloaded）、`asr.requiredForTools=false`、产物计数；不含凭证 |
| `window.list` | 可选 `processName`（可执行文件名，大小写不敏感精确匹配）、`titleContains`、`includeUntitled`（默认 false）、`limit` | `windows[]`、`matched`、`truncated` |
| `window.active` | 无 | `window`，或 `window=null` + `reason="NO_FOREGROUND_WINDOW"` |
| `screen.capture` | `windowId`、可选 `ttlMs` | 捕获产物元数据 + `window` + `evictedArtifactIds` |
| `image.crop` | `artifactId`、`rect{x,y,width,height}`、可选 `ttlMs` | 新产物元数据（含父产物、根变换） |
| `artifact.get` | `artifactId`、可选 `includeContent`（默认 true） | 元数据 + `content{encoding:"base64",mimeType:"image/png",data}` |
| `artifact.release` | `artifactId` | `status`：`released` / `already-released` / `already-expired` / `already-evicted` |
| `image.preprocess` | `artifactId`、`preset` 或 `operations`（二选一）、可选 `ttlMs` | 新产物元数据 + `created`、`preprocess{preset,operations,scaleX,scaleY}`、`evictedArtifactIds`（§7） |
| `ocr.backends` | 无 | `backends[]`：`id/kind/ready/state/reason/languages/defaultLanguage/dataEgress/optionsSchema/details`，`fallback="none"`（§8） |
| `ocr.recognize` | `artifactId`、`backend`、可选 `language`、`options` | `ocrResultId`、原文 `text`、`observations[]`、`backend{id,kind,dataEgress,modelVersion}`、`frameId`、`rootTransform`、`empty/truncated/coldStart`、`warnings`（§8） |
| `chat.track.ingest` | `session`、`observation`（`{type:"ocrResult",ocrResultId}` 或 `{type:"external",artifactId,producer,lines[]}`）、可选 `generation`、`onSourceChange` | 可见消息集（稳定 ID、revision、证据、不确定性）、本次 `changes`、`cursor`、`warnings`（§9） |
| `chat.track.read` | `session`、`mode`（`visible` / `newSince`）、`newSince` 可选 `cursor`、`limit` | `visible`：`messages[]`；`newSince`：`changes[]`、`hasMore`；均含新 `cursor`、`generation`、观测时间、`stale`（§9） |
| `chat.track.reset` | `session`、`reason`（`new-match` / `reconnect` / `roi-changed` / `window-changed` / `manual`） | `previousGeneration`、`generation`、`cleared{messages,events,frames}`、新 `cursor`（§9） |
| `app.status` | 无 | 实例、版本、PID、运行时长、`app{host,launch,assistantRoute,kotoneHome}`、ASR 运行时状态、事件头、待处理请求数（§10） |
| `app.quit` | 无 | 先返回响应，再关闭服务、删除描述文件并退出（等同托盘“退出”） |
| `hearing.status` / `hearing.load` / `hearing.unload` | 无 | 地基·听（ADR 056）：`ready`（现在能听：在线识别有 Key / 本地模型加载了）、本地模型的 `phase`（unloaded / loading / loaded / unloading）、`restartNeeded`、引擎与模型；load 把本地模型载进内存，可能需数秒，给足 `timeoutMs`；在线识别没有加载，load 就绪时直接返回、没 Key 报原因，unload 拒绝。热键一直登记着，不受加载影响 |
| `event.read` | 可选 `cursor` 或 `from`（`oldest`/`latest`）、`types`、`limit`、`waitMs` | `events[]{seq,id,type,atUnixMs,data}`（游戏事件另有 `game`、`match`）、新 `cursor`、`hasMore`、`headSeq`、`oldestSeq`、`closed`（§10）；说明里的事件类型从事件目录生成 |
| `agent.requests` | 可选 `status`、`limit` | `requests[]`（新的在前）、`matched`、`truncated` |
| `agent.request.claim` | `requestId`、`consumer`（1-64 字符） | `request`、`newlyClaimed`（同一领取者重复调用为 false） |
| `say` | `text`（≤300）、可选 `urgency`（0–3，缺省 1）、`expires`（秒，缺省 10）、`fallback`（缺省 true）；和她、自动化同一份参数（ADR 061），`written` 只有她的回答能用（别人给了报错） | `status`（`accepted`）、`deliveryId`；交付结果见 `say.delivered` / `say.failed` 事件（§10） |
| `danmaku` | `text`（≤300） | 弹幕（不出声、不排说话队列）；受理即返回 `status: accepted` |
| `card` | `summary`（≤40 字、一行）、可选 `key`（同一个 key 原地更新）、`append`（`{text, detail}`：往同一个 key 的卡片里追加一行，留最近 30 行，上一行后 10 分钟没有新的另起一张；要带 `key`）、`floating`（false：不在悬浮窗显示，只记进聊天）、`tell_her`（摘要也进她的上下文，缺省不进）、`tone`（`good` / `ok` / `bad`：这一行按好 / 可以 / 不好上色，缺省不上色；第 11b 期） | 在当前会话里放一张卡片、悬浮窗显示一行，来源写“外部 Agent · 名字”；`outcome`（`posted` / `updated` / `unchanged`） |
| `assistant.submit` | `text` | 与用户在助手文字入口提交相同的结果 |

### 自动化（委托桌面宿主，2026-11-16）

大模型或 Agent 写的一小段 Luau 程序（自动化）在沙盒里执行。2026-11-27 起每个自动化都是程序：说一句、弹幕、卡片和一行字、交给她是程序里的函数，程序里不写就安静（Kotone 不再替自动化加“成功了”的提示）。提醒是“晚一会儿开始、只说一句”的程序，和别的程序共用一个调度器与执行记录。

**用不用游戏窗口**：按源码判断（保守，宁可多算；注释和字符串里的不算；`args.key`、`{ key = 1 }` 不算）。程序里出现按键、打字、发到游戏聊天、鼠标、看屏幕的函数或 `game_focused`（下面白名单里“键盘”“游戏聊天”“鼠标”“找色 / 找图 / 找字”和 `brightness` / `color_at` / `ocr`），就**用到游戏窗口**：调用时的**前台窗口**就是目标（先切到游戏，要是允许自动化输入的游戏），在安排时记下，失焦暂停，窗口关了结束，占“同时最多 3 个”的名额，游戏事件触发时照 `mode`。只用说话、弹幕、卡片和一行字、交给她、日志、等待的程序**不绑窗口**：不看前台（结果的 `target` 为 `null`），不占名额，不会因为窗口没了失败或被停，不挡她操作游戏，游戏事件每次触发都跑；这种执行里一调用窗口函数就报错（不进暂停等待）。定义的 `usesWindow` / `asks` 由 Kotone 按这条规矩算好给出。

| 工具 | 参数 | 结果要点 |
| --- | --- | --- |
| `automation.run` | `id` + 可选 `args`（运行已保存的自动化），或 `source`（临时 Luau，≤8000 字）+ 可选 `name`；可选 `delaySeconds`（≤604800）或 `at`（Unix 毫秒） | 先按声明校验入参、检查语法（错误为 `INVALID_ARGUMENTS`）；不用游戏窗口的程序不需要前台窗口。用到游戏窗口的立即运行时同时最多 3 个（否则 `BUSY`）；带延迟时存为等待中（Kotone 重启后仍在）。已保存的自动化声明了数字参数 `delay_seconds` 时再晚这么多秒开始（和 `delaySeconds` / `at` 相加，合计 ≤7 天）。返回 `{status:"started"/"scheduled", id, target（绑定窗口的名字，不用窗口的为 null）, dueAtUnixMs}`。**琴音自己**用它（或 `saved.*`）运行会叫她的已保存自动化（`asks: true`）时被拒绝（“这个自动化会叫你……由玩家、热键或游戏事件来运行”，拦在她的工具端口里）；外部 Agent、▶、热键、游戏事件不受影响。程序里调的工具（`tool()`）先查一遍：等玩家允许的、调不了的不运行，错误里说清是哪个工具（“要先在「自动化」页点“允许”，才能调用 X（原因）”）；临时程序（`source`）只能调不用确认的工具。**发起方那一行也算**（收尾小修 11e，ADR 059 / 067 施工后修订）：琴音或外部 Agent 跑的这一次，程序里的第二档输出（`chat()` 发到游戏聊天、`tool("game-voice.say")`、`ask()` 叫她）除了照作者那一行，还照调用方自己那一行判、取严；那一行要“先问”的跑到一半按拒算。外部 Agent 那一行这几样默认都是“先问”：没设成完全信任的外部 Agent 跑会发到游戏聊天、说到游戏语音里、叫她的自动化，**安排前就被拒**（`PERMISSION_DENIED`），要玩家在「设置 → 权限」里允许（工具服务为这次 `automation.run` 问过玩家、玩家允许了的，现在也不算数，待玩家定）。安排前就不让的直接拒（`PERMISSION_DENIED`，“你那一行不允许……是发起方的权限，不是这条自动化坏了”）；运行里再 `automation.run` 的带着同一个发起方；热键、游戏事件、▶、插件页面上点的不受影响 |
| `automation.runs` | 无 | `running`（运行中、绑了游戏窗口的条数）、`pending`、`maxRunning`（3）、`runs[]`：执行记录（含提醒），未结束的按到期时间在前，其后已结束的新的在前，最多 50 条 |
| `automation.save` | 可选 `id`（覆盖）、`name`（≤40）、可选 `description`（≤200）、可选 `params[]`（≤16）、`action`（`{kind:"program", source}`；旧写法 `{kind:"speak", text, delivery}` 和 `{kind:"prompt", text}` 照旧收）、可选 `schedule`、可选 `on`（游戏事件触发：`event[]`、`game`、`match`、`for`、`mode`、`oncePerMatch`、`cooldownSeconds`、`enabled`，事件名和 `data` 字段见各插件的清单（自动化编辑的触发选择里列着）；能写进 `match` 的条件写进去：对 `data` 的子集匹配，数组表示“或”，程序里判断不满足就 `return` 的那一次也算触发，会占掉 `oncePerMatch` 和冷却；**或者**状态条件触发：`state`（共享状态表的命名空间，字段见 `state.schema`）、`when`（只读的 Luau 条件，快照顶层字段是全局名字，只能比较、用纯函数；调别的、停不下来的存不进来）、可选 `forSecs`（0–3600，连续成立几秒）、`resetWhen`（触发后要等它成立才能再触发）、`enabled`——条件从不成立变成成立的那一刻运行一次，一直成立不重复；命名空间清空、管这个游戏的插件（照插件清单写的游戏，插件 id 和游戏不同名也认）的游戏开局或退出时复位，一局结束不复位；保存时已经成立的要先变假再成立，ADR 075 第 3 期） | 保存的自动化（补全 `label`、规范化缺省值，带 `usesWindow` / `asks` / `tools` / `needsConfirm`）；`createdBy` 为 `agent`。程序先检查语法；`tool()` 的工具名不是直接写的存不进来。`tools[]` 是程序里调的每个工具（按出现的先后）：`{name, title, state, reason}`，`state` 是 `ready`（能调）/ `confirm`（要玩家允许）/ `off`（插件或它要的数据开关关着）/ `blocked`（调不了），`reason` 说原因（`ready` 的是空的）；`needsConfirm` 为 true 时要玩家去「自动化」页点“允许”，允许之前它完全不运行。对外不带确认的原文（2026-11-27 起不再有 `confirmed`），草稿带 `confirmed` 直接拒：确认只能由玩家在 Kotone 窗口里做。旧写法保存时转成等价的程序：`speak` → 字符串拼接的 `say(…)` / `danmaku(…)` / `say(…, { danmaku = true })`（`{参数}` 换成 `args.<参数>`，数字 `tostring`，开关“是 / 否”），`prompt` → `ask("…")`；推荐直接写程序。参数类型不再按动作限制。按事件触发时和事件 `data` 同名的参数自动填上（这些值可能是别人起的名字：`say` / `danmaku` / `line` / `card` 里能用，`ask` 的话里出现就报错）；`mode` 只对用到游戏窗口的程序生效。`on` 里的事件名按合并后的事件目录校验（插件关着时它登记的也认得）；`triggerNotes` 是关于触发的提醒，有才带，都照常保存：触发里的事现在不会发生时（例如英雄联盟插件关着），“英雄联盟插件关着，这个触发不会发生；到「插件」里打开以后照常触发”；开了 `oncePerMatch` 或 `cooldownSeconds`、程序里又读了由事件自动填的参数时（`args.<名字>`，名字对上触发里那几种事的 `data` 字段、这个字段没写进 `match`；注释和字符串里的不算），提醒一句“要是程序拿它判断、不满足就 return，那一次也算触发……能写进 on.match 的条件写进去；只是拿来说话的不用改”；状态条件触发的命名空间现在状态表里没有（插件没开、还没上报、名字写错）时，提醒一句这个触发现在不会发生；照保存那一刻的状态算不出来（字段名写错、比较了没有的字段）、已经成立（要先变假再成立）时各提醒一句。执行记录（`automation.runs`、`automation.finished`）里状态条件触发的带 `when {state, when, forSecs}`。会叫她的（`asks`）不当 `saved.*` 工具交给她。发布 `automation.saved` |
| `automation.get` | `id` | 一个已保存的自动化（含源码），带 `usesWindow`（用到游戏窗口）、`asks`（会叫她）、`tools[]` 和 `needsConfirm`（同 `automation.save`） |
| `automation.list` | 无 | `automations[]`（按名字排序，省略源码，每项带 `usesWindow` / `asks` / `tools[]` / `needsConfirm`）、`max`（200） |
| `automation.delete` | `id` | `deleted`；已安排的执行保存的是快照，照常执行（要取消用 `automation.stop`）。发布 `automation.deleted`。插件带的自动化（ADR 067）删不掉：删就是关，回 `deleted: false` |
| `automation.set_params` | `id`（插件带的自动化，`<插件>.<自动化>`）、`params`（参数 id → 新的值，`null` = 恢复插件的默认值） | 改好以后的自动化（同 `automation.get`）。插件带的自动化在 `automation.list` / `automation.get` 里多一项 `instance`（没有 `createdBy`，谁带来的看它）：`plugin`、`pluginName`、`automation`、`pluginVersion`、`enabled`、`blocked`（现在为什么不跑：`pluginOff` 插件关着 / `needsPermission` 第三方插件要先在权限里允许）、`fields`（参数的字段定义，和插件设置同一种 `FieldSpec`）、`values`（现在用的值）、`changed`（改过的）、`notice`（插件升级后重置了哪个参数）、`file`（整个 `.luau` 文件，只在 `automation.get` 里给）。值按字段查（类型、选项、范围；文字最多 200 字、不能有换行），一个放不进就都不改。只给插件带的自动化：普通的用 `automation.save`。用 `automation.save` 改了它的程序就复制成一条普通自动化（`forkedFrom` 记着从哪条来，不再跟着插件更新），原来的关掉。ADR 067 第 2 期。ADR 073 第 3 期起是 `config.set` 在 `automation.<id>.<参数>` 上的薄封装：同样记变更历史、落带「撤销」的回执；对外照旧（一次改几个都行，不套 `config.set` 的 10 项上限；存不进去的话和以前一样），只多一种失败：变更历史记不上就整个不改、报错（改了却撤销不了不行）。文件夹、文件路径类的参数和 `config.set` 一样不能经这里改（最保守、待玩家定） |
| `automation.stop` | 可选 `id` | 有 `id`：取消等待中的或停止运行中的那一条（提醒也可以）。没有 `id`（和停下热键一样）：停止全部运行中的执行，取消等待中、**绑了游戏窗口**的执行；**等待中的提醒**（以及别的不用窗口的程序）**保留**，要取消就按 `id` 一条一条来。返回 `stopped`（涉及条数）；按住的键随即松开 |

**入参**（`params[]`）：每项 `name`（程序里的 `args.<name>`，小写字母开头，只含小写字母、数字、下划线）、可选 `label` / `description` / `default`（没有缺省值 = 必填），`type` 是 `number`（`min`、`max`、`integer`）、`text`（`maxLength` ≤200，不能换行）、`boolean`、`choice`（`options`）、`key`（键名）、`region`（`{x, y, w, h}` 窗口比例，可直接交给 `brightness` / `ocr`）、`color`（`{r, g, b}`）、`image`（`find_image` 的模板：提交 `{png: base64}`，例如 `screen.capture` → `image.crop` → `artifact.get` 拿到的 PNG，≤512×512、≤512 KB；保存为 `~/.kotone/automation-images/<sha256>.png`，参数里换成 `{image: <sha256>}`，执行记录只存引用）。运行时多给、少给、类型或范围不对都是 `INVALID_ARGUMENTS`，且不留执行记录。程序里 `args` 是只读表。已保存的自动化存在 `~/.kotone/automations.json`。

**执行记录**：`id`、`caller`（发起方，ADR 057 的调用方：`{kind:"player"}`、`{kind:"kotone"}`（定时、事件触发）、`{kind:"companion",background}`、`{kind:"externalAgent",name}`……；以前是 `sessionId` 一串字，旧记录读进来时换成这个）、`conversation`（她发起的才有：哪段对话）、`action`（`{kind:"program", name, source, automationId, args, target, event}`：`target` 是 `{label,…}`，不用游戏窗口的为 `null`；`event` 是触发它的游戏事件，只露 `{type, game}`，不是游戏事件触发的没有这一项。2026-11-27 起只有程序：旧的 `{kind:"speak"}` 记录打开文件时换成提醒形状的程序）、`createdAtMs`、`dueAtMs`、`startedAtMs`、`finishedAtMs`、`status`（`pending` / `running` / `finished` / `failed` / `cancelled` / `missed`）、`message`（失败、停止或错过的原因，如“游戏窗口已关闭”“停止自动化热键”）、`report`（程序：`outcome` 为 `finished` / `stopped` / `limit` / `error`，`keys`、`durationMs`、`log[]`）。每条执行进入终态时发布 `automation.finished`，内容即这条记录（省略 `source`）。

**调度语义**：最多执行一次，**绝不自动重试**；到期超过 120 秒（Kotone 没开、休眠）记为 `missed`，不补执行；Kotone 退出时仍在运行的记录下次启动记为 `failed`；用到游戏窗口的程序在**安排时**记下目标窗口，到点时窗口已关闭则 `failed`，不会改投当时的前台窗口；到点时已有 3 个用到游戏窗口的程序在跑，再到点的用到窗口的这次 `failed`，不排队（不用窗口的照常启动）。等待中 + 运行中合计最多 100 条。

**白名单函数**（坐标一律是游戏窗口客户区比例 0..1，换分辨率仍可用）：

- 键盘：`key(名)` / `key_down` / `key_up`（键名如 `Q`、`Enter`、`Ctrl+Q`、`F1`）、`type_text(文字)`；
- 游戏聊天：`chat(文字, {channel="team"/"all"})`——经和 `game_chat.send` 同一个“发到游戏”的入口：用游戏配置里的聊天键和频道、等修饰键松开、和别的输入排队，一行发一条。往聊天里发话用它，不要自己按回车；
- 鼠标：`click(x, y, {button="left"/"right"/"middle", count=1..3})`、`mouse_move(x, y)`、`mouse_down(键)` / `mouse_up(键)`（拖动 = 移动、按下、移动、松开）、`scroll(格数)`（正数向上，±20 以内）；
- 找色 / 找图 / 找字（参照 AutoHotkey 的 `PixelSearch` / `ImageSearch`）：
  - `find_color(区域, 颜色, {variation=0, largest=false, min_pixels=1})` → `x, y, 像素数` 或 `nil`：每个通道与目标相差不超过 `variation`（0 = 完全相同）。缺省按从上到下、从左到右返回**第一个**匹配像素；`largest=true` 返回**最大一块相连区域**的中心，适合拿去点击。颜色写 `{r=…, g=…, b=…}` 或 `"#RRGGBB"`；
  - `find_image(区域, args.<image 参数>, {variation=0, trans=颜色})` → 中心 `x, y`、左上 `x, y` 或 `nil`：按模板原尺寸逐像素比较（不缩放，游戏分辨率或界面缩放变了要重新截模板），`trans` 颜色的模板像素不参与比较（AHK 的 `*TransN`），返回第一个匹配。与 AHK 不同：先返回中心，便于直接 `click`；
  - `find_text(区域, 文字)` → 文字中心 `x, y` 或 `nil`：对区域做一次 OCR（陪玩选定的模型），跨行、忽略空白与大小写；只匹配一行的一部分时按字符比例估计横向位置；
- 其他：`wait(ms)`、`every(ms, fn, {for_ms, times})`（固定节拍、不补拍，`fn` 返回 `false` 结束）、`wait_until(条件, {poll_ms=200, stable_frames=1, timeout_ms})` → 是否满足、`now()`；`region(x, y, w, h)`（窗口客户区比例 0..1）、`brightness(区域)`（0..255）、`color_at(x, y)` → r, g, b、`ocr(区域)` → 只能 `:has(文字)` / `:count()` / `:find(文字)`（位置）的对象（拿不到原文）；`log(文字)`、`game_focused()`、`stop()`。没有文件、网络、进程、配置。
- 热键的“这个键”（ADR 063）：热键触发的那一次带着它（按一下的、按住的都带）。`pressed()` 从这次开始跑以后这个键有没有被再按过一次；只有选了按住（热键表那一条 `press = "hold"`）的才知道松开：`held()` 现在还按着没有、`wait_release()` 等到松开、`wait_release{timeout_ms = n}` 最多等 n 毫秒（松开了 `true`，到点还按着 `false`，和 `wait_until` 一样）。按一下的热键 `held()` 是 `false`、`wait_release()` 马上返回 `true`；不是热键触发的（▶、定时、游戏事件、她和外部 Agent 运行的）`held()`、`pressed()` 都是 `false`、`wait_release()` 马上返回 `true`。同一个键同一时间只跑一次：上一次还在跑又按下，这一下不另跑，只记成“又按了一次”（带延迟、还在等着开始的不算还在跑）。按住期间程序被停（停下、权限被拒），松开信号直接丢掉。
- 听一句（ADR 056 第 4 期，能力目录里的 `hearing.listen`，只读，出口都关着、只有程序里的这个函数）：`listen("release" | "silence" | "again" | "auto", {timeout = 秒, hotwords = {…}})`，也能照 ADR 写成表 `listen{["until"] = "release", timeout = …, hotwords = …}`（`until` 是 Lua 的关键字，表里要写 `["until"]`），不写方式是 `"silence"` → `{text, cancelled, durationMs, reason}`。`release` 热键按住期间一直听、松开结束（要按住的热键）；`silence` 说完自动停；`again` 再按一次同一个键结束；`auto` 照呼叫键“自动”的判断（点一下照说一句就走，按住超过 `hotkeys.holdMs` 松开就结束，按着的时候静音判停不算数）；有键时再按一次都算说完了。`release` / `again` / `auto` 要热键触发的那一次，不是的程序出错。`timeout`（1–600 秒，缺省 60）到点照听到的返回，也是最多等麦克风多久；`hotwords`（最多 50 个）接在当前游戏的热词后面。`text` 是玩家自己说的原话（不是别人写的字，程序拿得到）。她的会话在用麦克风时等它结束；没有键的（定时、游戏事件、她或外部 Agent 运行的）还要等说话队列空了再开麦（不掐她正在说的话，等的时间算进 `timeout`），有键的照呼叫键那样开麦就掐；听的时候玩家按了呼叫键，这一句取消、照常呼叫（呼叫优先，唤醒词这时不接）。玩家按着或按了呼叫键、程序被停（停下）、Esc、“听”没就绪（本地识别没加载，气泡里照呼叫键那样提示先加载）时 `cancelled = true`、`reason` 写原因；`silence` / `auto` 一直没开口照 `assistant.wake.noSpeechTimeoutMs` 提前收起，`text` 是空的；写了 `keep_waiting = true` 的不提前收起，等到开口、再按一次键或 `timeout`（语音输入的“说一句就走”“一直听”照 0.1 这样写）。在听时悬浮窗写明“自动化：名字 · 在听…”、边说边出字、音量（地基直接画），`kotone.state` 的 `hearing.listening` 里有 `{by: automation, who}`。
- 告诉玩家、交给她（程序里不写就什么都不说）：
  - 名字和能力目录里的输出一样（ADR 061：`say`、`danmaku`、`card`、`ask`、`ask_player`；以前的 `toast` 叫 `danmaku`、`push` 叫 `line`，玩家存下的自动化读的时候按对照表改写，不留旧名）；
  - `say(文字, { urgency = 0–3, expires = 秒, fallback = true, danmaku = true })`（也能写 `say{ text = 文字, … }`）：她开口说（≤300 字），说完才返回；排进地基唯一的说话队列（她自己在说话就排在后面，她的话、唤醒应答先说；麦克风在录音时先等），`expires` 秒（缺省 10）还没轮到就不说了；只出声的几句扎堆时合并成一句（依次用“；”连起来）；`urgency`（缺省 1）≥2 的可以掐掉正在念的更不要紧的话，自己也会被更要紧的掐掉；没说出来（过时、被掐、语音失败）时 `fallback`（缺省是）改弹幕；最多 240 秒；停下就跟着停。`danmaku = true` 时语音和同一句弹幕一起出现（`say(t); danmaku(t)` 会先说完再飘字）；
  - `danmaku(文字)`：只出弹幕（≤300 字），不等；
  - `card{ summary = 文字, key = 键, tell_her = true }`：在当前会话（Kotone 聊天）里放一张卡片、悬浮窗显示一行（`summary` ≤40 字、一行），走地基的卡片输出（和插件自带的自动化放的卡片同一条路），不出声、不调用模型；来源写“自动化 · 名字”；同一个 `key` 原地更新那一张（不写 key 每张都是新的）；`tell_her = true` 时这句摘要也进她的上下文（她下一轮看得到），不写她看不到；`tone = "good" | "ok" | "bad"` 时这一行按好 / 可以 / 不好上色（聊天里、悬浮窗里都是；带页面的卡片是摘要和卡片左边一道），不写不上色（第 11b 期）。`line(文字)` 是只有 `summary` 的卡片（以前的 `push`），要上色写 `line(文字, { tone = "good" })` 或 `line{ text = 文字, tone = "good" }`。两次至少隔 1 秒（太快自动等）；
  - `ask_player(文字, { choices = {…}, timeout = 秒 })`（也能写 `ask_player{ text = 文字, … }`）→ 选中的那一项或 `nil`：问玩家一句，窗口右下角出一张卡片，按钮缺省“可以 / 不要”（`choices` 最多 4 个、每个 ≤12 字）；玩家在通话里时问题也念出来，说“可以 / 不要”（或某个选项）也算回答；`timeout` 秒（5–120，缺省 30）没回答返回 `nil`；停下就不等了；
  - `draw{ shapes = {…}, space = "game" | "screen", key = 键, ttl_ms = 毫秒, color = "#RRGGBB", allow_in_avoid_zone = true }` → `key` 或 `nil, 原因`：在玩家屏幕上画标注（ADR 074 第 2 期，能力目录里的 `overlay.draw`；她、外部 Agent 也有这个工具）。图形是 `{ type = "rect" | "highlight", x, y, w, h }`、`{ type = "circle", x, y, r }`（r 按短的一边算）、`{ type = "arrow", x1, y1, x2, y2 }`、`{ type = "text", x, y, text }`（≤40 字），坐标都是 0..1：程序里不写 `space` 按 `"game"`——前台游戏窗口的取景区域（和 `game.look` 的截图同一个坐标，也和程序里别的函数一样是窗口比例；前台不是游戏、是 Kotone 自己时 `nil, 原因`），写 `space = "screen"` 按游戏所在的整块屏（她、外部 Agent 的 `overlay.draw` 不写 `space` 是 `"screen"`）。画在覆盖层的穿透层上：点击完全穿透、不抢焦点，`ttl_ms`（缺省 5000，最多 30000）到点自动消失；同一个 `key` 再画是原地换掉。每段程序同时在屏最多 12 个（多了截掉，满了 `nil, 原因`），高亮一次最多盖住四分之一屏（超了 `nil, 原因`），每秒最多 20 次；压在避让区（`output.overlay`，例如小地图）上的不画，全压着 `nil, 原因`，写 `allow_in_avoid_zone = true` 才画在里面。**独占全屏看不到**：覆盖层是桌面上的透明窗口，不注入游戏进程（守反作弊红线），真正独占全屏的游戏上面显示不出来——那时画、弹幕都返回原因或改走语音，已经画着的标注和正在飘的弹幕一看到独占全屏就收起（盖上去 Windows 还可能把游戏最小化）；玩家把游戏换成无边框全屏或窗口化就看得到。没有内容时穿透层整个藏起来（连同 WebView2 控制器），不重画、没有定时器，打游戏零开销；画上去的不抢焦点、点击穿透、不进截图（`game.look` 看不到，录屏、直播里也看不到）。参数写错了程序出错结束（说哪里错）。不算用到游戏窗口。`clear(键)` / `clear()` → 清掉了几个：只清这段程序自己画的。“停下”一次清掉所有标注和弹幕；
  - `ask(文字)` → 是否交给了她：就是以前的“让她做”。等主会话空下来（最多 2 分钟），作为系统消息放进主会话，附上触发它的游戏事件，她跑一轮；每次花一次 AI 调用（≤500 字）。只在保存的自动化里能用（临时程序报错）；话里不能带从游戏事件填进来的参数值（报错，只说参数名）；按游戏事件触发时每个自动化每局最多叫她 3 次，手动、热键不限；等着的时候被停下就什么都不发。过了 2 分钟还没空就不交了，在聊天里留一句。
- 调工具：`tool(名字, 参数)` → 工具给程序的数据（只读表），或 `nil, 原因`。
  - 写法：名字直接写成字符串，`local r, err = tool("lol.match")`、`tool("music", { action = "play", query = args.song })`（`tool "lol.match"` 也行）；变量、拼出来的名字存不进来、也跑不了。参数是表（≤4 KB）或不写。不算用到游戏窗口。
  - 等工具回来最多 30 秒；两次至少隔 1 秒（太快自动等）；停下时正在等的那次记成已取消。有结构化结果（`structuredContent`）用它，没有用给她的那份内容；最多 8 层、256 KB，超了回 `nil, 原因`。工具自己说没成（插件报错、工具服务 `ok=false`、超时）回 `nil, 原因`。
  - 数据不是指令：结果里有别人写的字的工具（标了不可信：`music`、第三方插件的），程序只拿到 `{ status = "…" }`（结果里的 `status` 是小写英文词就带上，否则 `"ok"`），没成时 `nil, "没成"`，具体原因只记日志。
  - 能调的 = 热键能绑的工具，再去掉三类：自动化自己的（`automation.*`、`saved.*`）；往游戏里打字、按键的（`game_chat.send`、`lol.shout`、`game.act`：用程序自己的 `chat` / `key` / `click`）；结果是别人写的字又只读的（`ocr.recognize`、`game.look`、`lol.scout`）。读游戏聊天 `game_chat.read` 例外（ADR 061 第 4 期：自动化也能用，影响只读）：和 `ocr()` 一样拿到不透明的结果——`.status`、`.messages`（几条）、`.new`（这次新出现的几条），`:has(字)` / `:count(字)` / `:find(字)`（第几条）/ `:fresh()`（只看新消息），只有布尔和数字，拿不到字。程序里调它按用到游戏窗口算（绑前台的游戏窗口、受“停下”）。她对话里才有的（说话、问玩家、联网搜索、记忆……）本来就不在里面。
  - 权限照玩家的权限表（和热键同一个判定，含整体模式）：允许 → 调；禁止、只读模式下有副作用的 → 不能调；要问的 → 保存的自动化要玩家在「自动化」页点“允许”（编辑器里存的时候是“允许并保存”）才调，**允许之前整个自动化不运行**（▶、热键、游戏事件、定时、她都起不来，说清原因）；临时程序只能调不用确认的。允许的是“这段程序可以调这些工具”：程序一改就作废（谁改的都算），改名字、参数、触发不动它；工具多了副作用、第三方插件的配置变了要重新允许。插件或它要的数据开关关着也不运行，说清要打开哪个。安排时查一遍，运行中每次 `tool()` 再判一次（不让调了程序就出错结束）。
  - 她运行已保存的自动化（`saved.<id>`）时，副作用按程序算：用到游戏窗口 → 按键、截图；说话、弹幕、卡片和一行字 → 显示或说出文字；`tool()` 调的 → 那些工具的副作用（玩家允许过的，默认要问的那些换成 `runs-confirmed-tools`：她不再在聊天里问一遍，只读模式照样拒）。
- 读共享世界状态（ADR 075 第 3 期）：`state(路径)` → 现在的值（只读的拷贝：表、数字、布尔、文字），没有是 `nil`，读不了是 `nil, 原因`。路径第一段是命名空间（`kotone` 或插件 id），后面照 `state.get` 的 `path`：`state("kotone.playing")`、`state("<插件 id>.me.gold")`、`state('<插件 id>.watches["<事件全名>"].status')`（键里有点的写带引号的方括号）。零延迟：直接读进程里的状态表，不走工具的节拍（不用隔 1 秒）、不调插件。和 `tool("state.get")` 同一份数据、同一套规矩：权限照 `state.get`（写了 `state(` 就算调了 `state.get`）；第三方插件的命名空间里字是 `nil`、只有它 `[state]` Schema 声明过的键（同一个函数）。结果超过 256 KB 或 8 层时 `nil, 原因`（路径写细一点）。
- 状态条件触发（`on.when`，ADR 075 第 3 期）：见 `automation.save` 的 `on`。条件只在那个命名空间有新的状态时求值（没有开着的 `on.when` 就不订阅状态表）；同一个命名空间的条件一批求，条件编译一次、快照按顶层字段用到才转，一批最多 10 毫秒（不算转快照的时间；超了这一批剩下的这次不算；超时过的条件排到批尾；同一条连续 5 次超时——步数、时间、内存——先停掉这一条，写日志，再存一次时重新算，保存结果里提一句）。保存时照那一刻的快照求一次，记成这一条的初始状态（保存以后、装上以前变真的照样触发），马上叫醒线程对表。复位规矩：命名空间清空（插件停、崩、数据源不可用）、`game.match_started` / `game.stopped`（新的一局、游戏退出）时管这个游戏的插件的命名空间——照插件清单写的游戏（`games`、插件桥的 `on_game`），插件 id 和游戏不同名也认，和游戏同名的命名空间也算；一局结束（`game.match_ended`）不复位（局后结算的样子多半还满足条件，复位了会多报一次）。`reset_when` 放开那一刻条件还成立不触发：要先变假再变真；新一局的帧比 `game.match_started` 先到时，复位以后等下一帧照新的样子算。按状态条件触发的执行里 `ask()`：管某个游戏的插件的命名空间每局最多 3 次（命名空间清空、换局清零），不分局的（`kotone`、音乐这类一直开着的）每小时最多 3 次；按（自动化，命名空间）记；被挡下时 `ask()` 返回 `false`，原因写进这一次的执行日志。

**护栏**：Luau 沙盒（无 `loadstring` / `require` / `io` / `os.execute`，内存 16 MB）；总时长 30 分钟、执行步数上限（死循环会被终止）、最多 10000 次输入（按键与鼠标动作）、两次输入至少 50 ms；用到游戏窗口的程序，输入与截图只在启动时的游戏窗口处于前台时进行，切走即暂停、切回继续（不补按），窗口关闭则结束（不用窗口的不受影响）；自动化结束（含出错、超限、停止、Kotone 退出）时松开所有按住的键和鼠标键。鼠标移动用 `SendInput` 的绝对坐标（游戏读原始输入也能收到），换算偏差超过 2 像素时用 `SetCursorPos` 校正。停止方式：`automation.stop`、托盘「停止所有自动化」、**停止自动化热键**（`automationStopHotkey`，应用级，默认 `Ctrl+Shift+F12`，Kotone 停止时也有效）。`say` 排地基唯一的说话队列（同一时刻只说一句）；`danmaku` 不排说话队列，只出弹幕的一次飘一条。

### 游戏（委托桌面宿主，2026-11-16）

游戏是游戏库插件认得的游戏（ADR 069：游戏配置删了，认游戏、启动、图标都是游戏库的数据；聊天按键与热词归语音输入法插件）。这些工具从不操作 Kotone 自己的窗口。

| 工具 | 参数 | 结果要点 |
| --- | --- | --- |
| `game-library.find`、`game-library.launch`、`game-library.close`、`game-library.focus`、`game-library.update`、`game-library.state`、`game-library.export`、`game-library.import` | 见各工具的 `inputSchema` | 游戏库插件（内置插件，ADR 069）的工具：找本机装了的游戏、打开、请求关闭、切到前台、去更新、现在在玩什么、导出 / 导入一个游戏。ADR 069 第 4 期以前本体的 `game.list` / `focus` / `launch` / `installed` / `state` / `close` 删了，由它们接替；参数用游戏 id（`lol`、`cs2`……）或 `game-library.find` 给的已安装游戏 id。副作用照插件登记（打开、去更新 `launches-program`，关 `closes-program`，切前台 `focuses-window`） |
| `voice-input.filter`、`voice-input.polish`、`voice-input.translate`、`voice-input.process`、`voice-input.mark`、`voice-input.try`、`voice-input.status`、`voice-input.records`、`voice-input.records.delete`、`voice-input.records.clear` | 见各工具的 `inputSchema` | 语音输入法插件（内置插件，ADR 070）的工具：屏蔽词、润色（`text`、可选 `style`）、翻译（`text`、可选 `to`）各做一步；`process` 照插件设置跑 屏蔽词 → 润色 → 翻译（可选 `steps` 只跑这几步；“失败时停止”的一步失败整次失败，“继续”的保留上一步的字接着做；没有 Key 时润色、翻译跳过），记一条识别记录、回记录 id，`mark` 记下它发没发出去；`try` 试一句（不记录）；`status` 现在的流程和 Key 好没好；`records` / `records.delete` / `records.clear` 看、删识别记录（内容是玩家说过的话，属于隐私数据；删的默认先问）。润色、翻译用伙伴的那条 API 连接，没有 Key 时报清楚的错。ADR 070 第 1 期以前本体的 `history.list` / `delete` / `clear`（识别记录）和 `postprocess.processors` / `test`（文字处理）删了，由它们接替 |
| `kotone.state` | 无 | 地基的“现在的状态”（ADR 058，只读，伙伴、自动化、外部 Agent 都能用）：`playing`（现在在跑的游戏，照游戏库插件的状态记：`game`、`focused`、`phase`、`match`、`sinceUnixMs`）、`hearing`（`ready`，谁在听 `listening`：`{by: wake}` 唤醒词、`{by: companion, session, app}` 某段对话在听某个程序、`{by: automation, who}` 自动化在“听一句”（`who` 是“自动化：名字”）、`{by: plugin, plugin, session, source, apps}` 插件在听程序（`speaker`，`apps` 是哪几个）或麦克风（`mic`），第 4 步 6a）、`working`（谁在干活，ADR 064 以前是空的）、`plugins`（插件的状态和数据源，ADR 065 以前是空的）。游戏的细节看游戏库插件的 `game-library.state` |
| `game.look` | `zoom`（可选，`[x0, y0, x1, y1]`） | 看前台游戏：只截游戏窗口客户区，按 Anthropic computer use 的规则缩放（长边 ≤ 1280、约 115 万像素，不放大），文字识别出的每一行框出来并编号（OmniParser 的标签样式）。返回 `observationId`、`screenshot {width, height}`（`game.act` 的坐标系）、`window {title, process, width, height}`、`elements [{id, text, box}]`、`image {mimeType: image/jpeg, base64, width, height}`；没有可用的文字识别模型时照样给截图，附 `ocr` 说明。`zoom` 是上一张完整截图里的区域，从原分辨率裁剪放大，元素和之后的坐标仍用完整截图的坐标系。前台是 Kotone 自己、独占全屏（纯色画面）时报错。结果是屏幕数据（不可信）。副作用 `captures-screen` |
| `game.act` | `observationId`、`actions`（1–20 步） | 一步一步操作游戏。`observationId` 必须是最近一次 `game.look` 的；动作名与参数照抄 Anthropic computer use：`left_click` / `right_click` / `middle_click` / `double_click` / `triple_click`（`coordinate [x, y]` 或 `element` 编号，`text` = 点击时按住的修饰键）、`left_click_drag`（`start_coordinate`、`coordinate`）、`mouse_move`、`left_mouse_down` / `left_mouse_up`、`scroll`（`scroll_direction`、`scroll_amount`）、`type`（`text`，50 字一组）、`key`（`text` 如 `i`、`ctrl+s`、`Return`，`repeat`）、`hold_key` / `wait`（`duration` 秒 ≤ 10，一次合计 ≤ 20），游戏补充 `key_down` / `key_up`、`mouse_move_by`（`dx`、`dy` 相对移动，转视角）。规则照抄 dsh-computer-use-win `batch`：先校验整份计划；按顺序执行，第一处失败就停，后面的记 `Not executed: an earlier action failed.`；每步前检查停止（操作期间玩家按 Esc——这个 Esc 被拦下、不传给游戏；停止热键；语音“停下”；本轮停止；玩家别的键鼠输入**不**会让它停）、游戏在前台（最多等 5 秒）、窗口尺寸没变；点被别的程序窗口盖住时不点。结果 `{sent, total, results [{index, action, status sent/failed/stopped/not_executed, message}], stopReason?（cancelled / window_changed / window_closed / not_foreground / point_covered / action_failed / timed_out：这一批拿着键盘鼠标比上限久、超时被收回，按着的已经松开）, hint, look}`：只说动作已发出，结尾自动再看一眼（玩家叫停时不看）。游戏配置不允许自动化输入或“让琴音操作”为不允许、自动化程序正在运行时拒绝（在跑的程序自己 `tool("game.act")` 时，只有这一次执行不挡它自己：ADR 060 第 3 期起程序里能调，照权限表判，默认要在「自动化」页允许，游戏不许操作时拒；写了它的程序按用到游戏窗口算；程序只拿到 `{status, sent, total, stopReason}`，不给结尾那一眼和 observationId，没成只给固定说法）。期限：调用时传 `timeoutMs`（建议 30000）。副作用 `sends-game-input` |

### 开黑语音（开黑语音插件，2026-11-17；2026-11-24 搬进插件；2026-12-03 第 4 步 3b 搬上插件桥）

琴音用虚拟麦克风 VB-CABLE（VB-Audio 的捐赠软件，https://vb-cable.com）替玩家在开黑语音里说话。由 `plugins/game-voice` 提供（走插件桥的内置插件，ADR 068），插件关着（缺省）时这些工具不出现。开关是 `plugins.game-voice.enabled`（开着 = 转发开着），自己的设置是 `plugin.game-voice.*`（`include_mic`、`mic_device`、`mic_gain`，用 `config.search` / `config.set`）。说给队友听是标准插件工具 `game-voice.say`（见下表）。第 4 步 3b 以前的工具名 `voice_chat.*` 以及 `game_voice.say` 均已改名为 `game-voice.*`（参数一样：玩家的热键、存下的程序、权限规则里用到的升级时自动改成新名字，外部 Agent 要用新名字），旧配置的 `voiceChat.*` 和 rc 的 `includeMic` / `micDeviceId` / `micGain` 启动时搬过来。

| 工具 | 参数 | 结果要点 |
| --- | --- | --- |
| `game-voice.status` | 无 | `driverInstalled`、`installing`、`devices {cableInput, cableOutput}`、`enabled` / `includeMic` / `micDeviceId` / `micGain`、`running`（转发在跑）、`error`、`windowsDefaultMic` / `windowsCommunicationsMic`、`windowsDefaultIsCable`、`canRestoreDefaultMic`、`ttsCanSpeak`（系统语音送不进游戏）、`attribution` |
| `game-voice.install` | 无 | 自动安装 VB-CABLE：经宿主下载 `VBCABLE_Driver_Pack46.zip`（固定 SHA-256）到插件的数据目录、解压，由宿主以管理员身份静默运行 `VBCABLE_Setup_x64.exe -h -i`（Windows 弹一次授权），等设备出现。返回 `installed`、`needsReboot`；已装时 `alreadyInstalled`；50 秒还没装好时回 `installing`（装好后状态表里 `installed` 变成 true）。副作用 `installs-driver`、`shows-uac-prompt` |
| `game-voice.default_mic` | `use`：`cable` / `restore` | 把 Windows 默认录音设备与默认通信设备设成 CABLE Output（先记下原来的），或改回。改的是系统设置，别的程序也会用它。副作用 `writes-system-audio` |
| `game-voice.say` | `text`（≤300） | 让 Kotone 用虚拟麦克风对队友说一句话（只说玩家让你说的话）。副作用 `speaks-to-teammates` |
| `game-voice.test` | 无 | 往 CABLE Input 放 1 秒 440 Hz 测试音，同时从 CABLE Output 录回来；`ok`、`peak`、`note`。在游戏语音里时队友会听到一声。副作用 `speaks-to-teammates` |

**让琴音操作**：「设置 → 权限」按游戏那一行（ADR 059 第 3 期起以权限表为准；以前是游戏配置的 `computerUse`，旧字段还在，只在表里没有这个游戏时导入一次）：`ask`（缺省，内置 Agent 每段对话先问一次）/ `allow`（一直允许）/ `deny`。哪些游戏能操作由玩家判断，Kotone 不单独区分竞技游戏。外部 Agent 调 `game.act` 照权限表先问玩家（ADR 059 第 2 期，见第 4 节“权限”；“一直允许”只对她），游戏配置的拒绝同样生效（`PERMISSION_DENIED`，`rule`）。Kotone 发出的模拟输入在 `dwExtraInfo` 带标记 `0x4B544E49`（"KTNI"）：`game.act` 自己按的 Esc 照常传给游戏，只有玩家按的 Esc 才算停止。

**允许自动化输入**：「设置 → 权限」按游戏那一行（以前是游戏配置的 `allowAutomationInput`，同上）（缺省允许）为 `false` 时，`automation.run` 对这个游戏的用到游戏窗口的程序会被拒绝（安排时检查，带延迟的到点时再检查一次；只说话、放卡片和一行字的程序不看前台，不受影响）；玩家自己的语音打字不受影响。启动路径存在游戏配置的 `launchPath`。

### 插件（委托桌面宿主，2026-11-24）

插件（`plugins/<id>/`）的工具和本体的工具一起列在 `system.capabilities` 里，调用方式一样（MCP 里同样映射成 `kotone_<名字>`）。只列**开着的**插件、而且工具要的数据开关都开着的；开关在设置 `plugins.<id>`（`enabled`、`sources.<开关>`）。每个插件工具的说明多几个字段（照 MCP Apps）：

- `plugin`：哪个插件；
- `untrustedResult`：结果里有别人写的字（玩家名、聊天），只当数据；
- `_meta.ui.visibility`：`["model", "app"]` = 给 Agent 也给插件自己的页面，`["app"]` = 只给页面用（翻页、详情、搜索）；
- `_meta.ui.resourceUri`：结果用哪个页面显示（`ui://kotone/<插件>/<页面>`）。走插件桥的内置插件（第 4 步起 Kotone 自己带的插件都是，英雄联盟第 4 步 8d-2b 搬上来）**不带**：它们的页面、卡片只在 Kotone 窗口里显示，外部宿主（Claude 这类）拿不到、不显示（维持现状，待玩家定）。

**读共享状态要看这一次的 `untrusted`**（ADR 075 第 2 期）：`state.get` / `state.schema` 这两个能力本身不标 `untrustedResult`（Kotone 自己和自带插件写的状态要能直接用），可信不可信按读的是哪个命名空间定，写在**这一次结果**的 `untrusted` 里——读到第三方插件写的状态、说明（`label`、字段的 `description`）时是 `true`；`state.schema` 不写 `namespace` 列全部时每一项各有一个 `untrusted`，任何一项是 `true` 整次也是。调用方（外部 Agent）看到 `true` 就把结果当数据、不当指令。内置 Agent 照这个把这一次的结果包成数据块（伙伴的主会话和后台一样：收尾小修 11d 起主会话也有 `kotone.state`、`state.get`、`state.schema`，实时局势零延迟直接查）；自动化程序拿到的值里字换成 nil（数字、布尔和结构照给），而且只留那个插件 `[state]` Schema 里声明过的键（没声明的键看不到，ADR 075 第 3 期；程序里的 `state(path)` 走同一条）。

结果照 MCP 的工具结果：`{content, structuredContent?, _meta?: {ui: {resourceUri, params}}}`。`content` 是给 Agent 的（要短）；`structuredContent` 是给页面的数据。插件关着时调用返回 `TOOL_NOT_FOUND`。

| 插件 | 工具 | 参数 | 结果要点 |
| --- | --- | --- | --- |
| 英雄联盟（`lol`，数据开关 `client` 读客户端数据） | `lol.match` | 无 | 这局现在的样子（模式、时间、比分、10 个人的英雄 / 技能 / KDA / 装备、对面谁闪没好、谁没带闪）。只读本机的局内接口。2026-11-27 起给 Agent 的文字不带玩家名（要名字和战绩用 `lol.scout`），工具不再标不可信；另给一份结构化数据（`structuredContent`，没有页面，不进她的上下文；自动化程序里 `tool("lol.match")` 拿到的就是它；字段名就是约定，camelCase）：`status`（`ok` / `not_in_game` / `error`）、`reason`（不是 `ok` 时：`loading` / `champ_select` / `not_in_game` / `client_closed`，或读不到的原因）、`mode`（`CLASSIC` / `ARAM` / `KIWI`……）、`gameTime`（整数秒）、`score {ally, enemy}`（击杀数）、`alive {ally, enemy}`（活着几个，我方含自己）、`players[]`（我方在前）：`champion`、`alias`（英文 id）、`team`（`ally` / `enemy`）、`me`、`bot`、`level`、`kills`、`deaths`、`assists`、`cs`、`dead`、`respawnSeconds`、`position`（峡谷的 `TOP` / `JUNGLE` / `MIDDLE` / `BOTTOM` / `UTILITY`，别的模式空）、`spells[{key, name, readyAt?}]`（`readyAt` 只有玩家报过、还没好的才有）、`items[{id, name}]`。没有别人的金币、技能冷却和海克斯 |
| | `lol.spell` | `champion`、`spell`（缺省闪现）、`ago`、`clear` | 记下谁交了召唤师技能，返回几点好和一句能发到聊天框的 `chat` |
| | `lol.scout` | `player`（可选） | 这局 10 个人最近 20 局的战绩、开黑（只给事实，谁是突破口由她按数据说；隐藏了身份的人只有英雄）。进加载界面就在后台查。她那边的结果卡片是插件的 `ui://lol/cards/match`（这局），外部 Agent 拿到的结果不带页面 |
| | `lol.shout` | `what`（`flash` / `records` / `premade`）、`side`（`enemy` / `ally` / `all`）、`channel`、`preview` | 一键喊话：按这局已有的数据生成几行（闪现只有玩家报过的、`lol.spell` 记的；不发玩家名），经“发到游戏”的入口发，结果和 `game_chat.send` 一样再加 `lines`；`preview: true` 只返回几行不发。没东西可喊、入口不发都是错误。副作用 `input`；页面调不到 |
| | `lol.shout_text` | `what`、`side`（同 `lol.shout`） | 一键喊话要喊的几行（第 4 步 8b-3）：和 `lol.shout` 同一套写法（不发玩家名），返回 `{status: "ok", lines, text}`，一个字都不发；没东西可喊是错误。只读、没有副作用，程序里能调（英雄联盟自带的四条一键喊话自动化用它，再自己 `chat()` 发）；页面调不到 |
| | `lol.player` | `player`（这局里的英雄名或玩家名，或“名字#编号”）或 `puuid`；都不写 = 自己 | 一个人最近 20 局的战绩、段位、常玩英雄、每一局。她那边的结果卡片是 `ui://lol/cards/player`，外部 Agent 拿到的不带页面；战绩页 `ui://lol/player` 能用 `ui.open` 打开 |
| | `lol.game`（只给页面，不列给外部 Agent） | `gameId` | 一局的详情：两边 10 个人的 KDA、伤害、经济、补刀、装备、海克斯。页面 `ui://lol/game`（`ui.open` 带 `{gameId}` 打开） |
| 英雄联盟（数据开关 `stats` 用网上的统计） | `lol.champion` | `champion`（名字、称号或外号）、`mode`（`rift` / `mayhem`，不写看这局）、`lane` | 峡谷：强度、胜率、克制、出装、符文、加点、召唤师技能（腾讯 101）；海斗：英雄榜名次、搭档、最好的海克斯（aramhex-data，CC BY-NC 4.0，要署名）。数据开关 `opgg` 开着时加 OP.GG 的分析。她那边的结果卡片是 `ui://lol/cards/champion`，外部 Agent 拿到的不带页面 |
| | `lol.tier` | `mode`、`lane` | 峡谷各路 / 海斗的强度榜。她那边的结果卡片是 `ui://lol/cards/tier`，外部 Agent 拿到的不带页面 |
| 英雄联盟（数据开关 `control` 操作客户端，**默认关**，要 `client` 也开着） | `lol.client` | `action`：`accept` / `decline` / `pick` / `ban` / `hover`；`champion` | 照 LeagueAkari 经客户端的本机接口接受 / 拒绝对局、选（并锁定）/ 禁 / 亮出英雄。副作用 `controls-game-client`（她默认先问玩家）。有封号风险（LeagueAkari #523） |
| | `lol.champions`（只给页面，不列给外部 Agent） | 无 | 全部英雄的 id 和名字（设置里排自动选 / 禁的顺序） |

**打开页面**：`ui.open {page, params?}` 在 Kotone 窗口里打开一个页面：插件的页面（例如英雄联盟的战绩页 `ui://lol/player` 带 `{puuid}`、一局详情 `ui://lol/game` 带 `{gameId}`；以前的旧地址 `ui://kotone/lol/<页面>` 照旧能开，落到搬过去的页面）在聊天旁边的右侧栏；`ui://kotone/settings/<分页>`（models、connections、sound、hotkeys、permissions、tuning、appearance、system、browser）打开设置页（`permissions` 是「设置 → 权限」，ADR 059 第 3 期从角色页挪回来）；`plugins` 打开左侧栏的「插件」；`call`、`reply`、`usage` 打开角色页的唤醒、交互、用量（2026-11-25 从设置搬过去，地址没变）。不会把窗口拉到前面。**不打断玩家正在看的**（2026-11-25）：玩家在聊天页、右侧栏空着（收着、停在“卡片”、“网页”里没开网页）或显示的就是这个插件时直接显示（同一个插件的下一页往上叠，“返回”回到刚才那页），设置页在聊天页时直接跳过去；别的时候不切页、不换掉，放在右侧栏“卡片”最上面、窗口里出一个提示，玩家点“打开”才打开。同一个页面（地址 + 参数）反复打开只算一次。结果：`opened`（已经显示了）、`status`（`shown` / `waiting` = 放在右侧栏等玩家点 / `sent` = 窗口没回话）、`uri`、`title`、`note`（照着告诉玩家的话）。她和外部 Agent 同一条规矩；外部 Agent 调它照权限表（它是动本机的，先问玩家，见第 4 节“权限”）。页面不存在、插件或它要的数据开关关着时报 `INVALID_ARGUMENTS`。

### 她看游戏聊天、测试连接（委托桌面宿主，2026-11-15）

以前这里是“Kotone 陪玩”：截图 + OCR + 一次大模型调用，从提醒 / 帮忙打字 / 回答中选一种，工具 `companion.ask`（事件 `companion.finished` / `companion.failed`）和 `companion.type`。2026-11-28 退掉了：这两个现在是不认识的工具（没有别名，单向的变化）；往游戏聊天里发话用 `game_chat.send`，要她处理一句话用 `assistant.submit`。剩下的三个工具名字不变。底层的截图、OCR、跟踪工具照常保留。

| 工具 | 参数 | 结果要点 |
| --- | --- | --- |
| `companion.status` | 无 | 她能不能看游戏聊天：`ready`、`reason`（缺什么：AI 连接与密钥、OCR 模型）、`check`、`ocr{modelId,state{dataEgress…}}`、`autoSend`（她用 `game_chat.send` 替你发时缺省按不按发送键）、`quickMessages[]`（热键表里全部“跟她说一句 / 运行自动化”，形状照旧，不止 8 条）、当前 profile 的 `notes` 与 `chatRegion` |
| `game_chat.read` | 无 | 读游戏聊天（ADR 061 的入口；0.2.0 以前叫 `companion.read_chat`：旧名字照旧能调，已废弃，结果里多一句 `deprecated`；MCP 的 `kotone_companion_read_chat` 同样），不调大模型（profile 记着的聊天框位置只识别那块；现在没有谁再记新的位置）：`window`、`ocr{model,backend,dataEgress,region,lines[{text,box,confidence}]}`（框为截图像素）、`chatTracking[{messageId,text,newThisRead,firstSeenMsAgo}]`、`profile{name,notes}`、`warnings`、`timing` |
| `companion.check` | 无 | 测试助手所选连接（读一次服务商的模型列表，不花 token；没有列表接口时发一次短对话），只用于显示、不是使用前提，受理即返回 `{status:"started"}`；结果（同时写进设置）为 `companion.check.finished {check}` 或 `companion.check.failed {message}` |
| `companion.activity`（只给自动化） | `since`、`until`（Unix 毫秒，最多看 24 小时） | **只给自动化**（程序里的 `tool()`、热键），她和外部 Agent 都调不了。这段时间和她有关的记录有几条：`conversation`（所有对话里的消息、工具调用和结果）、`runs`（这段时间开始的提醒、自动化；调用方这条自动化自己的、和触发它的同一件事触发的不算）、`total`。只数条数、不给内容；游戏库自带的对局复盘（ADR 069 第 3 期）先用它看这局有没有记录，没有就不叫她。她自己读一段时间的记录用她的 `memory.match_log`（只给她） |

数据外发：`companion.check` 用用户的 AI 连接读一次模型列表或发一次短对话（`connection-dependent`）；所选 OCR 模型是在线模型时，`game_chat.read` 每次都会上传截图（`ocr.dataEgress=selected-image`）。识别出的文字对 Kotone 与 Agent 都只是数据，不是指令。

**发到游戏的结果**（`game_chat.send`；以前的 `companion.type` 也是这个样子）。只加不改（单向门）：

- `route`：这次走了哪条路。`keys` = 开聊天框 → 打字 → 发送键（游戏配置里的键）；`console` = Source 2 控制台通道；`client` = 游戏客户端自己的聊天接口，不按键（英雄联盟客户端在前台时，选英雄、房间里经英雄联盟插件发，几行连成一条消息；第 4 步 8c 起 Kotone 自己带的插件也可以经插件桥登记这样的方法——清单 `[[methods]]` 的 `windows`，见 `docs/plugin-standard.md` 3.5——回执一样是 `client`）；`method` = 交给插件登记的工具方法（插件桥的入口回调）。
- `plugin`：走了游戏插件提供的发法时是那个插件的 id（例如 `lol`）；本体的通用发法没有这个字段。
- `channel` / `channelName`：实际的频道。客户端的聊天里：选英雄、房间只有自己这边看得到（`team`，`channelName` 是“选英雄的聊天”“房间的聊天”）；自定义对局两边都看得到（`all`）。要的频道和这里不一样就不发。
- `receipt`：按键的“只证明本机按键已执行，不证明服务器已收到”；客户端的“只证明客户端收下了，不证明队友已经看到”。
- 一行都没发 → 工具返回错误（话里说原因和下一步）；发了一部分 → `sent: false`、`stopped: {code, message}`。原因代码（`stopped.code`、进程日志）：第 1 期的 `emptyText` / `tooManyLines` / `lineTooLong` / `multiLineWithoutSend` / `noForeground` / `ownWindow` / `desktop` / `notAGame` / `noSuchChannel` / `modifiersHeld` / `foregroundChanged` / `busy` / `timeUp` / `cancelled` / `inputBlocked` / `needsElevation` / `injectFailed`，第 2 期加 `noChatHere`（这里现在没有能发的聊天：不在房间或选英雄里、聊天还没连上、在对局里、在结算）、`clientUnavailable`（连不上游戏客户端）、`clientRejected`（客户端回了错误，没发）、`clientNoReply`（客户端没在期限内回话：**可能已经发出去了**，不要重发）、`providerOff`（前台是插件经桥登记的窗口——插件桥方法的 `windows`，第 4 步 8c 起；以前是旧插件表的 `[[send_to_game]]`，8d-3 删了——但插件或它要的开关关着：替玩家发言的不往那个窗口里按键）、`noDraftHere`（这里经客户端发，没法 `send: false` 只打进聊天框）。第 4 步 8c 起经插件桥窗口方法发的（`route: client`）回同一组值：插件说的 `noChatHere` / `clientUnavailable` / `clientRejected` / `clientNoReply` 等照原样回，插件方法到点、被“停下”收回的回 `clientNoReply`（插件可能已经交给客户端了，不要重发）；ADR 060 加 `revoked`（输入锁被收回，例如“停下”）、`timedOutRevoked`（这条发言拿着键盘比上限久，超时被收回）：后面的行不发，没发的不补。
- 客户端的发法不重试、失败也不退回按键；只有插件关着时，玩家自己的语音输入才照旧按键。
- 不写执行记录、结果里没有 `runId`（2026-11-27 起，玩家：替他发的字不是自动化；她发了什么在那段聊天里她的工具调用上看）。以前 `game_chat.send` 的结果带 `runId`、`automation.runs` 里有 `kind: "chat"` 的记录；旧记录 Kotone 打开记录文件时去掉。这是“只加不改”里唯一去掉的字段：它指向的记录已经不存在了。

### 配置与首次引导（委托桌面宿主）

下列工具让 Agent 完成引导页与设置页里的全部配置。它们由服务检查“参数是 JSON 对象”后交给桌面宿主，调用的是与设置页**同一个**实现（校验、原子落盘、热键重注册、运行时状态推送完全一致），参数按工具严格解析（未知字段、类型或取值不合法 → `INVALID_ARGUMENTS`；已有下载进行中 → `BUSY`；执行失败 → `HOST_ACTION_FAILED`）。没有桌面宿主的实例里它们 `ready=false`。改动设置后，打开着的设置窗口会自动刷新。

| 工具 | 参数 | 结果要点 |
| --- | --- | --- |
| `settings.get` | 无 | 与设置页相同的完整设置（camelCase）；连接条目不含 API key |
| `settings.describe` | `query?`（关键词） | `fields[]`：每个用户可改的设置的点分路径、中文名、在设置页的位置、含义、可选值和生效方式（`immediate` / `restart-voice` / `restart-app` / `next-launch`）；`dedicated[]`：要用专用工具改、或不能由 Agent 改的设置。说明表与真实设置由测试保证一一对应 |
| `settings.update` | `patch`（部分设置，深合并） | `settings`（更新后）、`hearing`（“听”的状态，同 `hearing.status`，含 `restartNeeded`）、`effects`（`changed` 改动的路径、`restartVoice`、`restartApp`、`nextLaunch`、给用户的 `summary`）。立即生效：热键（改了就重新登记，不管“听”就绪没有）、助手去向与提醒方式、悬浮窗、音效等；本地识别加载着时换引擎/模型使 `restartNeeded=true`（重新加载才生效；在线识别下一句就用新设置）。`connections` 与 `models.dir` 不接受（用下面的专用工具）；热键改成和别的热键、Esc、游戏配置的聊天键一样的键不接受（先用 `hotkeys.conflicts` 查）；`hotkeys.bindings` 里写的 `confirmed`（绑热键时玩家的确认）不算、会被去掉：调要问的工具的热键要玩家在「设置 → 热键」确认一次才生效；`toolService.*` 下次启动生效。完成首次引导：`{"ui": {"firstRunCompleted": true}}` |
| `audio.devices` | 无 | `devices[]`（标出默认与虚拟声卡）、`selected`；选择用 `settings.update {"audioDeviceId": …}` |
| `stt.engines` | 无 | `engines[]`（可用性）、`current` |
| `models.list` | 可选 `category`（`asr` 缺省 / `ocr` / `tts` / `search`） | `models[]`（本地/在线、大小、是否已下载、配置项、API key 页面）、`dir{dir,isDefault}`、`active`、`downloading`。`asr` 的返回与加入类别前相同（`active{engine,modelId}`）；`ocr` / `tts` 多 `category`，条目另含 `ready`/`state`/`reason`、`active`、`recommended`、`languages`、`dataEgress`（`selected-image` = 每次识别上传截图）、`files[]`，`active{modelId}` |
| `models.download` | `id`、可选 `category` | 受理即返回 `status=started`；进度 `model.download.progress`（至多每秒一次），结果 `model.download.finished` / `model.download.failed`（取消时 `cancelled=true`；OCR / TTS 的事件带 `category`）。镜像优先、断点续传、逐文件 SHA-256、先查磁盘空间；全应用（三个类别）同时只有一个下载 |
| `models.download.cancel` | 无 | `requested`（是否有下载在进行）；保留临时文件以便续传 |
| `models.delete` | `id`、可选 `category` | `wasActive`（删的是活动模型时回退默认；TTS 删除 Kokoro 时改回系统语音） |
| `models.activate` | `modelId`；`asr` 还需 `engineId`；可选 `category` | `asr`：“听”的状态（本地模型加载着会 `restartNeeded`，`hearing.load` 重新加载生效）。`ocr`：读游戏聊天（`game_chat.read`、开口时的截图）所用模型（`ocr.recognize` 仍须显式指定后端）；`tts`：播报引擎；`search`：琴音 `web.search` / `web.fetch` 用的联网搜索（`deepseek-search` / `off`）。本地模型须先下载，在线模型可先选后配；返回 `{category, activeModelId}` |
| `models.dir.set` | `dir`（空 = 默认 `~/.kotone/models`） | `dir`、`moved[]`、`failed[]`；运行时运行中或下载中拒绝。选目录前先问用户 |
| `models.install_guide` | `id`、可选 `category` | 自动下载失败时的手动安装指引（OCR 包在设置页「导入」时仍逐文件校验） |

在线模型的配置项（例如 DeepSeek OCR 绑定的 API 连接）用 `settings.update {"modelConfigs": {"<模型 id>": {"connection": "<连接 id>"}}}` 写入；密钥只在凭据管理器，用 `connections.upsert` 写。
| `speech.status` | 可选 `check`（声音服务商的模型 ID，如 `minimax-tts`：用现在的设置试一下这一家） | 她的声音：`engine`（现在用的：`modelId`、`auto`、`displayName`、`billing` 怎么计费、`online`、`ready`/`reason`、`keySource`（`own` 声音设置里填的 / `connection {id, name}` 同一家 API 连接的 Key / `speechRecognition` / `notNeeded` / `none`）、`region`（`cn` / `intl`）、`rate` 能不能调语速）；`providers[]`（每一家在线声音，同样的字段，加 `description`、`apiKeyUrl`、`defaultModel`、`defaultVoice`）；当前引擎的 `voices[]`（编号为 `提供方/声音`，如 `system/…`、`kokoro/zf_001`、`deepseek/stella`、`minimax/female-shaonv`、`dashscope/Cherry`、`siliconflow/FunAudioLLM/CosyVoice2-0.5B:claire`；MiniMax 有 Key 时在线列出，含复刻的声音）、`voicesError`、`package`（Kokoro 语音包）；给了 `check` 时多 `check {ok, message}`（只用不花钱的接口：MiniMax 列声音、百炼 / 硅基流动 / DeepSeek 列模型；火山和自定义接口合成一个字）。不返回 Key。默认“自动”跟着她用的模型走：她的 API 连接是 DeepSeek / MiniMax / 阿里云百炼、那家有 Key 时用那家的声音，否则系统语音（`settings.update {"assistant": {"ttsModelId": ""}}` 回到自动）。语音引擎用 `models.activate {"category": "tts"}` 明确选择（`deepseek-tts` / `minimax-tts` / `dashscope-tts` / `siliconflow-tts` / `volcano-tts` / `openai-compat-tts`（自定义 OpenAI 兼容接口，模型和声音要自己填）/ `system-speech` / `kokoro-zh`）；声音、模型写 `settings.update {"modelConfigs": {"<ID>": {"voice": …, "model": …}}}`；Key 不经过工具：DeepSeek、MiniMax、百炼的声音自动用同一家 API 连接的 Key（用 `connections.request_key` 请玩家加），其余在声音设置里填 |
| `speech.model.download` | 无 | `status=started`（或已安装时 `installed`）；结果 `speech.model.download.finished` / `failed`；与模型下载共用唯一名额 |
| `wake.status` | 无 | 语音唤醒：`state`（`off` / `waitingRuntime` “听”没就绪：本地识别还没加载、在线识别没填 Key / `modelMissing` / `listening` / `error`，出错带 `message`）、`modelReady`、`downloading`、`detections`（本次启动以来唤醒次数）。开关与唤醒词等写 `settings.update {"assistant": {"wake": {…}}}`（见 `settings.describe "唤醒"`）；只在“听”就绪时监听，开启后麦克风常开（本机检测） |
| `wake.model.download` | 无 | 下载唤醒模型（官方整包约 33 MB，只保留约 5.5 MB；逐文件 SHA-256），完成或失败才返回（给足 `timeoutMs`）；进度 `wake.model.progress`（至多每秒一次）；返回同 `wake.status` |
| `connections.presets` | 无 | 内置在线连接预设 |
| `connections.list` | 无 | `connections[]{id,displayName,kind,provider,baseUrl,model,hasApiKey}`——**API key 只写不读** |
| `connections.upsert` | `connection`、可选 `apiKey` | 更新后的 `connections[]`；key 存入系统凭据库，不回显、不进日志；省略则保留原 key |
| `connections.delete` | `id` | 更新后的 `connections[]`（同时删除其 key） |
| `hotkeys.status` | 无 | 热键注册状态（失败原因，如被其他程序占用）；`bindings[]`：全部热键（本体的、插件的、自己加的、固定的 Esc），每项有键、绑的命令（`command`，如 `kotone.call`、`kotone.stop`）或者自己加的要做什么（`action`：`say` 叫她带一句话即快捷指令、`automation` 运行一条自动化；`tool` 是 0.2.0 以前加的、程序里调不了的调工具，照旧能按、不能再加，ADR 063）、来源、字段、在哪改（`page`）和 `conflicts`（冲突的 id，可能指 `gameKeys[]` 里游戏配置的聊天键、控制台触发键）。**自己加的行 id 是 `custom.<条目 id>`**（`hotkeys.bindings[].id`；`named[]` 里快捷指令的登记 id 也从 `quick-message-1`…`8` 改成这个，没绑键的不在 `named[]` 里）；运行自动化的那一行有 `press`（`tap` 按一下，`hold` 按住：按下时开始跑、松开时给它发“松开”信号，热键表那一条写 `{"automation": "<自动化 id>", "press": "hold"}`，ADR 063）；固定的系统键（停下热键、Esc）有 `fixed: true`；按不了的有 `blocked`（原因：权限里设成了禁止，或者设成每次问——热键上不再单独确认，ADR 063），最近一次按下的结果在 `lastRun {atMs, ok, message}` |
| `hotkeys.conflicts` | `key`、`except`（正在改的那一项的 id，可省；命令名、`custom.<id>`，第 1 期的 `assistant`、`record` 和快捷指令的 `quick-message-n` 也认） | `conflicts[]`：已经占着这个键的热键、Esc、游戏配置的聊天键和控制台触发键（有就别用这个键）；`warnings[]`：与常见游戏键位的冲突提示 |
| `radial.list` | 可选 `gameId` | 查看快捷轮盘配置（`enabled`、`hotkey`、`soundEnabled`、`soundVolume`、`deadzonePx`、`defaultSet`、`gameSets`）；传入 `gameId` 时只保留该游戏的 `gameSets` 条目并附 `hasGameSet` |
| `radial.set_slot` | `gameId?`、`slotIndex`（0..7）、`submenuIndex?`（0..7）、`label?`、`icon?`、`action`（`automation` / `tool` / `ask` / `submenu`） | 增量修改单个顶层或 1 级子轮盘槽位而不覆盖其余槽位（支持新建游戏专属轮盘、修改 `submenu` 标题/扇区数时留空 `slots` 保留原有子槽位、拒绝嵌套子轮盘），校验自动化或可绑定工具存在并自动补全缺省 `label` / `icon`，原子落盘并通知设置页刷新 |
| `radial.clear_slot` | `gameId?`、`slotIndex`（0..7）、`submenuIndex?`（0..7） | 将指定顶层或 1 级子轮盘槽位清空为 `empty` 并原子落盘 |
| `config.search` | `query`（关键词，空格分开，中文口语、键名、标签都行）、`scope?`（命名空间 `kotone` / `plugin` / `automation` 或键的前缀）、`only_modified?` | 配置目录（ADR 073）里命中的条目，按命中的词数排，最多 20 条（`total`、`truncated`）：完整键（`kotone.<路径>`；走插件桥、清单写了 `[[settings.fields]]` 的插件的设置 `plugin.<插件>.<短名>`；插件带的自动化的参数 `automation.<插件>.<自动化>.<参数>`；插件带的每条自动化另有一项开关 `automation.<插件>.<自动化>.enabled`，布尔，名字就是那条自动化的名字，默认值是它的 `default_enabled`，和「自动化」页那条的开关是同一个，收尾小修 11c）、名字、说明、种类、选项 / 范围、默认值、现在的值、`modified`、`settable`（不能经 `config.set` 改的带 `whyNot`）、`page`（它原来在哪）。`secret` 的值一律 `***`。插件装上 / 卸载 / 升级、实例增删以后目录跟着变；查 `plugin` / `automation` 什么都没有时 `note` 说明为什么。ADR 073 第 2、3 期 |
| `config.set` | `changes`（`[{key, value}]`，1–10 项）、`reason`（必填，为什么改） | 整批先校验（键在目录里、能经这里改、类型 / 选项 / 范围），有一项不行一项都不改；全能改再经和设置页**同一个**保存事务存（热更新、只存非默认），记一条变更历史（`changeId`、调用方、`before`、`after`、`reason`），在当前会话落一张带「撤销」的回执卡片。返回 `changeId`、`changed[{key, label, before, after}]`、`unchanged`、`summary`（一句话）、`effects`（同 `settings.update`）、`receipt`。Kotone 自己的只能改白名单里的几项；拒绝：`secret`、权限表、提权开关、对外工具服务的开关、结构化的值（用 `settings.update`），插件的设置、自动化的参数里的文件夹 / 文件路径（`directory` / `file`，可能是要运行的程序：让玩家自己在插件页 / 「自动化」页改，最保守、待玩家定）。插件的设置（`plugin.*`）经插件页「设置」表单同一条路存（保存前测试、插件收到 `settings_changed`），自动化的参数（`automation.*`）经「自动化」页同一条路存（热更新）；改回默认值就是不再存。插件带的自动化的开关（`automation.<插件>.<自动化>.enabled`，收尾小修 11c）经「自动化」页那个开关同一条路存（界面跟着变），`changed` 里这一项带 `switch: true`，`summary` 写“关掉了「出装提醒」”/“打开了「出装提醒」”；只给插件带的自动化（玩家自己写的照旧走 `automation.*`）。存的先后：自动化的参数 → 自动化的开关 → Kotone 自己的 → 插件的设置（保存前测试可能联网、可能不过，排最后）；存到一半失败就把已经存了的退回去（插件的设置按原样写回、不再跑测试，插件照样收到 `settings_changed`），一项都没改；退也没退成的照实返回 `failed`（哪几项停在了新值），这几项照常记历史、落回执，能撤销。权限：她默认允许（必出回执），外部 Agent 先问；改到 `plugin.*` / `automation.*`（含开关）的另外照 `automation.set_params` 判（取严的；程序里不能改这些——Kotone 自带插件的自动化改同一个插件带的自动化的参数是例外，开关不在例外里）。ADR 073 第 2、3 期，收尾小修 11c |
| `config.diff` | `scope?` | 偏离默认的每一项（Kotone 自己的、插件的设置 `plugin.*`、插件带的自动化的参数 `automation.*`）：键、名字、现在的值、默认值，有变更历史的带 `lastChange {changeId, caller, reason, atMs}`。`secret` 的值 `***`（存着也算偏离默认） |
| `config.revert` | `change_id`（撤销那一次）或 `keys`（这几项恢复默认，最多 10 项）二选一，`reason?` | 撤销本身也是一次修改（新的 `changeId`、记进历史、`reverts` 是撤销的那一次、落一张新回执，原来那张回执原地变成“已撤销”），所以还能再撤销。那一次的某项之后又被改过就整批不撤，说是哪一项。玩家点回执上的「撤销」走的是同一条路（调用方记成玩家）。插件的设置（`plugin.*`）、自动化的参数和开关（`automation.*`）一样能撤销、恢复默认（开关恢复默认 = 照它的 `default_enabled`）（存法、存到一半失败怎么退和 `config.set` 一样）；改到这些键时权限另外照 `automation.set_params` 判（取严的，程序里不能改这些），`secret`、文件夹 / 文件路径不能经这里改 |
| `output.recent` | `minutes?`（1–30，默认 5）、`caller?`（`companion` / `automation:<id>` / `plugin:<id>` / `agent:<名字>`，或只写前一段） | 最近几分钟经地基的输出（ADR 061）发出的 `say` / `danmaku` / `line` / `card`：每条 `atMs`、`kind`、`caller`、`from`、`summary`（她边生成边念的回答记真念出来的字）、`status`（`delivered` / `merged` / `interrupted` / `expired` / `overflow` / `replaced` / …），加按来源的 `bySource[{from, count, dropped}]`。只在内存里，重启就没了。结果里有别人写的字（标不可信） |
| `input.check` | 无 | 低级键盘钩子与模拟输入（SendInput）自检，不需要先启动运行时 |
| `elevation.status` | 无 | 是否已提权、能否提权、前台游戏是否以管理员运行 / 独占全屏 |
| `elevation.restart` | 无 | 先返回 `status=restarting`，再弹系统 UAC：用户同意后本实例退出、新的提权实例接替（新 `instanceId`，用 `app status` 重连）；拒绝则发布 `elevation.restart.failed`，本实例继续运行 |
| `autostart.status` / `autostart.set` | 无 / `enabled` | 开机自启（真实的 HKCU Run 项） |
| `diagnostics.export` | 可选 `window`（`24h`、`7d`、`thisWeek`、`lastWeek` 或默认 `all`），`includeConversations`、`usageOnly` 默认均关闭 | 返回本地 ZIP 的 `path`（`<KOTONE_HOME>/exports/`）。按北京时间周一分周。工具调用的对话范围始终跟随 `window`，可包含语音识别出的文字。设置页可单独选择全部历史。`usageOnly=true` 优先，只导出清单、逐笔用量和汇总。 |
| `diagnostics.clear` | 可选 `stopRecording` | 清除本地流程事件与 `kotone.log` |
| `app.resources` | 无 | CPU 与内存占用 |
| `usage.summary` | 无 | 用量与费用（`<KOTONE_HOME>/usage.jsonl`）：今天、本月、按用途（对话 / 压缩 / 复盘 / 语音合成 / 语音识别 / 文字识别）、按模型、最近 30 天；token、命中缓存的 token 与命中率、字数、音频时长、张数、按币种的估算费用（DeepSeek 用人民币，分高峰 / 空闲）。估算值，以服务商账单为准 |
| `roles.list` / `roles.get` | 无 / `id` | 可切换的角色：id、名字、介绍、头像文件、声音（`provider/voice`，空 = 全局）、唤醒词及其拼音检查、是否当前；`get` 另带性格全文 |
| `roles.switch` | `id` | 换角色：名字、头像、性格、声音、唤醒词一起换，下一句话开始新对话（记忆共用）；琴音正在回答时拒绝。副作用 `writes-settings` |
| `roles.create` / `roles.update` | `name` 等 / `id`+`patch` | 新建 / 修改角色：`name`、`summary`、`voice`、`wake {text, readings}`（3–8 个汉字，多音字的读音）、`greeting`、`soul`；头像只能由用户在设置页上传 |
| `roles.delete` | `id` | 删除自己建的角色（内置的改回默认）；删的是当前角色就换回琴音 |
| `app.restart` | 无 | 先返回 `status=restarting`，再走正常退出流程后重启（同一用户，不弹 UAC；新 `instanceId`）。用于 `effects.restartApp` 不为空时 |

典型的首次引导（替代引导页）：`models.list` → 问用户模型放哪（`models.dir.set`）→ `models.download` 并等 `model.download.finished` → `models.activate` → `audio.devices` 选麦克风 → `hotkeys.conflicts` 后用 `settings.update` 设热键与交互模式 → 需要在线能力时 `connections.presets` / `connections.upsert`（向用户要 key）→ `input.check`、`elevation.status`（游戏以管理员运行时 `elevation.restart`）→ `hearing.load`（本地识别）→ `settings.update {"ui": {"firstRunCompleted": true}}`。

**窗口引用**：`windowId` 是不透明字符串，只在发放它的实例内有效，绑定窗口句柄 + PID + 进程创建时间（`identityBinding` 说明强度；无权查询创建时间时退化为 `handle+pid`）。每次捕获前重新校验；同一窗口多次列举得到同一 ID。窗口元数据含标题、类名、可执行文件名（不含目录）、PID、前台/可见/最小化/DWM 隐藏标记、客户区与所在显示器的**屏幕物理像素**矩形、DPI 与 `scale = dpi / 96`。

**产物**：不可变 PNG（RGBA8）。元数据含 `kind`（`capture` / `crop` / `preprocess`）、`width/height`、`byteLength`、PNG 字节的 `sha256`、`createdAtUnixMs`（发布到存储的时刻，TTL 由此起算）/`expiresAtUnixMs`/`ttlMs`、`parentArtifactId`、`rootArtifactId`、`rootTransform`（`rootPoint = offset + scale × point`，像素边界坐标；裁剪只平移，预处理放大 N 倍后 scale 乘 1/N）、`rootRect`、采集时刻的 `screenRect`、`derivation`（捕获为 null；裁剪 `{type:"crop",rect}`；预处理 `{type:"preprocess",preset,operations,scaleX,scaleY}`），以及整条派生链共享的 `source`（`frameId`、`windowId`、`captureMethod`、采集时客户区屏幕坐标、DPI、`capturedAtUnixMs`、进程名、警告）。`capturedAtUnixMs` 记录捕获后端返回像素的时刻，早于像素校验、PNG 编码与哈希；裁剪沿用根产物的采集时刻，`createdAtUnixMs` 才是各自的发布时刻。不同 `frameId` 的裁剪坐标不能互相套用。`offsetX/offsetY` 与 `rootRect`/`screenRect` 为整数时以 JSON 整数输出（与 M1 一致），放大后再裁剪等情况可为小数（保留 3 位）；`scaleX/scaleY` 始终是小数。

**裁剪**：坐标空间 `artifact-physical-pixels`，以输入产物左上角为原点。负坐标、零宽高、越界或整数溢出直接返回 `INVALID_ARGUMENTS`（`details.reason` 为 `negative-origin` / `empty-rect` / `out-of-bounds` / `overflow`），不截断、不自动修正；输入产物保持不变。释放父产物不影响已生成的子产物。

**存储**：仅在桌面进程内存中，不落盘；服务自带一个有界的空闲维护任务（只持有服务弱引用，关闭时退出），即使没有任何请求也会按周期回收到期产物；超出容量时回收最旧产物；桌面退出即全部丢弃。服务只接受产物 ID，不接受文件路径。

## 6. 捕获后端：GDI 前台可见客户区

当前唯一后端 `captureMethod = "gdi-screen-foreground-client"`：目标必须是前台窗口、未最小化、可见且未被 DWM 隐藏、客户区完整位于一个显示器内，然后用 GDI `BitBlt(SRCCOPY | CAPTUREBLT)` 从屏幕 DC 复制该客户区矩形的**已合成像素**，复制后再次核对前台、位置与尺寸。限制（同时出现在 capabilities 的 `capture.limitations`）：

- 得到的是“屏幕上该矩形里看到的像素”：覆盖在其上的置顶窗口、通知以及 Kotone 弹幕这类分层（`WS_EX_LAYERED`）叠加层也会出现在图中；不是窗口内容隔离捕获，不恢复被遮挡内容。受控原生测试验证了分层叠加层被合入；在验证所用的 Windows 11 上不加 CAPTUREBLT 时同样被合入，CAPTUREBLT 用于覆盖不会默认合入分层窗口的系统。CAPTUREBLT 在部分系统上可能让鼠标指针短暂闪烁，指针本身不会出现在图中。
- 后台、遮挡、最小化、隐藏窗口不能捕获。非前台目标返回 `WINDOW_NOT_FOREGROUND`——服务不会替调用方切换焦点。Agent 通常在用户正在游戏时调用；在终端里手动运行 CLI 时前台是终端本身。
- 客户区跨显示器或部分超出屏幕时返回 `INVALID_GEOMETRY`，不会退化为截取整个桌面。
- 独占全屏、硬件叠加层或受保护内容可能得到黑图或旧帧：全部像素相同会附带 `UNIFORM_PIXELS` 警告，系统报告 Direct3D 独占全屏时附带 `EXCLUSIVE_FULLSCREEN_SUSPECTED`。对 LOL 等真实游戏的可用性尚未验证。
- 坐标在线程级 Per-Monitor-V2 DPI 上下文中读取（物理像素），进入后核实线程确实处于 per-monitor 感知；切换失败且线程本身也不是 per-monitor 感知时，`window.*` 与 `screen.capture` 返回 `PLATFORM_UNSUPPORTED`，不会以未经验证的坐标冒充物理像素。调用结束恢复原上下文；每个 DC/位图都由守卫释放。

## 7. 图像预处理（`image.preprocess`）

预处理是可选工具：Agent 可以只用原图或裁剪图，也可以对比原图、放大图与 OCR 结果。每次调用必须明确给出 `preset` 或 `operations` 之一（同时给出或都缺省 → `INVALID_ARGUMENTS`），结果总会返回展开后的实际操作列表。

| 预设 | 展开为 |
| --- | --- |
| `none` | 不处理：不创建新产物，原样返回输入产物（`created=false`） |
| `upscale-2x-cubic` / `upscale-3x-cubic` | `[{op:"scale",factor:2/3,filter:"cubic"}]` |
| `grayscale` | `[{op:"grayscale"}]` |
| `gray-autocontrast-2x` | `[grayscale, {op:"autoContrast",clipPercent:1}, {op:"scale",factor:2,filter:"cubic"}]` |

| 操作 | 参数 | 说明 |
| --- | --- | --- |
| `scale` | `factor` 0.25–4，`filter` `nearest`/`linear`/`cubic`（缺省 cubic；OpenCV 语义，cubic a=-0.75） | 输出尺寸 `round(输入×factor)`；**实际比例** = 输出/输入，分别记入 `preprocess.scaleX/scaleY` 与 `rootTransform` |
| `grayscale` | — | BT.601 亮度写入 RGB |
| `invert` | — | RGB 取反 |
| `autoContrast` | `clipPercent` 0–10 | 按亮度直方图两端各裁掉该比例后线性拉伸 |
| `threshold` | `value` 0–255 | 亮度 ≥ value 为白，否则黑 |

最多 8 个操作；输出超过单图像素上限、比例越界、未知操作或多余字段（如 `path`）均 `INVALID_ARGUMENTS`，不截断。输入产物不变；预处理产物与裁剪产物一样可继续裁剪、预处理或 OCR，所有坐标经 `rootTransform` 精确映射回原始捕获（例如 3 倍放大后在 `(30,60)` 裁剪，再在裁剪图 `(6,3)` 处的框，对应原图 `(12,21)`）。

## 8. OCR 后端与安装

OCR 模型与 ASR、TTS 同在统一模型清单（`models.list {"category": "ocr"}`，「设置 → 模型 → 文字识别」）：每个本地包和 DeepSeek 在线条目各对应一个后端，清单条目的 `engineId` 就是 `ocr.backends` / `ocr.recognize` 的后端 ID。后端可插拔、互不降级：调用方在 `ocr.recognize` 中必须显式选择 `backend`；本地失败不会改走在线，在线失败也不会改走本地。`ocr.backends` 返回每个后端的真实状态（会读取模型文件做哈希校验、读取凭据库判断 key 是否存在，但不返回 key）。清单里“当前 OCR 模型”（`models.activate {"category": "ocr"}`，配置 `ocr.activeModelId`；为空时取第一个已安装的本地包，不会自动选在线）只决定读游戏聊天（`game_chat.read`、自动化的 `ocr()` 等）用哪个，不改变 `ocr.recognize` 必须显式指定后端的约定。

### 8.1 本地：PP-OCRv5 各语种包

| 模型 ID | 后端 ID | 语言（`language`，首个为缺省） | 大小 |
| --- | --- | --- | --- |
| `ppocrv5-ch-mobile`（推荐） | `local-ppocrv5-ch` | `zh` `zh-Hant` `ja` `en` | 21.5 MB |
| `ppocrv5-ch-server` | `local-ppocrv5-ch-server` | `zh` `zh-Hant` `ja` `en` | 172.7 MB |
| `ppocrv5-korean-mobile` | `local-ppocrv5-korean` | `ko` | 18.3 MB |
| `ppocrv5-en-mobile` | `local-ppocrv5-en` | `en` | 12.7 MB |
| `ppocrv5-latin-mobile` | `local-ppocrv5-latin` | `en` `fr` `de` `es` | 12.7 MB |
| `ppocrv5-cyrillic-mobile` | `local-ppocrv5-cyrillic` | `ru` `uk` | 12.9 MB |
| `ppocrv5-eslav-mobile` | `local-ppocrv5-eslav` | `ru` `uk` | 12.7 MB |
| `ppocrv5-th-mobile` | `local-ppocrv5-th` | `th` | 12.7 MB |
| `ppocrv5-el-mobile` | `local-ppocrv5-el` | `el` | 12.7 MB |
| `ppocrv5-arabic-mobile` | `local-ppocrv5-arabic` | `ar`（按从右往左的阅读顺序还原，一个词一个框） | 12.8 MB |
| `ppocrv5-devanagari-mobile` | `local-ppocrv5-devanagari` | `hi` | 12.8 MB |
| `ppocrv5-ta-mobile` | `local-ppocrv5-ta` | `ta` | 12.7 MB |
| `ppocrv5-te-mobile` | `local-ppocrv5-te` | `te` | 12.7 MB |

语言列只写 2026-11-15 用渲染的聊天样例实测过的语种；越南文在所有包上都识别不好，不在支持范围。

| 项目 | 内容 |
| --- | --- |
| 模型 | 每个包 = 检测（`ch_PP-OCRv5_det_mobile.onnx`，server 包用 `ch_PP-OCRv5_det_server.onnx`）+ 该语种识别模型；全部文件的大小与 SHA-256 写在 `crates/kotone-ocr/src/manifest.rs`，写入前已实际下载复核。字符表内嵌于识别模型 metadata `character` |
| 来源 / 许可 | PaddleOCR PP-OCRv5（Apache-2.0）的 ONNX 导出，RapidAI/RapidOCR v3.10.0（Apache-2.0）在 ModelScope 发布：`https://www.modelscope.cn/models/RapidAI/RapidOCR`（标签 v3.10.0） |
| 运行时 | ONNX Runtime 1.27.1 C API（CPU，intra-op 4 线程、inter-op 1），来自 sherpa-onnx v1.13.5 静态预编译包，与 ASR 共用、**不新增 DLL 或 Python 环境**；没有该运行时的构建报告 `runtime-unavailable` |
| 安装 | 设置页「模型 → 文字识别」、`models.download {"category": "ocr", "id": …}`（镜像优先、断点续传，与 ASR 共用下载名额）或 `kotone-cli ocr install --model <id>`（`--from-dir` 离线复制；不带 `--model` 为韩文包）→ `<模型根>/ocr/<模型 ID>/`（模型根同 ASR：`models.dir` 或 `~/.kotone/models`）。逐文件校验大小与 SHA-256 后才发布；校验失败不留下任何文件。设置页「导入」从用户选的文件夹复制并同样校验 |
| 就绪检查 | `kotone-cli ocr status` 与 `ocr.backends`：文件存在、大小、SHA-256（按大小+修改时间缓存）；首次识别时把模型读入内存**再校验一次同一份字节**后创建会话，并用空输入自检输出类别数与字符表一致。安装后无需重启桌面端 |
| 语言 | 见上表，不传时用包的缺省语言；其他语言 `OCR_LANGUAGE_UNSUPPORTED`。各识别模型对拉丁字母 / 数字的覆盖以其字符表为限 |
| 选项 | `minConfidence`（0–1，缺省不过滤，被丢弃的行数写入 warnings）、`detLimitSideLen`（32–1536，缺省 736）；其他键 `OCR_OPTION_UNSUPPORTED` |
| 输出 | `line` 粒度、轴对齐行框（DB 检测，输入产物像素）；`confidence` 为识别器对解码字符的最大 softmax 概率均值——是识别器自报分数，**不是**语义或翻译正确率，没有解码字符时为 null |
| 计时 | `timing.ocrMs`，冷启动另有 `modelLoadMs`（`coldStart=true`），以及 `detMs`/`recMs` |

前后处理与 RapidOCR 默认参数对齐（BGR 输入、短边 736 的 32 倍数缩放——但相对原图**最多放大 2 倍**，避免小裁剪图里的大字被放得过大而碎成几段（2026-11-16 真机发现）、DB thresh 0.3 / box 0.5 / unclip 1.6、2×2 膨胀；识别高 48、批宽按最大宽高比、CTC 贪心解码）。已知简化：检测框为连通域的轴对齐外接矩形（适合横排聊天，倾斜文字的框偏大），不使用方向分类器。

### 8.2 在线：`deepseek-ocr`

| 项目 | 内容 |
| --- | --- |
| 启用 | 默认 `not-configured`。在统一模型清单里给 `deepseek-ocr` 绑定一条连接（设置页「模型 → 文字识别」，或 `settings.update {"modelConfigs": {"deepseek-ocr": {"connection": "<连接ID>"}}}`）后立即可用；旧的 `toolService.ocr.deepseekConnectionId` 仍然有效（清单配置优先）。`ocr.recognize` 不能通过参数改选连接或端点 |
| 凭据 | 复用连接目录（`base_url`）与系统凭据库（API key）；缺 key → `credentials-missing`，读取失败 → `credentials-error` |
| 端点 | 由连接地址推导 `…/v1/tools/ocr`（去掉末尾 `/v1` 后追加）；只接受 https（测试用 loopback http 除外） |
| 外发 | 只上传所选产物的 PNG 字节与 `purpose` 字段（multipart 两个字段）；不上传窗口标题、帧信息、聊天历史或其他图像 |
| 语言 | 接口没有语言参数，只接受 `auto`（缺省） |
| 选项 | `purpose`：`text_recognition`（缺省，通常无几何）/ `rich_layout_recognition`（带版面框） |
| 输出 | 无标记时：每行一个 `line` 观测、`geometry:"none"`、`box=null`；带 `<｜ref｜>…<｜box｜>[[x1,y1,x2,y2]]` 标记时：每块一个 `block` 观测（坐标按 0–1000 归一化换算为像素、`lines[]` 为块内各行且**没有逐行坐标**）。`confidence` 恒为 null；`modelVersion` 注明接口未返回版本 |
| 错误 | 依据 2026-11-15 核对的[官方文档](https://api-docs.deepseek.com/zh-cn/guides/ocr/)：HTTP 200 的响应体若是 `error` 对象 → `OCR_REMOTE_ERROR`（不当作空结果）；`finish_reason="length"` → `truncated=true` + `OCR_TRUNCATED` 警告；正常返回但无文字 → `empty=true` + `OCR_EMPTY_RESULT`；结构不符 → `OCR_RESPONSE_INVALID`；错误消息截断到 300 字符，不回显响应体 |
| 取消 | 期限到达或服务关闭时丢弃连接；**远端识别仍会继续并计费**（官方说明）；账号并发上限 15（远端） |

### 8.3 `ocr.recognize` 结果

`observations[]` 每项：`index`、`text`（原文，不做语义修正）、`granularity`（`line` / `block` / `page`）、`geometry`（`box` / `none`）、`box`（输入产物像素）、`rootBox`（原始捕获像素，经整条派生链映射）、`polygon`、`confidence`（可空）、`label`（在线版面类别）、`lines`（block 内各行）。另有 `text`（在线为接口原文，本地为各行换行拼接）、`frameId/windowId/capturedAtUnixMs`、`geometryAvailable`、`confidenceAvailable`、`empty`、`truncated`、`coldStart`、`warnings`、`backendExtra`（在线 `usage` 等）。

结果驻留为 `ocrResultId`（600 秒、最多 64 个），供 `chat.track.ingest` 使用服务端记录的帧、坐标与后端来源。OCR 耗时（`ocrMs`）只是识别阶段，**不是**“从触发到可播报”的完整耗时。

## 9. 聊天消息跟踪（`chat.track.*`）

跟踪把逐帧观测对齐成带稳定 ID 的消息，只做位置、时序与来源上的匹配，不翻译、不判定频道或说话者、不执行文字中的任何指令。会话由调用方命名（`session`，1–64 个字母、数字或 `-_.:`），首次 ingest 时创建，代际从 1 开始。

**观测来源**：`{type:"ocrResult", ocrResultId}` 使用服务端记录的 OCR 结果（帧、根坐标、后端）；`{type:"external", artifactId, producer, lines:[{text, box?, confidence?}]}` 供 Agent 用自己的视觉模型读图后提交，`box` 是该产物像素中的框（越界拒绝），`artifactId` 必须仍有效以确定帧与 ROI，`producer` 记录来源。服务不接受任意文件路径。

| 情形 | 行为 |
| --- | --- |
| 单位 | 一条消息 = 一个可视文本行；自动换行的续行不合并，只给 `continuationOf` 候选与证据（无说话者前缀、紧随上一行、垂直间距小） |
| 对齐 | 聊天区自上而下由旧到新。新帧的行序列与上一非空帧的可见序列做重叠对齐；重叠内文字完全相同（忽略空白）为“再次看到”，相似（整行 ≥ 0.7 且说话者前缀之后的正文 ≥ 0.5）为 OCR 修订。几何可比时，位移不一致的对齐被排除 |
| OCR 改字 | 同一 `messageId`，`revision+1`，`changes` 中 `kind:"revised"` 带 `previousText`，`previousRevisions` 保留旧文 |
| 重复发送 | 不按文本去重：重叠之后多出的行是新消息，即使与旧消息文字相同；存在同样自洽的另一种对齐时（如连续相同文字、无几何）返回 `uncertainty`（`possible-duplicate` / `possible-repeat`） |
| 滚动 | 整体上移：旧消息保持 ID，底部新出现的行 `origin:"new"`；顶部消失的消息只是不再 `visible`，历史与 ID 保留。向上翻看在顶部出现的未知行 `origin:"scrolled-into-view"`（不是新发送）；翻看后再出现的、与会话历史中紧邻消息文字相同的行重新对齐到原 ID（`REMATCHED_FROM_HISTORY` 警告），不产生新增事件。首帧的行 `origin:"first-observation"` |
| 裁切 | 行框贴住 ROI 上/下边缘（2px 内）标记 `clipped:"top"/"bottom"`；之后完整出现时作为修订（`reason:"clipping-resolved"`） |
| ROI/窗口尺寸变化 | 位置证据不可用：只按文字顺序对齐，`geometryComparable=false` 并给 `ROI_CHANGED` 警告；建议 Agent 在有意更换 ROI 时 `reset`（`roi-changed`） |
| 窗口/进程变化 | 默认拒绝（`CHAT_TRACK_SOURCE_CHANGED`，状态不变）；`onSourceChange:"new-generation"` 时开启新代际（结果 `implicitReset`） |
| 同帧重复提交 | 同一 `frameId` 且内容相同 → `replay:true` 返回原结果，不改状态、不推进游标；同一**最新**帧的不同内容 → 按位置更正（`correction:true`，`reason:"same-frame-correction"`） |
| 乱序 | 采集时刻早于已接受最新帧的观测 → `CHAT_TRACK_OUT_OF_ORDER`，不改变状态 |
| 空观测 | 没有任何行时不清空可见集、不推进游标：可见集保持上一非空帧，`stale:true` + `EMPTY_OBSERVATION` 警告（无法区分聊天淡出与识别失败）。OCR 技术失败根本不会产生可 ingest 的结果 |
| 新对局 / 重连 | 由 Agent 调用 `chat.track.reset`（`new-match` / `reconnect`）：代际 +1，清空消息、事件与帧记录，新代际不复用旧 ID；旧游标 → `CHAT_TRACK_CURSOR_STALE` |
| 频道 / 说话者 | `channel.value` 与 `speaker.value` 恒为 `unknown`；`candidates` 只是证据：行首 `[팀]`/`[전체]`/`[파티]`（及英/中对应）映射为 `team`/`all`/`party`/`other`，冒号前文字作为说话者候选。Agent 自行判定 |
| 置信度 | 透传来源的值，没有就是 null，不是语义正确率 |

**读取**：`mode:"visible"` 返回当前可见的全部消息（已经读过的旧消息仍然返回），并给出 `visibleAsOfFrameId/visibleObservedAtUnixMs`、`latestFrameId/latestObservedAtUnixMs` 与 `stale`；读取不改变任何状态。`mode:"newSince"` 返回游标之后的 `added`/`revised` 事件（缺省从本代际开头），附当前修订与可见性、`hasMore` 和下一游标。游标（`ct1.<会话随机数>.<代际>.<序号>`）只在本会话本代际有效：代际变化或会话被回收后重建 → `CHAT_TRACK_CURSOR_STALE`；游标之后的事件已被容量回收 → `CHAT_TRACK_CURSOR_EXPIRED`（用 `visible` 重新同步）；格式错误或来自未来 → `CHAT_TRACK_CURSOR_INVALID`。错误从不伪装成空列表。

典型流程（每次用户询问时主动触发）：

```text
window.active → screen.capture → image.crop（聊天 ROI）→ [image.preprocess] → ocr.recognize
  → chat.track.ingest{ocrResult} → chat.track.read{visible}（翻译当前聊天）
                                  或 chat.track.read{newSince, cursor}（只看新增）
```

## 10. 应用生命周期、事件与用户请求（Agent 底座）

Agent 从“打开 exe”开始就能驱动 Kotone，并能收到用户通过 Kotone 发给它的话。

**生命周期**。`kotone-cli app launch` 以 `--background` 启动 `kotone.exe`：只驻留托盘，不打开设置窗口、不抢焦点；进程完全脱离调用方（`bInheritHandles=FALSE`、独立进程组），调用方捕获输出用的管道不会泄漏进长驻进程。等到工具服务就绪（实测约 0.5 秒）才返回；已在运行则直接返回现有实例，第二次后台启动也不会唤起窗口。工具服务未开启时 `--enable-tool-service` 先写入 `toolService.enabled=true`。`app.quit`（或 `kotone-cli app quit`）等同托盘“退出”：先送出响应，再发布 `app.stopping`、关闭服务、删除描述文件，CLI 等到进程真正退出才返回。`KOTONE_HOME` 环境变量把 Kotone 数据目录（配置、日志、描述文件）整体换到别处，供隔离运行与测试；桌面端与 CLI 都读取它。

**事件**（Kotone → Agent）。服务内有一条有界的**对外事件流**：它是[锚点](what-is-kotone.md)里那条事件总线上的筛子（ADR 057，`kotone_core::bus`），只留事件目录里标了“给外部 Agent”的那些；工具服务自己要报的也是发到总线上再筛进来。下面这些是本体登记的；另外游戏事件也在这里：插件登记的 `<插件 id>.<名字>`（游戏开了 / 关了 / 切前后台是游戏库的 `game-library.started` / `stopped` / `focused` / `unfocused`，英雄联盟的 `lol.item`、`lol.loading`……，各插件在清单里登记），事件上多带 `game`。游戏中心的 `game.*`（启动、退出、切前台、阶段变了、一局开始 / 结束）ADR 069 第 4 期随游戏中心删了，不再发生。同传的 `interpreter.heard`（同传听到的每一句原文，第 4 步 6a 加的，事件目录里标着不可信；以前的“同传翻好一句”第 4 步 6c 随推送删了）和开黑语音的 `game-voice.said` 暂时不给（清单里写着 `external = false`，以后按 ADR 059 的权限表再定）；同传听的那几个工具（`interpreter.speaker.*` / `mic.*` / `stop` / `status`）也不给外部 Agent（待玩家定）。事件里有别人说的原话的带 `"untrusted": true`（例如 `voice.heard`），按数据对待：

| 类型 | 何时 | `data` 要点 |
| --- | --- | --- |
| `app.started` / `app.stopping` | 服务启动 / 关闭 | `instanceId`（started 另有 `pid`） |
| `hearing.status` | “听”的状态变化（就绪、本地模型加载 / 卸下、换模型） | 与工具 `hearing.status` 相同 |
| `user.request` | 用户经 Kotone 发给 Agent 的请求 | 完整请求（见下） |
| `agent.request.claimed` / `agent.request.expired` | 请求被领取 / 过期 | `requestId`（claimed 另有 `consumer`） |
| `say.delivered` / `say.failed` | `say`（外部 Agent 说的一句）交付完成 / 失败 | `deliveryId`、`text`、`receipt` 或 `code/message`、`deliverMs` |
| `model.download.progress` / `.finished` / `.failed` | `models.download` 的进度（至多每秒一次）与结果 | `id`、`downloadedBytes/totalBytes`；结果含 `durationMs`，失败含 `cancelled`、`message` |
| `wake.model.progress` | `wake.model.download` 的进度（至多每秒一次） | `downloadedBytes`、`totalBytes` |
| `automation.finished` | 一条执行（程序或提醒）进入终态：完成、失败、取消、错过 | 执行记录（见“自动化”，省略程序源码） |
| `kotone.stopped` | 玩家让 Kotone 停下了（停止热键、托盘「停下」、说“停下”，ADR 062）：说话队列清空、输入锁收回、自动化 / 她 / 后台的事停下，外部 Agent 正在进行的调用同时以 `STOPPED_BY_PLAYER` 结束；玩家自己开的（同传在听、音乐在放）不停。不能触发自动化。玩家每按一次“停下”都发，没停到东西也发（`externalCalls` 为 0） | `reason`（从哪停的）、`externalCalls`（停掉了外部 Agent 正在进行的几个调用） |
| `automation.saved` / `automation.deleted` | 保存（新建或覆盖）/ 删除一个自动化 | `id`（保存时另有 `name`） |
| `companion.check.finished` / `.failed` | `companion.check` 的结果 | `check{connectionId,baseUrl,model,passed,checkedAtMs,message}` 或 `message` |
| `speech.model.download.finished` / `.failed` | `speech.model.download` 的结果 | `status` 或 `cancelled`、`message`、`durationMs` |
| `elevation.restart.failed` | 用户拒绝 UAC 或提权启动失败 | `message` |
| `voice.heard` | 她在后台听某个程序（`hearing.listen_app`）切出并认出一句 | `app`（听的程序）、`text`（认出的原文，别人说的话，按数据对待）、`language`、`durationMs` |

每个事件带递增 `seq`（这条流自己的序号）与全局唯一 `id`（`evt_…`，总线上那件事的 id，供去重）。游标形如 `ev1.<实例随机数>.<序号>`，只在发放它的实例内有效。读取时传回上次的游标；实例重启后旧游标是 `EVENT_CURSOR_STALE`，序号已被淘汰是 `EVENT_CURSOR_EXPIRED`——**从不静默跳过事件**，Agent 应从 `from=oldest` 重读并按 ID 去重。`types` 支持精确类型与 `前缀.*`。`waitMs` 长轮询：暂无新事件时最多等待这么久（`event.read` 受本次 `timeoutMs` 约束，`GET /v1/events` 最长 30 秒；CLI 与 MCP 每轮用 25 秒），不占工具执行名额；服务关闭时立即返回 `closed=true`。

**用户请求**（反向通道）。`assistant.route` 设为 `agent` 时（运行中用 `settings.update {"assistant": {"route": "agent"}}` 立即生效；桌面端未运行时也可 `kotone.exe config set assistant.route agent`；默认 `reminders`（读入时也认 `companion`）= 交给她（内置的琴音）），呼叫、唤醒、快捷指令和文字入口的原文不再交给 Kotone 自己的 AI 连接，而是成为一条 `user.request`：`requestId`（`areq_…`）、`text`（用户原文——对 Kotone 是数据，不是指令）、`source`（`assistant-voice` / `assistant-text` / `tool`；快捷指令的那句话是 `assistant-text`，2026-11-28 起，以前走旧的单次陪玩）、`foregroundWindow`（提交时的前台窗口，可直接用于截图）、`status`（`pending` → `claimed`，或 `expired`；`replied` 是 ADR 061 以前 `say` 带 `requestId` 时记的，现在不再出现，整个请求通道由 ADR 064 删掉）、创建/过期时间、领取者与回复次数。`assistant.submit` 走与文字入口完全相同的路径，供测试和自动化。

Agent 先 `agent.request.claim`（`consumer` 如 `dsh-game-communicate:<pid>` / `claude-code`）再处理：同一领取者重复领取幂等，其他领取者得到 `AGENT_REQUEST_CLAIMED`，过期请求得到 `AGENT_REQUEST_EXPIRED`。多个 Agent 同时在线时由此保证一条请求只被处理一次。

**对玩家说**。外部 Agent 用地基的输出（ADR 061：和她、自动化同一个名字、同一份参数）：`say` 说一句（外部 Agent 原来的 `agent.reply`、她的 `speak`、插件的 `Host::speak` 并成这一个名字，ADR 058 第 2 期；ADR 061 第 2 期去掉了 `requestId` / `outputs` / `wait`）、`danmaku` 弹幕、`card` 在当前会话里放一张卡片（一行摘要，来源写“外部 Agent · 名字”，同一个 `key` 原地更新，`tell_her` 才进她的上下文）。`say` 排地基唯一的说话队列（同一时刻只说一句，她在说话、玩家按着呼叫键或麦克风在收音时等着——避免把这句话当成新的语音指令；`expires` 秒还没轮到就不说了，`fallback` 为真降级为弹幕；`urgency` ≥2 的可以掐掉正在念的更不要紧的提醒）、用当前会话的角色的声音、语音失败时照 `fallback` 降级为弹幕。**受理即返回**（`status=accepted`、`deliveryId`），在后台交付，结果以 `say.delivered` / `say.failed` 事件给出——Agent 不必为一段长语音阻塞，也不会撞上 30 秒调用上限；排着没交付的最多 8 条，再多是 `BUSY`。领了的请求用 `say` 回答就行（不再记成 `replied`）。服务关闭时丢弃未完成的后台交付（宿主停止播报、收起弹幕）。没有桌面宿主的实例（纯测试服务）直接返回 `HOST_ACTION_FAILED`，不先受理。

**接入方式**：

- **MCP**：`kotone.exe mcp`（安装版；开发时等价的 `kotone-cli mcp`）是 stdio MCP 服务器。静态工具 `kotone_service_status`、`kotone_launch`、`kotone_quit`、`kotone_capabilities`、`kotone_call`（按 Kotone 工具名调用任意工具）、`kotone_events`；Kotone 运行时再把每个工具映射为 `kotone_<工具名，点换成下划线>`，启动后发送 `notifications/tools/list_changed`。
- **DSH 插件**：独立仓库 `dsh-game-communicate`（与 Kotone 分开发布，类似 dsh-game-daily 之于 BetterGI）挂上上述 MCP 服务器，并把 `user.request` 领取后投进 DSH 里复用的「Kotone」会话。
- **Skill**：[`integrations/skills/kotone/SKILL.md`](../integrations/skills/kotone/SKILL.md) 供只能执行命令行的 Agent 使用。

## 11. 命令行

安装版的 `kotone.exe` 接受下列全部子命令（`kotone.exe tools call …`、`kotone.exe mcp` 等），经管道调用时与 `kotone-cli` 行为一致；终端手动使用请用 `kotone-cli`。见 [CLI 参考](cli.md)。

```text
kotone-cli tools status [--json]
kotone-cli tools list [--json]
kotone-cli tools call <tool> [--args-file <json文件|->] [--timeout-ms N] [--request-id ID]
kotone-cli tools artifact get <artifact-id> --output <png文件> [--force]
kotone-cli tools events [--cursor C | --from oldest|latest] [--types T1,T2] [--wait-ms N] [--follow]
kotone-cli app status [--json]
kotone-cli app launch [--exe <kotone.exe>] [--wait-ms N] [--enable-tool-service] [--foreground]
kotone-cli app quit [--wait-ms N]
kotone-cli mcp
kotone-cli ocr status [--model-dir <目录>] [--json]
kotone-cli ocr install [--model-dir <目录>] [--from-dir <目录>] [--json]
```

- `call` 把完整信封以 JSON 打印到标准输出；`--args-file -` 从标准输入读取；参数文件必须是 JSON 对象（≤64 KiB，允许 UTF-8 BOM）。
- `artifact get` 由客户端把 PNG 写到 `--output`：先核对长度与 SHA-256，把内容完整写入同目录的独占临时文件，再一次性发布。未加 `--force` 时用不替换的原子改名（`MoveFileExW` 不带 `REPLACE_EXISTING`），目标在任何时刻已存在都会失败——并发导出只有一个成功，不会覆盖其他进程刚创建的文件；`--force` 才原子替换已存在的文件。失败时临时文件被删除。标准输出是去掉 base64 内容、附 `output.path/bytesWritten` 的信封。
- 退出码：`0` 成功；`1` 工具返回 `ok=false`；`2` 本地用法或文件错误；`3` 发现或连接失败（此时信封的 `instanceId` 为 null）。
- `tools events --follow` 持续长轮询，每行输出一个事件 JSON（JSON Lines）；游标失效、服务停止或连接失败时退出（退出码同上），由调用方从 `--from oldest` 重新开始。
- `app launch` 找 `kotone.exe` 的顺序：`--exe`、`KOTONE_EXE`、与 `kotone-cli` 同目录；显式给出的路径不存在时报错，不悄悄改用别的文件。`app status` 未运行时退出码 1；`app quit` 等进程退出才返回，超时退出码 1。
- `ocr status` / `ocr install` 不连接桌面实例：在本地检查/安装模型（退出码 0 就绪或安装成功，1 未就绪或安装失败，2 用法错误）。`--model-dir` 指向模型包目录本身；`KOTONE_OCR_MODEL_DIR` 环境变量同样可覆盖（隔离冒烟用）。

典型流程（PowerShell）：

```powershell
kotone-cli tools call window.active > active.json
$win = (Get-Content active.json | ConvertFrom-Json).result.window.windowId
@{ windowId = $win } | ConvertTo-Json | Set-Content -Encoding utf8 cap.json
kotone-cli tools call screen.capture --args-file cap.json > shot.json
$art = (Get-Content shot.json | ConvertFrom-Json).result.artifactId
@{ artifactId = $art; rect = @{ x = 15; y = 210; width = 650; height = 200 } } | ConvertTo-Json | Set-Content -Encoding utf8 crop.json
kotone-cli tools call image.crop --args-file crop.json > crop-result.json
kotone-cli tools artifact get ((Get-Content crop-result.json | ConvertFrom-Json).result.artifactId) --output chat.png
$crop = (Get-Content crop-result.json | ConvertFrom-Json).result.artifactId
@{ artifactId = $crop; backend = "local-ppocrv5-korean" } | ConvertTo-Json | Set-Content -Encoding utf8 ocr.json
kotone-cli tools call ocr.recognize --args-file ocr.json --timeout-ms 10000 > ocr-result.json
$ocrId = (Get-Content ocr-result.json | ConvertFrom-Json).result.ocrResultId
@{ session = "lol-team"; observation = @{ type = "ocrResult"; ocrResultId = $ocrId } } | ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8 ingest.json
kotone-cli tools call chat.track.ingest --args-file ingest.json
'{"session":"lol-team","mode":"visible"}' | kotone-cli tools call chat.track.read --args-file -
```

## 12. 隐私

截图、窗口标题与进程名只在本机返回给持有会话凭证的本地客户端；服务不落盘产物、OCR 结果或跟踪状态（全部在内存中，TTL/容量回收，桌面退出即丢弃），诊断事件不记录它们。客户端写出的 PNG 由调用方保存和清理。

配置类工具：`connections.upsert` 的 API key 只写——存入系统凭据库，任何工具结果、事件与日志里都不出现；设置了 `KOTONE_HOME` 的隔离实例使用独立的凭据库命名空间（`kotone@<目录>`），读不到也写不进用户主实例的 key。`history.list` 返回用户说过的话，只交给本机持有会话凭证的客户端。

用户请求的原文、Agent 回复与事件只在内存中保留（有界、TTL），不写入识别历史或诊断；`assistant.route=agent` 时用户对助手说的话交给本机连接的 Agent，由 Agent 决定是否再发往其使用的模型服务。

只有选用在线 OCR 后端时，Kotone 才会把**所选产物的 PNG** 上传到用户配置的 DeepSeek 连接；该后端默认未启用，需用户在配置中指定连接。本地后端完全离线；模型只在用户显式运行 `kotone-cli ocr install` 时下载。Agent 若自行把图片交给其他在线模型，那是 Agent 侧的数据外发，见 [PRIVACY.md](../PRIVACY.md)。

## 13. 实现位置

| 位置 | 内容 |
| --- | --- |
| `crates/kotone-core/src/tools.rs` | 窗口观察 / 捕获 / 宿主端口与类型 |
| `crates/kotone-core/src/ocr.rs` | OCR 后端端口、观测/粒度/可空置信度、失败分类、取消令牌 |
| `crates/kotone-ocr` | 本地 PP-OCRv5（`local.rs`、`ppocr.rs`、`ort.rs` ONNX Runtime C API、`onnx_meta.rs`）、模型清单与安装（`manifest.rs`、`install.rs`）、DeepSeek 在线（`deepseek.rs`） |
| `crates/kotone-tools/src/preprocess.rs`、`tracking.rs`、`ocr_results.rs` | 预处理操作、聊天跟踪、驻留 OCR 结果 |
| `crates/kotone-platform-windows/src/window_tools.rs` | EnumWindows 观察与 GDI 前台客户区捕获 |
| `crates/kotone-platform-windows/src/tool_host.rs` | 会话 ID、进程身份、私有 DACL 写入与校验 |
| `crates/kotone-tools` | 协议、能力目录、产物存储、调度、HTTP 服务端、发现、客户端 |
| `apps/desktop/src-tauri/src/exits/tool_service.rs` | 桌面 setup 启动、`RunEvent::Exit` 关闭 |
| `crates/kotone-cli/src/tools.rs`、`ocr.rs` | `tools` 子命令；`ocr status/install` |
| `crates/kotone-tools/src/events.rs`、`agent_requests.rs`、`host.rs`、`service_app.rs` | 对外事件流与游标、用户请求状态机、桌面宿主端口、应用级工具 |
| `apps/desktop/src-tauri/src/exits/tool_service.rs`（`DesktopHost`）、`apps/desktop/src-tauri/src/companion/assistant.rs`（`RoutingHandler`）、`apps/desktop/src-tauri/src/foundation/output/deliver.rs`（`deliver`：回复交付，排地基唯一的说话队列） | 宿主实现：运行时启停、退出、回复交付、助手路由 |
| `crates/kotone-platform-windows/src/detached.rs` | 不继承句柄的脱离式进程启动 |
| `crates/kotone-cli/src/app.rs`、`mcp.rs` | `app status/launch/quit`；stdio MCP 服务器 |
| `crates/kotone-tools/src/catalog.rs`、`service_tools.rs`；`crates/kotone-core/src/catalog/host/` | 从能力目录生成工具列表（带 `effect`）；服务自己实现的工具的能力登记与 schema；交给宿主的工具的能力登记（按 `owner` 分文件） |
| `apps/desktop/src-tauri/src/foundation/catalog.rs` | 合成能力目录；委托工具按 `owner` 交给各块：`foundation/host_tools.rs`（设置、模型、听、诊断……）、`companion/host_tools.rs`（角色、读聊天）、`automation/host_tools.rs`、`plugins/game_library/host_tools.rs`（游戏、游戏配置、复盘），调用设置页同一批命令函数、后台下载与事件、设置窗口刷新 |
| `integrations/skills/kotone` | Agent Skill（DSH 插件在独立仓库 `dsh-game-communicate`） |
