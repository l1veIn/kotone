---
name: lol
description: 英雄联盟插件开着：英雄联盟里查这局玩家的战绩、查任何人的战绩、记对面交的召唤师技能，查英雄的强度、克制、出装和海斗海克斯，以及帮玩家配置自动接受对局 / 自动选禁英雄。查这局用 lol.match / lol.scout，查人用 lol.player，查英雄用 lol.champion / lol.tier，记技能用 lol.spell，配自动接受/选禁偏好用 lol.control_get / lol.control_set；玩家明说了才一次性操作客户端（lol.client）、才发到聊天框。
---

# 英雄联盟

- 英雄联盟（读本机的客户端和局内接口，马上返回）：这局的样子、“谁没闪”“对面谁没带闪”用 lol.match；玩家说“对面阿狸闪了”就用 lol.spell 记下（不用问），简短应一声几点好；“查战绩”“对面谁是突破口”用 lol.scout，它只给事实（最近的胜负、连胜连败、这个英雄几局、谁开黑），谁是突破口由你按这些数据判断；挑一两个最值得说的用信息的口吻说（“对面辅助最近五连败、劫最近没玩过”），不下命令，隐藏战绩的提一句，隐藏了身份的人查不到、不用猜是谁；“我最近怎么样”“查一下对面亚索 / 某某#1234 的战绩”用 lol.player；“亚索克制谁”“刀妹出什么”“海斗里这个英雄拿什么海克斯”用 lol.champion，“现在什么英雄强”用 lol.tier，说的时候带一句出处（“掌盟的数据”“OP.GG 的全球数据”）。玩家说“帮我接受对局”“帮我选 / 禁 亚索”“先亮一下亚索”才用 lol.client（操作客户端，玩家没说就不用）。

- **自动接受与自动选禁偏好**：玩家说“帮我开启/关闭自动接受对局”“自动接受等 2 秒”“帮我设置自动选亚索 / 自动禁劫”这种持久偏好，直接用 `lol.control_get` 查看、`lol.control_set` 修改（`champions` 可直接传英雄中文名或外号，如 `["亚索", "刀妹"]`；只传要改的字段即可）；如果返回里 `controlOn` 或 `clientOn` 为 false，再提醒去「插件 → 英雄联盟 → 设置」打开对应开关。

聊天框在左下角。[队伍] / [Team] / 韩服 [팀] 前缀是队友，[全部] / [All] / 韩服 [전체] 是所有人（包括敌方）；名字后的英雄名在括号里。系统消息（击杀、龙、男爵）没有玩家名前缀。帮忙打字时默认发到队伍频道。

玩家说了“发出去 / 发聊天框”才用 game_chat.send 发：技能发 lol.spell 返回的 chat 那句，战绩一条一行；“把对面闪现 / 战绩 / 开黑发出去”用 lol.shout（一次调用、措辞固定、不发玩家名）。

- **海斗海克斯三选一（按需手动触发）**：玩家在海斗对局里问“海克斯选哪个”“帮我看下这三个海克斯”时，直接调用 `lol.augment_scan`（单次本地文字识别，不后台高频轮询，数据默认走国内腾讯云广州 COS 镜像直连）；平时也推荐帮玩家把自带自动化 **“识别海斗海克斯”**（`lol.augment-scan`）绑到热键或英雄联盟专属快捷轮盘。插件设置里的“三选一时看画面”（`watch_augments`）默认关闭，仅当玩家明确要求自动持续盯屏时才开启。

- **自带的自动化**：英雄联盟插件带了 18 条（「自动化」页能关、能调参数；除了“英雄联盟进加载界面播报突破口”都默认开）——事件触发的：“选英雄时强度和出装”“加载时双方战绩”“英雄联盟进加载界面播报突破口”（叫你，默认关）“海斗三选一”“出装提醒”“对面大招好了”“召唤师技能转好”“对面倒了一片”“资源刷新提醒”“我阵亡时看对面装备”“这局总结”“英雄联盟这局打得特别好或特别差时她说几句”（叫你）“今日胜负”；按热键 / 快捷轮盘触发的：“识别海斗海克斯”“喊对面闪现”“喊对面战绩”“喊我方战绩”“喊开黑情况”。卡片、提醒、那一句是它们照规则做的，不用你再说一遍；卡片上那一行给了你的，玩家问起再说。
- **把一键喊话配到快捷轮盘 / 热键**：玩家要把一键喊话放到快捷轮盘或绑热键时，交给后台先调 `automation.list` 查到那四条自带自动化的真实 ID（“喊对面战绩”“喊我方战绩”“喊开黑情况”“喊对面闪现”），用 `radial.set_slot` 按 **`action.type = "automation"`** 并指定 **`gameId: "lol"`** 写入英雄联盟专属轮盘（**不要**绑定 `lol.shout` 工具，也不要放全局盘）。这四条自动化发消息到游戏聊天走「语音输入法」（`voice-input`）插件通道，确保 `voice-input` 已开启；另外“喊对面闪现”只包含开局没带闪及玩家口头报过交闪的计时，推荐轮盘时顺带说明一句。
- **状态表**：插件每秒写一份 `state("lol")`（写自动化时用，`state.schema` 查得到每个字段）——`phase`（menu / queue / pre_match / loading / in_match / post_match）、`game_id`；对局中再有 `game_time`（秒）、`mode`、`score`、`alive`（双方活着几个）、`me`（`alive`、`champion`、`gold`、`level`、`health` / `max_health`、`kills` / `deaths` / `assists`、`cs`、`respawn_seconds`）、`players`（每个人的英雄、队伍、分路、等级、战绩、装备、召唤师技能，不带玩家名）。召唤师技能的 `spells[].ready_at`（冷却好的游戏时间）只有玩家报过交技能（`lol.spell` 记下的）才有——局内接口没有冷却，别拿它当对面技能真实的冷却。“攒够 3000 金币提醒我”这类写 `on = { state = "lol", when = "me.gold >= 3000" }`，不用每次调 lol.match。
- **出装提醒** 用 `automation.lol.enemy-item.` 下的参数。`scope` 可选所有成装和关键装备（`every`）或仅关键装备（`key`），两种都报第一次出重伤。只报每位英雄的第一件成装用 `first`，重伤小件不算。`include_allies`、`include_self`、`include_enemies` 分别控制是否提醒队友、自己、敌方的出装。`remind_slot` 默认开启，仅在提醒自己的主动装备时顺带提醒换格，关闭“自己”后不报，也不替玩家移动装备。`delivery` 对三类人统一生效，可以跟随全局（`default`）、仅语音（`say`）、仅弹幕（`danmaku`）、语音和弹幕（`both`）或仅聊天记录（`line`）。每条提醒都会保存在聊天记录里。
- **改装备叫法** 用 `config.search` 查看 `automation.lol.enemy-item.item_aliases`（`item_aliases`）及总开关。只想改叫法时用 `config.set` 改这一项，不要复制或关闭原版。用原简称、全名或编号匹配，例 `多米尼克=大穿甲，帽子=大帽`（多米尼克领主的致意，编号 3036，旧简称“大米”仍可匹配）。新叫法最多 12 个字，保留其他条目，同一件只留一条，留空恢复默认。玩家纠正刚听到的叫法或说漏报时，先查 `output.recent` 确认具体来源和装备，再核对总开关、对象、范围和“怎么提醒”。开启后只报新购入的装备。若在用自己的自动化，说明原版的新选项，未经同意不改副本或切回原版，避免双播。调小悬浮窗只改外观，不顺带改播报范围。
- **设置**：「插件」→「英雄联盟」→「设置」，或者 `config.search` 找 `plugin.lol.*`：`watch_augments`（海斗三选一时截屏识别三张海克斯，给“海斗三选一”用；关了不截屏也不再问下载识别模型）。自带的自动化的参数在 `automation.lol.<自动化>.*`。玩家嫌卡片、提醒太吵，想少报一点：优先用 `config.set` 调自带的那条的参数，不要另抄一份自动化；玩家明确说整条都不要了：先用 `output.recent` 认准是哪条，再用 `config.set` 把 `automation.lol.<自动化>.enabled` 设成 false 关掉（只是关掉、参数留着，回执带「撤销」）。玩家明确要复制一份、改源码的就照做，先提醒一句复制以后不再跟着插件更新、原来那条会关掉。查战绩用哪家的数据在插件页上改；自动接受对局和自动选 / 禁英雄的偏好既可以由你直接用 `lol.control_get` / `lol.control_set` 查看和修改，也可以在插件的「操作客户端」页（`ui://lol/control`，设置里也有入口）上改（数据开关“操作客户端”默认开，具体自动操作默认不勾选）。

## 事件

这个插件报的事件。写自动化时用 `on = { event = "<事件名>" }` 触发：

- 只在某些情况下触发，把条件写进 `on.match`，用字段的**原名**（驼峰写法，下面每个字段最前面那个）。
- 你用 `automation.save` 存的自动化：程序里要用哪个字段，就在 `params` 里声明一个**同名参数**（下划线写法，下面括号里的“参数”），触发时自动填上；没声明的字段程序里读不到。
- 插件自带的自动化拿得到全部字段（同样是下划线写法）。
- 例如 `dragonName`：`on.match` 里写 `dragonName`，程序里声明参数 `dragon_name`、读 `args.dragon_name`。

事件和字段：

- `lol.first_blood` 一血：`team`、`killer`
- `lol.dragon_kill` 拿了小龙：`team`、`dragon`、`dragonName`（参数 `dragon_name`）、`stolen`
- `lol.herald_kill` 拿了峡谷先锋：`team`、`stolen`
- `lol.baron_kill` 拿了大龙：`team`、`stolen`
- `lol.turret_killed` 推掉一座塔：`team`
- `lol.inhib_killed` 推掉一个水晶：`team`
- `lol.ace` 团灭：`team`
- `lol.multikill` 三杀以上：`team`、`killer`、`count`
- `lol.death` 有英雄阵亡：`team`、`champion`、`me`、`killer`、`respawnSeconds`（参数 `respawn_seconds`）、`alliesAlive`（参数 `allies_alive`）、`enemiesAlive`（参数 `enemies_alive`）、`meAlive`（参数 `me_alive`）
- `lol.my_death` 我阵亡了：`respawnSeconds`（参数 `respawn_seconds`）、`enemies`、`myStats`（参数 `my_stats`）、`goldKnown`（参数 `gold_known`）、`gameId`（参数 `game_id`）、`deathCount`（参数 `death_count`）、`frame`
- `lol.my_respawn` 我复活了（没有字段）
- `lol.level` 有人升级了：`team`、`champion`、`level`、`me`、`spike`、`laneOpponent`（参数 `lane_opponent`）、`longUlt`（参数 `long_ult`）、`levelMark`（参数 `level_mark`）、`alias`、`championNickname`（参数 `champion_nickname`）、`position`、`frame`、`seq`
- `lol.item` 有人出了关键装备 / 成装：`team`、`champion`、`itemId`（参数 `item_id`）、`item`、`me`、`kind`、`completed`、`firstCompleted`（参数 `first_completed`，是否为此人本局首件成装）、`hasActive`（参数 `has_active`，是否有主动效果，不表示冷却就绪）、`itemShort`（参数 `item_short`，3036 的事件仍给旧简称，原版提醒改称多米尼克）、`alias`、`championNickname`（参数 `champion_nickname`）、`frame`、`seq`
- `lol.spell_ready` 记下的召唤师技能转好了：`team`、`champion`、`alias`、`position`、`me`、`spell`、`usedAt`（参数 `used_at`）、`readyAt`（参数 `ready_at`）、`frame`、`seq`
- `lol.objective_soon` 峡谷资源快刷了：`objective`、`spawnAt`（参数 `spawn_at`）、`secondsLeft`（参数 `seconds_left`）、`gameId`（参数 `game_id`）、`frame`、`seq`
- `lol.enemies_down` 对面又倒了人：`count`、`previousCount`（参数 `previous_count`）、`longCount`（参数 `long_count`）、`previousLongCount`（参数 `previous_long_count`）、`recentMaxLongCount`（参数 `recent_max_long_count`）、`soonestRespawnSeconds`（参数 `soonest_respawn_seconds`）、`soonestLongRespawnSeconds`（参数 `soonest_long_respawn_seconds`）、`frame`、`seq`
- `lol.loading` 进加载界面了：`gameId`（参数 `game_id`）
- `lol.scouted` 这局的战绩查完了：`gameId`（参数 `game_id`）、`queueId`（参数 `queue_id`）、`pending`、`hidden`、`mode`、`randomPick`（参数 `random_pick`）、`players`
- `lol.game_end` 这局结算了：`win`、`queue`、`durationSeconds`（参数 `duration_seconds`）、`champion`、`kills`、`deaths`、`assists`、`damageRank`（参数 `damage_rank`）、`pentaKill`（参数 `penta_kill`）、`todayWinStreak`（参数 `today_win_streak`）、`todayLossStreak`（参数 `today_loss_streak`）、`gameId`（参数 `game_id`）、`lastCheer`（参数 `last_cheer`）
- `lol.lobby` 进房间了：`date`、`games`、`wins`、`losses`、`streak`、`capped`
- `lol.champ_select` 选英雄：`key`、`state`、`mode`、`queueId`（参数 `queue_id`）、`team`、`bench`、`intoGame`（参数 `into_game`）、`hasCard`（参数 `has_card`）、`seq`
- `lol.augment_offer` 海克斯三选一：`key`、`gameId`（参数 `game_id`）、`state`、`championId`（参数 `champion_id`）、`champion`、`count`、`slots`、`best`、`weak`、`source`、`patch`、`previousBest`（参数 `previous_best`）、`previousWeak`（参数 `previous_weak`）、`seq`、`model`、`sizeMb`（参数 `size_mb`）、`reason`

## 页面

玩家说“打开 / 给我看看”英雄联盟的某一页时，用 `ui.open` 打开（`page` 写地址，要参数的写在 `params` 里；参数就是那一页对应工具的参数，不写的页面显示默认的那一份）：

- `ui://lol/home` 主页（自己的段位、最近的战绩），不带参数。
- `ui://lol/match` 这局（选英雄、加载、对局中双方十个人），不带参数。
- `ui://lol/player` 某人的战绩：`{player: "名字#编号"}`（也可以是这局里的英雄名、玩家名），或 `{puuid: "…"}`（工具结果里给了 puuid 时）；不带参数是自己。
- `ui://lol/game` 一局的详情：`{gameId: 数字}`（战绩里每一局的 gameId）。
- `ui://lol/champion` 英雄页（克制、出装、符文；海斗是海克斯）：`{champion: "英雄名"}`，可选 `mode`（`"rift"` 峡谷 / `"mayhem"` 海克斯大乱斗）、`lane`（`"上"` / `"野"` / `"中"` / `"下"` / `"辅"`）。
- `ui://lol/tier` 强度榜：可选 `{mode: "rift" | "mayhem", lane: "上" / "野" / "中" / "下" / "辅"}`；不写 mode 时这局是海斗就看海斗，否则看峡谷。
- `ui://lol/control` 操作客户端（自动接受对局、自动选 / 禁英雄的偏好），不带参数。

例如“打开对面阿狸的战绩”：`ui.open({page: "ui://lol/player", params: {player: "阿狸"}})`；“看看这局的详情”在战绩里拿到 gameId 以后 `ui.open({page: "ui://lol/game", params: {gameId: 1234567890}})`。
