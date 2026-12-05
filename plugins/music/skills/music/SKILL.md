---
name: music
description: 网易云音乐开着：放歌、暂停、切歌、这首歌叫什么、红心都用 music.player 马上做，不交给后台（Kotone 自己放网易云的歌，不用网页放）。玩家要听某首歌就 play 带 query；“每日推荐”“我喜欢的”“私人 FM”“xx 歌单”用 from。返回 need_login 就照它的 note 请玩家点“登录网易云音乐”扫码。登录、音质、音量、放不了的歌怎么说时读。
---

# 网易云音乐

- **放歌马上做**：放歌、暂停、切歌、这首歌叫什么、红心都用 `music.player` 马上做，不交给后台（Kotone 自己放网易云的歌，不用网页放）。玩家要听某首歌就 `{action: "play", query}`；“每日推荐”“我喜欢的”“私人 FM”“xx 歌单”用 `from`（`daily` / `liked` / `fm` / `playlist`，歌单再带 `playlist` 写歌单名）。`pause` / `resume` / `next` / `previous` / `stop` 控制，`volume` 带 `value`（0–100），`now` 是现在放的是什么，`like` 红心现在这首。
- **跳过的歌**：结果里 `skipped` 是跳过了的歌（要 VIP、没版权）和原因，照实说一句，例如“原唱要 VIP，先放了 xx 的版本”。
- **要登录**：返回 `status: "need_login"` 就照它的 `note` 请玩家点“登录网易云音乐”扫码（聊天里会来一张卡片带这个按钮：没登录过的是“要登录”，登录过期的是“登录过期”；「插件」→「网易云音乐」页面上也能点）。你自己不弹登录窗口（玩家多半在游戏里，弹窗会抢前台）。
- **停下**：玩家点了放、或者你处理玩家亲口说的“放首歌”时放的歌，玩家按“停下”时不停（是玩家要听的）；别的（自动化、外部 Agent 放的）照停。玩家要停歌就 `{action: "stop"}` 或 `pause`。
- **你说话时**：音乐自动压低到四分之一，说完恢复，不用你管。
- **设置**：「插件」→「网易云音乐」→「设置」，或者 `config.search` 找 `plugin.music.*`：`quality`（`exhigh` 极高，默认；`standard` 标准；`lossless` 无损，要 VIP）、`volume`（0–100，播放条上调的也存在这里）。
- **状态**：`state("music")` 里有 `status`（idle / loading / playing / paused / error）、`playing`（在出声）、`track`（“歌名 - 歌手”）、`source`、`positionSec` / `durationSec`（秒）、`volume`、`loggedIn`、`loginExpired`。

## 事件

这个插件报的事件。写自动化时用 `on = { event = "<事件名>" }` 触发：

- 只在某些情况下触发，把条件写进 `on.match`，用字段的**原名**（驼峰写法，下面每个字段最前面那个）。
- 你用 `automation.save` 存的自动化：程序里要用哪个字段，就在 `params` 里声明一个**同名参数**（下划线写法，下面括号里的“参数”），触发时自动填上；没声明的字段程序里读不到。
- 插件自带的自动化拿得到全部字段（同样是下划线写法）。
- 例如 `expiredAt`：`on.match` 里写 `expiredAt`，程序里声明参数 `expired_at`、读 `args.expired_at`。

事件和字段：

- `music.login_expired` 网易云的登录过期了：`expiredAt`（参数 `expired_at`）
- `music.login_needed` 她要放歌，网易云还没登录：`neededAt`（参数 `needed_at`）
- `music.logged_in` 网易云登录好了：`nickname`、`expiredAt`（参数 `expired_at`）、`neededAt`（参数 `needed_at`）
