# Kotone 文档索引

**先读 [Kotone 是什么（锚点）](what-is-kotone.md)。** 它说 Kotone 是什么、分哪几块、往哪走；别的文档和它冲突时，以它为准。

| 文档 | 讲什么 |
| --- | --- |
| [development.md](development.md) | 开发环境、检查命令和修改约定 |
| [glossary.md](glossary.md) | 术语表：界面用语、架构里的叫法和代码名 |
| [cli.md](cli.md) | 命令行（`kotone.exe <子命令>` / `kotone-cli`）怎么用 |
| [tool-service.md](tool-service.md) | 给外部 Agent 用的本机工具服务：协议、工具、对外事件流、MCP |
| [diagnostics.md](diagnostics.md) | 诊断包里有什么、怎么导出 |
| [eval-playbook.md](eval-playbook.md) | 本地语音识别模型的评测、标注和缓存规则 |
| [release-checklist.md](release-checklist.md) | 发布前要过的检查和分发步骤 |
| [third-party/](third-party/) | 参照或复制了别的项目的地方，各记一份来源 |
| [plugins/lol/design/lol-app.md](../plugins/lol/design/lol-app.md) | 英雄联盟插件的视觉和每页布局 |
| [PRIVACY.md](../PRIVACY.md) | 什么数据留在本机，什么会发出去、发给谁 |
| [SECURITY.md](../SECURITY.md) | 怎么报告安全漏洞 |
| [CHANGELOG.md](../CHANGELOG.md) | 每个版本玩家能看到的变化 |

旧文档全部在 git tag `docs-before-reset` 里；0.2.0 施工日志已归档至 git tag `archive-0.2.0-notes`。新 ADR 从 055 开始编号，放 `docs/adr/`。
