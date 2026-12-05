# Kotone 开发指南

Kotone 是什么、分哪几块，见 [锚点](what-is-kotone.md)；统一用语见 [glossary.md](glossary.md)。旧的设计文档和 ADR 留在 git tag `docs-before-reset` 里，不作为当前规范。

## 环境与启动

完整桌面构建面向 Windows 10/11 x64，需要 rustup（Rust 版本钉在根目录的 `rust-toolchain.toml`，进仓库目录自动用它，不用再写 `+版本号`）、MSVC / Windows C++ Build Tools、WebView2，以及根 `package.json` 指定的 pnpm。先安装依赖，再从仓库根运行：

```powershell
pnpm install --frozen-lockfile
pnpm dev
```

`pnpm dev:web` 启动浏览器 mock UI，适合快速调整页面；它不连接真实热键、音频、注入或 Windows 语音。`cargo build -p kotone-cli` 构建无 Tauri 命令前端。桌面和 CLI 默认带 sherpa 与 VAD；真实 ASR 模型按需下载，不应为了普通单元测试下载大模型。

本机模型（语音识别、VAD、唤醒、Kokoro、文字识别）一律跑在 CPU 上，代码里写死 `provider = "cpu"`：游戏开着时显卡被游戏占着，不要给它们加 GPU 推理。

仓库存在 `.codegraph/` 时，理解或定位代码先用 `codegraph explore "问题或符号"`；不为完成任务自行建立索引。不要扫描用户配置、录音或密钥目录来代替测试夹具。

### 开发时往插件桥里装插件（`hello`、Steam 插件）

插件桥的新宿主（ADR 065）正式版里现在一个插件都没有。**调试版**（`pnpm dev`、`cargo build` 出来的）认环境变量 `KOTONE_DEV_PLUGINS`：指向一份开发配置（JSON），按里面写的以第三方方式（独立进程）装插件；正式版不认它，玩家看不到这些插件。装上以后插件页给每个一张卡片：六种状态之一、出错原因、出错时“重启”。

装 `hello`（跑通插件桥的小插件，`crates/kotone-plugin/examples/hello/`）：

```powershell
cargo build -p hello                      # 出 target/debug/hello.exe
$env:KOTONE_HOME = "$PWD\target\dev-home"  # 别碰自己的 ~/.kotone
$env:KOTONE_DEV_PLUGINS = "$PWD\crates\kotone-plugin\examples\hello\dev-plugins.json"
pnpm dev
```

开发配置的格式（路径都相对这份文件；`dir` 里要有 `plugin.toml`，`command` 是插件的 exe，`env` 另给的环境变量）：

```json
{ "plugins": [
  { "dir": ".", "command": "../../../../target/debug/hello.exe" },
  { "dir": "C:/path/to/kotone-plugin-steam", "command": "C:/path/to/kotone-plugin-steam/target/debug/kotone-plugin-steam.exe",
    "env": { "STEAM_POLL_SECONDS": "10" } }
] }
```

`hello` 的方法只给假游戏 `hello-game`，不会接管真游戏的聊天。调试版另有一个命令 `plugin_host_call_dev`（直接调新宿主里插件的工具，正式版回错误），真机脚本 `scripts/manual-e2e/plugin_host_real.py` 用它和 `plugin_host_list` / `plugin_host_restart` 走一遍“运行中 → 崩 3 次出错 → 重启”。Steam 插件那条外壳测试是 `#[ignore]` 的，要设 `KOTONE_STEAM_PLUGIN_DIR` 指向那个仓库、`-- --ignored` 跑（`scripts/prepush.mjs` 在 `target/kotone-plugin-steam` 存在时自动带上）。读不进来的开发配置写进 `kotone.log`（“插件桥：开发配置没读进来”），一个都不装。代码在 `apps/desktop/src-tauri/src/plugins/host/dev.rs`。

## 修改入口

| 需求 | 入口 |
| --- | --- |
| 会话状态、取消、配置 | `crates/kotone-core/src` 与 `crates/kotone-core/tests` |
| 模型与识别适配器 | `crates/kotone-stt/src/model.rs`、`sherpa_runtime.rs`、各适配器 |
| Windows 采音、热键、注入、语音 | `crates/kotone-platform-windows/src` |
| AI 服务和凭据 | `crates/kotone-ai/src` |
| 文字处理、识别记录（语音输入插件，ADR 070） | `plugins/voice-input/src`（处理步骤 `process/`、流水线 `pipeline.rs`、识别记录 `records.rs`） |
| 她（工具目录、权限、提示词、角色、后台的事） | `crates/kotone-agent`；桌面端 `apps/desktop/src-tauri/src/companion/agent/`；后台的事用的命令和文件工具 `crates/kotone-exec` |
| 自动化（Luau 沙盒、已保存的自动化、调度） | 都在 `crates/kotone-script`：沙盒 `src/lib.rs`，库 `src/library.rs`，调度和定时 `src/schedule.rs`、`src/schedule/cron.rs`，执行记录 `src/runs.rs`，事件触发 `src/triggers.rs`，提醒 `src/reminders.rs`，升级时的改写 `src/upgrade.rs`（ADR 067 第 1 期从 `kotone-core` 搬来）；桌面端 `apps/desktop/src-tauri/src/automation/` |
| 插件 | 每个插件 `plugins/<id>/`（清单 `plugin.toml`、`src/`、页面 `ui/`、文案 `messages/`、测试 `e2e/`）；插件桥和插件标准 `crates/kotone-plugin`；宿主 `apps/desktop/src-tauri/src/plugins/plugins.rs`、`plugins_cmd.rs`；第三方插件 `crates/kotone-plugin/src/host/third_party/`（由插件桥的新宿主起，ADR 065 第 5 期）、外壳 `plugins/host/third_party.rs`、`plugins/host/mcp_servers_cmd.rs` |
| 游戏中心（阶段、游戏事件、自动化的 `on`） | 纯数据 `crates/kotone-core/src/games.rs`，自动化的 `on` 的匹配 `crates/kotone-script/src/triggers.rs`；分发和 `generic` 适配器 `apps/desktop/src-tauri/src/plugins/game_library/games.rs` |
| 发到游戏（入口、输入锁） | `crates/kotone-core/src/output/game_chat.rs`、`output/game_chat/`（入口、插件的发法、本体的按键发法 `keys.rs`）、`output/method.rs`（方法登记，ADR 061）、`input_lock.rs`；桌面端 `apps/desktop/src-tauri/src/foundation/game_chat.rs`、`foundation/output/methods.rs`；读游戏聊天 `foundation/output/game_chat_read.rs`，说到游戏语音里 `foundation/output/game_voice.rs` |
| 桌面组合与 IPC | `apps/desktop/src-tauri/src`；前端 `lib/ipc.ts` 命令封装、`lib/ipc/contracts.ts` 类型、`lib/ipc/browserMock.ts` 浏览器实现、`lib/assistant.ts` 助手命令 |
| 设置页面、悬浮窗、浏览器测试 | `apps/desktop/src/routes`、`apps/desktop/e2e` |
| 命令行与评测目标解析 | `crates/kotone-cli/src/lib.rs`（`main.rs` 只是入口）、`crates/kotone-stt/src/eval.rs` |
| 本机 Agent 工具服务 | 端口 `crates/kotone-core/src/tools.rs`、`ocr.rs`；协议/存储/预处理/跟踪/服务端/客户端 `crates/kotone-tools`；OCR 后端与模型安装 `crates/kotone-ocr`；Windows 实现 `kotone-platform-windows/src/window_tools.rs`、`tool_host.rs`；桌面生命周期 `apps/desktop/src-tauri/src/exits/tool_service.rs`；CLI `crates/kotone-cli/src/tools.rs`、`ocr.rs` |
| 连外部 MCP 服务器（客户端） | `crates/kotone-mcp`（rmcp 上包一层：子进程 stdio、Streamable HTTP）；子进程的 Job Object `kotone-platform-windows/src/job.rs`；测试服务器 `kotone_mcp::testing`、`crates/kotone-mcp/examples/stdio_server.rs` |
| 插件桥的 SDK、宿主、假宿主（ADR 065） | SDK `crates/kotone-plugin/src/sdk.rs`；宿主（`host` 特性）`src/host/`，外壳 `apps/desktop/src-tauri/src/plugins/host/`（开发配置 `dev.rs`）；假宿主测试框架（`testing` 特性）`src/testing.rs`；跑通桥的小插件 `crates/kotone-plugin/examples/hello/`（独立的 package `hello`，`cargo test -p hello`）；两种方式跑同一份测试 `crates/kotone-plugin/tests/hello.rs`、`tests/bridge.rs` |
| 插件标准 0.2 的清单、检查（ADR 065） | 类型、解析、检查 `crates/kotone-plugin`（`manifest.rs`、`validate.rs`、`naming.rs`、`bundle.rs`）；给作者的 JSON Schema `crates/kotone-plugin/schema/plugin-manifest-0.2.schema.json`（从类型生成，`KOTONE_WRITE_PLUGIN_SCHEMA=1 cargo test -p kotone-plugin --test schema` 重写）；CLI `kotone-cli plugin validate`；标准正文 `docs/plugin-standard.md` |
| 第三方插件的检查命令、兼容测试 | 真起服务器检查 `crates/kotone-plugin/src/host/third_party/probe.rs`，CLI `kotone-cli plugin validate --run`（旧名字 `plugin check`，`crates/kotone-cli/src/plugin.rs`）；三种第三方的测试 `crates/kotone-plugin/tests/third_party.rs`；老插件快照 `crates/kotone-plugin/tests/old-plugins/`，测试 `tests/old_plugins.rs` 测“0.1 插件工具能用、提示升级”（快照不许为了让测试过而改：它们代表已经发出去的插件） |

**配置兼容（2026-11-16 起）**：用户可能不升级，或升级后又装回旧版。旧版本读到某个字段里不认识的值时，会把整份 `config.json` 当作损坏、改名备份并恢复默认（0.1.13 即如此）。因此：已有字段只写旧版本认识的值，不扩展它的取值范围、不改变写法；新能力一律用新字段（旧版本会忽略未知字段）。例如在线语音写 `assistant.ttsModelId` 而不是给 `assistant.speechEngine` 加新值；声音编号在界面与接口上是 `提供方/声音`，落盘仍是 `kokoro:zf_001` 与不带前缀的 Windows 语音；陪玩路由落盘仍是 `reminders`。代价：旧版本保存配置时会丢掉它不认识的新字段。`kotone-core` 有对应的回归测试。**0.2.0 是一次性断点；从 0.2.0 起照旧守单向门**（ADR 072）：0.2.0 这一次不守单向门，不保证装回 rc.17 还能读；搬什么、恢复什么以 ADR 072 的搬迁表为准（Key、热键、自己写的自动化、聊天键照搬，其余设置能照搬的也照搬，搬不了的恢复默认，都在“0.2.0 变了什么”页如实列明）。0.2.0 以后的新字段照旧只加不改。

**只存非默认（ADR 073，2026-12-02 起）**：`config.json` 只写和默认不一样的项（`kotone_core::config::overrides`），读的时候缺的项按默认补上；写之前把要写的读回来比一遍，读回来不一样就照旧写整份并记日志。所以**读配置时要看“有没有这一项”的迁移**（例如“文件里没有新字段就从旧字段搬过来”），必须把字段加进 `config::overrides::PINNED`（这一项总是写进文件），或者改用版本号来判断迁没迁过——不然只存非默认以后，等于默认的新字段不会落盘，下次读又会被当成“没有”再迁一遍。

**改默认值必须写迁移（玩家 2026-12-02 定）**：因为只存非默认，玩家显式存过、恰好等于当时默认的值不会落盘，以后改默认值会把老用户一起带走。所以以后改任何设置的默认值，都要在 `kotone-core/src/upgrade.rs`（ADR 072）写一条迁移，明确老用户跟不跟新默认。

修改接口时同时检查 Rust、IPC 类型、Svelte 消费者和浏览器 mock。新增能力通过领域端口注入；core 不能反向依赖平台、STT 或网络实现。锁保护区内避免网络/音频设备/模型加载等阻塞操作，异步结果交付前再次核对会话代际。

**文件组织**：新功能尽量放新文件；一个文件只管一件事；按职责拆，不按行数拆（例如桌面端 `agent/` 按“入口与附注 / 跑一轮 / 语音收尾 / 工具宿主 / 后台任务 / 转达 / 界面命令”分文件，`lib.rs` 只留组装，命令放在各自的 `*_cmd.rs`）。

## 验证

先运行覆盖改动的测试，再执行适用的集成门禁。普通测试使用临时目录、假引擎和假注入器，不发送到真实游戏窗口，不读取个人语料。真实模型、音频回路、SAPI 播报和游戏测试单独标明前置条件及人工结果；编译成功不能代替真机验收。

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
pnpm check
pnpm -C apps/desktop test:e2e
pnpm release:verify
pnpm release:test
```

三条写测试的约定（2026-11-25，CI 提速时定的）：

- **Playwright**：CI 上 2 个 worker（4 核的机器上再多开只让每个测试更慢、总时间不怎么省，理由和实测在 `playwright.config.ts`）、`fullyParallel`，本地默认 1 个，要快加 `--workers=4`；所以 spec 之间不能共享状态（固定端口、同一个文件）。截图一律走 `e2e/screenshot.cts`：CI 上不截，`KOTONE_E2E_SHOTS=1` 强制截、`=0` 强制不截。CI 上失败会自动重试一次（单个测试超时放到 60 秒、`expect` 放到 15 秒；本地不重试、30 秒和 5 秒），报告里的 flaky 要跟进。点了以后整页重新加载的（例如切语言），先 `Promise.all([page.waitForEvent("load"), 点击])` 再看页面，别让 `expect` 的几秒替整页加载背锅。
- **kotone-cli 的集成测试**写成 `crates/kotone-cli/tests/it/` 下的子模块（在 `it/main.rs` 里 `mod`），不要在 `tests/` 下再加文件：每多一个文件就多链接一个大测试程序。
- **要一个“没人听的端口”**：绑一个不 `listen` 的 socket，测完再放；不要绑了马上放掉再连（Windows 上连没人听的端口要重试约 2 秒，这期间同进程别的测试可能正好绑上它）。

测试碰不到玩家的数据（2026-11-26）：没设 `KOTONE_HOME` 的 cargo 测试程序，数据目录是 `target/tmp/kotone-test-home/<进程号>`，不是 `~/.kotone`（`crates/kotone-core/src/settings.rs` 的 `kotone_dir()` 按 exe 的位置认出测试程序），凭据库的服务名也跟着分开；真机脚本和 `pnpm dev` 要隔离就自己设 `KOTONE_HOME`。

### 推送前

**推送到 main 之前跑 `pnpm prepush`**，最后一行是“可以推送”才推。它把上面的检查按 CI 的样子跑一遍（`scripts/prepush.mjs`）：

- 每次都跑：`cargo fmt --check`、`release:verify` / `release:test`、`pnpm check`、`cargo clippy … -D warnings`、`cargo test --workspace --locked --no-fail-fast`；
- 相对 `origin/main` 改了前端（`apps/desktop/`、`plugins/`，以及 spec 直接读的几个 Rust 文件和文档）才跑 Playwright（4 个 worker、`KOTONE_E2E_SHOTS=0`，不覆盖 `target/plugin-shots/` 里的审查截图）；改了 `Cargo.lock` / `pnpm-lock.yaml` 才跑两种依赖审计。`--all` 全跑，`--dry-run` 只列出要跑什么；
- 每一步开跑前都查游戏进程（含地下城与勇士和腾讯 ACE 反作弊的进程），跑着的时候也每 15 秒查一次：查到就把自己和之后的子进程降到低优先级、cargo 用 `-j 2`、Playwright 1 个 worker，正按正常设置跑的那一步停掉、按游戏模式重跑；`target/` 里的 `kotone.exe` 在跑（玩家在用 `pnpm dev` 测）就不跑。`TMP` / `TEMP` 设到 `target/tmp`，每一步的日志在 `target/prepush/`；
- 一步失败也接着跑后面的，最后一起列出没过的步骤。

这是文档里的规矩，不是 git hook：推送的多半是 Agent，全量要好几分钟，做成 hook 每次推送（包括只改文档的）都要干等。

受控窗口的前台像素测试会短暂把测试窗口切到前台，默认忽略，需要交互式桌面时单独运行：`cargo test -p kotone-platform-windows --test native_capture -- --ignored --test-threads=1`。

两条构建与真机测试的环境事实（2026-11-16 自动化真机测试时确认）：

- **C++ 依赖统一用静态运行时 `/MT`**：sherpa-onnx 预编译库是 `static-MT`，`.cargo/config.toml` 的 `[env]` 因此给 MSVC 目标设了 `CXXFLAGS_x86_64_pc_windows_msvc=/MT`，否则 cc 以 `/MD` 编译的 C++（如 `kotone-script` 用的 Luau）会和 sherpa 的 `libcpmt` 冲突（LNK2005 / LNK2038）。改过这个设置后需 `cargo clean -p luau0-src -p mlua-sys -p mlua` 让 C++ 重新编译。
- **从本仓库目录启动的 exe 以低完整性级别运行**：仓库根目录带 `Mandatory Label\Low Mandatory Level`（OI/CI 继承，供工具沙盒写入），所以 `target/debug/kotone.exe` 是 Low IL。Windows 的 UIPI 会**静默丢弃**它向普通（Medium）窗口发送的模拟输入——`SendInput` 仍返回成功。需要真实按键 / 打字的真机测试，先把 exe 复制到仓库外（例如 `%LOCALAPPDATA%\Temp\kotone-script-e2e\`）再启动；已安装的 Kotone 不受影响。不要改仓库目录的完整性标签。

GitHub 上（精确命令以工作流文件和 [发布清单](release-checklist.md) 为准）：

- [ci.yml](../.github/workflows/ci.yml)：推 main、PR、手动时跑，三个 job 并行——Rust lint（fmt、clippy）、Rust test（全量）、Frontend（release 校验、`pnpm check`、`pnpm build:web`、Playwright）。只改 `docs/`、`website/`、`*.md` 的推送不跑（测试会读的术语表、根目录 README、官网中文文案、`SKILL.md` 除外）。CI 里 `CARGO_BUILD_JOBS` 覆盖本机 `.cargo/config.toml` 的 `jobs = 1`（clippy 4、test 2）；Rust 缓存只在 main 上保存。
- [audit.yml](../.github/workflows/audit.yml)：依赖审计，锁文件变了时跑，另外每天定时一次；忽略的公告写在 `.cargo/audit.toml`。
- [installer.yml](../.github/workflows/installer.yml)：debug NSIS 安装包，只在打包相关文件（Tauri 配置、`installer/`、图标、`Cargo.toml` / 锁文件、打进安装包的许可证文件等）变了时打。
- [release.yml](../.github/workflows/release.yml)：推 `v*` tag 时打正式安装包。依赖审计、版本校验每次都跑；这个提交在 ci.yml 上三个 job 都绿了就不再跑一遍测试（CI 还在跑就等它，最多 25 分钟），查不到就照旧全跑。
- 升级 Rust：单独一个提交只改 `rust-toolchain.toml` 的版本号，本机 `pnpm prepush` 过了再推。

CI 里不能为了快砍掉的检查（2026-11-25 给 CI 提速时定的；它们本身都不慢，慢的是编译）：

| 检查 | 在哪跑 | 为什么留 |
| --- | --- | --- |
| `crates/kotone-plugin/tests/plugin_boundaries.rs`、`crates/kotone-core/tests/event_boundaries.rs` | Rust test | 守插件边界：插件只依赖插件桥 `kotone-plugin`、`crates/` 不依赖插件（依赖插件的只有外壳）、插件不碰全局钩子、不自己按键（只经“发到游戏”入口），游戏专用的事件名只在插件清单里登记。扫文件，毫秒级 |
| `apps/desktop/e2e/terminology.spec.ts` | Frontend（Playwright） | 文案都在 messages 里、中英参数一致、“不说”一栏的词不出现。几秒 |
| 配置迁移测试（如 `kotone-core` 的 `new_capabilities_never_write_values_old_versions_cannot_read`、热键表从旧字段迁移、旧字段搬进插件） | Rust test | 配置格式是单向门，见上面“配置兼容”。毫秒级 |
| `cargo clippy --workspace --all-targets --locked -- -D warnings` | Rust lint | 拦过新工具链的弃用 API |
| `cargo test --workspace` 全量 | Rust test | 测试本身只跑半分钟，砍测试几乎不省时间 |
| Playwright 用户路径（`apps/desktop/e2e/`、`plugins/*/e2e/`） | Frontend | 唯一测到界面接线的地方 |
| `release:verify`、`release:test`、`cargo fmt --check` | Frontend、Rust lint | 加起来不到 10 秒，fmt 挂过不止一次 |

`pnpm build` 生成 release NSIS 安装包；用户配置与模型不会因为构建而迁移。

## 文档和发布

行为变化在同一变更中更新当前手册。领域名词补 [术语表](glossary.md)，数据外发的变化补 [隐私政策](../PRIVACY.md)。碰到 [锚点](what-is-kotone.md) 第一层或第二层的改动先问玩家。重要取舍新增 ADR（编号从 055 起），开头先写一句这条落在哪一块（伙伴 / 自动化 / 插件 / 外部 Agent / 地基）。

版本与发布说明通过仓库脚本维护，按 [release-checklist.md](release-checklist.md) 走完整发布验收。不把测量样本成绩写成所有设备的性能承诺。
