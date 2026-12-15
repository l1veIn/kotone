<p align="center">
  <img src="assets/banner.webp" alt="Kotone — 琴音 · 开源游戏 Agent（Open Gaming Agent）" width="100%">
</p>

<p align="center">
  <a href="https://github.com/l1veIn/kotone/releases"><img src="https://img.shields.io/github/v/release/l1veIn/kotone?style=flat-square&label=release&color=00E5FF" alt="release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-1A1A2E?style=flat-square" alt="platform">
  <img src="https://img.shields.io/badge/Tauri%202-Rust%20workspace-FF2D78?style=flat-square" alt="tauri">
  <img src="https://img.shields.io/badge/plugins-MCP%20%2B%20Luau-6366F1?style=flat-square" alt="plugins">
</p>

**Kotone（琴音）** 是面向 Windows 玩家的 **开源游戏 Agent（Open Gaming Agent）**——**真正能帮到游戏玩家的 Agent！**（伙伴 + 自动化 + 插件）

她不是只看屏幕瞎指挥的云玩家桌宠：直连游戏真实数据与电脑硬件，手不离键替你报点打字，不挡视野、不抢焦点、零广告、零订阅抽成；装上插件后，还能把游戏、语音、音乐、OBS、B站直播间和外设打通成一套随叫随到的游戏桌搭系统。架构上是一个面向游戏场景的本地 Agent Harness，完整定义见 [Kotone 是什么](docs/what-is-kotone.md)。

---

## Kotone 能做什么

### 1. 看得懂战局的局内副驾
- **实时游戏感知** 结合局内数据与按需运行的本地 OCR。英雄联盟支持 10 人战绩、对面关键成装与第一件重伤高优提醒、6 / 16 级关键等级、大小龙与峡谷先锋计时、召唤师技能记录、海斗海克斯与克制出装。另装 CS2 插件后可通过 Valve 官方 GSI 查看比分、回合与炸弹倒数。
- **真正不打扰的播报与覆盖层**：全局单一说话队列，高危事件自动抢断低优消息，你自己在开麦说话时她自动闭嘴；全屏透明点击穿透覆盖层，绝不抢游戏焦点，自动避让小地图。
- **真人感陪伴与复盘**：内置多角色人格并支持导入 Character Card V2 角色卡；打得好会夸、连败会损会哄，而不是只会复读数据的冰冷插件。

### 2. 手不离键的局内交互
- **游戏语音输入（默认本地）**：按住热键说话、松手直接打进游戏聊天框。内置游戏术语热词、挡键保护（发字时不误触技能）、自动频道切换，并支持过屏蔽词、高情商润色与外服直译。
- **外语实时同传**：匹配到外服队友开麦时，逐句实时翻译成你的语言。
- **开黑语音与本地 AI 变声**：内置 RVC v2（ONNX / DirectML）本地实时 AI 变声与 DSP 音效，也支持通过虚拟麦克风（VB-CABLE）让琴音在游戏语音里替你说话。
- **60fps 快捷轮盘**：按住热键在覆盖层展开 4 / 6 / 8 扇区与二级子轮盘，鼠标盲甩或数字键 `1–8` 直选，并按当前前台游戏自动切换套组。

### 3. 一句话调手感，零 Token 跑自动化
- **口头改配置，带「撤销」回执**：不用翻十几层菜单。打着游戏直接说一句“出装提醒太吵了，以后只报对面的、改成弹幕”或“把呼叫键改成鼠标侧键，只在游戏里生效”，她会反查最近输出直接改好并弹出可一键撤回的回执卡。
- **确定性肌肉记忆（Luau 自动化）**：事件总线 + 共享世界状态表驱动的毫秒级自动化引擎，零 Token 消耗。插件自带的自动化源码公开可读、可调参，你也可以自己写或让琴音帮你生成跨插件联动规则。

### 4. 一键打通整个游戏桌面的插件生态
Kotone 内置 **6 个插件**。在「插件 → 插件市场」可以按需安装其他官方和社区插件，联动游戏、直播、录屏、音乐、外设和手机通知。市场优先使用国内镜像，校验下载包，无需安装 Node.js。

---

## 插件一览

### 内置插件（开箱即用）

| 插件 | 做什么 | 默认 |
| --- | --- | --- |
| **游戏库** | 自动发现 Steam / WeGame / Epic / 战网与独立游戏，启动、切前台并广播游戏运行状态 | 开 |
| **英雄联盟** | 局内 10 人战绩、对面成装 / 关键装备 / 重伤提醒、召唤师技能计时、英雄强度克制与海斗海克斯 | 关（引导按需开启） |
| **语音输入** | 按住说话直发游戏聊天框，支持游戏方案/热词自动切换、屏蔽词过滤、润色与翻译 | 关（引导按需开启） |
| **同传** | 队友说外语时，逐句实时翻译成你的语言 | 关（引导按需开启） |
| **网易云音乐** | 搜歌、每日推荐、私人 FM、歌单、队列与同步滚动歌词，Kotone 自己放 | 开 |
| **开黑语音** | 本地实时 RVC v2 AI 变声、DSP 音效，以及通过虚拟麦克风（VB-CABLE）让她在游戏语音里替你开口 | 关（引导按需开启） |

### 官方独立插件

- **CS2** 通过 Valve 官方 GSI 展示比分、回合、个人数据和炸弹倒数。
- **原神** 调用本机已安装的 BetterGI，运行一条龙、配置组或计划，并展示任务进度。

从 Kotone **0.2.4** 起，CS2 和原神按需安装，两个插件的首个独立版本均为 **0.2.0**。使用 0.2.3 或更早的版本时，请继续使用内置版。

- **从旧版升级**时会保留原有设置和开关。升级前已开启的插件会在「插件」页提示安装，由你确认。安装前，聊天里的历史卡片仍能查看摘要。
- **安装和更新**都由你操作。上架后可在「插件 → 插件市场」安装，后续在插件页点击更新。原来关闭的插件仍需手动开启。要使用自动化，请按页面提示确认许可。
- **本地安装**适用于已拿到官方签名包的玩家。将 ZIP 与配套校验文件放在同一目录，例如 `cs2-0.2.0.zip` 和 `cs2-0.2.0.zip.sha256`。打开「插件 → 安装插件 → 从本地安装」，填写 ZIP 完整路径，点击「开始安装」。无需解压，校验值和启动命令可留空。

### 官方插件市场（软件内一键安装）

| 插件 | 做什么 |
| --- | --- |
| **B站直播副驾** | 实时接收直播间弹幕、醒目留言（SC）、礼物与上舰事件，支持播报、SC 点歌联动网易云与 AI 嘴替防冷场 |
| **OBS 控台** | 连接本机 OBS Studio（obs-websocket v5）：切场景、开停录屏推流、联动游戏高光自动保存回放切片 |
| **游戏整备体检** | 开局纯用户态体检：高刷屏降频一键恢复、蓝牙 HFP 音质降级检测、鼠标加速/粘滞键、代理冲突、焦点劫持与崩溃取证 |
| **存档时间机** | 单机游戏存档自动快照、运行期坏档/空档/体积骤降检测与带防覆盖保险的 100% 可逆安全回滚 |
| **无线外设电量** | 监测无线鼠标、耳机、Xbox / DualSense / DualShock 4 手柄与蓝牙电量，低电量提醒与赛后充电提示 |
| **心率感应** | 蓝牙心率带（GATT）与本机 HTTP 双通道实时心率监测，追踪心率骤升与持续高心率（可联动播报或 OBS 切片） |
| **跨端手机提醒** | 将游戏状态、战绩摘要与重要事件转发到 Bark、飞书、钉钉、Telegram、Server酱或自定义 Webhook |
| **Steam** | 只读本机 Steam 文件：已装游戏、游玩时长、最近玩与最近解锁成就 |
| **Jev 决策引擎** | 接入 System-1 超快智能决策模型，提供毫秒级选项判断与主动陪伴时机门控 |

> **第三方与 MCP 插件**：在插件页支持直接安装第三方插件包，也可粘贴配置或从 Claude Desktop、VS Code 导入标准 MCP 服务器。涉及非官方接口的插件会在「风险和许可」中明确标注风险。想自己开发插件或交给 AI 帮你写，直接看 [**`kotone-plugin-starter`**](https://github.com/l1veIn/kotone-plugin-starter)（支持 `npx skills add l1veIn/kotone-plugin-starter`）。

---

## 安装与开始

### 1. 安装
- 前往 [Releases](https://github.com/l1veIn/kotone/releases) 下载 `Kotone_*_x64-setup.exe`（支持 Windows 10 / 11 x64，内置自动更新）。
- 安装包目前尚未购买代码签名，Windows SmartScreen 可能会弹出提示；请仅从本仓库 Release 下载并核对页面中的 SHA-256。
- Kotone 默认以管理员身份启动（会弹 UAC），因为许多游戏本身以管理员权限运行，同级权限才能让全局热键和游戏内打字生效；不需要时可在「设置 → 系统」中关闭。

### 2. 开始使用
- **填一个 DeepSeek Key，让琴音上线**
  - 首次打开在引导页填入一个 DeepSeek Key 即可打通全链路（对话、联网搜索、在线语音识别与语音合成、AI 润色与翻译），聊天页实时显示今日花费，按量透明计费、无订阅抽成。
  - **首次见面主动把脉与配置引导**：填完 Key 进入聊天页后，琴音会先静默查看你的电脑配置、刷新率、基础环境与硬盘里的游戏，顺手帮你把把脉，再用几道轻松的选择题了解你的游玩与直播习惯，一站式帮你把推荐插件、热键、常用自动化与本地模型都配齐。
  - 平时按呼叫键跟她说话（默认 `Ctrl + ~`，轻按说一句，按住说话松手发送，推荐绑成仅游戏内生效的鼠标侧键）；也可以按住 `CapsLock` 直接语音打字进游戏聊天框，或开启语音唤醒喊“琴音琴音”（优先从魔搭直下 ~5.5 MB 轻量唤醒模型）。

#### 英雄联盟局内提醒

- **海斗选海克斯**　在「设置 → 热键」把「识别海斗海克斯」加到快捷轮盘或绑定按键。游戏前台出现选择界面时触发一次即可。首次使用按提示下载文字识别模型，无需开启后台持续识别。
- **出装提醒**　在「自动化 → 英雄联盟 → 出装提醒」分别勾选自己、队友和敌方。默认跟随全局回答方式。也可单独选择仅语音、仅弹幕、语音加弹幕或仅聊天记录。只有选中的装备才会留下聊天记录。
- **屏幕显示**　在交互设置中调整弹幕不透明度。若游戏使用独占全屏，请切换到无边框全屏或窗口模式，以便显示快捷轮盘、悬浮窗和弹幕。

### 3. 安全边界与一键止停
- 所有能力统一走权限表（只读 / 动本机 / 动游戏 / 对外）；有影响的操作默认先征求你的同意。
- 任何时候说一句“停下”，或在她操作游戏时按下 `Esc`，都会立刻清空说话队列、清除临时覆盖层、收回输入锁并停止正在执行的自动化。

---

## 隐私与资源透明

- **本地优先**：本地语音识别（sherpa-onnx / X-ASR / Silero VAD）、本地文字识别（PP-OCRv5）、本地 RVC 变声与系统语音默认不联网；启用在线识别、AI 对话或联网插件时，哪些数据发给谁见 [隐私政策](PRIVACY.md)。
- **内存可控、随时卸载**：悬停或点击窗口右上角 CPU / 内存读数，即可查看主进程、界面、第三方插件及本地语音识别 / 文字识别模型的实时内存占用，支持一键停止卸载本地模型（本地文字识别闲置 5 分钟自动卸载）。
- 安全漏洞报告见 [SECURITY.md](SECURITY.md)。

---

## 给外部 Agent 与开发者

- **外部 Agent 接入**：Claude、Codex 等 Agent 可通过命令行（`kotone.exe <子命令>`）或 MCP（`kotone.exe mcp`）调用 Kotone 的工具（工具服务默认关闭）。详见 [工具服务](docs/tool-service.md) 与 [命令行](docs/cli.md)。
- **第三方插件开发快速入口**：前往模板仓库 [**`l1veIn/kotone-plugin-starter`**](https://github.com/l1veIn/kotone-plugin-starter)（内置 Python / TypeScript / Rust 三套模板与打包校验工具），或直接运行 `npx skills add l1veIn/kotone-plugin-starter` 让 Claude Code / Codex / Cursor / Antigravity 帮你按标准写完并跑通验收；开源作品欢迎投稿到 [插件市场目录](https://github.com/l1veIn/kotone-plugins-registry/blob/main/CONTRIBUTING.md)。
- **协议规范**：插件可使用任意语言编写，也可使用官方 Rust SDK（`kotone-plugin`）。详见 [插件标准 0.2](docs/plugin-standard.md) 与 [官方插件发布流程](docs/plugin-release.md)。

```bash
git clone https://github.com/l1veIn/kotone.git
cd kotone
pnpm install --frozen-lockfile
pnpm dev          # 需要 Rust 与 Windows C++ Build Tools
```

环境、检查和修改约定见 [开发指南](docs/development.md)，全部文档见 [文档索引](docs/README.md)，版本变化见 [CHANGELOG.md](CHANGELOG.md)。

---

## 鸣谢

| 项目 | 用在哪 |
| --- | --- |
| [**DeepSeek Harness**](https://github.com/deepseek-ai/deepseek-harness) | 界面布局、前缀缓存的请求组织、压缩请求形状与命中率统计 |
| [**goose**](https://github.com/aaif-goose/goose) | 上下文压缩的时机与提示词要点 |
| [**OpenClaw**](https://github.com/openclaw/openclaw) · [**Hermes Agent**](https://github.com/NousResearch/hermes-agent) | 后台的事、工作区（SOUL / 记忆）、记忆工具与技能管理 |
| [**sherpa-onnx**](https://github.com/k2-fsa/sherpa-onnx) | 本地语音识别、关键词唤醒与 Kokoro 合成的运行时 |
| [**X-ASR**](https://huggingface.co/GilgameshWind/X-ASR-zh-en) · [**SenseVoice**](https://github.com/FunAudioLLM/SenseVoice) · [**FunASR**](https://github.com/modelscope/FunASR) · [**Silero VAD**](https://github.com/snakers4/silero-vad) | 语音识别与端点检测模型 |
| [**PaddleOCR**](https://github.com/PaddlePaddle/PaddleOCR) | PP-OCRv5 本地多语种文字识别 |
| [**rig**](https://github.com/0xPlaygrounds/rig) · [**mlua**](https://github.com/mlua-rs/mlua) | 模型通信层与 Luau 沙盒 |
| Anthropic computer use · [**UFO²**](https://github.com/microsoft/UFO) · [**Cradle**](https://github.com/BAAI-Agents/Cradle) · [**UI-TARS**](https://github.com/bytedance/UI-TARS) | 一边看一边操作游戏的动作清单、截图编号与游戏循环 |
| [**LeagueAkari**](https://github.com/LeagueAkari/LeagueAkari) · [**Playnite**](https://github.com/JosefNemec/Playnite) | 英雄联盟文本发送、已安装游戏检测 |
| [**dsh-pet**](https://github.com/PC2005-cloud/dsh-pet) · [**Claude大小姐素材库**](https://github.com/opsCar/claude-daxiaojie-assets) | 内置角色大肥鱼、Claude大小姐的形象（CC BY-NC-SA 4.0） |
| [**Character Card V2**](https://github.com/malfoyslastname/character-card-spec-v2) | 角色卡格式 |
| [**VB-CABLE**](https://vb-cable.com) | 游戏语音用的虚拟麦克风（不随安装包分发） |
| [**Tauri**](https://github.com/tauri-apps/tauri) · [**Svelte**](https://github.com/sveltejs/svelte) · [**shadcn-svelte**](https://github.com/huntabyte/shadcn-svelte) | 桌面壳与前端 |
| [**RepoChan**](https://github.com/l1veIn/repochan-mono) | 角色形象与品牌资产 |

许可证与模型归属见 [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md)。
