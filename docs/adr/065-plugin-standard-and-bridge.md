# ADR 065：插件标准和插件桥

落在：**插件**（插件桥）。插件只有一种：照“Kotone 插件标准”写的 MCP 服务器。插件桥 = 这份标准 + 官方 Rust SDK（`kotone-plugin`）。内置插件编进 Kotone、第三方单独起进程，两者用同一套接口（原则 5，待办 4 的前半）。

状态：已采纳（2026-11-29）· 第 3 步第 1 期 · 依赖：第 2 步全部（ADR 055–064）

## 玩家能看到什么变化

- 基本感觉不到。
- 插件页上每个插件多一个状态：未启动 / 启动中 / 运行中 / 重试中 / 出错 / 已停止。出错时写原因，有“重启”按钮。
- 插件只在需要时启动（例如 CS2 插件等 CS2 开了才起来），不玩的时候不占内存。
- 用旧标准（0.1）写的第三方插件还能用它的工具，但它的事件暂时收不到，插件页上写“这个插件要升级到新标准”。

## 现状（照代码核实，2026-11-29）

- **内置插件**走 Rust 私有接口：`trait Plugin`（9 个方法）和 `trait Host`（约 40 个方法，`kotone-plugin-api/src/lib.rs:730,804`），宿主是外壳 `plugins.rs` 的 `DesktopHost` 和一张写死 7 个插件的静态表（`:47`）。`Host` 的方法按用途分：
  - 发事件：`game_observe`、`game_claim`、`game_event`、`playing_game`
  - 读听看：`listening`、`background_task_listeners`、`she_is_audible`、`screen_text`、`local_ocr`、`download_local_ocr`
  - 输出：`speak`、`push`、`push_done`、`push_enabled`、`emit`、`player_says`
  - 输入：`send_to_game`
  - 凭据和存储：`secret` / `set_secret` / `delete_secret`、`settings` / `update_settings`、`data_dir`
  - 下载：`download`；登录窗：`open_web_window` 等 4 个；合成：`synthesize`、`can_synthesize`
  - 其他：`spawn`、`process_ids`、`process_command_line`、`companion_enabled`……
- **清单** `Manifest`（`:57`，不许未知字段）有 17 个字段，**没有版本字段**，没有设置字段（设置表单是前端组件 `plugins/<id>/ui/index.ts`），工具在 Rust 代码里定义、不在清单里。
- **第三方插件**是普通 MCP 服务器（`kotone-remote-plugin`，8568 行）：清单从服务器的 `kotone://manifest`、Kotone 带的预设、玩家本地的 `manifest.json` 三处合并（`HOST_STANDARD = "0.1"`）；观察项定时调只读工具、变了就发事件，只进自动化；`kotone-cli plugin check`；老插件快照测试（`tests/old-plugins/`，“快照不许为了让测试过而改”）。第三方的宿主 `RemoteHost` 只实现开关、设置、数据目录、`spawn`、`game_event`、凭据，其余一律拒绝。
- **启动**：`kotone-mcp/src/stdio.rs` 把子进程放进 Job Object、环境变量只给白名单；Kotone 以管理员运行时用普通权限启动子进程，降不下来就不启动（`:238`）。代码里没有 sampling、elicitation。
- **依赖**：`kotone-plugin-api` 依赖并重导出 `kotone-core`，所以 7 个插件都间接依赖本体；另有 5 个直接依赖 `kotone-core`、3 个直接依赖 `kotone-platform-windows`、英雄联盟依赖 `kotone-mcp`。边界测试（`kotone-plugin-api/tests/boundaries.rs:66`）允许这些。
- `docs/plugin-standard.md` 已经不存在，但代码注释和 `CHANGELOG.md:58` 还在引用。外部的 Steam 插件仓库 `l1veIn/kotone-plugin-steam` 照 0.1 写。

## 设计

### 两样东西：标准和 SDK

1. **Kotone 插件标准**（新写 `docs/plugin-standard.md`，版本 0.2）：跟语言无关，任何能写 MCP 服务器的语言都能照着写。Kotone 要守住的是这份标准。
2. **官方 Rust SDK**：`crates/kotone-plugin`，替掉 `kotone-plugin-api` 和 `kotone-remote-plugin`。
   - `kotone-plugin`（默认）：标准里的类型 + 写插件用的 SDK，**不依赖 `kotone-core`**。插件只依赖它（文件夹规矩 2）。
   - `kotone-plugin` 的 `host` 特性：Kotone 这边的宿主实现，依赖 `kotone-core`，只有外壳打开它。
   - Python SDK 先不做（锚点“开工前查漏”）。锚点文件夹那一节原来写着“Rust 库 + Python 包”，玩家 2026-11-29 定了改成“Rust 库”。

**内置插件和第三方用同一套接口**：内置插件编进 Kotone，经进程内的 MCP 传输（内存里的一对管道）和宿主说话；第三方经 stdio 或 Streamable HTTP。插件代码看不出区别。

### 清单（`plugin.toml`，第三方也可以从 `kotone://manifest` 资源给出同一份）

必填：

```toml
manifest_version = 2          # 清单格式
kotone = ">=0.2"              # 最低 Kotone 版本
bridge_api = 1                # 桥的级别
id = "lol"                    # [a-z0-9-]，发布后不能改
name = "英雄联盟"
version = "0.2.0"
```

可选的段（每段的细节写进标准，这里只列有哪些）：

| 段 | 内容 |
|---|---|
| `[[tools]]` | 工具名、说明、参数 Schema、`effect`（只读 / 动本机 / 动游戏 / 对外）、`visible_to`（伙伴 / 自动化 / 页面 / 外部 Agent） |
| `[[events]]` | 事件名、主版本、JSON Schema；同一主版本里只许加字段 |
| `[state]` | 本插件上报到地基共享状态表的 JSON Schema（ADR 075）；插件经桥调用 `state.put` / `state.patch` 静默更新，停或崩时宿主自动清空 |
| `[[methods]]` | 给哪个入口（`game_chat.send` / `game_chat.read` / `game_voice.say`）、哪个游戏、哪个场景；内容是一段按键顺序数据，或者一个工具名 |
| `[[resources]]` | 要用的共享资源：麦克风、扬声器、热键、屏幕区域 |
| `[activation]` | `always` / `on_game = ["lol"]` / `on_demand` |
| `requires` / `uses` | 硬依赖 / 软依赖的插件 id（例如 `requires = ["game-library"]`） |
| `[[pages]]`、`[[cards]]`、`[settings]`、`[sidebar]` | 界面，见 ADR 066 |
| `skills/` 目录 | 技能（SKILL.md），见下 |
| `automations/*.luau` | 自带的自动化，见 ADR 067 |
| `[[sources]]`、`[[notices]]` | 数据开关和风险说明、许可和出处（照现在） |
| `[declares]` | 进程层面的事：`network = ["op.gg"]`、`files`、`spawn`、`external_writes` + `cleanup` 工具。只作公开说明，装插件时写明“这些 Kotone 管不住” |
| `[i18n]` | 默认语言；玩家看的文字在 `messages/<BCP47>.json` |

**命名**：插件 id 发布后不能改；插件的工具、事件、方法、设置、`ui://` 地址一律以 `<id>.` 开头，桥负责检查；`kotone.`、`ui://kotone/` 和内置插件的 id 保留，第三方不能用。

### 插件桥给插件的东西

原则 5 的三样，加锚点“开工前查漏”定的六样宿主服务：

| 类 | 桥提供 | 说明 |
|---|---|---|
| 1 | 发事件与更新状态 | 只能发清单里登记过的事件（按 Schema 校验，每秒最多 20 条）；另可经 `state.put` / `state.patch` 静默更新本插件命名空间下的世界状态表（不上总线，ADR 075） |
| 1 | 读“听和看” | `listen_app`（录某个程序的声音，一句一句给文字）、`screen.ocr`、本地 OCR；都按权限表的“只读”查，插件关着就停。`listen_app` 第 4 步 6a（ADR 068 / 071，同传）接上：`kotone/listen.start`，听某几个程序或者玩家的麦克风，每句给原文、语种、哪个程序 / 麦克风；要声明扬声器 / 麦克风，只在副作用标了 `listens-to-game-audio` / `listens-to-microphone` 的工具调用里放行，麦克风让着呼叫、说话键，谁在听显示在悬浮窗上，插件停了、崩了就停，不存录音；**只给 Kotone 自己带的插件**（第三方给不给待玩家定；开放以前宿主要自己加“开了不读”的上限） |
| 2 | 注册方法 | 见下“入口回调” |
| 3 | 声明共享资源 | 麦克风、扬声器、热键、屏幕区域由地基协调；没声明的拿不到 |
| 服务 | 凭据 | `secret.get/set`，只能读写自己那份（Windows 凭据管理器，条目名 `<id>:<名字>`），永远不进日志和诊断 |
| 服务 | 数据目录 | 宿主分配 `<KOTONE_HOME>/plugins/<id>/{data,cache,logs}`，经环境变量告诉插件 |
| 服务 | 下载 | 和模型下载共用一个队列 |
| 服务 | 网页登录小窗 | 打开 / 是否开着 / 读这个窗口的 Cookie / 关闭（网易云扫码登录用） |
| 服务 | 用当前角色的声音合成 | 返回 PCM。**只在入口回调里能用**（`game_voice.say` 的方法），其余时候拒绝，免得插件拿她的声音绕过说话队列（ADR 061） |
| 服务 | 伙伴在不在出声 | 一个状态，音乐靠它压低音量 |
| 服务 | 声音合成得出合成不出 | `kotone/voice.status`：现在用的声音合成得出能送进虚拟麦克风的 PCM 没有（Windows 系统语音合成不出）；不合成、不出声，谁都能问。第 4 步 3b（ADR 068，游戏语音的状态）加的 |
| 服务 | 以管理员身份运行程序 | `kotone/elevated.run`：宿主弹一次 UAC，运行插件自己目录里（`data/…` / `cache/…`）的一个 `.exe`、等它结束（最多 300 秒，到点不杀），回退出码；玩家拒了、运行不了、到点都回 `unavailable`。**只给 Kotone 自己带的插件**（插件进程一律降权，第三方没有提权的口子），**只在这个插件正有一次工具调用在进行时**（询问规则已经照工具的副作用标记 `shows-uac-prompt` 问过），或者带着这一次工具调用里拿的提权票据 `kotone/elevated.ticket`（一次性、10 分钟作废、只认发给这个插件的；票据也只在工具调用里发）——工具先回了以后还在跑的后台任务（下得慢的 VB-CABLE 安装）用它。第 4 步 3b（ADR 068，游戏语音装 VB-CABLE；票据是审查 2 加的） |
| 服务 | 改自己的设置 | `kotone/settings.update`：只写给的这几项（短名 → 新值，`null` = 恢复默认），照清单 `[[settings.fields]]` 校验（`secret`、没有的字段、Kotone 自己记的 `trusted`、类型不对、超出范围都回 `invalid_params`；`secret` 用 `secret.set`）；存好以后插件页的表单重新读，不给插件自己发 `settings_changed`；存着的格式比清单旧、还没迁成的照旧的版本号存（下次启动再迁）。**只给 Kotone 自己带的插件、只在工具调用里**（第三方、插件自己的后台回 `denied`）。第 4 步 4a（ADR 068，网易云的播放条上调音量、音乐页上换音质）加的 |
| 服务 | “玩家开的”标记 | ADR 062：玩家按“停下”时标着的不停（不给插件发 `stop`）。**标上按调用记账**：插件在开始这件事的那一次工具调用的结果 `_meta` 里声明 `kotone/playerStarted`（名字的数组），宿主照这一次调用的来历认——玩家刚在这个插件的页面上点了的那一次页面调用、伙伴处理玩家亲口的话的那一轮——不是就标不上、去掉同名的旧标记；同时进行的别的调用拿不走、也借不到；工具没做成的不算。去掉用 `kotone/player_started.clear`（随时都行）；插件停了、崩了宿主把它的都去掉。**只给 Kotone 自己带的插件**（第三方回 `denied`、声明的不理；外壳另有一张能标的插件名单，现在只有音乐）。第 4 步 4a（ADR 068，网易云放歌）加的 |
| 服务 | 游戏允不允许自动化输入 | `kotone/game_input.allowed`：插件给游戏的进程名（`YuanShen.exe` 这样，1 到 8 个），宿主照游戏库认成游戏，再照权限表里那个游戏的“允许自动化输入”（ADR 060）回让不让、不让时是哪个游戏（id 和名字，写给玩家看去哪打开）；游戏库认不出的不算。只读，不动任何东西。**只给 Kotone 自己带的插件、只在工具调用里**（第三方、插件自己的后台回 `denied`）。驱动别的工具替玩家操作游戏的插件启动之前问（同一个工具的副作用标记 `sends-game-input` 照旧让询问规则先问玩家）。第 4 步 5a（ADR 068，原神插件搬上桥以后不能读权限表）加的 |

**桥不提供的**：直接让伙伴开口、弹卡片、按键（只能经自带的自动化或入口回调，原则 5）；插件之间直接调对方的工具（只通过总线上的事件和入口打交道）；`player_says`（页面上“玩家点了”经 ADR 066 的页面接口走，宿主知道是玩家点的）。

### 入口回调

- 插件在清单里登记一个方法（例如英雄联盟的“选人阶段走客户端接口发消息”是一个工具；CS2 的“打开聊天框的键、发送键、频道”是一段按键数据）。
- 按键数据由地基照着按，插件不参与。工具类的方法：地基在拿到输入锁以后回调插件的这个工具，**这一次调用期间**把按键、打字、等待、检查前台这几个原语借给它（经桥的 `input.*`，同一次调用的令牌才有效）。
- 持锁有硬上限，默认 3 秒，到时强制收回（ADR 060 的 `revoke`），这次算失败，回执写“插件方法超时”。
- **`game_voice.say`、`game_chat.read` 这类入口方法不整段拿锁**（玩家 2026-12-02 定，第 4 步第 3a 期已实现，在迁游戏语音（ADR 068）之前）：回调本身不先拿输入锁、不受 3 秒上限，时限按工具时限算（见“时限和频率”），到时同样收回、回执“插件方法超时”；只在真正借按键 / 打字的那一刻拿锁（排不上回“键盘被占着”），按完放锁；按下不松的键没松完时一直拿着那一次锁，松完才放，回调结束、超时、停下时先松键再放锁。原因：游戏语音一句长话合成加播放可能超过 3 秒被截断，整段占着键盘锁也没必要。`game_chat.send` 照上面整段拿锁。第 3 步做的是三个入口都整段拿锁、受 3 秒上限。
- **第三方插件登记的入口方法**（发 / 读游戏聊天、说到游戏语音）要玩家单独打开一个开关（“接管这个游戏怎么发聊天 / 说到游戏语音”，默认关，不跟 ADR 067 的第二档绑），开了才进入口的方法表；打开以后这个游戏里谁发聊天、读聊天、说到游戏语音都经过它。见 ADR 067。
- 失败只回执，不自动换下一个方法（ADR 061）。

### MCP 自带的几样

| MCP 的 | Kotone 怎么处理 |
|---|---|
| `elicitation/create` | 映射到地基的“问玩家”（`ask_player`），走 ADR 067 的两档授权；表单里不许要密码和 Key |
| `sampling/createMessage` | 不声明（插件叫伙伴只能经自带的自动化，ADR 067） |
| MCP Apps 的 `ui/message`、`ui/update-model-context` | 第一版不支持 |
| `roots` | 不声明 |
| `notifications/message`（日志） | 收进插件自己的日志 |

### 技能

插件可以带 `skills/<名字>/SKILL.md`。原来清单 `[agent]` 里的 `overview` / `rule`（写进伙伴系统提示的那些字）并进技能。技能平时不在伙伴的上下文里，系统提示里只列名字和一句说明，她需要时用 `skill.view` 读全文（照现在已装技能的做法，`kotone-agent/src/prompt.rs:249-258`）。第三方插件带的技能，在授权弹窗里写清楚（ADR 067）。

### 生命周期

- **启动时机**三选一：一直开着 / 游戏开了才启动（等游戏库发 `game-library.started`，游戏库做好以前是 `game.started`；这些游戏都关了过 60 秒停）/ 第一次有人用它的工具时启动。游戏库插件本身是“一直开着”。要在客户端阶段干活的插件（英雄联盟：选人、房间）用“一直开着”，自己看客户端在不在。
- **六种状态**，宿主统一维护，显示在插件页。
- **设置格式要迁时**（ADR 066 的 `migrate`）：握手以后、标“运行中”以前先发 `kotone/settings.migrate`，插件回了（或者 10 秒没回）才算起来了（标准 3.9）。
- **崩了**：10 分钟内第 1 次崩等 1 秒重启、第 2 次等 5 秒重启，第 3 次崩就标“出错”并停下，等玩家手动重启（起不来也算崩一次）。插件不在线时它的工具立刻返回“插件没在运行”。
- **数据源暂时不可用**：桥提供 `source.status(源, 可用 | 不可用, 原因)`，地基把它放进“现在的状态” `kotone.state`（ADR 058），伙伴和自动化都读得到，免得伙伴编数据。不经过别的插件。
- **关闭**：先关输入，等 3 秒再强杀。
- **插件进程一律降到普通权限启动**（照现在的 `stdio.rs`），标准里不提供提权的口子。内置插件在 Kotone 进程里，不受这一条影响；它们要做的提权操作（游戏语音装虚拟声卡）由宿主弹 UAC。

### 时限和频率

- 入口回调持锁：硬上限 3 秒（只管 `game_chat.send`；`game_voice.say`、`game_chat.read` 只在借原语那一刻拿锁、回调按工具时限算，见“入口回调”）。
- 工具调用：默认 10 秒，插件报进度可以延长，总上限 60 秒；超时就转成后台的事。现在伙伴这边“慢工具转后台”的窗口是 3 秒（`kotone-agent/src/background.rs:31` 的 `WINDOW`），主会话照旧 3 秒转后台，工具本身的时限照标准。
- 发事件、更新卡片：每个插件每秒 20 条。

### 日志、诊断

宿主收集每个插件的 stderr 和 MCP 日志，写进它的 `logs/`（按大小轮转，默认只记 warn 以上）。导出诊断包时，凭据和清单里声明要脱敏的字段统一换成 `***`（诊断归地基）。

### 打包、检查和测试

- 标准里写明包的格式：zip，根目录放 `plugin.toml`，附 sha256 和签名（照 MCPB）；吊销清单的格式也写进去。**0.2.0 只实现**：从文件夹或 zip 装、校验 sha256；签名、吊销清单、插件目录、更新等装插件那一套一起做（锚点“附”：等插件桥定了再一起做），不在 0.2.0。
- `kotone-cli plugin validate`（替掉 `plugin check`）：检查清单、Schema、命名空间。
- 假宿主测试框架（`kotone-plugin` 的 `testing` 特性）：能发事件、调方法、记录输出，插件自己的测试用它，不用起 Kotone。

### 0.1 标准怎么办

- 0.x 允许不兼容（锚点“开工前查漏”）。写一份迁移说明 `docs/plugin-standard-0.1-to-0.2.md`。
- 观察项挪进插件桥：0.2 清单里可以声明 `[[watches]]`，由桥替插件定时调只读工具、变了发事件。**没有清单的普通 MCP 只给工具**（原则 5）。
- 0.1 清单的插件：工具照常能用，事件和观察项不加载，插件页写“要升级到新标准”。
- 老插件快照测试改成测这个“提示升级”的行为（快照本身不改，它们代表已经发出去的插件）。
- Steam 插件照 0.2 标准升级，**不用 SDK**，用来验证“照标准写也能用”。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `crates/kotone-plugin-api/` | 第 4 步所有内置插件迁完以后删（ADR 068）；这一步不动 |
| `crates/kotone-remote-plugin/` | 并进 `crates/kotone-plugin/src/host/`（清单读取、观察项、检查）；`tests/old-plugins/` 搬到 `crates/kotone-plugin/tests/old-plugins/` |
| `plugins/plugins.rs`、`remote_plugins.rs`、`plugin_apps.rs`、`app_proxy.rs`、`mcp_servers_cmd.rs` | `plugins/host/`：一个宿主，内置和第三方共用 |
| `kotone-cli/src/plugin.rs`（`plugin check`） | 改成 `plugin validate`，调 `kotone-plugin` |
| （新） | `crates/kotone-plugin/examples/hello/`：跑通桥用的小插件 |

## 分几期

1. **标准和清单**：写 `docs/plugin-standard.md`、清单的 Schema、`plugin validate`。
2. **SDK 和宿主**：`kotone-plugin`（SDK + `host`），进程内和 stdio 两种传输，宿主服务，生命周期，时限，日志。
3. **入口回调和共享资源**：方法登记接上 ADR 061 的入口，原语在回调期间借出，3 秒硬上限。
4. **跑通**：`hello` 插件（一个工具、一个事件、一个方法、一张卡片）在 Kotone 里跑通；假宿主测试框架；Steam 插件不用 SDK 升级到 0.2 并通过 `plugin validate`。
5. **并掉 `kotone-remote-plugin`**：第三方走新宿主；0.1 插件的“提示升级”；迁移说明。

## 怎么验收

- `hello` 插件以第三方进程和内置两种方式各跑一遍，行为一样（同一份测试）。
- `cargo tree -p hello` 里没有 `kotone-core`。
- 一个方法故意卡 5 秒：3 秒时锁被收回，回执“插件方法超时”，按着的键松开。
- 插件进程崩 3 次：插件页显示“出错”，它的工具立刻返回“插件没在运行”。
- Kotone 以管理员运行时，任务管理器里插件进程是普通权限。
- Steam 插件 0.2 版本：事件能触发自动化；0.1 版本：工具能用，插件页提示升级。

## 风险

- **进程内传输和 stdio 行为不一致**：两种传输跑同一份测试。
- **入口回调来回一趟的延迟**：发一句游戏聊天要经桥回调插件，比现在直接调 Rust 多一次进程间往返（第三方）。内置插件在进程内，没有这个代价；第三方方法的上限是 3 秒（只对整段拿锁的 `game_chat.send`；`game_voice.say`、`game_chat.read` 按工具时限），足够。
- **标准定得太早**：第 4 步重做 8 个插件时一定会发现标准不够用的地方。0.x 允许不兼容，第 4 步里改标准时同步改 `docs/plugin-standard.md` 和迁移说明，Steam 插件跟着升。

## 第 3 步施工后修订（2026-12-02，玩家已定）

照第 3 步施工的实际做法和玩家 2026-12-02 的决定改了上面几处文字，决定方向不变：

1. **崩了的退避**：原文“按 1、5、30 秒退避重启，10 分钟内崩 3 次就标出错”——第 3 次崩就标出错，30 秒那一档用不到。改成实际的“1、5 秒，第 3 次崩标出错”（标准第 10 节）。
2. **按游戏启动的插件什么时候停**：原文“游戏关了过一会儿停”，定为这些游戏都关了过 60 秒停；游戏库插件做好以前等的是 `game.started`。
3. **设置迁格式的时机**：ADR 066 写“先调 `migrate` 再启动（ADR 065）”，这里原来没写。实际是握手以后、标“运行中”以前（标准 3.9），补进“生命周期”。
4. **游戏语音、读游戏聊天的入口方法不整段拿锁**（玩家新定，已实现）：第 3 步三个入口的工具方法都是先拿输入锁、受 3 秒上限，一句长话可能被截断。定为 `game_voice.say` / `game_chat.read` 只在真借按键 / 打字等原语那一刻拿锁，回调按工具时限算；第 4 步第 3a 期（迁游戏语音（ADR 068）之前）实现，按下不松的键没松完时一直拿着那一次锁（标准第 6 节）。
5. **第三方插件的入口方法单独一个开关、默认关**：第 3 步第 1e、3c 期定下的，ADR 原来没写；详见 ADR 067。

## 施工后修订（玩家 2026-12-05 定，第 11f 期）

玩家定的 1 下半（第 4 步小结第 3 节 #12、附录 A“英雄联盟”组“自动化关着插件照样干活”；锚点原则 5 已写“自带自动化开关通知”）。原来的决定文字不改，宿主服务多一样：

1. **自带自动化开关通知**（`notifications/kotone/automations`，参数 `{automations: {<文件名>: true|false}}`，全量）：插件起来（接上桥）时宿主给一份记着的；之后任一条变了（「自动化」页、`config.set`、撤销、升级、复制成普通自动化、卸掉）再给一份，和上一份一样不给。外壳每次自动化库变了把每个插件的全量交给宿主（`PluginHost::set_automation_switches`），宿主按插件 id 记着、比较、发；发通知每个插件排一个队，总是发排到时最新的一份。
2. **开着 = 那条实例开着，或者玩家从它复制出来的普通自动化还开着**（触发或定时开着；两样都没有、只靠热键 / ▶ 的也算开着）。复制的那条照旧收同样的事件，插件不能因为原实例关了就停。
3. **给所有接了桥的插件**（第三方也给：只是它自己的自动化开没开的事实，不算受限宿主服务）；只给工具的不发。插件没收到过、名单里没有的当开着（和以前一样）。插件标准 0.x 只加不减：不认这条通知的插件忽略它，没坏处。
4. **SDK**：`PluginServer::on_automations_changed`（变了时调）、`Bridge::automation_enabled(名字)` / `Bridge::automation_switches()`（SDK 记着最近一份，随时查）；假宿主 `Fake::automations`（接上时发）、`FakeHost::set_automations`。插件标准第 5 节“Kotone 发给插件的通知”同步。
