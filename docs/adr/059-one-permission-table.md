# ADR 059：权限只有一张表

落在：**地基**（权限）。现在散在八处的权限收成一张表：谁在调用 × 做什么；所有出口都经同一个判断，外部 Agent 也照这张表先问。

状态：已采纳（2026-11-29）· 第 2 步第 4 期 · 依赖：ADR 058

## 玩家能看到什么变化

- 「权限」从角色页挪到 **「设置 → 权限」**，一页看全：她、她写的自动化、你写的自动化、插件带的自动化、每个外部 Agent，各一行；每行按“只读 / 动本机 / 动游戏 / 对外”四档写着 允许 / 先问我 / 禁止，点开能按工具、按游戏单独改。角色页的「权限」分页换成一句“在「设置 → 权限」里改”和一个跳转。
- 游戏列表里每个游戏的“允许自动化输入”“让{名字}操作”两个开关挪进这张表（按游戏的那几行）。升级到 0.2.0 时权限恢复默认（锚点：只搬 Key、热键、自己写的自动化、聊天键），“变了什么”那一页会列出来（ADR 072）。
- **外部 Agent（Claude、Codex……）要做有影响的事时会先问你**，和她一样。你可以在这一页把某个外部 Agent 设成“完全信任”，之后不再问。
- 第三方插件的“总是允许”、浏览器里同意过的网站，都在这张表里能看到、能撤销。

## 现状（照代码核实，2026-11-29）

权限现在在八个地方，各自存、各自判断：

| 地方 | 存在哪 | 在哪判断 |
|---|---|---|
| 伙伴的权限 `agent.permissions`：整体模式（全部允许 / 只读 / 默认）+ 每个工具 允许 / 禁止 / 先问（`kotone-core/src/agent.rs:13-45`） | config.json | `kotone-agent/src/permissions.rs:223-254`；默认规则按副作用推（默认允许 28 种，默认要问 33 种）；热键和自动化也借这张表 |
| 游戏配置的 `allow_automation_input`、`computer_use`（问 / 允许 / 不许）（`profile.rs:163,171-223`） | `~/.kotone/profiles` | `computer_use.rs:388`、`agent/host.rs:159`、`game_tools.rs:264` |
| 插件的数据开关和风险弹窗（`sources`、`riskSeen`） | config `plugins.<id>` | 只是提示 |
| 第三方 MCP 的“信任”（配置指纹）和“总是允许” | config | 伙伴的权限表 |
| 观察项的确认（内容摘要） | 插件设置 `watches.<事件>` | `watch.rs:183` |
| 浏览器同意过的网站 | `browser-sites.json` | `agent/browser_tools.rs:106-125` |
| 自动化保存时确认过的工具 | `automations.json` 每条的 `confirmed` | `automation/mod.rs:330` |
| 热键确认过的工具 | 热键表那一行的 `confirmed` | `hotkey_bind.rs` |

- **工具服务完全不做权限检查**（`kotone-tools/src/service.rs`），只认凭证和本机回环。外部 Agent 能 `settings.update` 改 `agent.permissions` 和插件的信任（禁止改这两样的 `AGENT_PROTECTED` 定义在 `kotone-core/src/settings_guide.rs:383`，只在伙伴那条路上用，`kotone-agent/src/port.rs:710-716`）。游戏配置里的“先问”对外部 Agent 等于允许（`computer_use.rs:388` 只拦“不许”）。
- 外部 Agent 能做而且不问的有影响的事：改设置、退出 / 重启 / 提权重启、`game.act`、存 / 跑 / 删自动化（带源码的临时程序也能跑）、移动模型目录、删模型、清历史、改连接、启动 / 关闭游戏。
- `integrations/skills/kotone/SKILL.md:14` 写着“不受琴音的权限规则约束，请你自己按这里的确认指引来”。

## 设计

### 表的样子

一条规则 = 调用方 × 做什么（× 可选的范围）→ 允许 / 先问我 / 禁止。

- **调用方**是 ADR 058 的 `Caller`，在表里分成这几行：
  - 伙伴（主会话）、伙伴的后台的事；
  - 自动化，按作者分：玩家写的 / 伙伴写的 / 插件带的（每个插件一行，ADR 067）/ 外部 Agent 写的；
  - 插件（入口回调期间，ADR 065）；
  - 每个连进来过的外部 Agent 一行（按它报的名字）。
- **做什么**：四档影响（只读 / 动本机 / 动游戏 / 对外）是每行的默认；某个能力可以单独覆盖。
- **范围**（可选）：游戏（`game:lol`）、网站（`site:music.163.com`）。按游戏分的两个开关、浏览器同意过的网站都变成带范围的规则。

### 默认值（照原则 7）

| 调用方 | 只读 | 动本机 | 动游戏 | 对外 |
|---|---|---|---|---|
| 伙伴 | 允许 | 照现在每个工具的默认（不放宽） | 先问 | 先问（`game_chat.send` 照现在允许） |
| 玩家写的自动化 | 允许 | 允许 | 允许 | 允许 |
| 伙伴写的自动化 | 允许 | 保存时问 | 保存时问 | 保存时问 |
| 插件带的自动化 | 照 ADR 067 的两档 |||
| 外部 Agent | 允许 | 先问 | 先问 | 先问 |
| 外部 Agent（设为完全信任） | 允许 | 允许 | 允许 | 允许 |

**输出的第一档单独算**：说一句、弹幕、卡片 / 一行字、问玩家（ADR 061）在能力目录里是“动本机”，但对伙伴、伙伴写的自动化、玩家写的自动化、外部 Agent 默认都是**允许**，不问也不在保存时确认。这和现在一样：她的 `speak`、自动化的 `say` / `toast` / `push`、外部 Agent 的 `agent.reply` 现在都不问。否则外部 Agent 每说一句都要问，她每设一个提醒都要你确认。插件带的自动化用这几样，照 ADR 067 的两档（第一档装插件时一起允许）。

“保存时问”就是现在的做法：伙伴写的自动化保存时列出它要用的有影响的工具，玩家点“允许”，确认记在那条自动化上（源码一改要重新确认）。表里只放规矩，确认记录还跟着那条自动化走。

**有几样谁都改不了**（除了玩家自己在页面上改）：这张权限表本身、插件的信任、外部 Agent 的“完全信任”。伙伴、自动化、插件、外部 Agent 调 `settings.update` 碰这几项一律拒绝（把 `AGENT_PROTECTED` 从只拦伙伴改成只放行玩家）。

### 只有一个判断

```rust
permissions::decide(caller, capability, scope) -> Allow | Ask | Deny
```

ADR 058 的能力目录在分发任何一次调用前都先调它；四个出口没有各自的判断。`Ask` 时：

- 伙伴：照现在（聊天里一张确认卡片，通话里用嘴问）。
- 外部 Agent：用现在伙伴的那张确认卡片（`Asker`，`kotone://agent-ask`）弹一次确认，卡片上写明是哪个外部 Agent、要做什么、参数（ADR 061 做好以后这张卡片就是地基的“问玩家”）；可以选“允许 / 拒绝 / 这次连接都允许”。等不到回答（60 秒）就算拒绝，工具返回 `PERMISSION_DENIED`，说明是“玩家没回答”。
- 自动化：不在运行时问，没确认过的就“等你确认”不运行（照现在）。
- 插件进程：不问，按它的那一档直接允许或拒绝（ADR 067）。

### 留在原处的

- **插件的数据开关、风险弹窗**：留在插件里，只当事实开关（锚点地基表）。它们管的是“插件去不去拿这份数据”，不是“谁能做什么”。
- **命令和文件工具的安全规则**（`kotone-exec` 的 taint 和 `policy::RULES`）：这是后台的事自己的沙盒，在权限表允许以后再加一层，不算权限。
- **一段对话里的“这段对话都允许”**（`Grants`）：会话级的临时授权，跟着会话走，不进表。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-core/src/agent.rs` 的 `Policy` | `kotone-core/src/permissions.rs`（新，表的数据和 `decide`） |
| `kotone-agent/src/permissions.rs` 的默认规则、热键和自动化的判断 | 默认规则搬进 `kotone-core/src/permissions.rs`；伙伴这边只留 `Asker`（怎么问）和 `Grants` |
| `profile.rs` 的 `allow_automation_input`、`computer_use`、`computer_use_verdict` | 删掉，变成表里 `game:<id>` 范围的规则 |
| `kotone-agent/src/browser.rs` 的 `SiteApprovals`、`browser-sites.json` | 删掉，变成表里 `site:<域名>` 范围的规则 |
| 热键表那一行的 `confirmed` | 删掉（ADR 063：热键只跑自动化或叫伙伴，权限看自动化的作者） |
| 前端 `AgentSettings.svelte`（角色页 → 权限） | `AdvancedPage` 新分节「权限」 |

## 分几期

1. 建表和 `decide`，把伙伴的 `agent.permissions`、两个按游戏的开关、第三方“总是允许”、浏览器网站搬进来；伙伴、自动化、热键改走 `decide`。行为不变（测试：改之前和改之后每种调用方 × 工具的结果一致）。
2. 工具服务走 `decide`，外部 Agent 先问；`AGENT_PROTECTED` 改成只放行玩家；`SKILL.md` 删掉“不受权限约束”那句。
3. 「设置 → 权限」页。

## 怎么验收

- 全仓库判断“能不能做”的只有 `permissions::decide` 一处（`grep` 不到 `computer_use_verdict`、`SiteApprovals::allows`、`binding_decision`）。
- 外部 Agent 用 MCP 调 `game.act`：Kotone 弹出确认，拒绝后工具返回 `PERMISSION_DENIED`；调 `settings.update` 改 `agent.permissions` 被拒。设成完全信任后不再弹。
- 在权限页把英雄联盟那一行的“动游戏”设成禁止，她调 `game.act` 被拒；外部 Agent 和她写的自动化同样被拒。
- 第 1 期的开发分支上，把现有配置读进新表：她的权限、按游戏的两个开关、“总是允许”、浏览器网站都能在新表里查到（0.2.0 升级时这些恢复默认，见 ADR 072；这里测的是读写新表的代码）。

## 风险

- **外部 Agent 的使用习惯变了**：以前不问，现在会问。DSH、Claude 这类用法里第一次会多几次确认，玩家可以设完全信任。`SKILL.md` 和 `docs/tool-service.md` 要写清楚怎么处理 `PERMISSION_DENIED`。
- **默认值算错会放宽权限**：第 1 期的测试逐条比对伙伴现在的 61 条默认规则，任何一条从“先问”变成“允许”都算失败。
