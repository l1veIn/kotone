# ADR 072：0.2.0 的升级搬迁（一次性断点）

落在：**地基**（设置）。0.2.0 是一次性断点：升级时自动搬能搬的——Key、热键、玩家自己写的自动化、聊天键；其余恢复默认，并告诉玩家；不保证能再降回 rc.17（锚点“开工前查漏”）。

状态：提议（2026-11-29）· 跨第 2–4 步（每份 ADR 往搬迁表里加自己那几行），第 4 步收尾时整体验收 · 依赖：ADR 056–071

## 玩家能看到什么变化

- 升级到 0.2.0 第一次打开时，有一页“0.2.0 变了什么”：
  - **照搬了的**：你的 Key、热键（呼叫键、停止热键、快捷指令、说话键……）、你自己写的自动化、每个游戏的聊天键和频道。
  - **恢复了默认的**：其余设置（悬浮窗、弹幕样子、插件设置、推送开关、权限……），列出来给你看。
  - 升级前的数据整份备份在哪个文件夹。
- 0.1.x 一直只用语音输入的玩家：照常升级，CapsLock 还是说话键，语音输入照旧能用（不用填 Key）。
- 升级以后不能直接装回 rc.17 接着用（rc.17 读不懂新的配置）；真要回去，用备份文件夹。

## 现状（照代码核实，2026-11-29）

- 配置在 `config.json`，`settings.rs` 里有 10 个迁移函数（`migrate_legacy_upgrade_json`、`migrate_call_hotkey_json`、`migrate_call_idle_json`、`migrate_call_mode_json`、`migrate_plugins_json`、`migrate_music_json`、`migrate_voice_chat_json`、`migrate_legacy_post_processing_json`、`migrate_legacy_engine_ids`，以及 `hotkey_bindings::migrate_hotkeys_json`），读配置时依次跑（`:1105-1119`）。
- `docs/development.md` 的“配置兼容”规则：旧版本读到不认识的值会把整份配置当坏的，所以已有字段只写旧版本认识的值、新能力只用新字段（单向门）。
- 别的数据：`automations.json`、`profiles/`（游戏配置）、`mcp.json`（第三方插件）、`plugins/<id>/`（插件数据）、`browser-sites.json`、工作区（她的记忆、技能、角色、对话）、`usage.jsonl`、凭据库（Key、网易云登录）。
- 0.1.x 升上来的玩家现在由 `LegacyUpgrade` 处理（ADR 056 删掉）。

## 设计

### 什么时候跑、跑之前做什么

- 配置里加 `configVersion`。没有这个字段、或小于 2，就是 0.2 以前的配置，第一次启动时跑一次 `upgrade::to_0_2`，跑完写 `configVersion: 2`。
- 跑之前把 `KOTONE_HOME` 里除了模型和缓存以外的文件整份复制到 `KOTONE_HOME/backup-before-0.2/`。
- 跑的过程中出错：恢复备份、照旧启动 0.1 的配置是做不到的（代码已经不认识它），所以出错时只搬能搬的、其余照默认，错误写进“变了什么”那一页和日志，不让 Kotone 起不来。

### 搬迁表

每份 ADR 往这里加自己那几行，实现时全部放在 `kotone-core/src/upgrade.rs`，替掉现在的 10 个迁移函数。

| 搬什么 | 从哪 | 到哪 | 来自 |
|---|---|---|---|
| Key | 凭据库、`connections` | 不动 | — |
| 网易云登录 | 凭据库 | 不动（条目名不变） | ADR 068 |
| 呼叫键（含方式、`when`）、停止热键、快捷指令 | `hotkeys.bindings`、`assistant.callMode` | 不动 | ADR 063 |
| `tool + args`、`page` 热键 | `hotkeys.bindings` | 各生成一条玩家写的自动化，键指向它 | ADR 063 |
| 启停本地识别的热键 | `runtimeToggleHotkey` | 丢掉，告诉玩家 | ADR 063 |
| 说话键（含方式）和频道切换、重发、文字处理的键 | `hotkey`、`interactionMode`、`*Hotkey` | 绑到语音输入插件自带的对应自动化 | ADR 070 |
| 英雄联盟一键喊话的键 | `hotkeys.bindings` 里的 `lol.shout-*` | 绑到英雄联盟自带的对应自动化 | ADR 068 |
| 玩家自己写的自动化 | `automations.json` 里 `created_by = User` 的 | 照搬；源码里旧函数名按对照表改写（`toast` → `danmaku`、`push` → `line`），那条标“已按新名字改写” | ADR 058、061 |
| 本体自带的 9 条里玩家改过参数或开着的 | `automations.json` 的 `builtin-*` | 变成玩家写的自动化（看 ADR 067 的 ❓；不同意就恢复默认 = 删掉） | ADR 067 |
| 聊天键、频道、控制台通道 | `profiles/*.json` 的 `open_chat_key`、`send_key`、延时、`prefer_clipboard_paste`、`channels`、`console_chat` | 有专门插件的游戏进那个插件的设置；其他进游戏库里那个游戏的方法数据 | ADR 069 |
| 自己加的游戏（认游戏、启动路径、图标） | `profiles/*.json` 里不是内置的 | 游戏库里加这个游戏 | ADR 069 |
| `assistant.route = agent` | config | 丢掉，告诉玩家“呼叫一律交给她” | ADR 064 |
| 写给她的游戏说明 | `profiles/*.json` 的 `companion_notes` | 并进她的记忆 `memory/games/<id>.md` 开头（看下面 ❓：算“数据”就搬，不算就丢） | ADR 069 |
| 其余 config 字段（输出样子、气泡、弹幕、插件设置和推送开关、权限、按游戏的两个开关、浏览器同意过的网站、语音输入的文字处理（屏蔽词、润色）、复盘开关……） | config 等 | 恢复默认，在“变了什么”那一页列出来 | 锚点 |

### 搬完告诉玩家

“0.2.0 变了什么”那一页：照搬了的、恢复了默认的（逐项列名字，不列技术字段）、备份在哪、不能直接装回 rc.17。点“知道了”以后不再出现，在「关于」里还能再看。

### 单向门这条规矩

- 0.2.0 这一次不守（锚点：不保证能降回 rc.17）。`docs/development.md` 的“配置兼容”一节在实现这一期时改成：“0.2.0 是一次性断点；从 0.2.0 起照旧守单向门”。
- 0.2.0 以后的新字段照旧只加不改。

### 安装包的说明

`tauri.conf.json` 的 `shortDescription` / `longDescription`（现在写着“面向游戏玩家的本地语音输入工具”）改成照锚点第一层的说法，在第 5 步发布时和 README 一起改。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-core/src/settings.rs` 里的 10 个 `migrate_*`、`hotkey_bindings::migrate_hotkeys_json` | 删掉，`kotone-core/src/upgrade.rs` 一个入口 |

## 分几期

搬迁表的每一行跟着它来自的那份 ADR 一起写、一起测（那一期的验收里有“升级测试”）。第 4 步收尾时做整体验收。

## 怎么验收

- 测试夹具：一份 0.1.13 只用语音输入的配置、一份 rc.17 用了全部功能的配置（含自己写的自动化、自己加的游戏、改过的权限）。各跑一次升级，检查搬迁表每一行。
- 0.1.13 夹具升级后：CapsLock 按住说话能发进游戏聊天（不填 Key）。
- rc.17 夹具升级后：呼叫键照旧；自己写的一条用了 `toast` 的自动化能跑，源码里已是 `danmaku`；英雄联盟的聊天键在英雄联盟插件的设置里。
- 备份文件夹里有升级前的 `config.json`、`automations.json`、`profiles/`。
- 再启动一次不会再跑升级。

## 风险

- **玩家丢了自己调过的设置**：锚点定了只搬四样，其余恢复默认。“变了什么”那一页逐项列出来，玩家能照着重新设。
- **降级读坏配置**：装回 rc.17 时它会把新配置当坏的、改名备份后恢复默认（0.1.13 起就是这样），不会崩，但设置全没了。“变了什么”那一页写明要回去就用备份文件夹。

## 需要你定的

❓ **“其余恢复默认”包不包括她的记忆、角色、对话历史和用量记录。** 锚点只列了要搬的四样（Key、热键、自己写的自动化、聊天键）。可记忆、角色、对话、用量不是“设置”，是数据，格式这次也不变。
- **我的建议**：这些照留（工作区、对话、`usage.jsonl` 不动），“恢复默认”只指 `config.json` 里的设置。游戏配置里“写给她的这个游戏的说明”（`companion_notes`）也算她的记忆，并进这个游戏的记忆里。同样照留的还有：第三方插件的配置（`mcp.json`，但要重新照新的两档授权确认一次）、插件自己的数据（`plugins/<id>/`，例如英雄联盟的战绩缓存）。
- 另一种：严格只搬四样，其余全部清掉，那么她会“不认识”玩家了。
