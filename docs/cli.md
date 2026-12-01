# kotone-cli 命令参考

> 无 Tauri 的命令行前端：core 的一等消费者，也是无人值守自动化测试的入口。
> 构建：`cargo build -p kotone-cli`（默认带 sherpa 引擎，见 crates/kotone-cli/Cargo.toml）
>
> **两个入口，同一套命令**：安装版只带 `kotone.exe`，它的首个参数是下表的子命令时就按命令行执行（在启动应用与单实例检查之前分流），例如 `kotone.exe mcp`、`kotone.exe tools call …`、`kotone.exe app status`；其他参数（如 `--background`）照常启动桌面端。`kotone.exe` 是 GUI 程序、没有控制台：被程序经管道调用（Agent、DSH 插件、MCP 客户端）时输入输出与退出码和 `kotone-cli` 完全一致；在终端里手动使用（命令行不会等它结束、输出也不显示）以及 `elevate`、热键 `listen` 这类需要控制台的命令，请用开发构建的 `kotone-cli.exe`。

## 命令清单

| 命令 | 说明 |
|------|------|
| `send --text <文本> [--profile lol] [--clipboard] [--delay-ms N]` | 一次性注入文本到前台窗口 |
| `listen [--engine <id>] [--key <键>] [--mode toggle\|hold]` | 热键模式：LL 钩子 → 地基·听的“听一句”（`Hearing::listen_once`，ADR 056 第 4 期）→ JSONL 事件流（Ctrl+C 退出，码 2）。键缺省是热键表里的呼叫键；`--mode toggle`（缺省）按一下开始、再按一下结束（`until = "again"`），`hold` 按住说、松开结束（`until = "release"`）；Esc 取消这一句。听到的一句打印成 `{"event":"heard","payload":{text, cancelled, durationMs, reason}}`，不交给她、不往任何窗口打字；本地模型先加载 |
| `listen --wav <file> [--speed N] [--engine <id>] [--profile <id>]` | wav 直灌会话模式（可固定音频 A/B 对比 profile 热词，见下） |
| `listen --no-hotkey --duration <秒> [--engine <id>]` | 无热键会话模式（配合虚拟声卡）：“听一句”（录音笔）到时结束，只打印听到的话、不碰任何窗口 |
| `download <模型id>` | 下载模型（清单内任意 id，如 `x-asr-480ms-streaming-zh-en-punct-int8-2026-06-05` / `silero-vad`；镜像策略见 download.source） |
| `config show` | 打印当前完整配置（JSON，含默认值合并） |
| `config get <key>` | 读单个配置项（点路径，如 `hotkey.key`） |
| `config set <key> <value>` | 写配置项（点路径，原子写入，枚举值校验） |
| `devices` | 枚举音频输入/输出设备，标出默认与虚拟声卡 |
| `play <wav> [--device "<名称子串>"]` | 播放 16kHz wav 到输出设备（自动重采样） |
| `eval list` | 列出本地评测录档 |
| `eval replay <id> [--engine <id>] [--model <id>]` | 回放指定本地模型；缺省对比所有已安装本地模型 |
| `eval label <id> --text <正确文本>` | 回填标注；旧 CER 缓存自动失效 |
| `eval report` | 已标注录档 × 已安装本地模型，含目标身份及配置指纹 |
| `doctor` | 环境自检：设备/引擎/profile/提权/VAD/history 逐项 ✓/⚠/✗ + 修复建议（有 ✗ 退出码 1） |
| `elevate <command> [args...]` | sudo 式提权：以管理员权限在新控制台执行子命令（典型 `elevate listen`；裸 elevate 报用法错误） |
| `profile list / use <id> / detect` | 游戏 profile 列表 / 激活 / 前台进程匹配检测 |
| `log list [--limit N] [--json] / clear [--yes] / delete --session-id <id> --ts <ts> [--yes]` | 识别历史查看 / 清空 / 单条删除（~/.kotone/history/） |
| `tools status [--json] / list [--json]` | 连接**已运行**的桌面实例，查看工具服务状态 / 实际实现的工具与 schema |
| `tools call <tool> [--args-file <json文件\|->] [--timeout-ms N] [--request-id ID]` | 调用工具服务的工具，输出 JSON 信封 |
| `tools artifact get <artifact-id> --output <png> [--force]` | 下载图像产物，由客户端写入指定路径 |
| `tools events [--cursor C \| --from oldest\|latest] [--types T1,T2] [--wait-ms N] [--follow]` | 读取工具服务的对外事件流（类型见[工具服务手册 §10](tool-service.md#10-应用生命周期事件与用户请求agent-底座)）；`--follow` 逐行输出（JSON Lines）并持续长轮询 |
| `app status [--json]` | 桌面端是否在运行；运行时给出实例、版本、ASR 相位、启动方式与待处理用户请求数（未运行退出码 1） |
| `app launch [--exe <kotone.exe>] [--wait-ms N] [--enable-tool-service] [--foreground]` | 后台启动桌面端（只驻留托盘、不开窗口、不抢焦点）并等待工具服务就绪；已在运行直接返回 |
| `app quit [--wait-ms N]` | 等同托盘“退出”，等进程真正结束才返回 |
| `plugin validate --run (--command <exe> [-- 参数…] \| --url <地址> \| --config <mcp.json>) [--id <名字>] [--env N=值] [--header N=值] [--cwd <目录>] [--json] [--strict]` | 给插件作者（ADR 065 第 5 期，原来的 `plugin check` 并到这里）：照 `mcp.json` 的一项真起插件的服务器（stdio 或 Streamable HTTP），**用宿主同一份代码**看 Kotone 会怎么待它——连接；清单是三种第三方的哪一种（0.2 完整走桥，过一遍 `validate` 的检查、`id` 对不对得上；0.1 报 ✗：工具照常能用、事件和观察项不加载、要升级；没有清单报 !：只给工具）；工具（名字、0.2 清单的 `[[tools]]` 和 `tools/list` 对不对得上）；0.2 清单的每个观察项真调一次。`--id` 不写就用清单里的 id；`${input:名字}` 从环境变量 `KOTONE_INPUT_<名字>` 读（不读凭据库），填进去的 Key 不出现在输出里；三级和退出码同上，参数不对退出码 2 |
| `plugin check …` | `plugin validate --run` 的旧名字：参数一样，先在 stderr 说一句换名了，再照 `validate --run` 跑（`--no-modern` 照收、不再用：插件桥只用 2025-11-25 的握手） |
| `plugin validate <插件文件夹 \| plugin.toml \| 清单.json> [--json] [--strict] [--builtin]` | 给插件作者：照[插件标准 0.2](plugin-standard.md)静态检查一个插件（不连服务器）：清单、Schema、命名空间，`skills/`、`automations/`、`messages/` 的基本格式；✓ / ! / ✗ 三级，有 ✗ 退出码 1（`--strict` 时 ! 也算），路径不对退出码 2；`--builtin` 只给内置插件（可以用内置插件的 id） |
| `plugin install <插件文件夹 \| zip> [--sha256 <值>] [--command <包里的程序> [-- 参数…]]` | 从文件夹或 zip 装一个插件（[插件标准第 2 节](plugin-standard.md#包的格式)；0.2.0 只做这个，签名、吊销、目录、更新以后做）：zip **一定校验 sha256**（`--sha256` 给，或者 zip 旁边的 `<文件名>.sha256`），对不上不装；装之前照 `plugin validate` 查，有 ✗ 不装；装到 `KOTONE_HOME/plugins/<id>/package/`（换掉旧的那份，插件的 data、cache、logs 不动）。给了 `--command` 就在 `mcp.json` 里加（或换掉）一条 `<id>`（命令在包里找得到就写包里的完整路径）；Kotone 开着的话在插件页点“重新读 mcp.json”。包里的 `plugin.toml` 优先于服务器给的 `kotone://manifest` |
| `music search <歌名> / url <id> / login / whoami / daily / playlists / play <歌名> / logout [--session <文件>]` | 网易云音乐的真网络冒烟：搜歌、播放链接、扫码登录（终端里显示二维码）、每日推荐、歌单、放几秒；登录状态存在 `--session` 文件（缺省 `~/.kotone/music/cli-session.json`），不碰桌面端的登录 |
| `mcp` | stdio MCP 服务器：把工具服务映射为 `kotone_*` 工具，供支持 MCP 的 Agent（DSH 插件即用它） |
| `ocr list [--json]` | 列出可安装的本地 OCR 模型（ID、语种、大小） |
| `ocr status [--model <id>] [--model-dir <目录>] [--json]` | 本地 OCR 模型就绪检查：文件、大小、SHA-256 与本构建的 ONNX Runtime（不联网、不连接桌面）；缺省查韩文包 `ppocrv5-korean-mobile` |
| `ocr install [--model <id>] [--model-dir <目录>] [--from-dir <目录>] [--json]` | 显式安装本地 OCR 模型（PP-OCRv5，缺省韩文包，约 18.3 MB）；校验通过才发布 |

### config set 支持的键

热键存在热键表 `hotkeys.bindings` 里，`hotkey.key` 这类旧字段是它的镜像：`config set hotkey.key F8` 照旧能用，写进表里；`config get` 读到的是表里的值。改成和别的热键、Esc、游戏配置的聊天键一样的键不写入（退出码 2，说明撞了谁）。

`hotkey.key`、`hotkey.mode`(hold/toggle)、`hotkeyBackend`(auto/llhook/register)、
`sttEngine`（校验已注册）、`activeProfileId`、`autoSend`(true/false)、
`audioDeviceId`、`language`、`evalRecording`、`runAsAdminOnStart`、
`interactionMode`(push-to-talk/dictation/one-shot/solo)、`vadSilenceMs`(200-5000)、
`hotwordsScore`、`vad.threshold`、`vad.minSpeechMs`、`vad.minSilenceMs`、
`history.mode`(capped/keep-all/off)、`history.maxRecords`(1-100000)、
`history.includeAudio`(true/false)、`download.source`(auto/official/mirror)、
`download.ghProxy`（GitHub 加速代理前缀，默认 `https://ghfast.top/`，失效可换）、
`overlay.visibility`(always/on_demand/never)、`overlay.style`(card/capsule)、
`overlay.position`、`overlay.draggable`、`overlay.clickThrough`、
`toolService.enabled`(true/false，默认 false；桌面端启动时读取——先从托盘退出 Kotone，再写入并重新启动)、
`toolService.ocr.deepseekConnectionId`（在线 OCR 使用的已有连接 ID；空字符串清除；不存在的连接被拒绝；同样需先退出再重启桌面端）、
`assistant.route`(reminders/agent，默认 reminders；agent 时呼叫、唤醒、快捷指令和文字入口转交外部 Agent，见[工具服务手册 §10](tool-service.md#10-应用生命周期事件与用户请求agent-底座)；桌面端运行中请改用工具 `settings.update`（立即生效）——直接改配置文件会被运行中的桌面端覆盖，需先退出再重启)。

环境变量 `KOTONE_HOME` 把 Kotone 数据目录（默认 `~/.kotone`：配置、日志、历史、工具服务描述文件）整体换到别处，CLI 与桌面端都读取，用于隔离运行与测试；`KOTONE_EXE` 指定 `app launch` 使用的 `kotone.exe`。

`config get` 可读取存在的配置路径，`config set` 仅支持上述白名单，不等于全部设置字段。
评测参数、旧模型族别名与缓存规则见 [评测手册](eval-playbook.md)。提醒是桌面端的自动化（跟她说，或在「自动化」页安排），不是 `eval` 或 `listen` 的隐藏模式。

### 工具服务客户端（tools 命令）

`tools` 子命令通过 `~/.kotone/run/`（或 `$KOTONE_HOME/run/`）下当前用户/会话私有的描述文件，直接连接已经运行并开启了
`toolService.enabled` 的 Kotone 桌面实例；它不会启动 `kotone.exe`（启动用 `app launch`）、不读取或修改配置、不启动 ASR，
桌面 ASR 运行时处于停止状态时同样可用。会话凭证只从描述文件读取，不作为参数、也不出现在输出里。
退出码：0 成功；1 工具返回 `ok=false`；2 本地用法/文件错误；3 未发现服务、描述文件过期/不安全或连接失败。
协议、工具 schema、捕获限制与示例见 [工具服务手册](tool-service.md)。

### 本地 OCR 模型（ocr 命令）

`ocr` 子命令不连接桌面实例，也不需要开启工具服务。模型目录缺省为
`<模型根>/ocr/<模型 ID>`（模型根同 ASR：`models.dir` 或 `~/.kotone/models`），
`--model-dir` 可直接指定包目录（韩文包另可用 `KOTONE_OCR_MODEL_DIR`，隔离冒烟用）。命令行里只有 `install` 会下载 OCR
模型（桌面端在「设置 → 模型 → 文字识别」里下载）：从 ModelScope（RapidAI/RapidOCR v3.10.0）下载检测和识别两个文件，或用 `--from-dir` 从本地目录复制，
每个文件写入临时文件并核对字节数与 SHA-256 后才原子发布；任一校验失败不留下文件。
退出码：0 就绪/安装成功；1 未就绪/安装失败；2 用法错误。桌面实例无需重启即可使用新安装的模型。

### 识别历史（log 命令）

history.mode 非 off 时，每次会话终态自动追加一条 JSONL 到
`~/.kotone/history/history.jsonl`：`sent`（发送成功）/ `cancelled`（Esc 取消）/
`error`（注入或转写失败）。error 后重试成功会同 sessionId 再记一条 sent
（刻意的「失败→重试」叙事）；error 后的 Esc 是清理动作，不双记 cancelled。
取消时没有任何可验证的语音产出（流式引擎从未出过识别 partial，如结束
`solo` 模式时刚开出的空段；非流式引擎不发 partial，取消一律不落账）的会话
不记录，只记真正放弃过的一句话。空转写不会注入目标窗口，并显示错误提示；不能据此假定所有失败都不留历史。
sessionId 与 eval 录档一致时仍可互查；`history.includeAudio` 开启时会独立把
会话音频写到 `history/audio/<sessionId>.wav`，不要求开启 `evalRecording`。
one-shot / solo（VAD 模式）下音频按语音区间裁剪后再落盘：段首思考静音
与段尾判停尾音不进 wav，音频时长即实际说话时长（silero 判定语音，
300ms 以内的句间停顿保留；每个语音段首/尾各保留 150ms 缓冲，避免 VAD
判定延迟把字头/尾音裁掉）。
capped 模式超上限自动裁剪最旧记录（联动删除其音频）。`log delete
--session-id <id> --ts <ts>` 按 `log list --json` 输出的 sessionId + ts 精确
删除单条记录；该记录带录音且不再被其他记录引用时（error→retry 会共享
同 sessionId 音频）一并删除对应 wav，记录不存在时幂等成功。

### doctor 与提权（elevate）

`doctor` 启动自检六项：音频输入设备（标注虚拟声卡）、STT 引擎就绪、
激活 profile 存在性、提权链路（目标进程已提权而自身未提权 → ✗ 并提示
`kotone-cli elevate listen`）、VAD 模型、eval/history 配置摘要。
`listen`（热键模式）启动时也会做同样的提权预检，命中即 stderr 警告（不阻断）。
`elevate <command> [args...]` 是 sudo 式语义：ShellExecuteExW runas 拉起提权副本，
在新控制台窗口执行给定子命令（参数按 MSVC/CommandLineToArgvW 规则转义透传，
带空格的参数如 `--profile "lol oce"` 原样还原），UAC 确认后新进程接管；
裸 `elevate` 无参数报用法错误；已是管理员时直接提示无需提权。

### listen 退出码

| 码 | 含义 |
|----|------|
| 0 | 听到了一句（`heard` 的 `text` 不空、没取消） |
| 1 | 错误（“听”没就绪 / wav 读失败 / 识别失败 / 没听到话） |
| 2 | 中断（Ctrl+C）或用法错误（如 --no-hotkey 缺 --duration） |

会话模式（`--wav` / `--no-hotkey`）走“听一句”（`Hearing::listen_once`，录音笔：到时间由命令行“再按一次”结束），听到的话只打印，不交给她、不往任何窗口打字——无人值守安全。
`--speed` 为喂入倍率：1.0 实时（默认），0 全速。

## 自动化测试路径一：wav 直灌（零音频设备依赖）

`WavFileBackend` 把 16kHz wav 当采集设备喂给 orchestrator，不经过系统音频栈：

```bash
cargo run -p kotone-cli -- listen --wav crates/kotone-stt/tests/fixtures/zh-game-3s.wav \
    --engine sherpa-onnx-x-asr-zh-en > out.jsonl
# 断言 final 文本
grep -F '"text":"对面打野在下路"' out.jsonl && echo PASS
```

### 热词 A/B 验证

对同一个包含稀有词的 WAV 分别使用无热词 `generic` 和 LOL profile 回放，排除
两次说话内容、语速和麦克风噪声不同造成的干扰：

```powershell
cargo run -p kotone-cli -- listen --engine sherpa-onnx-x-asr-zh-en `
  --profile generic --wav "C:\path\lol-hotword.wav" --speed 0 > without-hotwords.jsonl
cargo run -p kotone-cli -- listen --engine sherpa-onnx-x-asr-zh-en `
  --profile lol --wav "C:\path\lol-hotword.wav" --speed 0 > with-hotwords.jsonl
```

建议语料包含容易写成同音常用词的专名，例如“悠米跟打野去大龙”或
“璐璐辅助去插真眼”。第二次运行的控制台或 `~/.kotone/kotone.log` 应出现
“已向本次会话提交 N 条热词（modeling_unit=bpe）”，且不得出现 `Cannot find ID` /
`Encode hotwords failed`；JSONL 最终文本中目标专名的命中率应高于无热词对照。
热词是解码偏置而非强制替换，单句两边都正确不能证明无效，应使用多条或多次回放统计。

## 自动化测试路径二：虚拟声卡回路（全系统音频栈）

play 播到 `CABLE Input`（输出设备），listen 从 `CABLE Output`（输入设备）采集，
覆盖 cpal 采集 + 重采样 + 播放重采样全链路：

```bash
# 1. 找到虚拟声卡（devices 输出第 2 列是设备 id）
cargo run -p kotone-cli -- devices

# 2. 采集指向 CABLE Output（listen 只打印听到的话，不往窗口打字）
cargo run -p kotone-cli -- config set audioDeviceId "CABLE Output (VB-Audio Virtual Cable)"

# 3. 后台 listen，前台 play
cargo run -p kotone-cli -- listen --no-hotkey --duration 6 \
    --engine sherpa-onnx-x-asr-zh-en > out.jsonl &
sleep 1.5
cargo run -p kotone-cli -- play crates/kotone-stt/tests/fixtures/zh-game-3s.wav \
    --device "CABLE Input"
wait
grep -F '"text":"对面打野在下路"' out.jsonl && echo PASS

# 4. 恢复配置
cargo run -p kotone-cli -- config set audioDeviceId default
```

一键双路径验证：`scripts/e2e-virtual-audio.sh`（无虚拟声卡时自动跳过路径 2 并提示）。
