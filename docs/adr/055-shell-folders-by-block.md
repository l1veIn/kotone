# ADR 055：外壳按块分文件夹

落在：**外壳**（`apps/desktop/src-tauri`）。不改任何一块的边界，只把现有文件放进它所属那块的文件夹，后面每份 ADR 都在这个结构上改。

状态：已采纳（2026-11-29）· 第 2 步第 0 期 · 依赖：无

## 玩家能看到什么变化

没有。这一步只挪文件，功能、界面、设置都不变。

## 现状（照代码核实，2026-11-29）

- `apps/desktop/src-tauri/src` 下有 89 个 `.rs`，共 42 355 行。顶层平铺 66 个（锚点写的 60 个是旧数），另有 4 个子目录：`agent/`（13 个）、`automation/`（2 个）、`browser/`（5 个）、`floating/`（3 个）。
- `lib.rs` 669 行，声明 68 个 `mod`，`generate_handler!` 注册了 204 个 Tauri 命令。
- 外壳里直接引用插件 crate 的非测试代码有 3 处：`plugins.rs` 的静态表（7 个插件）、`agent/push.rs:559`（引用英雄联盟的页面常量）、`lib.rs:110`（`VoiceInputExt`）。
- 含游戏专用逻辑的文件：`games.rs`、`game_tools.rs`、`profiles_cmd.rs`、`recap.rs`、`compatibility.rs`（内置 dota2 / cs2 / 原神的配置）、`plugins.rs`。

## 设计

`src-tauri/src` 分成五个文件夹，名字照锚点：`companion/`、`automation/`、`plugins/`、`foundation/`、`exits/`。顶层只留外壳自己的文件（建窗口、托盘、启动、把各块接起来）。

| 去哪 | 文件 |
|---|---|
| 顶层（外壳） | `lib.rs`、`main.rs`、`startup.rs`、`tray.rs`、`window.rs`、`ui_open.rs`、`system_cmd.rs`、`floating/`、`bubble.rs`、`browser_cmd.rs`、`browser/view.rs`（改名 `browser_view.rs`）、`app_sandbox.html` |
| `companion/` | `agent/` 整个目录（改名 `companion/agent/`）、`assistant.rs`、`call.rs`、`companion.rs`、`follow_up.rs`、`fillers.rs`、`voice_reply.rs`、`voice_ask.rs`、`speech_screen.rs`、`roles.rs`、`workspace_cmd.rs`、`web_tools.rs`、`key_request.rs`、`browser/` 里除 `view.rs` 以外的 4 个文件（`companion/browser/`） |
| `automation/` | `automation/mod.rs`、`automation/program.rs`（原地不动） |
| `plugins/` | `plugins.rs`、`plugins_cmd.rs`、`plugin_apps.rs`、`app_proxy.rs`、`remote_plugins.rs`、`mcp_servers_cmd.rs`；游戏中心的 4 个文件先放进 `plugins/game_library/`：`games.rs`、`game_tools.rs`、`profiles_cmd.rs`、`recap.rs`（它们在 ADR 069 搬出本体，放在这里是为了一眼看出它们不属于本体） |
| `foundation/` | 总线：`events.rs` · 听和看：`runtime.rs`、`wake.rs`、`voice_listen.rs`、`ocr_engines.rs`、`models_cmd.rs`、`model_catalog.rs` · 输出：`speech_cmd.rs`、`speech_models.rs`、`tts_online.rs`、`game_chat.rs` · 电脑操作：`computer_use.rs`、`game_session.rs` · 热键：`hotkey.rs`、`hotkey_bind.rs`、`hotkey_gate.rs`、`hotkey_run.rs`、`hotkey_table_cmd.rs` · 其余：`stop.rs`、`attention.rs`、`screen_corner.rs`、`compatibility.rs`、`tool_call.rs`、`usage.rs`、`diagnostics.rs`、`diagnostics_cmd.rs`、`voice_timing.rs`、`settings_cmd.rs`、`connections_cmd.rs` |
| `exits/` | `tool_service.rs`、`tool_config.rs` |
| 不挪（ADR 056 删掉或拆开） | `overlay.rs`、`overlay_window.rs`、`history_cmd.rs`（删）；`runtime_cmd.rs`（试说、确认发送删掉，运行时的三个命令改名后进 `foundation/hearing/`） |

几条说明：

- **按“现在归谁”放，不按“以后归谁”放。** `assistant.rs` 里一半是伙伴的入口、一半是输出的交付，先整个放进 `companion/`，ADR 061 把交付那一半拆进 `foundation/output/`。`tool_config.rs` 是外部 Agent 那批工具的实现，先放进 `exits/`，ADR 058 把每个实现交还给它所属的块。
- **每个文件夹一个 `mod.rs`**，只做 `pub mod` 和必要的 `pub use`。`lib.rs` 里的 `mod` 从 68 个降到 5 个加外壳自己的几个。
- **Tauri 命令名不变**（前端不用改）。`generate_handler!` 里的路径跟着改。
- **代码注释里的“ADR 0xx”**：这一期不改，后面各期碰到哪个文件就把旧 ADR 编号改成新编号或删掉（锚点“附”里说的“重构时顺手改”）。

### `crates/` 里要挪的东西由哪份 ADR 负责

这一期只动外壳。`crates/` 里不在自己块里的模块，各由重做它的那份 ADR 挪：

| 现在 | 挪到 | 由谁挪 |
|---|---|---|
| `kotone-core` 的 `orchestrator/`、`interaction`、`vad`、`audio`、`stt`、`runtime`、`eval` | `kotone-stt`（地基·听） | ADR 056 |
| `kotone-core` 的 `games` 里的分发 | `kotone-core::bus` | ADR 057 |
| `kotone-core` 的 `games`（状态、阶段）、`profile` | 游戏库插件和各游戏插件 | ADR 069 |
| `kotone-core` 的 `automation/`、`reminders` | `kotone-script`（自动化） | ADR 067 |
| `kotone-core` 的 `history`、`postprocess`，整个 `kotone-postprocess` | 语音输入插件 | ADR 070 |
| `kotone-tools` 的 `computer_use/` | `kotone-core::computer`（地基·电脑操作） | ADR 060 |
| `kotone-cli` 依赖语音输入 / 音乐插件；`kotone-core` 测试依赖语音输入；`kotone-agent` 测试依赖游戏语音 | 断开，插件自己的命令行和测试搬进插件文件夹 | ADR 056（语音输入）、ADR 068（音乐、游戏语音） |

## 分几期

一期做完：一个提交只挪文件、改 `mod` 和 `use` 路径，不改任何逻辑。

## 怎么验收

- `cargo build`、`cargo test --workspace`、`pnpm check`、Playwright 全过，和挪之前一样。
- `git diff -M --stat` 里除了 `lib.rs`、各 `mod.rs` 和 `use` 行，其余都显示为改名（相似度 ≥ 95%）。
- 顶层只剩上表“顶层（外壳）”一行列出的文件，加上 ADR 056 要删的 4 个。

## 风险

- **和别的分支冲突**：挪文件以后，别的分支上对这些文件的改动都要重新对位置。这一期放在第 2 步的最前面做，做之前确认没有别的开着的分支要合。
- **`git blame` 断开**：用 `git log --follow` 能接上，提交说明里写清是纯挪动。
