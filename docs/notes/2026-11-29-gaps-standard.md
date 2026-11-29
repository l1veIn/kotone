# 插件标准：我们还没想到、但标准必须规定的东西

> 2026-11-29。对照的是锚点 `docs/what-is-kotone.md` 原则 5–8，也就是“插件 = 工具 + 事件 + 界面 + 自带的自动化；底层 MCP；Kotone 加清单、发事件、注册方法、声明共享资源；授权给自带的自动化；第三方输出分两档”，再加上“整页用 MCP Apps，卡片声明式，设置由清单声明”这个设想。
> 拿来对照的：MCP 2025-11-25 规范、MCP Apps（SEP-1865，2026-01-26 稳定版）、MCPB 清单、VS Code 扩展、Home Assistant 集成、Obsidian、OBS。另外补了两个和游戏伴侣最像的：Overwolf 和 Dalamud。Cortico 没有找到公开文档；Coopanion World 也没找到官方文档，只找到一个类似的 Vifu Companion SDK（alpha 版），所以这两个没有单独成条。
> 排序按“现在不定，第 4 步所有插件重做完以后就得返工”的程度，最容易返工的在前。

---

## 1. 版本契约：清单版本、本体最低版本、桥的 API 级别

- **是什么**：清单自己用的是第几版格式；插件最低要求哪一版 Kotone 和插件桥；版本对不上时，宿主该拒绝加载、降级，还是装一个旧版本。
- **别人怎么定的**：
  - MCPB 的 `manifest_version` 是清单格式的版本，`compatibility` 写客户端最低版本、平台和运行时（[MANIFEST.md](https://github.com/modelcontextprotocol/mcpb/blob/main/MANIFEST.md)）。
  - VS Code 的 `engines.vscode` 必填，不能写 `*`（[Extension Manifest](https://code.visualstudio.com/api/references/extension-manifest)）。
  - Obsidian 用 `minAppVersion`。另外有一份 `versions.json`，记着插件的每个版本最低要哪一版 Obsidian；旧版 Obsidian 会照它去找能用的最新插件版本（[obsidian-releases](https://github.com/obsidianmd/obsidian-releases)）。
  - HA 蓝图的 `homeassistant.min_version`（[Blueprint schema](https://www.home-assistant.io/docs/blueprint/schema/)）。
  - Dalamud 用 `DalamudApiLevel`：游戏一更新，API 级别跟着升，旧级别的插件整批停用。
  - MCP 握手时协商 `protocolVersion`，扩展能力另外协商：MCP Apps 要在 `capabilities.extensions["io.modelcontextprotocol/ui"]` 里声明（[Lifecycle](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)、[MCP Apps](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)）。
- **对 Kotone 意味着什么**：现在的 `plugin.toml` 一个版本字段都没有。ADR 047 说了“只加不删、0.x”，可清单里没有字段能表达这句话。第 4 步要重做 8 个插件，第三方也要开始写；如果第一版清单没有版本号，以后每改一次格式，都得靠猜去兼容旧插件。
- **建议**：清单必填三项：`manifest_version`（清单格式）、`kotone = ">=0.2"`（本体最低版本）、`bridge_api = 1`（桥的级别）。宿主不认识的大版本一律不加载，并在插件页写明原因；插件的发布处同时给一份“插件版本 → 最低 Kotone 版本”的对照表。

## 2. 身份和命名空间：插件 id 不能改，所有名字挂在 id 下面

- **是什么**：插件 id 的字符集、能不能改、谁能占用；事件类型、工具名、方法名、设置键、自动化 id、`ui://` 地址的前缀规则；保留哪些前缀；两个第三方都想叫 `lol` 时怎么办。
- **别人怎么定的**：
  - HA 的 `domain` 只允许小写字母、数字和下划线，要和文件夹同名，而且“永远不能改”（[manifest](https://contributors.home-assistant.io/core/integrations/manifest/)）。
  - Overwolf 的应用 UID 由 `name + author` 生成，发布以后不能改（[manifest.json](https://dev.overwolf.com/ow-native/reference/manifest/manifest-json)）。
  - VS Code 用 `publisher.name` 作为全局 id。
  - Obsidian 的 id 只能是小写字母加连字符，不能含 “obsidian”（[Manifest](https://docs.obsidian.md/Reference/Manifest)）。
  - MCP 的工具名建议 1–128 个字符，只用 `A-Za-z0-9_-.`，区分大小写（[Tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)）。
  - MCP Apps 保留了 `ui://` 前缀和 `io.modelcontextprotocol/ui` 这个标签。
- **对 Kotone 意味着什么**：玩家和伙伴写的自动化，里面直接写着 `lol.item`、`cs2.round_started` 这样的名字。插件一改名，这些自动化就全断了。现在的 `tool_prefix`、`adapter`、`id` 是三个字段，可能各写各的。第三方插件还可能抢占 `lol.` 前缀，冒充内置插件发事件。
- **建议**：id 用 `[a-z0-9-]`，发布以后不能改；插件发的事件、工具、方法、设置、`ui://` 地址一律以 `<id>.` 开头，桥负责检查；`kotone.`、`ui://kotone/` 和内置插件的 id 都保留，第三方不能用。

## 3. MCP 本身带的几个“后门”：elicitation、sampling、roots、MCP Apps 的消息

- **是什么**：MCP 的服务端不经过 Kotone 的输出，也能直接碰到玩家或模型：
  - `elicitation/create`：弹表单，或者让玩家打开一个链接。
  - `sampling/createMessage`：借用客户端的模型。
  - `notifications/message`：发日志。
  - MCP Apps 的 `ui/message`：往对话里塞一条消息。
  - MCP Apps 的 `ui/update-model-context`：改模型能看到的上下文。
  - MCP Apps 的 `ui/open-link`：打开外部链接。
  - MCP Apps 页面里调 `tools/call`：直接调工具。
- **别人怎么定的**：
  - elicitation 要求客户端标清楚是哪个服务器在要信息、可以拒绝、做限频；表单模式里禁止要密码和密钥（[Elicitation](https://modelcontextprotocol.io/specification/2025-11-25/client/elicitation)）。
  - sampling 要求“始终有人能拒绝”，并且做限频（[Sampling](https://modelcontextprotocol.io/specification/2025-11-25/client/sampling)）。
  - MCP Apps 说宿主“可以拦截某些消息，或者要求批准”；`ui/message` 可以先征得同意；`visibility: ["app"]` 的工具只允许同一个服务器的界面调用（[MCP Apps](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)）。
- **对 Kotone 意味着什么**：锚点写了“碰到玩家的事只有两个口子：自带的自动化和入口回调”。可只要 Kotone 作为 MCP 客户端声明了 `elicitation` 或 `sampling`，插件进程就能绕开这两个口子：弹问题、花玩家的 DeepSeek 额度、往伙伴的对话里塞内容。iframe 里的页面也能自己调工具。这一条不定，桥的形状就定不下来。
- **建议**：桥一条一条写明：`elicitation` 只映射到地基的“问玩家”输出，按第三方两档授权走；`sampling` 默认不开，要在清单里声明、玩家单独允许、按插件限额，密钥永远不交给插件；`ui/message` 和 `ui/update-model-context` 第一版不支持；`roots` 不声明。

## 4. 事件的结构怎么写、怎么演进

- **是什么**：事件字段用机器能校验的结构来定义，写清哪些字段必有、什么类型、能取哪些值；插件更新时哪些改动允许，弃用一个字段要提前多久。
- **别人怎么定的**：
  - MCP 工具可以带 `outputSchema`（JSON Schema 2020-12）。服务端必须照它返回，客户端应该校验（[Tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)）。
  - HA 的实体靠 `unique_id` 保持稳定，弃用的东西用 repair issue 提前告诉用户（[quality scale rules](https://contributors.home-assistant.io/core/quality-scale/rules/)）。
  - Overwolf 每个游戏的事件都有固定的 id 列表，应用要先用 `setRequiredFeatures` 声明需要哪些（[game events](https://dev.overwolf.com/ow-native/reference/games/events)）。
- **对 Kotone 意味着什么**：现在的写法是 `data.round = "第几回合（从 1 数）"`，只有给人看的说明，没有类型，没有哪些字段必有，也没有枚举值。成装提醒的 `kind` 取值（成装 / 关键 / 重伤）就是自动化参数要依赖的枚举。自动化是玩家写、伙伴写的，插件悄悄改一个字段名，它们就静默失效，而且没人报错。
- **建议**：事件在清单里用 JSON Schema 声明，事件类型带主版本号（`lol.item@1`）；同一主版本内只许加字段，改名或删字段就升主版本，两个版本并行发至少一个大版本周期；桥在发事件时按 Schema 校验，开发模式下直接报错。

## 5. 插件自带的自动化升级时，玩家改过的怎么办

- **是什么**：插件更新带来了新的 Lua 源码和新参数，而玩家已经调过参数、甚至改过源码。哪些跟着插件更新，哪些保留，参数的定义变了怎么迁移。
- **别人怎么定的**：HA 蓝图是最接近的先例（[Using blueprints](https://www.home-assistant.io/docs/automation/using_blueprints/)、[Blueprint schema](https://www.home-assistant.io/docs/blueprint/schema/)）：
  - 每条自动化记的是“哪个蓝图 + 自己填的参数”，蓝图一更新，所有实例跟着变。
  - 玩家要改源码，就“接管”（take control），把它变成普通自动化。这一步是单向的，从此不再跟着蓝图更新。
  - 蓝图的参数可以有 `default`、选择器、按条件显示（`visible`），也可以分组。
- **对 Kotone 意味着什么**：锚点说玩家有三种改法（在页面改参数、让伙伴改、自己写一条），却没说插件升级时谁说了算。不定的话：要么插件一更新就冲掉玩家的修改，要么玩家改过的永远拿不到修复。
- **建议**：自带的自动化记成“插件 id + 自动化 id + 版本 + 玩家的参数值”，源码随插件更新；玩家或伙伴一改源码就复制成一条普通自动化（界面上写明“不再跟着插件更新”）；参数按名字迁移，新参数取默认值，类型变了就重置并告诉玩家。

## 6. 时限和频率：入口回调持有输入锁时尤其要定

- **是什么**：每类调用最多等多久，超时以后怎么办；插件最多能多快发事件、更新卡片；怎么取消。
- **别人怎么定的**：
  - MCP 要求所有请求都有超时。超时后发 cancellation 通知；收到 progress 可以重新计时，但必须有一个总上限（[Lifecycle · Timeouts](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)）。
  - MCP 要求服务端对工具调用限频，客户端给工具调用设超时（[Tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)）。
  - HA 要求每个平台设 `PARALLEL_UPDATES`，轮询间隔要合理（`parallel-updates`、`appropriate-polling`，见 [rules](https://contributors.home-assistant.io/core/quality-scale/rules/)）。
  - MCP Apps 提醒宿主给页面设资源上限。
- **对 Kotone 意味着什么**：“方法”是在输入锁下回调插件的。插件一卡住，玩家的键盘就被锁着，打团时这是事故，而且按 ADR 032，吞掉的按键不能补按。事件刷屏会让自动化连环触发，说话队列也会被塞满。伙伴调工具要求快，第三方工具不能拖住主会话。
- **建议**：标准里写数字：入口回调持锁的硬上限（例如 3 秒，到时强制收回锁，这次算失败并回执）；工具默认 10 秒，收到 progress 可以延长，但总上限 60 秒，超过就转成后台的事；每个插件发事件和更新卡片的频率上限（例如每秒 20 条，超出的合并或丢弃，并记日志）。

## 7. 激活和生命周期：什么时候启动进程，有哪些状态

- **是什么**：插件进程什么时候启动、什么时候停；启动失败后重试的节奏；有哪些状态给玩家看；关闭时等它多久。
- **别人怎么定的**：
  - VS Code 用 `activationEvents` 按需激活。`*` 只在实在没办法时用，`onStartupFinished` 不拖慢启动；`deactivate()` 负责清理（[Activation Events](https://code.visualstudio.com/api/references/activation-events)）。
  - Overwolf 的 `launch_events` 可以写“某个游戏启动时再起应用”（`GameLaunch`），还能等帧率稳定。
  - HA 的配置项有 `SETUP_RETRY`（退避，最长 10 分钟）、`SETUP_ERROR`、`FAILED_UNLOAD` 等状态（[Config entries](https://contributors.home-assistant.io/core/integrations/config-entries/)）。
  - MCP 的 stdio 关闭顺序是：先关 stdin，等一会儿发 SIGTERM，再等一会儿 SIGKILL（[Lifecycle](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle)）。
- **对 Kotone 意味着什么**：玩家在这台机器上打游戏，8 个插件全部常驻会白占内存。游戏插件应该在游戏开了以后再起，而“游戏开了”这个事件本身来自游戏库插件，所以游戏库必须先起来。玩家关掉插件，进程也要真正停掉，不能只是不显示。
- **建议**：清单加 `activation`，取值三选一：`always`、`on_game = ["lol"]`（游戏库发出游戏开了的事件后启动，游戏关了过一会儿停）、`on_demand`（第一次有人调它的工具时启动）；宿主统一维护 `未启动 / 启动中 / 运行中 / 重试中 / 出错 / 已停止` 六个状态，显示在插件页；关闭时等 3 秒再强杀。

## 8. 同一个入口有多个方法时，用哪一个

- **是什么**：“发到游戏聊天”在英雄联盟里，可能同时有好几个方法：英雄联盟插件的客户端接口、游戏库里默认的“回车 → 打字 → 回车”、一个第三方插件。用哪个，谁说了算，失败了退不退到下一个。
- **别人怎么定的**：VS Code 一种语言有多个格式化器时，用户用 `editor.defaultFormatter`（可以按语言分别设）指定用哪个，没指定就弹出来让用户选（[Formatter 最佳实践](https://code.visualstudio.com/blogs/2016/11/15/formatters-best-practices)）。HA 的 `dependencies` 和 `after_dependencies` 规定谁先加载。
- **对 Kotone 意味着什么**：原则 6 只说“方法归插件”，没说重名的时候怎么办。这个不定，英雄联盟插件和游戏库重做时就会各写一套优先级。
- **建议**：方法登记成“入口 + 游戏 + 场景（例如选人阶段 / 对局中）”；默认的优先级是专门插件 > 游戏库 > 内置默认；玩家可以在游戏的设置里改，选中的方法失败时不自动换下一个，只回执失败（免得重复发送）。

## 9. 工具的影响分级和可见性

- **是什么**：每个工具声明自己有没有副作用、会不会碰到外部世界、能被谁调（伙伴 / 自动化 / 界面 / 外部 Agent）。
- **别人怎么定的**：
  - MCP 工具的 `annotations` 有 `readOnlyHint`、`destructiveHint`、`idempotentHint`、`openWorldHint`；规范说“除非服务器可信，客户端必须把注解当作不可信”（[Tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)）。
  - MCP Apps 的 `visibility: ["model","app"]`：只给界面调的工具不出现在模型的工具列表里（[MCP Apps](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)）。
- **对 Kotone 意味着什么**：原则 7 说“伙伴写的自动化，有影响的事在保存时由玩家确认”，“外部 Agent 有影响的事先问”。可宿主怎么知道哪个工具算“有影响”？靠第三方自己说的又不可靠。现在代码里“给她的和只给页面的”工具已经是两类，只是还没标准化。
- **建议**：清单里每个工具必填 `effect = "read" | "local" | "game" | "external"` 和 `visible_to = [...]`；第三方声明的 `read` 只用来展示，确认规则按“宁可多问”算，只有内置插件和玩家设为信任的插件，声明才算数。

## 10. 设置和凭据

- **是什么**：设置有哪些类型；密钥类的值存在哪里、怎么交给插件进程；保存前要不要试一下能不能用；凭据过期后怎么重新登录；改了设置要不要重启插件。
- **别人怎么定的**：
  - MCPB 的 `user_config` 类型有 `string`、`number`、`boolean`、`directory`、`file`，另有 `required`、`default`、`min`/`max`、`multiple`；`sensitive: true` 的值遮住输入、存进安全存储；值可以用 `${user_config.KEY}` 代进启动参数或环境变量，文档建议密钥走环境变量（[MANIFEST.md](https://github.com/modelcontextprotocol/mcpb/blob/main/MANIFEST.md)）。
  - HA 规定保存前先测试连接（`test-before-configure`），凭据失效时走重新认证（`reauthentication-flow`），装好以后也能改（`reconfiguration-flow`）（[rules](https://contributors.home-assistant.io/core/quality-scale/rules/)、[reauth](https://contributors.home-assistant.io/core/integrations/reauth-reconfigure/)）。
  - VS Code 有 `SecretStorage`（[Common capabilities](https://code.visualstudio.com/api/extension-capabilities/common-capabilities)）。
  - MCP 禁止用表单模式的 elicitation 要密钥，规定要用 URL 模式（[Elicitation](https://modelcontextprotocol.io/specification/2025-11-25/client/elicitation)）。
- **对 Kotone 意味着什么**：内置插件现在走 `Host::secret()`，到了桥上第三方没有对应的东西。网易云扫码登录的 cookie 会过期，要有“重新登录”的路径。“由清单声明、Kotone 画表单”需要一份封闭的类型表，不然表单画不出来。
- **建议**：设置类型就用 MCPB 那几种，再加 `enum` 和 `secret`；`secret` 存进 Windows 凭据管理器，只在插件启动时通过环境变量交给它，或者让它通过桥的 `secret.get` 读自己那份，永远不写进日志和诊断；清单可以指定一个“试一下”的工具，保存前调用；插件返回“凭据失效”时，宿主在插件页显示“重新登录”。

## 11. 输出和共享资源以外的能力声明，以及插件进程不能带管理员权限

- **是什么**：联网（连哪些域名）、读写自己目录以外的文件、启动别的程序、截屏 / 读麦克风、剪贴板、用模型。这些哪些靠宿主强制，哪些只能靠插件如实声明。
- **别人怎么定的**：
  - Overwolf 有一份封闭的权限表：`Microphone`、`Hotkeys`、`GameInfo`、`FileSystem`、`Clipboard`、`Web` 等（[manifest.json](https://dev.overwolf.com/ow-native/reference/manifest/manifest-json)）。
  - MCP Apps 的页面要声明 `csp.connectDomains` 等允许连接的域名，没声明的宿主必须拦；摄像头、麦克风、剪贴板要单独声明 `permissions`。
  - MCPB 规定插件连外部服务时必须给 `privacy_policies`。
  - Obsidian 2026 年 5 月宣布：插件要声明“网络、文件系统、剪贴板等”，装之前给用户看。但这只是公开说明，宿主不强制（[Future of plugins](https://obsidian.md/blog/future-of-plugins/)）。
  - VS Code 直说：扩展宿主“和 VS Code 本身权限相同”（[Extension runtime security](https://code.visualstudio.com/docs/configure/extensions/extension-runtime-security)）。
- **对 Kotone 意味着什么**：
  - 锚点只管了输出两档和共享资源。可插件是一个原生进程，联网、读文件这些宿主根本拦不住，玩家却会以为弹窗里列出来的就是全部。
  - 更要紧的一点：Kotone 默认以管理员身份运行，MCP stdio 子进程默认会继承管理员权限，等于第三方插件全都拿着管理员权限在跑。
  - OP.GG、网易云这些外部服务，按“警告，不拦着”的规矩，也应该写进同一个风险弹窗。
- **建议**：分两类声明。经过桥的能力（听和看、输入原语、输出、模型）由宿主强制；进程层面的（`network = ["op.gg", ...]`、`files`、`spawn`）只作公开说明，在装插件的弹窗里写明“这些 Kotone 管不住”；所有插件进程一律降到普通权限启动，标准里不提供提权的口子。

## 12. 每个插件的数据放在哪，升级、降级时怎么迁移

- **是什么**：宿主给每个插件分配的数据、缓存、日志目录；设置和数据带版本号，升级时迁移；玩家降级 Kotone 或插件时怎么办。
- **别人怎么定的**：
  - VS Code 给每个扩展 `globalStorageUri`、`globalState`、`secrets`（[Common capabilities](https://code.visualstudio.com/api/extension-capabilities/common-capabilities)）。
  - Obsidian 用 `loadData/saveData`，数据存在插件目录里的 `data.json`。
  - OBS 用 `obs_module_config_path()` 取插件自己的配置目录（[Module reference](https://docs.obsproject.com/reference-modules)）。
  - HA 的配置项有 `VERSION/MINOR_VERSION`，配合 `async_migrate_entry` 迁移：大版本变了是破坏性的，比自己还新的大版本直接拒绝加载；迁移失败进入 `MIGRATION_ERROR`，可以重试（[Config entries](https://contributors.home-assistant.io/core/integrations/config-entries/)）。
- **对 Kotone 意味着什么**：插件在桥上重做以后，各自往哪写数据还没规定（头像已经“存本机”了）。插件更新时设置的格式变了，没有迁移的钩子，只能靠插件自己猜。
- **建议**：宿主分配 `%APPDATA%/Kotone/plugins/<id>/{data,cache,logs}`，并通过环境变量告诉插件；插件的设置存成 `{schema_version, values}`，版本升了宿主先调插件的 `migrate` 再启动它；遇到比自己新的大版本就拒绝启动，并提示玩家。

## 13. 卡片的组件词汇表要带版本，还要有纯文字兜底

- **是什么**：卡片是声明式、由 Kotone 来画的，那“有哪些组件、每个组件有哪些属性”本身就是标准的一部分。宿主遇到不认识的组件怎么办；没有屏幕可用的时候（语音、伙伴读、外部 Agent）用什么内容。
- **别人怎么定的**：
  - MCP Apps 要求“工具必须仍然返回有意义的 `content`”，给模型和只能显示文字的宿主用；`structuredContent` 只给界面用，不进模型上下文（[MCP Apps](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)）。
  - MCP 的内容可以带 `annotations.audience: ["user"|"assistant"]` 和 `priority`（[Tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools)）。
  - HA 用 `entity-category`、`device-class` 这样的封闭枚举，前端据此决定怎么画。
- **对 Kotone 意味着什么**：现在卡片走的是 `ui://kotone/...` 页面，以后改成声明式，需要一份封闭的组件清单（标题、键值行、进度 / 倒数、列表、按钮……）。不带版本的话，新加一个组件，旧版 Kotone 就画不出来；伙伴读卡片时也需要一份文字。
- **建议**：卡片带 `card_version`，组件用封闭清单，只加不改；宿主遇到不认识的组件就跳过，并显示卡片必带的 `text` 摘要；同一份 `text` 给伙伴、外部 Agent 和“一行字”用。

## 14. 崩溃隔离、自动重启，以及“事件源暂时不可用”的状态

- **是什么**：插件崩了以后宿主重启几次，什么时候放弃；插件崩着的时候，它的自动化、工具、卡片表现成什么样；游戏更新以后某个事件暂时没了，怎么表示。
- **别人怎么定的**：
  - OBS 的插件和主程序在同一个进程里，插件一崩 OBS 就跟着崩。异常退出后再启动时会问要不要进“安全模式”（禁用第三方插件、脚本和 WebSocket）。
  - HA 要求设备连不上时把实体标成 `unavailable`，断开时记一次日志、恢复时再记一次（`entity-unavailable`、`log-when-unavailable`）；启动失败按退避重试。
  - Overwolf 的文档明说，游戏更新或游戏厂商要求时，某些事件会暂时不可用，每个游戏的页面上有“Game event status”（[GEP 介绍](https://dev.overwolf.com/ow-native/reference/live-game-data-gep/live-game-data-gep-intro)）。
- **对 Kotone 意味着什么**：现在 7 个内置插件都在本体进程里，到了桥上变成独立进程，正好可以做到“一个插件崩了不影响她”。但 LCU 断开、英雄联盟更新改了接口这类“半坏”的情况更常见，伙伴会因此编出不存在的数据（CS2 的提示词里已经在防这个了）。
- **建议**：插件崩溃后按 1、5、30 秒退避重启，10 分钟内崩 3 次就标成“出错”并停下，等玩家手动重启；插件不在线时它的工具立刻返回“插件没在运行”；桥提供 `source.status(源, 可用|不可用, 原因)`，伙伴和自动化都能读到；Kotone 自己异常退出后，下次启动时提议“这次先不启动第三方插件”。

## 15. 停用和卸载时要清理什么，尤其是插件写到外面去的东西

- **是什么**：停用和卸载是两回事；卸载时删哪些、留哪些；插件写到自己目录以外的东西谁负责清理。
- **别人怎么定的**：
  - VS Code 的 `vscode:uninstall` 脚本在扩展完全卸载、VS Code 重启以后执行（[Extension Manifest](https://code.visualstudio.com/api/references/extension-manifest)）。
  - HA 的 `async_remove_entry` 专门用来清理外部的东西（例如注册到别处的 webhook），设备、实体和 repair issue 由宿主自动删；另外要求文档写明怎么卸载（`docs-removal-instructions`）（[Config entries](https://contributors.home-assistant.io/core/integrations/config-entries/)）。
  - Obsidian 要求 `onunload` 释放插件创建的所有资源，用 `register*` 系列函数登记以后自动回收（[Plugin guidelines](https://docs.obsidian.md/Plugins/Releasing/Plugin+guidelines)）。
- **对 Kotone 意味着什么**：CS2 插件往游戏目录写了 `gamestate_integration_kotone.cfg`。以后还会有插件改启动器配置、写注册表。插件被删了，这些东西就永远留在玩家电脑上。自带的自动化、热键绑定、卡片也要跟着撤掉。
- **建议**：清单里登记 `external_writes`（路径或说明）和一个 `cleanup` 工具；卸载时宿主先调 `cleanup`，再删插件目录，并问玩家“要不要保留设置和数据”；停用时只停进程、撤热键和自动化，什么都不删。

## 16. MCP Apps 页面拿到的宿主信息：主题、CSS 变量、语言、尺寸、关闭

- **是什么**：整页界面在 iframe 里，它要知道当前主题、Kotone 的颜色和字体变量、语言、能用多大的地方、什么时候要被关掉。
- **别人怎么定的**：
  - MCP Apps 的 `hostContext` 里有 `theme`、`locale`、`timeZone`、`displayMode`（`inline`/`fullscreen`/`pip`）、`containerDimensions`，还有一套标准的 CSS 变量 `styles.variables`（`--color-background-*`、`--font-sans`、`--border-radius-*`……）。之后有变化会发 `host-context-changed`；关闭前宿主必须先发 `ui/resource-teardown`，页面借这个机会保存状态。
  - 没声明 `csp` 时，默认 `connect-src 'none'`（[MCP Apps](https://github.com/modelcontextprotocol/ext-apps/blob/main/specification/2026-01-26/apps.mdx)）。
  - Obsidian 要求“不要写死样式，用 CSS 变量”。
- **对 Kotone 意味着什么**：第三方页面要和 Kotone 的界面看起来一致，就要有一份 Kotone 自己承诺长期不变的变量名。页面要放在哪些位置（插件页的标签页？伙伴的悬浮窗？），每个位置给多大地方，也得先定下来。
- **建议**：照 MCP Apps 的变量名原样实现，不自创一套；第一版只支持 `inline`（插件页标签）和 `fullscreen` 两个位置，悬浮窗和游戏里一律不开放给 iframe；切主题、切语言时发 `host-context-changed`，关闭前一定先发 teardown。

## 17. 插件之间的依赖和通信

- **是什么**：插件 A 必须依赖 B（硬依赖），还是“有 B 就用”（软依赖）；B 被关掉时 A 怎么办；插件进程能不能直接调另一个插件的工具。
- **别人怎么定的**：
  - VS Code 有 `extensionDependencies`（功能上的依赖）和 `extensionPack`（只是一起装，彼此不能有功能依赖）（[Extension Manifest](https://code.visualstudio.com/api/references/extension-manifest)）。
  - HA 有 `dependencies`（必须先加载）和 `after_dependencies`（配置了就先加载，不强制）。
  - MCP Apps 规定，界面只能调同一个服务器的 `app` 工具。
- **对 Kotone 意味着什么**：几乎所有游戏插件都要靠游戏库发的“游戏开了”事件（第 7 条的激活也靠它）；没有专门插件的游戏，发聊天的方法也在游戏库。锚点只说了自动化能用 `tool()` 调任何插件，没说插件进程之间可不可以。
- **建议**：清单写 `requires = ["game-library"]` 和 `uses = [...]` 两种；插件之间只通过总线上的事件和入口打交道，桥不提供“插件直接调插件的工具”；硬依赖被关掉时，宿主同时停掉依赖它的插件，并说明原因。

## 18. 国际化

- **是什么**：清单里哪些文字要翻译，键怎么命名，语言找不到时按什么顺序回退；给伙伴看的文字和给玩家看的文字是否分开；错误提示怎么翻译。
- **别人怎么定的**：
  - MCPB 的 `localization.resources = "mcpb-resources/${locale}.json"`，`default_locale` 用 BCP 47 标签；语言文件只写要覆盖的值，找不到时按相近语言回退（[MANIFEST.md](https://github.com/modelcontextprotocol/mcpb/blob/main/MANIFEST.md)）。
  - VS Code 用 `package.nls.json` 和 `@vscode/l10n`（[vscode-l10n](https://github.com/microsoft/vscode-l10n)）。
  - HA 的 `strings.json` 连错误提示也要翻译（`exception-translations`）。
  - MCP Apps 通过 `hostContext.locale` 把语言告诉页面。
- **对 Kotone 意味着什么**：现在是 `plugin.toml` 里写中文，`messages/<语言>.json` 里再写一遍，靠一个测试保证两边一致，第三方很难照做。`terminology.spec` 守护界面用语 v2，可它守不到第三方插件。`[agent].rule` 是写给伙伴的，不该和界面文字混在一起。
- **建议**：清单里只写键，或者只写默认语言；所有给玩家看的文字统一放在 `messages/<BCP47>.json`，回退顺序是 `zh-CN → zh → 清单默认`；给伙伴的说明单独一个字段，不翻译；宿主在界面上显示第三方文字时标出来源，`terminology.spec` 只管内置插件。

## 19. 日志和诊断包，要脱敏

- **是什么**：插件的日志写到哪里、分几级、怎么轮转；玩家报 bug 时导出一份诊断，里面不能带密钥。
- **别人怎么定的**：
  - MCP 有 `logging` 能力和 `notifications/message`；stdio 的服务端可以把所有日志写到 stderr（[Changelog](https://modelcontextprotocol.io/specification/2025-11-25/changelog)）。
  - HA 的诊断是插件提供 `async_get_config_entry_diagnostics`，再用 `async_redact_data` 去掉密码、令牌、坐标，因为用户常把它贴到公开的 issue 里（[diagnostics](https://contributors.home-assistant.io/core/quality-scale/diagnostics/)）。HA 还用 `loggers` 把第三方库的日志归到对应的集成下面。
  - Overwolf 的 `max_rotation_log_files` 规定保留 10–40 个日志文件。
  - Obsidian 要求“默认只在控制台打错误”。
- **对 Kotone 意味着什么**：`docs/diagnostics.md` 讲的是本体的诊断。插件变成独立进程以后，它的 stderr 没人收，玩家报“英雄联盟插件不灵了”时什么都拿不到。
- **建议**：宿主收集每个插件的 stderr 和 MCP 日志，写进它自己的 `logs/` 目录（按大小轮转，默认只记 warn 以上）；插件可以提供一个 `diagnostics` 工具；导出诊断时，宿主按第 10 条的 `secret` 和清单声明的脱敏字段，统一替换成 `***`。

## 20. 打包、签名、更新、吊销，以及上架前的校验工具

- **是什么**：插件包是什么格式，怎么验证完整性和来源；怎么检查更新、怎么回滚；发现恶意插件怎么远程停用；作者用什么工具自查。
- **别人怎么定的**：
  - MCPB 的包是一个 zip，签名是附在包末尾的 PKCS#7，用 `mcpb sign / verify / validate / pack` 处理，`.mcpbignore` 排除文件（[CLI.md](https://github.com/modelcontextprotocol/mcpb/blob/main/CLI.md)）。
  - VS Code 商店给所有扩展签名，安装时校验；装第三方发布者的扩展前要先确认信任这个发布者；确认恶意的扩展进黑名单，已装的自动卸载（[Extension runtime security](https://code.visualstudio.com/docs/configure/extensions/extension-runtime-security)）。
  - Obsidian 从 GitHub Release 取 `manifest.json`、`main.js`、`styles.css`，每个版本都自动扫描，不合格的 24 小时内下架（[Future of plugins](https://obsidian.md/blog/future-of-plugins/)）。
  - HA 有 `hassfest` 自动校验清单，还有铜、银、金、白金四级质量标准（[rules](https://contributors.home-assistant.io/core/quality-scale/rules/)）。
- **对 Kotone 意味着什么**：锚点写着“插件目录、安装器、更新都没做，等插件桥定了再一起做”。可包的格式和签名会反过来影响清单的写法（多平台的二进制、Python 运行时）。Kotone 以管理员身份运行，装一个被篡改的插件后果更重。
- **建议**：包用 zip，根目录放 `plugin.toml`，附 sha256 和签名（直接照 MCPB 的格式）；装第三方插件时先确认信任作者；Kotone 定期拉一份吊销清单，名单上的插件停用，并告诉玩家原因；`kotone plugin validate`（检查清单、Schema、命名空间）和一个“假宿主”测试框架（能发事件、记录输出）随插件桥一起发布。
