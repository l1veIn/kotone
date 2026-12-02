# ADR 066：插件的界面

落在：**插件**（插件桥的界面部分）。插件的整页和卡片都用 MCP Apps，是同一个页面的两种尺寸；每张卡片带一句文字摘要；设置由清单声明、Kotone 照着画表单；侧栏留一个固定位置给插件放一个小页面。

状态：已采纳（2026-11-29）· 第 3 步第 2 期 · 依赖：ADR 061、065

## 玩家能看到什么变化

- 插件的页面和聊天里的卡片长得和现在差不多；“这局总结”这种卡片嵌在聊天里，点开就是整页。
- 悬浮窗里、打游戏的时候，插件的卡片显示成一句话（卡片的摘要），回到 Kotone 窗口里才是完整的卡片。
- 每个插件的「设置」长得一样（同一种表单），第三方插件也一样。
- 侧栏底部那一块（例如网易云的小播放条）还在，以后第三方插件也能用这个位置。

## 现状（照代码核实，2026-11-29）

- 内置插件的界面大多是 **Svelte 组件，编进 Kotone 前端**：`apps/desktop/src/lib/pluginUi.ts` 按插件 id 登记 7 个插件的 `plugins/<id>/ui/index.ts`，每个给出图标、整页、设置页、侧栏底部一小块（`sidebarFooter`）、聊天输入框上面一条（`chatBanner`）、游戏配置页里的小节（`gameSection`）、按 `ui://kotone/<插件>/<页>` 的视图（整页 + 卡片两种尺寸）、工具在聊天里的名字。
- 只有一部分是真正的 MCP App（独立 HTML，例如 `plugins/lol/app/`），宿主在 `McpAppFrame` 里显示，经 `plugin_apps.rs` 读资源、`app_proxy.rs` 回环代理、`app_sandbox.html` 沙盒。
- 清单里页面写在 `pages`（`PageSpec{uri,title,needs}`）；没有设置字段。
- 推送的卡片 `PushCard` 只有 `title/uri/params/data`，没有文字摘要。
- 第三方插件的页面经 `plugin_apps.rs` 的 `read_remote` 读。

## 设计

### 一个页面，两种尺寸

- 插件的每个页面都是一个 MCP App 资源（`ui://<id>/<页>`，HTML），由插件经桥提供，宿主在沙盒 iframe 里显示。内置插件也一样：现在 `plugins/<id>/ui/` 里的 Svelte 组件各自打包成插件自己的 App（照 `plugins/lol/app/` 的做法），不再编进 Kotone 前端。
- 两种尺寸照 MCP Apps 的 `displayMode`：
  - `inline`：聊天里的卡片（小、是她那一刻的快照）；
  - `fullscreen`：插件页（能操作、会刷新）。
- 第一版只开这两个位置。**悬浮窗和游戏里一律不放 iframe**，那里显示卡片的摘要。
- **过渡**：还走老宿主的内置插件（英雄联盟等）的卡片在悬浮窗里照旧整块显示（海克斯选择、开局战绩），ADR 068 重做每个插件时再换成只显示摘要，英雄联盟放最后。第 3 步只有走插件桥的插件照上面这条做。

### 卡片和摘要

- 卡片就是 ADR 061 的 `card` 输出：`{summary, ui?: {uri, params, data}, tell_her?}`。
- `summary` 必填，一句话。悬浮窗、游戏里、通知、外部 Agent 看到的都是它。
- 只有 `summary` 会进伙伴的上下文，而且要调用的一方标了 `tell_her` 才进（ADR 061）。卡片本身是给玩家看的。
- 同一张卡片内容变了就原地更新（照现在推送的做法），更新频率按 ADR 065 的上限。

### 页面拿到的宿主信息

照 MCP Apps 原样实现，不自创：

- `hostContext`：`theme`、`locale`、`displayMode`、`containerDimensions`、`styles.variables`（MCP Apps 的标准 CSS 变量名，Kotone 承诺长期不改名）。切主题、切语言时发 `host-context-changed`；关掉前一定先发 `ui/resource-teardown`。
- 页面调工具（`tools/call`）只能调同一个插件的工具，`visible_to` 里有“页面”的才行。页面也能跑同一个插件自带的自动化（例如同传页的“开始”，ADR 071）。页面发起的这两种调用，宿主都记为“玩家在页面上点的”（`Caller::Player`），这就替掉了 `Host::player_says`（ADR 061）。
- 页面要连外网，在资源的 `csp.connectDomains` 里声明，没声明的拦掉（MCP Apps 默认 `connect-src 'none'`）。
- `ui/message`、`ui/update-model-context` 第一版不支持；`ui/open-link` 打开系统浏览器前先在 Kotone 窗口里弹确认框问玩家（写明哪个插件、哪个网址），不走 `ask_player`（那是聊天区的问题，玩家在插件页时看不到）。

### 设置由清单声明

```toml
[settings]
[[settings.fields]]
id = "region"
type = "enum"            # string | number | boolean | enum | secret | directory | file
label = "大区"
description = "英雄联盟所在大区，用来查战绩和段位"   # 给玩家和伙伴读（ADR 073）
options = ["艾欧尼亚", "黑色玫瑰"]
default = "艾欧尼亚"

[[settings.fields]]
id = "cookie"
type = "secret"          # 存进凭据库，表单里遮住
label = "登录信息"
description = "网易云扫码登录后的登录信息，用来放你的歌单和每日推荐"

[settings.test]
tool = "music.login_status"   # 保存前调一下，看能不能用
```

- 类型照 MCPB 的那几种，加 `enum` 和 `secret`；支持 `required`、`default`、`min` / `max`、`description`（给玩家和伙伴看的语义说明）、按条件显示、分组。**接缝（ADR 073）**：字段定义与 ADR 067 的 `[[params]]` 共用同一个 Rust 类型（`FieldSpec`），方便 ADR 073 收拢进统一配置目录。
- Kotone 画表单，存进 `plugins.<id>.settings`（`secret` 进凭据库），改了以后通知插件（`settings_changed`）。设置的格式带版本，格式升了版本时，宿主在握手以后、标“运行中”以前先调插件的 `migrate`，回了（或者 10 秒没回）才算起来（ADR 065，标准 3.9）。
- 插件页的「设置」里，表单下面是 ADR 067 的“这个插件带的自动化”，再下面是数据开关和“风险和许可”（照现在）。
- 插件返回“凭据失效”时，插件页显示“重新登录”。

### 侧栏的固定位置

- 侧栏底部留一个位置（现在的 `sidebarFooter`），插件在清单里声明 `[sidebar] uri = "ui://music/mini"`，宿主用一个很小的 `inline` 尺寸显示。
- 同一时间只给一个插件（先开的那个，玩家可以在插件页换）。

### 现在那几个槽位怎么办

| 现在 | 之后 |
|---|---|
| `page`、`views` | 插件的 MCP App 页面 |
| `settings` | 清单声明的表单 |
| `sidebarFooter` | 侧栏的固定位置 |
| `chatBanner`（网易云“要登录”） | 一张卡片（`card`），带“登录”按钮 |
| `gameSection`（英雄联盟在游戏配置页里的小节） | 挪进英雄联盟自己的设置；游戏库的页面不再嵌别的插件的东西（插件之间只通过总线打交道） |
| `toolLabels` | 清单里工具的 `title` |
| `adapterOn` / `eventsOffNote` | 插件的状态和 `source.status`（ADR 065） |

### 国际化

清单里只写键或默认语言（清单里写的原话就是键）；给玩家看的字放 `messages/<BCP47>.json`，回退顺序：界面语言（例如 `zh-CN`）→ 主语言（`zh`）→ 清单默认 → 原样。`e2e/terminology.spec.ts` 只查内置插件。宿主显示第三方插件的文字时标出来源。`messages/` 只从装进来的包里读。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `plugins/<id>/ui/*.svelte` | `plugins/<id>/app/`（插件自己的 MCP App，单独打包） |
| `apps/desktop/src/lib/pluginUi.ts` 的静态表 | 删掉；宿主只认清单 |
| `apps/desktop/src/routes/settings/pages/PluginPage.svelte` 等 | 留在外壳：插件页的外框、状态、表单渲染、自动化列表 |
| `plugins/plugin_apps.rs`、`app_proxy.rs`、`app_sandbox.html` | `plugins/host/apps.rs`、`apps_proxy.rs`（外壳的沙盒页不动） |

## 分几期

1. 宿主这边：MCP Apps 的 `hostContext`、teardown、页面调工具记为玩家、`csp`；卡片的 `summary` 在悬浮窗和游戏里显示。
2. 设置表单：清单声明、渲染、`secret`、保存前测试、`migrate`。
3. 侧栏固定位置。
4. 每个内置插件的界面在 ADR 068 重做它时改成 MCP App（不在这一期集中改）；这一期用 `hello` 插件（ADR 065）验。

## 怎么验收

- `hello` 插件的一张卡片：聊天里是 `inline`，点开是 `fullscreen`，悬浮窗里只显示摘要。
- 切到深色主题，`hello` 的页面跟着变（收到 `host-context-changed`）。
- `hello` 的清单声明一个 `enum` 和一个 `secret` 设置，插件页画出表单；`secret` 的值在 `config.json` 和诊断包里都找不到。
- 页面里调一个 `visible_to` 不含“页面”的工具被拒绝。

## 风险

- **内置插件的界面全部改成 iframe**：这是第 4 步工作量最大的部分（英雄联盟有 12 个页面）。每个插件重做时一起改，英雄联盟放最后（锚点）。
- **iframe 里的页面看起来和 Kotone 不一致**：靠 MCP Apps 的标准 CSS 变量。内置插件的 App 共用一份变量表和一套小组件（放在 `plugins/_shared/app/`），不进本体。

## 第 3 步施工后修订（2026-12-02，玩家已定）

照第 3 步施工的实际做法和玩家 2026-12-02 的决定改了上面几处文字，决定方向不变：

1. **`ui/open-link`**：原文“先问玩家（`ask_player`）”。实际是在 Kotone 窗口里弹确认框（写明哪个插件、哪个网址）——`ask_player` 是聊天区的问题，玩家在插件页时看不到。
2. **`migrate` 的时机**：原文“升级时宿主先调插件的 `migrate` 再启动它（ADR 065）”，ADR 065 里原来没有这个约定。实际是握手以后、标“运行中”以前（标准 3.9），ADR 065 也补上了。
3. **内置插件的卡片在悬浮窗里**：还走老宿主的内置插件照旧整块显示，ADR 068 重做时再换；补了一条过渡说明。
4. **插件文字的回退顺序**：原文写死 `zh-CN → zh → 清单默认`，实际按界面语言 → 主语言 → 清单默认 → 原样；第三方插件的文字标出来源（照原文）。
