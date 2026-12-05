# ADR 060：电脑操作是一个能力

落在：**地基**（电脑操作）。看屏幕、按键、鼠标只实现一份：伙伴的 `game.look` / `game.act`、自动化 Lua 里的按键鼠标、外部 Agent 的 `game.act`、插件方法在入口回调里借到的原语，都是同一个能力，走同一套权限、同一把输入锁。

状态：已采纳（2026-11-29）· 第 2 步第 5 期 · 依赖：ADR 058、059

## 玩家能看到什么变化

没有。她操作游戏、自动化连发连点、外部 Agent 操作游戏，表现和现在一样。

## 现状（照代码核实，2026-11-29）

- **代码写了三份，底下共用两层。**
  - `game.act` / `game.look`：纯逻辑在 `kotone-tools/src/computer_use/`（1748 行），按键鼠标由外壳 `computer_use.rs` 的 `DesktopActHost`（`:436-536`）做。伙伴和外部 Agent 调的是同一份（`tool_config.rs:999-1009`）。
  - Lua：`automation/program.rs` 的 `DesktopHost`（`:300-436`）自己解析、自己设上限。函数是 `key`、`key_down`、`key_up`、`type_text`、`click`、`mouse_move`、`mouse_down`、`mouse_up`、`scroll`，看屏幕是 `region`、`brightness`、`color_at`、`ocr`、`find_text`、`find_color`、`find_image`。
  - 两边都调 `kotone_platform_windows::inject`，都用 `GameSession`（`game_session.rs`，204 行：绑窗口、前台检查、只截这个窗口、坐标换算、松开按住的键）。
- **截屏至少三条路**：`GameSession::capture_view`、`companion::capture_frame`（`companion.rs:233`）、工具服务的 GDI 截屏。
- **输入锁**（`kotone-core/src/input_lock.rs`，324 行）的占用者三种：`Chat(Speaker)`、`GameAct`、`Program`。`game.act` 整批拿一次，Lua 每按一下拿一次，发到游戏聊天每条拿一次。锁没有收回或超时的办法（`:116-184`）。
- **互斥**：有自动化程序在跑时不能 `game.act`（`computer_use.rs:397`），反过来也一样（`:67`）。`tool()` 不许调会按键的工具（`kotone-agent/src/permissions.rs:290-318`）。
- **按 Esc 中止**只在 `game.act` 执行期间有效，按了只调 `agent::stop`（`computer_use.rs:572-604`）。
- **权限**：`game.act` 标 `sends-game-input` 默认要问；Lua 按键不标；游戏配置里的“让{名字}操作”只管伙伴，对外部 Agent 等于允许（ADR 059 已经处理）。

## 设计

### 一组能力，登记在目录里

| 能力 | 影响 | 说明 |
|---|---|---|
| `screen.capture` | 只读 | 截前台窗口或某个区域，返回产物 id；三条截屏路径合成这一条 |
| `screen.find`（`text` / `color` / `image`）、`screen.ocr`、`screen.color_at` | 只读 | Lua 的 `find_*`、`ocr`、`color_at` 就是它们 |
| `game.look` | 只读 | `screen.capture` + 编号的文字元素（现在的样子） |
| `input.key`、`input.type`、`input.click`、`input.move`、`input.scroll`（各带按下 / 松开） | 动游戏 | Lua 的 `key`、`type_text`、`click`…… 是它们的简写 |
| `game.act` | 动游戏 | 一批 `input.*`，整批拿一次锁（现在的样子） |

- 实现只有一份：`kotone-core::computer`（纯逻辑：动作解析、上限、坐标换算、批量）+ `foundation/computer/`（桌面那一半：`GameSession`、调 `inject`）。Lua 的 `DesktopHost` 和 `DesktopActHost` 删掉，改调这一份。
- 权限都是 `permissions::decide(caller, "input.*", game:<id>)`，四个出口一样。自动化 `tool("game.act", …)` 也放开（以前被拦，是因为两边各写一份、没法统一检查；现在是同一个能力、同一个判断）。
- 插件进程**不能直接调** `input.*`。只有在入口回调期间，桥把这几个原语借给它（原则 5、6，ADR 065）。

### 一把输入锁，能收回

- 锁的占用者改成 ADR 058 的 `Caller`，再带上“这一次是什么”（发言、一批动作、程序的一下、插件方法）。
- 加两个操作：
  - `revoke()`：立刻收回，正在等的全部取消，正在持有的那一方下一次调用就失败。给“停下”（ADR 062）和入口回调的硬上限（ADR 065）用。
  - 持有上限：每次拿锁时声明最多拿多久（发言按行数算，`game.act` 按动作数算，插件方法默认 3 秒），到时自动收回并在回执里写“超时被收回”。
- 收回时一定松开所有按着的键和鼠标键（现在 `GameSession` 已经会做，挪到锁收回的那一步统一做）。
- **没送出去的按键不补按**：锁被收回时，没送出去的按键直接丢掉，不在之后重新按。这是现在代码的做法，照留：发游戏聊天时吞掉的玩家按键不补发（`kotone-platform-windows/src/input_gate.rs:7`），没发出去的话不重试（`kotone-core/src/send_to_game.rs:17`），自动化恢复后不补拍错过的按键（`kotone-script/src/tests.rs:303`）。

### 互斥和 Esc

- 自动化程序和 `game.act` 的互斥由锁本身保证，删掉两边各自的“有人在跑就不许”的判断。
- Esc：行为不变，只在 `game.act` 执行期间有效（伙伴和外部 Agent 的都算）。按了就 `revoke()` 这一批，并停掉发起它的那一方这一轮（伙伴：停这一轮；外部 Agent：这次调用失败）。自动化程序不被 Esc 打断（游戏里 Esc 本来就常用），要停用“停下”（ADR 062）。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `kotone-tools/src/computer_use/` | `kotone-core/src/computer/` |
| `foundation/computer_use.rs`、`foundation/game_session.rs` | `foundation/computer/{mod,session}.rs` |
| `automation/program.rs` 里 `DesktopHost` 的按键、鼠标、看屏幕部分（`:300-436`） | 删掉，改调 `foundation/computer/` |
| `companion/companion.rs` 的 `capture_frame` | 删掉，改调 `screen.capture` |
| `kotone-core/src/input_lock.rs` | 原地，占用者改成 `Caller`，加 `revoke` 和持有上限 |

## 分几期

1. 合并实现：Lua 的按键和看屏幕改调 `kotone-core::computer`；截屏三条路合成一条。
2. 输入锁改造：`Caller`、`revoke`、持有上限；互斥判断删掉；Esc 改成调 `revoke()`。
3. 权限统一：`tool()` 放开 `game.act`；删 `permissions.rs:290-318` 的特判。

## 怎么验收

- 全仓库只有 `kotone-core::computer` 一处解析动作、一处调 `inject`（`grep` 不到第二个 `DesktopHost` 的按键实现）。
- 内置的连发、连点、连招程序（以后是模板，见 ADR 067）在英雄联盟训练模式里和改之前一样。
- 测试：一个调用方拿着锁时 `revoke()`，按着的键全部松开，正在等的调用都返回“被收回”，没送出的按键事后不会出现。
- 她 `game.act` 时按 Esc，这一批停下、按着的键松开；外部 Agent 的 `game.act` 同样。

## 风险

- **持有上限误伤长程序**：Lua 程序是每按一下拿一次锁，不会碰到上限；`game.act` 的上限按动作数算，现有的上限（单批动作数）不变。

## 施工后修订（玩家 2026-12-05 定，第 11g 期）

截屏“只有一条路”（ADR 058）的那一条上加了地基的短窗帧复用和本地识别队（详见 ADR 056 本期修订），这里只补和电脑操作有关的两条，原来的决定文字不改：

1. **按了键马上看，看到的是新画面**：全仓库唯一发按键鼠标的 `WindowsInject` 每发一次，地基留着的那一帧就作废（`screen::input_sent`），自动化程序 `key(...)` 之后紧接着 `color_at` / `ocr()`、`game.act` 之后的 `game.look` 都会重新截，不会拿到按之前的画面。
2. **自动化连续看屏幕**：同一个程序在 200 毫秒里反复 `color_at` / `pixels`，拿到的可能是同一帧（最多旧 200 毫秒）；要等画面变，照旧用 `wait` 隔开。玩家自己按的键 Kotone 不知道，不作废。
