# 语音输入法（voice-input）

Kotone 自带的插件（ADR 070）：把玩家说的话处理一下再发（屏蔽词、润色、翻译），记下识别过的每一句。走插件桥（ADR 065），编进
Kotone、在 Kotone 进程里跑，默认开着。

- 清单：`plugin.toml`（工具、两页 MCP App、设置字段）；给玩家看的字的英文：`messages/en.json`；她的技能：`skills/voice-input/SKILL.md`。
- 代码：`src/pipeline.rs`（文字处理的流水线，以前本体的 `kotone-core/src/postprocess.rs`）、`src/process/`（屏蔽词、润色、翻译，
  以前的 `kotone-postprocess` crate）、`src/records.rs`（识别记录，以前本体的 `kotone-core/src/history.rs`）、`src/settings.rs`
  （插件设置 → 流水线）、`src/upgrade.rs`（升级到 0.2.0）、`src/lib.rs`（工具）。
- 自带的屏蔽词表：`data/lol-zh-cn-starter.csv`（英雄联盟中文，两列：屏蔽词,替换词）。
- 页面：`app/records.html`（识别记录）、`app/processing.html`（文字处理），不用任何库、不连网。
- 润色、翻译经插件桥用伙伴的模型（`kotone/model.chat`，只给 Kotone 自带的插件、只在工具调用里）；没有 Key 时跳过。
- 依赖只有 `kotone-plugin`（插件桥），`crates/` 里没有谁依赖它。

测试：`cargo test -p kotone-plugin-voice-input`（`tests/` 用假宿主 `kotone_plugin::testing` 调工具）；页面：
`pnpm --filter kotone-desktop exec playwright test ../../plugins/voice-input/e2e`。
