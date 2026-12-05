# ADR 073：一份配置目录（地基、插件、自动化共用，伙伴代调）

落在：**地基**（设置）。把地基设置、插件 `[settings]`、插件自带自动化的 `[[params]]` 收进同一份带描述的配置目录，提供统一搜索、修改、偏离默认查看、一键撤销，以及“最近输出流水”回溯；玩家说“现在推送有点频繁了”，伙伴先查最近是谁在刷屏，再精准调对应的配置。

状态：已采纳（2026-11-30）· 第 3 步第 4 期（ADR 067 之后）· 依赖：ADR 058、059、061、066、067

## 玩家能看到什么变化

- 你可以直接跟她说“现在的推送有点频繁了”“对面出普通成装别报了，只报复活甲和水银”“低紧急度提醒多的时候合并一下”，她能查到最近触发的提醒和对应配置，帮你改好并给出一张带「撤销」按钮的回执卡片。
- 设置页依然保持克制，只露高频常用项；所有细粒度参数（说话队列打断/合并/队列上限、各插件设置、每条自动化的参数）都沉在统一配置目录里，由搜索框和她操作。搜索框是「设置」分页那一排右边的“查找设置”：一个只读弹窗，能查 Kotone、插件、自动化三类设置的说明、当前值、默认值、是否改过，“去改”跳到这一项原来所在的位置。
- 随时能看“我一共偏离默认改过哪些配置”，或者让她一键撤销刚才的改动，不怕改着改着变成黑盒。

## 现状（照代码核实，2026-11-30）

- **地基与伙伴的设置**在 `kotone-core/src/settings.rs`（`config.json`），已有静态说明表 `kotone-core/src/settings_guide.rs`（996 行）：按点分路径定义 `Field{path, label, page, description, values, effect}`，并有测试保证默认 `Settings` 的每个叶子要么写进说明表、要么列在 `INTERNAL`。
- **配置分成三张皮**：
  1. 地基设置走 `settings.*` 工具和 `settings_guide.rs`（静态表，只管 `config.json`）；
  2. 插件设置走 ADR 066 的清单 `[settings.fields]`，存进 `plugins.<id>.settings`；
  3. 插件自带自动化的参数走 ADR 067 的 `[[params]]`，存进 `~/.kotone/automations.json`，用单独的 `automation.set_params` 改。
- **缺少面向 Agent 的闭环工具**：
  - 没有跨三类的 `config.search`（配置项多到几百上千个时不能全塞进系统提示词）；
  - 没有“只看偏离默认的覆写（`config.diff`）”和带 `Caller` 的修改审计 + 一键撤销（`config.revert`）；
  - 没有只读的“最近输出流水（`output.recent`）”——玩家说“刚才推送太吵了”时，她看不到最近几分钟到底是哪条自动化发的、哪条被合并/打断/过期丢掉了；
  - 说话队列的打断紧急度门槛、合并窗口、合并上限、队列上限（ADR 061）目前是写死的常量，没登记为配置项。

## 设计

### 一份目录，三个命名空间

`kotone-core::config`（替换掉只能管静态 `config.json` 的 `settings_guide.rs` 骨架，保留其完备性测试思路）：

| 命名空间 | 来源 | 存储位置 | 变更通知 |
|---|---|---|---|
| `kotone.*` | 地基与伙伴各模块注册（含 `output.speech.*`、`overlay.*`、`hearing.*` 等） | `config.json`（只存非默认覆写） | 地基热更新回调 |
| `plugin.<id>.*` | 插件清单 `[settings.fields]`（ADR 066） | `plugins.<id>.settings`（`secret` 走凭据库） | 桥发 `settings_changed` |
| `automation.<id>.*` | 自动化头注释 `[[params]]`（ADR 067） | 自动化实例参数（`automations.json`） | 实例参数热更新 |

### 共用同一套 `FieldSpec`

ADR 066 的 `[settings.fields]`、ADR 067 的 `[[params]]` 与地基自身的配置注册，全部共用 `kotone-core::config::FieldSpec`：

- `key`：完整键名（如 `kotone.output.speech.interrupt_min_urgency`、`automation.lol.enemy-item.scope`）
- `kind`：`string | number | boolean | enum | secret | directory | file | rect_list`（覆盖避让区等结构），另有地基专用的 `json`（热键表、回答方式这类地基结构值）
- `label`：给玩家看的短名（国际化）
- `description`：**必填**，写给玩家和伙伴看的语义说明（“调大了会怎样、调小了会怎样”）
- `default`、校验约束（`min` / `max` / `options` / `required`）
- `effect`：沿用现有 `Immediate | RestartVoice | RestartApp | NextLaunch`
- `common`：bool——是否直接出现在面向人类的常用设置页；`false` 的项不挤占主设置页，但可被搜索框和伙伴查到
- `tags`：关键词标签（例如 `["推送", "频率", "合并", "打断", "语音"]`），辅助 `config.search` 命中口语表述

`secret` 类型字段**只出现在目录里用于校验与表单渲染，读值接口一律脱敏返回 `***`**，不经 `config.search` / `config.diff` 泄露。

### 面向伙伴和外部 Agent 的五个能力（登记进 ADR 058 能力目录）

| 能力 | 影响 | 说明 |
|---|---|---|
| `config.search{query, scope?, only_modified?}` | 只读 | 按关键词、命名空间或标签检索配置项，返回匹配的 `FieldSpec`、当前值、默认值和是否被改过；限制单次返回条数（默认最多 20 条），防止撑爆上下文 |
| `config.set{changes: [{key, value}], reason}` | 动本机 | 原子校验整批改动（类型、范围、权限），写入并记录一条变更历史（含 `change_id`、`Caller`、`before`、`after`、`reason`），返回可读回执。能改哪些见文末“玩家定的”和“第 3 步施工后修订” |
| `config.diff{scope?}` | 只读 | 列出所有偏离默认值的配置项（含上次谁改的、为什么改），防“黑盒漂移” |
| `config.revert{change_id? \| keys?}` | 动本机 | 按某次变更或指定键一键恢复到改之前的值（或默认值） |
| `output.recent{minutes?, caller?}` | 只读 | 查最近 N 分钟（默认 5 分钟，内存环形缓冲）经 ADR 061 发出的 `say` / `danmaku` / `line` / `card` 及被合并/打断/过期丢弃的记录，每条带来源 `Caller`、摘要、时间、状态 |

### 典型闭环：“现在的推送有点频繁了”

1. 伙伴先调 `output.recent{minutes: 5}`，看到最近 5 分钟 `lol.enemy-item` 发了 4 条、`lol.level` 发了 2 条；
2. 再调 `config.search{query: "合并 推送 装备"}`，拿到 `kotone.output.speech.merge_window_ms`、`kotone.output.speech.merge_max_items` 和 `automation.lol.enemy-item.scope` 的说明与当前值；
3. 调 `config.set` 修改，宿主写审计日志并在当前会话落一张带「撤销」按钮的回执卡片（`把英雄联盟「成装提醒」范围从「每件」改为「仅关键」，低紧急度语音合并窗口 300ms → 800ms [撤销]`）。（第 4 步实际：那条自动化叫“出装提醒”（ADR 068 表格和代码都这么叫）；回执写明是哪条自动化、选项写的是 id，例如“把「出装提醒」的范围 「every」 → 「key」”——选项显示名字要给 `[[params]]` 的 options 加可选显示名，待玩家定。第 8f 期审查，9e-2 补注。）

### 地基硬编码参数借此开放为配置

ADR 061 的说话队列参数不再写死在代码里，登记到 `kotone.output.speech.*`（已按玩家决定去掉硬冷却，改为紧急度覆盖打断 + 低紧急度队列合并）：

- `kotone.output.speech.interrupt_min_urgency`（默认 `2`，范围 `1–3`：达到该紧急度且严格高于当前播报时，允许打断正在念的低紧急度语音）
- `kotone.output.speech.merge_window_ms`（默认 `300`，范围 `0–3000`：低紧急度提醒同批合并等待窗口）
- `kotone.output.speech.merge_max_items`（默认 `3`，范围 `1–6`：单次合并播报最多合并几条）
- `kotone.output.speech.queue_max_len`（默认 `8`，范围 `2–20`：等待队列最大条数，超出时按最低紧急度/最旧先降级）

后续 ADR 074 的覆盖层避让区、TTL 默认值等同样登记在 `kotone.overlay.*`。

### 历史记录与只存非默认

- 变更审计保存在 `<KOTONE_HOME>/config-history.jsonl`（按条数轮转，例如保留最近 500 条），`secret` 字段只记“已修改”不记值。
- 写入 `config.json` 和自动化参数时，只持久化相对默认值的覆写（向后兼容现有结构，升级搬迁规则纳入 ADR 072）。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-core/src/settings_guide.rs`（996 行，静态表） | 演进为 `kotone-core/src/config/{mod,registry,spec,history}.rs`；地基静态表变成 `kotone.*` 注册源，保留叶子完备性测试 |
| `foundation/settings_cmd.rs` | 接入统一配置目录；回执卡片的「撤销」和前端“查找设置”的命令放在新文件 `foundation/config_cmd.rs` |
| `kotone-core/src/output/`（ADR 061） | 补内存环形缓冲 `RecentOutputs` 给 `output.recent`；说话队列参数从 `kotone.output.speech.*` 读 |
| 插件 `[settings]`（ADR 066）、自动化 `[[params]]`（ADR 067） | 复用 `kotone_core::config::FieldSpec` 并向目录注册 |

## 分几期

1. **目录与地基注册**：建 `kotone-core::config`（`FieldSpec`、注册表、只存非默认、变更历史）；`settings_guide.rs` 迁入并保持完备性测试；说话队列参数注册进 `kotone.output.speech.*`；补 `output.recent`。
2. **五个能力上目录**：`config.search` / `config.set` / `config.diff` / `config.revert` / `output.recent` 登记进 ADR 058 能力目录，走 ADR 059 权限表；聊天卡片支持“配置改动回执 + 撤销按钮”。
3. **接入插件与自动化**：把 ADR 066 的插件 `[settings.fields]` 和 ADR 067 的自动化 `[[params]]` 接入同一张配置目录；`automation.set_params` 改成对 `config.set` 的薄封装（或合并）。

## 怎么验收

- 完备性测试：默认 `Settings` 的每个非 `INTERNAL` 叶子都在目录里，且 `description` 非空；`secret` 字段经 `config.search` / `config.diff` 永不返回明文。
- 端到端测试：模拟最近 5 分钟触发 5 条 `lol.enemy-item` 提醒 → `output.recent` 返回 5 条带来源的记录 → `config.search` 能同时命中 `kotone.output.speech.*`、`plugin.lol.*`、`automation.lol.*` → `config.set` 改两项 → `config.diff` 只显示这两项 → `config.revert` 后两项完全恢复原值。
- 真机：跟她说“现在推送太频繁了”，她先查最近输出再调配置，聊天里出现带「撤销」的回执，点「撤销」恢复。
- **英雄联盟那一段挪到第 4 步**：英雄联盟还没走插件桥、它带的自动化还没有参数，第 3 步端到端里 `plugin.lol.*` 用 hello、`automation.lol.*` 用 ADR 067 里 `enemy-item` 的原文当替身；“推送太吵了 → 改英雄联盟出装提醒”的端到端和真机验收挪到第 4 步 ADR 068（英雄联盟带上参数以后）。

## 风险

- **伙伴一次乱改太多项**：`config.set` 单次限制最多改 10 项，必须写 `reason`，每次都在会话留可读回执加「撤销」；权限表里属于 `动本机`，玩家可设“先问”或“允许”。
- **配置名一旦对外暴露就形成兼容债**：不要把纯内部实现细节登记进目录；只登记语义稳定、玩家真会关心的旋钮。

## 玩家定的（2026-11-30）

✅ **伙伴调 `config.set` 的默认权限**：**白名单里的非敏感项**（2026-12-02 改，原文是“非敏感配置，排除 `secret`、权限表本身、提权开关”）**默认允许 + 必出带「撤销」按钮的回执卡片**；涉及权限表和凭据的配置一律禁止经 `config.set` 改。
- **白名单**（以代码 `crates/kotone-core/src/config/foundation.rs` 的 `AGENT_SETTABLE` 为准）现在是：说话队列 4 项（多紧急才打断、合并等待、一次最多合并几条、排队最多几条）、她说话的音量和语速、弹幕的速度 / 字号 / 距顶 / 颜色 / 表情、开始录音提示音的开关 / 音量 / 哪一声。
- **其余地基项**走先问玩家的 `settings.update`（包括内容审核、热键、呼叫方式、替你打字后直接发、引擎和模型、复盘、思考强度、下载和代理、提权、开机自启、插件、工具服务、内置浏览器）。
- **插件设置和插件带的自动化参数**（`plugin.<id>.*`、`automation.<插件>.<自动化>.*`）不进地基白名单，照 `automation.set_params` 的权限判、和 `config.set` 自己的取严的（伙伴默认允许、外部 Agent 先问、第三方插件带的自动化照两档），“这段对话都允许”分开记；程序里不能改。
- **一律不能经 `config.set` 改**：权限表、凭据（`secret`）、提权、`toolService.*`（对外工具服务）、文件夹 / 文件路径类的设置和参数（可能是要运行的程序；`automation.set_params` 也一起拒）。

✅ **说话队列去掉 20 秒硬冷却，改为紧急度覆盖打断 + 低紧急度队列合并**：紧急度只管排序与高紧急度打断低紧急度（默认 `interrupt_min_urgency = 2`），不因硬冷却丢弃真实信息；低紧急度扎堆时进队列依次播报或合并播报（已同步更新 ADR 061）。

## 第 3 步施工后修订（2026-12-02，玩家已定）

照第 3 步施工的实际做法和玩家 2026-12-02 的决定改了上面几处文字，决定方向不变：

1. **能直接改的是白名单，不是黑名单**：原文“非敏感配置默认允许”按字面是黑名单。审查实测黑名单下伙伴能关掉内容审核、把停止热键改成空，所以改成白名单（见“玩家定的”第一条）；先这样，用一段时间再按需往白名单里加。
2. **插件设置、自动化参数的权限**：照 `automation.set_params` 的权限、取严的；文件夹 / 文件路径类一律不能改。
3. **字段种类多一个 `json`**：地基结构值（热键表、回答方式这类）要一个种类，只给地基用。
4. **回执和「撤销」的命令在 `foundation/config_cmd.rs`**，不在 `settings_cmd.rs`。
5. **“查找设置”**：「设置」分页那一排右边的只读弹窗，“去改”跳到原来的位置。
6. **英雄联盟相关的端到端 / 真机验收挪到第 4 步 ADR 068**：英雄联盟带上参数以后才通，第 3 步用 hello 和 `enemy-item` 原文当替身。

## 施工后修订（玩家 2026-12-05 定，第 11c 期）

玩家定的 #4（第 4 步小结第 3 节）：`config.set` 能开关一条插件自带的自动化，带「撤销」。原来的决定文字不改，补这几处：

1. **目录里多一类项：插件带的自动化那一条的开关**。键 `automation.<插件>.<自动化>.enabled`，布尔，默认值是那条自动化说明块的 `default_enabled`，名字就是那条自动化的名字（“出装提醒”），说明写“关掉就整条不跑、参数留着，和「自动化」页那条的开关是同一个”，带“开关、关掉、打开、停用、不要了”几个关键词。存的就是实例的开关（`automations.json`），写走「自动化」页那个开关同一条路，所以「自动化」页、插件页即时跟着变。只管插件带的自动化；玩家自己写的仍走 `automation.*`。参数里如果也有一个叫 `enabled` 的，参数先登记、开关那一项登记不上（跳过、写日志）。
2. **权限照 `automation.set_params`**（和参数一样，同一个 `also`，取严的）：她默认允许；「设置 → 权限」把“改自动化参数”设成禁止就拒；外部 Agent 先问。程序里不能开关：Kotone 自带插件的自动化改同一个插件带的自动化的**参数**那个例外（ADR 070 第 2 期）不含开关。第三方插件带的自动化照现有分档一样能开关：打开它不绕过两档和“点过好”（没点过的照旧不跑）。
3. **回执写明是哪条**：关是“关掉了「出装提醒」”，开是“打开了「出装提醒」”（撤销、恢复默认同样）；回执里那一项带 `switch: true`，英文界面写 “Turned off “…””，名字照插件自己的文字换。
4. **`config.diff` / `config.revert` 认得它**：关着的默认开的那条算偏离默认；按改动撤销、按键恢复默认都行。
5. **她的提示词和设置技能**：玩家明确说整条都不要了，她先用 `output.recent` 认准是哪条，再 `config.set` 把那条的 `enabled` 设成 false（回执带「撤销」）；调参数能解决的照旧先调参数。英雄联盟技能同一说法。
