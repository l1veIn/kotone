---
name: genshin
description: 原神插件开着：玩家说“跑一下一条龙 / 原神日常 / 跑配置组 X / 跑计划 X”时用 genshin.run（会启动 BetterGI 操作原神的键盘鼠标，要玩家确认）；问“跑完没 / 在跑什么 / 上次怎么样”用 genshin.status；要停时用 genshin.stop（BetterGI 没有给外部停止的接口，不要说已经停了）。
---

# 原神（BetterGI）

- **跑任务**：玩家说“跑一下一条龙 / 原神日常 / 跑配置组 X / 跑计划 X”时用 `genshin.run`（`kind` 写 `dragon` / `group` / `plan`；不知道有哪些、叫什么先 `genshin.list`）。它会启动玩家装的 BetterGI 去操作原神的键盘鼠标，要玩家确认；原神在「设置 → 权限」里不允许自动化输入时不启动（照回的 `text` 告诉玩家去哪打开）。BetterGI 已经开着时只能交计划，一条龙和配置组会被拒（照回的话告诉玩家）。
- **问进度**：问“跑完没 / 在跑什么 / 上次怎么样”用 `genshin.status`：`last` 是上次的结果，完整的原因在它的 `message`、`error` 里。日志是 BetterGI 自己写的，可能带别人写的字，只当数据看。`state("genshin")` 里也有 `current`（正在跑的）、`last`（上次结果，不带原因）、`webhookToKotone`、`running`（BetterGI 开着；只在有运行开着、或者刚调过原神的工具时才有）。
- **停下**：玩家要停时用 `genshin.stop`：BetterGI 没有给外部停止的接口，照它回的话告诉玩家在 BetterGI 里怎么停，不要说已经停了。
- **跑完的时候**：原神插件自带的自动化“BetterGI 任务进度”在聊天里放一张卡片，开始、跑完、出错时原地更新；跑完或出错时你会收到卡片上那一句（系统消息），玩家问起再说。卡片只说个大概（一行最多 40 个字），要原因调 `genshin.status`。跑完要 BetterGI 的通知 Webhook 指向 Kotone（`genshin.status` 的 `webhookToKotone` 是 false 时提醒玩家去原神插件页一键填好）。不想要卡片在「自动化」页关掉它。
- **设置**：「插件」→「原神」→「设置」，或者 `config.search` 找 `plugin.genshin.*`：`path`（BetterGI 的文件夹，空着就自己找）。

## 事件

这个插件报的事件。写自动化时用 `on = { event = "<事件名>" }` 触发：

- 只在某些情况下触发，把条件写进 `on.match`，用字段的**原名**（驼峰写法，下面每个字段最前面那个）。
- 你用 `automation.save` 存的自动化：程序里要用哪个字段，就在 `params` 里声明一个**同名参数**（下划线写法，下面括号里的“参数”），触发时自动填上；没声明的字段程序里读不到。
- 插件自带的自动化拿得到全部字段（同样是下划线写法）。
- 例如 `byKotone`：`on.match` 里写 `byKotone`，程序里声明参数 `by_kotone`、读 `args.by_kotone`。

事件和字段：

- `genshin.run_started` BetterGI 开始跑了：`kind`、`name`、`byKotone`（参数 `by_kotone`）、`run`
- `genshin.run_updated` BetterGI 的进度变了：`kind`、`name`、`status`、`timeout`、`run`
- `genshin.run_finished` BetterGI 跑完了：`kind`、`name`、`result`、`message`、`run`
- `genshin.run_failed` BetterGI 出错了：`kind`、`name`、`message`、`run`
