# 架构决策记录（0.2.0 起）

先读 [锚点](../what-is-kotone.md)。ADR 照锚点写，只讲锚点定下来的事；和锚点冲突时以锚点为准，并先问玩家。旧 ADR（001–054）在 git tag `docs-before-reset` 里，规则一律不算数；0.2.0 施工日志已归档至 git tag `archive-0.2.0-notes`。

每份 ADR 的开头一句话写它落在哪一块（伙伴 / 自动化 / 插件 / 外部 Agent / 地基；外壳的纯挪动写“外壳”），然后是“玩家能看到什么变化”、照代码核实的现状、设计、文件挪到哪、分几期、怎么验收、风险，需要玩家定的标 ❓，定了以后改成 ✅ 并写明是谁哪天定的。

## 0.2.0 的 ADR 和实施顺序

| ADR | 讲什么 | 落在 | 对应待办 | 在哪一步 |
|---|---|---|---|---|
| [055](055-shell-folders-by-block.md) | 外壳按块分文件夹 | 外壳 | （文件夹规矩 1） | 2 · 第 0 期 |
| [056](056-hearing-in-foundation.md) | “听”归地基，删掉语音输入，自动化能“听一句” | 地基 | 7（前半） | 2 · 第 1 期（“听一句”在第 9 期） |
| [057](057-one-event-bus.md) | 一条事件总线 | 地基 | 1、3（转发） | 2 · 第 2 期 |
| [058](058-capability-catalog.md) | 一份能力目录，四个出口 | 地基 | 2（前半） | 2 · 第 3 期 |
| [059](059-one-permission-table.md) | 权限只有一张表 | 地基 | （地基·权限） | 2 · 第 4 期 |
| [060](060-computer-control-one-capability.md) | 电脑操作是一个能力 | 地基 | （地基·电脑操作） | 2 · 第 5 期 |
| [061](061-outputs-and-one-speech-queue.md) | 输出是一套原子动作，只有一个说话队列 | 地基 | 2（后半）、4（堵口子） | 2 · 第 6 期 |
| [062](062-stop-everything.md) | “停下”停掉一切正在碰玩家的事 | 地基 | （地基·停下） | 2 · 第 7 期 |
| [063](063-two-kinds-of-hotkeys.md) | 热键只剩两种，能按住 / 松开触发自动化 | 地基 | （查漏：热键） | 2 · 第 8 期 |
| [064](064-external-agent-is-a-caller.md) | 外部 Agent 是第四个调用方 | 外部 Agent | （原则 7、查漏：呼叫） | 2 · 第 10 期 |
| [065](065-plugin-standard-and-bridge.md) | 插件标准和插件桥 | 插件 | 4（前半） | 3 · 第 1 期 |
| [066](066-plugin-ui.md) | 插件的界面 | 插件 | 4（界面） | 3 · 第 2 期 |
| [067](067-plugin-automations-and-two-tiers.md) | 插件自带的自动化，和第三方输出的两档授权 | 自动化 | 4（后半）、8（本体自带的） | 3 · 第 3 期 |
| [068](068-rebuild-plugins-on-the-bridge.md) | 所有插件在桥上重做，推送改成自带的自动化 | 插件 | 5、8 | 4 |
| [069](069-game-library-plugin.md) | 游戏库插件，拆掉游戏中心，拆散游戏配置 | 插件 | 3 | 4 · 第 1 个插件 |
| [070](070-voice-input-as-an-automation.md) | 语音输入重写成一条自动化 | 插件 | 7（后半） | 4 · 第 2 个插件 |
| [071](071-interpreter-redesign.md) | 重新设计同传 | 插件 | 6 | 4 · 第 6 个插件 |
| [072](072-upgrade-to-0-2-0.md) | 0.2.0 的升级搬迁（一次性断点） | 地基 | （查漏：一次性断点） | 2–4 跟着做，4 收尾验收 |
| [073](073-config-registry.md) | 一份配置目录（地基、插件、自动化共用，伙伴代调） | 地基 | （0.2.0 新增：配置目录） | 3 · 第 4 期（067 后） |
| [074](074-overlay-foundation.md) | 覆盖层归地基（弹幕、悬浮窗、屏幕标注与避让区共底） | 地基 | （0.2.0 新增：覆盖层） | 2 · 第 10 期（056 第 4 期后） |
| [075](075-world-state-and-edge-triggers.md) | 共享世界状态表与 `on.when` 边沿触发 | 地基·自动化 | （0.2.0 新增：状态表与边沿触发） | 3 · 第 5 期（073 后、重写插件前） |
| [076](076-radial-menu.md) | 快捷轮盘（热键 1-to-N 空间升级，复用覆盖层穿透层） | 地基·热键与覆盖层 | （0.2.0 新增：快捷轮盘） | 后续迭代 |

### 第 2 步：地基（一个分支）

第 2 步里有几处看得到的小变化（外部 Agent 先问、权限页挪到「设置 → 权限」、所有说话排一个队、“停下”清掉排着的话但不停同传、“调工具 / 打开页面”的热键变成自动化，以及 074 带来的覆盖层避让区和屏幕标注）。锚点这一步写的是“其余功能表现不变”，玩家 2026-11-29 / 11-30 接受了这几处：都在开发分支上，0.2.0 一次发。

```
055 挪文件 → 056 拆“听”、删语音输入、删老用户模式 → 057 总线 → 058 能力目录
→ 059 权限 → 060 电脑操作 → 061 输出和说话队列（含堵口子）→ 062 停下 → 063 热键
→ 056 第 4 期“听一句” → 074 覆盖层地基（064 外部 Agent 暂搁置）
```

和锚点第 2 步那一行的对应：拆“听”、删语音输入 = 056；一条总线 = 057；电脑操作 = 060；权限一张表（外部 Agent 也先问）= 059；停下 = 062；能力目录、四个出口 = 058；一个说话队列 = 061；自动化“听一句”、热键按住 / 松开 = 056 第 4 期、063；堵上插件绕过开关的口子 = 061 第 3 期。

顺序和锚点那一行的列法不完全一样，是按依赖排的：权限表要用能力目录里的影响分级，所以 058 在 059 前；电脑操作要用权限表，所以 060 在 059 后；“停下”要清空说话队列、收回输入锁，所以 062 在 060、061 后；“听一句”要能力目录和热键的按住 / 松开，所以放在 063 后。外部 Agent（064）要用权限、总线和停下，放最后。

### 第 3 步：插件桥（一个分支）

```
065 标准和 SDK（hello 小插件跑通、Steam 插件不用 SDK 升级）→ 066 界面 → 067 自带的自动化和两档授权 → 073 一份配置目录 → 075 共享世界状态表与边沿触发
```

### 第 4 步：所有插件统一重做（每做完一个出一个 rc）

```
069 游戏库 → 070 语音输入 → 068 游戏语音 → 068 网易云音乐 → 068 原神 → 071 同传 → 068 CS2 → 068 英雄联盟 → 068 收尾 → 072 整体验收
```

游戏库最先（别的游戏插件靠它的事件启动），语音输入第二（让 CapsLock 尽早回来），英雄联盟最后（锚点）。

### 每一份都要挪的文件

“文件挪到哪”写在每份 ADR 里。总的去向：

| 现在 | 0.2.0 做完时 | ADR |
|---|---|---|
| `apps/desktop/src-tauri/src/` 平铺的 66 个文件 | `companion/`、`automation/`、`plugins/`、`foundation/`、`exits/`，顶层只剩外壳 | 055 |
| `kotone-core` 的编排器、VAD、音频、识别端口 | `kotone-stt` | 056 |
| `kotone-core` 的游戏中心分发 | `kotone-core::bus` | 057 |
| 工具服务、伙伴、Lua 各自的工具清单 | `kotone-core::catalog` | 058 |
| 散在八处的权限 | `kotone-core::permissions` | 059 |
| `kotone-tools/src/computer_use/` | `kotone-core::computer` | 060 |
| `assistant.rs` 的交付、`push_voice.rs`、`send_to_game` | `kotone-core::output`、`foundation/output/` | 061 |
| `kotone-cli/src/mcp.rs` | `kotone-mcp/src/server.rs` | 064 |
| `kotone-plugin-api`、`kotone-remote-plugin` | `kotone-plugin`（标准 + SDK + 宿主） | 065、068 |
| `kotone-core` 的自动化库、调度 | `kotone-script` | 067 |
| `kotone-core` 的 `games`、`profile`，外壳的 `games.rs`、`game_tools.rs`、`recap.rs`、`profiles_cmd.rs`，`kotone-platform-windows/src/games.rs` | `plugins/game-library/`，聊天和热词进各游戏插件 | 069 |
| `kotone-postprocess`、`kotone-core` 的 `postprocess`、`history` | `plugins/voice-input/` | 070 |
| `kotone-cli` 依赖音乐和语音输入、`kotone-core` 和 `kotone-agent` 的测试依赖插件 | 断开，搬进插件文件夹 | 056、068 |
| `kotone-core/src/settings_guide.rs`（静态表） | `kotone-core::config`（地基、插件、自动化统一配置目录） | 073 |
| `floating/`、`screen_corner.rs`、弹幕窗（`routes/danmaku/`） | `kotone-core::overlay`、`foundation/overlay/`、`routes/overlay/` | 074 |
| `kotone-core/src/catalog/state.rs`（只管 `kotone.state`） | `kotone-core::state`（共享世界状态表与只读条件求值）+ `kotone-script` 的 `on.when` | 075 |
