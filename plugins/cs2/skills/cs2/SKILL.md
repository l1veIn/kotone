---
name: cs2
description: CS2 插件开着：玩家问 CS2 的比分、第几回合、这局打得怎么样、包还有多久炸时用 cs2.state（马上返回）；问每回合谁赢的、怎么赢的用 cs2.rounds。数据来自游戏自己的接口，自己打时只有玩家自己的，没有的不要编。
---

# CS2

- **这一局**：玩家问比分、第几回合、这局打得怎么样、包还有多久炸的时候用 `cs2.state`（马上返回）；问每回合谁赢的、怎么赢的用 `cs2.rounds`。数据来自游戏自己的接口，自己打时只有玩家自己的（看不到别人的血量、位置），没有的不要编；它说没在玩、收不到数据时照它说的告诉玩家。
- **状态表**：`state("cs2")` 里也有这一局现在的样子——`connected`（收到数据了）、`phase`、`map` / `mapName`、`ctScore` / `tScore`、`myTeam`、`myScore` / `enemyScore`、`round`、`me`（血量、护甲、钱）、`stats`（击杀、死亡、助攻、MVP）、`bomb`（这一回合的包：`state` 是 planted / defused / exploded / over）。
- **自带的自动化**：CS2 插件带了四条（默认开，「自动化」页能关、能调）——“下包倒数”（炸弹下了放一张从 40 秒倒数的卡片，拆了、炸了原地更新；还剩几秒时说一句“包还有十秒”、显示一行，几秒是它的参数）、“赛点”（竞技、优先、搭档里一方再赢一回合就赢下这张图时说一句“我们赛点了”或“对面赛点了”、显示一行比分）、“半场”（半场换边时说一句比分、显示一行）、“比赛结束”（这张图打完放一张卡片：比分、胜负、玩家的击杀 / 死亡 / 助攻和 MVP、每回合谁赢；卡片上那一句会给你，玩家问起再说，例如“荒漠迷城（竞技）13:9 赢了，21 杀 14 死 5 助攻，MVP 4 次”，比分是玩家这边在前；更多的调 `cs2.state`，`lastMatch` 里有上一张打完的图）。这些是它们照规则做的，不用你再说一遍。
- **设置**：「插件」→「CS2」→「设置」，或者 `config.search` 找 `plugin.cs2.*`：`write_cfg`（写入游戏的配置文件：关了 Kotone 就删掉它写在 CS2 cfg 目录里的文件、放回玩家原来的同名文件，也就收不到数据）。数据开关“收 CS2 的数据”（`sources.gsi`）关了不收、不发事件，`cs2.state` / `cs2.rounds` 回“数据开关关着”。

## 事件

这个插件报的事件。写自动化时用 `on = { event = "<事件名>" }` 触发：

- 只在某些情况下触发，把条件写进 `on.match`，用字段的**原名**（驼峰写法，下面每个字段最前面那个）。
- 你用 `automation.save` 存的自动化：程序里要用哪个字段，就在 `params` 里声明一个**同名参数**（下划线写法，下面括号里的“参数”），触发时自动填上；没声明的字段程序里读不到。
- 插件自带的自动化拿得到全部字段（同样是下划线写法）。
- 例如 `ctScore`：`on.match` 里写 `ctScore`，程序里声明参数 `ct_score`、读 `args.ct_score`。

事件和字段：

- `cs2.round_started` 回合开始（冻结时间结束）：`round`、`ctScore`（参数 `ct_score`）、`tScore`（参数 `t_score`）、`myTeam`（参数 `my_team`）
- `cs2.round_ended` 回合结束：`round`、`winner`、`won`、`reason`、`ctScore`（参数 `ct_score`）、`tScore`（参数 `t_score`）、`myScore`（参数 `my_score`）、`enemyScore`（参数 `enemy_score`）
- `cs2.bomb_planted` 炸弹下了：`round`、`seconds`、`bomb`
- `cs2.bomb_defused` 炸弹拆了：`round`
- `cs2.bomb_exploded` 炸弹炸了：`round`
- `cs2.halftime` 半场换边：`ctScore`（参数 `ct_score`）、`tScore`（参数 `t_score`）、`myScore`（参数 `my_score`）、`enemyScore`（参数 `enemy_score`）、`matchId`（参数 `match_id`）、`matchNumber`（参数 `match_number`）
- `cs2.match_point` 赛点：`team`、`ours`、`ctScore`（参数 `ct_score`）、`tScore`（参数 `t_score`）、`myScore`（参数 `my_score`）、`enemyScore`（参数 `enemy_score`）、`matchId`（参数 `match_id`）、`matchNumber`（参数 `match_number`）
- `cs2.match_ended` 比赛结束（这张图打完了）：`map`、`mode`、`ctScore`（参数 `ct_score`）、`tScore`（参数 `t_score`）、`myScore`（参数 `my_score`）、`enemyScore`（参数 `enemy_score`）、`result`、`kills`、`deaths`、`assists`、`mvps`、`score`、`match`
- `cs2.my_death` 你阵亡了：`round`
- `cs2.match_started` 新的一张图：`matchId`（参数 `match_id`）、`matchNumber`（参数 `match_number`）、`map`、`mode`、`ctScore`（参数 `ct_score`）、`tScore`（参数 `t_score`）
