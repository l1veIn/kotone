# CS2 插件

内置插件，插件在 Kotone 里是哪一块见[锚点](../../docs/what-is-kotone.md)。数据只来自 Valve 官方的游戏状态接口（Game State Integration，GSI）：
不读游戏内存、不注入、不改封包。

## 怎么收数据

第 0.2.0 版第 4 步 7a 起走插件桥（ADR 068）：插件编进 Kotone、在 Kotone 进程里跑（插件桥的进程内传输），只依赖 `kotone-plugin`；
Steam 怎么找 CS2 的代码（`src/steam.rs`）也在插件里。

- 插件在跑时在 `127.0.0.1` 上听一个端口（默认 23730，被占了往后找最多 20 个）。数据开关“收 CS2 的数据”`gsi` 关着时照开关做到底：
  不开端口（收到的也丢掉）、不发 `cs2.*` 事件、状态表清空、`cs2.state` / `cs2.rounds` 回“数据开关关着”；cfg 照旧只听
  `write_cfg`。插件桥没有“数据开关变了”的通知，开关由外壳建插件时交进来（`server_switched`），后台每一轮对一次。端口和随机
  令牌存在插件的数据目录（`<KOTONE_HOME>/plugins/cs2/data/gsi.json`，以前在 `plugins.cs2.settings`，升级时搬过来、令牌不变）。
- 往 CS2 的 cfg 目录（`<安装目录>/game/csgo/cfg`）写 `gamestate_integration_kotone.cfg`：只发到本机这个端口、带随机令牌，令牌不对的
  POST 回 403 丢掉。默认就写（清单声明的设置 `write_cfg`，缺省 true；插件页上的开关是同一个）；关掉就删掉——只删第一行带
  `// Written by Kotone` 的那个。只在 CS2 没开时写、删；同名但不是我们写的文件，写之前备份到插件数据目录的 `backups/`，要删时不碰，
  删掉 Kotone 写的以后位置空了放回最近的备份。清单 `[declares] external_writes` 登记了这个文件；卸载时、玩家在插件页关掉 CS2
  插件时（外壳停插件前调）调 `cs2.cleanup`：删掉 Kotone 写的（CS2 开着也删）、放回最近的备份。找到的 cfg 目录没了时重新找。
- 找 CS2：`KOTONE_CS2_DIR`（测试用，指向 `target/` 下的假目录）→ 隔离的实例（设了 `KOTONE_HOME`）不找 → Steam 库里的 appid 730。
- 端口开不了、找不到 CS2、cfg 写不上：数据开关报“用不了”（`source.status`），原因照 `messages/en.json` 翻译，宿主在插件页上面一行写出来。

## 给出去的东西

- 事件 `cs2.*`（只说事实，数据的 Schema 在 `plugin.toml`；新的一张图 `cs2.match_started` 声明了 `starts_match`，“每局一次”、每局
  叫她的次数按每张图清零）和状态表（`state.patch`：连没连上、阶段、比分、你的数据、这一回合的炸弹；
  `[state]` 里有 Schema）。同样的输入同样的输出。
- 自带的自动化（`automations/*.luau`，默认都开，玩家在「自动化」页能关、能调参数）：下包倒数（卡片原地更新 + 参数“还剩几秒时提醒”，
  默认 10）、赛点、半场、比赛结束（卡片 + 给她的一句）。以前写死在 Rust 里的 5 条推送就是它们；话写在 .luau 里。
- 工具：`cs2.state`、`cs2.rounds`（给她、马上返回）；`cs2.status`、`cs2.cfg`（只给页面）；`cs2.cleanup`（只给宿主，卸载时）。
- 给她的说明在 `skills/cs2/SKILL.md`。
- 界面（第 4 步 7b 起是插件自己的 MCP App，`app/`；以前外壳里的 Svelte 删了）：首页 `ui://cs2/home`（`app/home.html`：收没收到
  数据、这一局、上一张图、游戏的配置文件和它的开关；页面在看时每 1 秒读一次 `cs2.status`，没收着数据时每 3 秒，看不见时不读——包括插件页切到「设置」）、
  卡片“下包倒数”`ui://cs2/cards/bomb` 和“这一局”`ui://cs2/cards/match`（`app/cards/`）。她调 `cs2.state` 在打的时候结果用“这一局”
  的卡片显示（清单 `result_card`；在打时结果带结构化结果、字的第一行是卡片的一句摘要，悬浮窗只显示它；没在打时只回字、没有卡片）。以前的地址 `ui://kotone/cs2/home|match|bomb` 照 `OLD_PAGES` 改到新地址。给玩家看的字的英文在 `messages/en.json`
  （中文原文就是键）。`e2e/mock.ts` 只是浏览器预览的假后端（第 4 步 9e-1 从 `ui/` 挪来）。

## 自己打时拿不到的

GSI 自己打的时候只给自己的数据（和你在看的队友）：别人的血量、位置、炸弹在哪、`phase_countdowns` 只有观战才有。
所以下包倒数按 40 秒（`mp_c4timer` 默认）从收到“下了”那一刻算；观战时用游戏给的倒数。

## 测试

- `cargo test -p kotone-plugin-cs2`：GSI 解析（`tests/fixtures/` 里是照 Valve 文档字段合成的样例）、令牌、只听 127.0.0.1、
  端口被占换端口、阶段 / 事件的判定、cfg 写入 / 删除 / cleanup（`target/tmp/cs2-tests/` 和临时目录下的假目录）、Steam 怎么找 CS2；
  `tests/tools.rs` 经假宿主跑整个插件（清单、技能、自带的自动化、POST → 事件 / 状态表 / 工具）。
- 自带的自动化的回放：外壳的 `automation/cs2_tests.rs`（同样输入同样卡片和话、关了没有、改参数跟着变）。
- Playwright：`e2e/cs2.spec.ts`（首页、两种卡片在聊天 / 悬浮窗、插件关着时的摘要、以前的地址）。
- 真机：`scripts/manual-e2e/cs2_gsi_real.py`（隔离实例 + 假 CS2 目录，按时间线 POST 一局）。
