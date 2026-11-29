<p align="center">
  <img src="assets/banner.webp" alt="Kotone — 琴音 · 陪你打游戏的 Agent" width="100%">
</p>

<p align="center">
  <a href="https://github.com/l1veIn/kotone/releases"><img src="https://img.shields.io/github/v/release/l1veIn/kotone?style=flat-square&label=release&color=00E5FF" alt="release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-1A1A2E?style=flat-square" alt="platform">
  <img src="https://img.shields.io/badge/Tauri%202-Rust%20workspace-FF2D78?style=flat-square" alt="tauri">
</p>

## Kotone 是什么

给游戏玩家用的桌面陪伴 Agent：**Kotone = 伙伴 + 自动化 + 插件**。伙伴（默认叫琴音）自己拿主意，自动化照写好的做，插件懂某个游戏、某件事。完整的说法见 [Kotone 是什么](docs/what-is-kotone.md)。

## 安装

- 从 [Releases](https://github.com/l1veIn/kotone/releases) 下载 `Kotone_*_x64-setup.exe`，支持 Windows 10 / 11（x64）。
- 安装包还没有代码签名，系统可能弹 SmartScreen 提示。只从本仓库的 Release 下载，并核对 Release 里写的 SHA-256。
- Kotone 默认以管理员身份启动，会弹 UAC。游戏以管理员身份运行时，Kotone 也要是管理员，热键和往游戏里打字才管用。可以在「设置 → 系统」里关掉。

## 开始用

1. **填一个 DeepSeek Key。** 第一次打开时的引导会让你填；以后在「设置 → API 连接」里改。一个 DeepSeek Key 就够：她用的模型、文字识别、语音合成、联网搜索都走 DeepSeek。
2. **按呼叫键跟她说话。** 默认是 `Ctrl + ~`（`~` 是 Esc 下面那个键）。点一下说一句，按住就是按住说话。也可以在聊天页打字，或者打开语音唤醒喊“琴音琴音”（默认关）。
3. **按住 `CapsLock` 说话**，说的话直接打进游戏聊天框，不经过她。这是「语音输入」插件。

两个键都在「设置 → 热键」里改。她做有影响的事之前会先问你；说“停下”或者在她操作游戏时按 Esc，她和全部自动化都会停。

## 插件

左侧栏「插件」里能开关每个插件、看它的设置。现在内置这些：

| 插件 | 做什么 | 默认 |
| --- | --- | --- |
| 英雄联盟 | 这局 10 个人的战绩、记对面交的召唤师技能、英雄的强度、克制、出装和海斗海克斯 | 开 |
| CS2 | 这一局的比分、回合、你的数据和炸弹倒数（Valve 官方的游戏状态接口） | 开 |
| 原神 | 驱动你装的 BetterGI 跑一条龙、配置组或计划，跑完告诉你 | 关 |
| 语音输入 | 按住说话，打进游戏聊天框；可以先过屏蔽词、润色、翻译 | 开 |
| 同传 | 队友说外语时，一句一句翻成你的语言 | 开 |
| 游戏语音 | 她用虚拟麦克风（VB-CABLE）在游戏语音里替你说话 | 关 |
| 网易云音乐 | 搜歌、每日推荐、私人 FM、你的歌单，Kotone 自己放 | 开 |

**第三方插件**：别人写的 MCP 服务器，在插件页粘贴配置，或者从 Claude Desktop、VS Code 导入。

有的插件用到非官方接口，有封号或违反服务条款的风险。每个插件的「风险和许可」弹窗里写明了。

## 给外部 Agent 用

Claude、Codex 这些 Agent 可以经命令行（安装版 `kotone.exe <子命令>`）或 MCP（`kotone.exe mcp`）调用 Kotone 的工具。工具服务默认关。见 [工具服务](docs/tool-service.md)、[命令行](docs/cli.md)。

## 隐私

本地语音识别、本地文字识别、系统语音默认不联网。用到在线服务和插件时，什么数据发给谁，见 [隐私政策](PRIVACY.md)。漏洞报告见 [SECURITY.md](SECURITY.md)。

## 开发

```bash
git clone https://github.com/l1veIn/kotone.git
cd kotone
pnpm install --frozen-lockfile
pnpm dev          # 需要 Rust 与 Windows C++ Build Tools
```

环境、检查和修改约定见 [开发指南](docs/development.md)，全部文档见 [文档索引](docs/README.md)，版本变化见 [CHANGELOG.md](CHANGELOG.md)。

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
