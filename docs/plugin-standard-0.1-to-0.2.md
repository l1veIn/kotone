# 插件标准 0.1 → 0.2 迁移说明

> 给第三方插件作者看。0.1 标准的原文在 git tag `docs-before-reset` 的 `docs/plugin-standard.md`；0.2 标准是现在的 [`docs/plugin-standard.md`](plugin-standard.md)。
> 下面逐条对照，例子照 [Steam 插件](https://github.com/l1veIn/kotone-plugin-steam)实际改的（`main` 分支是 0.1，`kotone-0.2` 分支是 0.2，不用 Kotone 的 SDK）。

## 先说结论：不升级会怎样

Kotone 0.2 照玩家 `mcp.json` 里的一项起你的服务器，按它给的清单分三种（标准第 14 节）：

| 你的服务器 | 在 Kotone 0.2 里 |
|---|---|
| 给 0.2 清单 | 完整走插件桥：工具、事件、状态、方法、观察项、页面 |
| 给 0.1 清单（现在的你） | **工具照常能用**（名字不变），**事件和观察项收不到**，插件页写“这个插件要升级到新标准” |
| 什么清单都不给 | 只给工具 |

所以只用工具的插件不升级也能用；要事件（自动化的“当……的时候”）就得升级。

## 逐条对照

### 1. 清单在哪、长什么样

| 0.1 | 0.2 |
|---|---|
| 只有资源 `kotone://manifest`（JSON），`"standard": "0.1"` | 一份 `plugin.toml`（TOML），`kotone://manifest` 给它的 **JSON**（同一份内容、同样的字段名）。两边别各写一份：Steam 插件在 `src/manifest.rs` 里 `include_str!("../plugin.toml")`，读成 JSON 交出去 |
| 没写的字段有默认值，不认识的字段忽略 | 必填 6 项：`manifest_version = 2`、`kotone = ">=0.2"`、`bridge_api = 1`、`id`、`name`、`version`；**不认识的字段一律报错**（写错字段名会被发现） |
| 字段名 camelCase（`everySeconds`） | 字段名一律 snake_case（`every_seconds`、`input_schema`、`visible_to`） |

### 2. 插件 id

- 0.1：没有 id，插件 id 就是玩家在 `mcp.json` 里给的名字。
- 0.2：清单里写 `id`（小写字母、数字、连字符，**发布后不能改**），工具、事件、页面都以它开头。
- **玩家要把 `mcp.json` 里的名字起成和 `id` 一样**，Kotone 才完整接上；不一样的照“只给工具”接，插件页写明“清单里的 id 是 X，要把名字改成 X”。在 README 里告诉玩家这个名字（Steam：`"steam"`）。

### 3. 工具名

| 0.1 | 0.2 |
|---|---|
| `tools/list` 里写短名 `library`，Kotone 显示成 `<玩家起的名字>.library` | `tools/list` 和清单 `[[tools]]` 里都写**全名** `steam.library`（一字不差），Kotone 照用 |

只要玩家起的名字和 `id` 一样，**升级前后 Kotone 里的工具名不变**（Steam：0.1 时是 `steam.library`，0.2 还是 `steam.library`），玩家存的自动化、权限里的“总是允许”不用改。

注意反过来：全名的 0.2 服务器接到 0.1 的 Kotone 上会变成 `steam.steam.library`。所以 0.2 版别直接替掉 0.1 版——Steam 插件的 0.2 在单独的分支 / 版本里，0.1 的 Kotone 用户继续用 `v0.1.0`。

### 4. 工具的说明：`[[tools]]`

0.1 靠 MCP 的注解，0.2 写进清单（`tools/list` 照旧要给）：

| 0.1（`tools/list` 里） | 0.2（清单 `[[tools]]`） |
|---|---|
| `annotations.readOnlyHint: true` | `effect = "read"`（另有 `local` / `game` / `external`）。Kotone 照旧：只读的、玩家信任了你就不问；别的第一次问 |
| `_meta.ui.visibility: ["app"]` | `visible_to = ["page"]`；给伙伴、自动化、外部 Agent 的写 `"companion"`、`"automation"`、`"external"` |
| `inputSchema` | `input_schema`（同一份 JSON Schema） |

### 5. 挂在哪个游戏上：`games` → `activation`

| 0.1 | 0.2 |
|---|---|
| `"games": ["zzz"]` | `activation = { on_game = ["zzz"] }`：这个游戏开了才起你的进程，关了过 60 秒停 |
| 不写 = 不挂在游戏上 | `activation = "always"`（Kotone 开着就一直开着）或 `"on_demand"`（第一次有人用工具时起，不写就是它） |
| `"games": ["zzz"]`，但要一直开着（不等游戏开） | `activation = "always"` 加顶层的 `games = ["zzz"]`（可选，第 4 步 9e-1 加的）：一直开着；「自动化」页里你的事件照样分在这个游戏下面，这个游戏新开一局时复位你的状态表命名空间，`ask()` 按它的每局计数（标准 3.7） |

要定时查东西的（有观察项的）插件要在跑：用 `always` 或 `on_game`。Steam 插件用 `always`。

### 6. 事件：`events` → `[[events]]`

```jsonc
// 0.1
"events": [{ "name": "recently_played", "label": "玩了一个 Steam 游戏",
             "data": { "from": "之前的时间", "to": "现在的时间", "appid": "appid", "name": "游戏名" } }]
```

```toml
# 0.2
[[events]]
name = "steam.recently_played"          # 全名
label = "玩了一个 Steam 游戏（最近玩的记录变了）"
needs = ["activity"]                    # 要哪个数据开关开着（见 8）
schema = { type = "object", properties = { from = { type = ["integer", "null"], description = "上一次的最近玩时间（Unix 秒）" }, to = { type = "integer", description = "这一次的最近玩时间（Unix 秒）" }, appid = { type = "integer", description = "appid" }, name = { type = "string", description = "游戏名" } }, required = ["from", "to", "appid", "name"] }
```

- `data`（字段 → 说明）换成 JSON Schema，每个字段写 `description`（伙伴靠它读懂），字段名 camelCase。
- Kotone 按 Schema 校验你发的每一件事，不合的不收。
- 同一个主版本里只许加字段；删字段、改意思要升 `version`。

### 7. 观察项：`watches` → `[[watches]]`

```jsonc
// 0.1
"watches": [{ "event": "recently_played", "tool": "recent", "arguments": { "limit": 1 },
              "everySeconds": 120, "compare": "changed", "field": "lastPlayed" }]
```

```toml
# 0.2
[[watches]]
event = "steam.recently_played"   # 全名
tool = "steam.recent"             # 全名，清单里要是 effect = "read"
arguments = { limit = 1 }
every_seconds = 120
compare = "changed"
field = "lastPlayed"
```

- 字段名 snake_case，`event`、`tool` 写全名，`to` 写成数组（`to = ["success"]`）。
- `changed` 的事件 Schema 里要有 `from`、`to`（`plugin validate` 会提醒）。
- **和 0.1 一样的**：第一次只记底；`changed` 带 `from` / `to` 和结果顶层里登记过的字段，`new` 按 `id` 去重、带元素里登记过的字段；结果用 `structuredContent`。
- **和 0.1 不一样的**：
  - 不用玩家一个个打开、确认：插件在跑、玩家没关掉插件、**玩家信任了你的插件**，Kotone 就照清单查（工具必须只读，`plugin validate` 查）。要玩家自己决定的，挂在一个默认关的数据开关上（见 8）。
  - 不再有“只在游戏开着时查、退出后再查 3 分钟”：插件什么时候在跑由 `activation` 定。
  - 间隔下限 10 秒（你的服务器不在玩家本机、是个网址的：60 秒）；同一轮里几个观察项调同一个工具、同样的参数只调一次；查不成就退避（最多 10 分钟），**连续 5 次查不成停下**，等插件重新起来或者玩家点“重试”（和 0.1 时一样）。
  - 每次查的结果写进你的状态（`watches.<事件全名>`，ADR 075 的共享状态表读得到；事件全名带点，读的时候写 `watches["<事件全名>"]`）。`watches` 这个键是 Kotone 的，插件自己经桥写状态时不能带它。
  - 玩家不能再自己往你的插件上加观察项（0.1 时写在玩家本地的 `manifest.json` 里，0.2 不读了）。
- **Steam 插件的变化**：升级时一度自己在进程里每 2 分钟轮询、经桥发事件（过渡做法）；Kotone 接上观察项以后改回 `[[watches]]`，删掉了自己的轮询（`src/bridge.rs`）。行为上的小差别：0.1 时“最近玩的时间变早了（换了账号）不发”，现在照通用的 `changed`，变了就发。

### 8. 风险说明：`risk` → `[[sources]]` / `[[notices]]`

| 0.1 | 0.2 |
|---|---|
| `"risk": "……"`（一段话，进“风险和许可”弹窗） | 有风险的功能做成数据开关：`[[sources]]`（`id`、`name`、`description`、`enabled_by_default`、`risk`），事件用 `needs = ["<开关>"]` 挂上去，开关关着 Kotone 不收；许可和出处写 `[[notices]]` |

Steam 插件把两个事件挂在开关 `activity`（“玩游戏、解锁成就的事件”）上，`enabled_by_default = false`——和 0.1 时“观察项默认没开”的体验一样，玩家在插件页打开以后才发。

### 9. 页面

- 0.1：`ui://` 地址随便写，按“哪个服务器给的”算你的。
- 0.2：页面在你的命名空间里 `ui://<id>/<路径>`，在清单里登记 `[[pages]]`（整页）、`[[cards]]`（卡片）。Steam：`ui://steam/library`。

### 10. 新东西（0.1 没有，按需用）

- 状态 `[state]`：一份 JSON Schema，插件经桥 `kotone/state.put` / `state.patch` 写自己那份快照（标准 5.1）。只用观察项的插件不用写（观察项的结果宿主替你写）。
- 发事件、凭据、下载、读屏幕文字……都经插件桥（标准 5.2）：握手时看 `capabilities.experimental.kotone`，有才发，别的宿主照普通 MCP 服务器用。不用 SDK 也能写，线上格式就是 JSON-RPC。
- 入口方法 `[[methods]]`（发到游戏聊天等）、共享资源 `[[resources]]`、技能 `skills/`、自带的自动化 `automations/`。

## 检查和发布

1. 静态查清单和文件夹：`kotone-cli plugin validate <插件文件夹>`（0.1 的清单会报 ✗，提示升级）。
2. 真起服务器看 Kotone 怎么待它：`kotone-cli plugin validate --run --command <你的程序> [-- 参数…] --id <id>`（原来的 `plugin check`，旧名字照样能用）。0.2 清单会说“完整接上”，再核对 `[[tools]]` 和 `tools/list`，每个观察项真调一次。
3. 打包（可选）：zip 根目录直接放 `plugin.toml` 和程序，再发一个 `<文件名>.sha256`。玩家用 `kotone-cli plugin install <zip> --command <包里的程序>` 装（校验 sha256，装到 `KOTONE_HOME/plugins/<id>/package/`，顺带写好 `mcp.json`）。

## 检查表

- [ ] 写 `plugin.toml`，必填 6 项；`kotone://manifest` 给它的 JSON
- [ ] 定一个 `id`，README 里告诉玩家 `mcp.json` 里的名字要一样
- [ ] `tools/list` 和 `[[tools]]` 都用全名，`effect`、`visible_to` 写上
- [ ] `games` → `activation`
- [ ] `events` → `[[events]]`（全名、JSON Schema、字段 camelCase 带说明）
- [ ] `watches` → `[[watches]]`（snake_case、全名、`to` 是数组），删掉自己的轮询
- [ ] `risk` → 默认关的 `[[sources]]` + 事件的 `needs`；许可写 `[[notices]]`
- [ ] 页面挪到 `ui://<id>/…`，登记 `[[pages]]`
- [ ] `plugin validate` 和 `plugin validate --run` 没有 ✗
- [ ] 0.2 版单独发布（别替掉给 Kotone 0.1 用的那一版）
