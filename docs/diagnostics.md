# 诊断包与流程挖掘

Kotone 的诊断数据只保存在本机，不会自动上传。在「设置 → 高级 → 系统 → 诊断包」中，
可以选择最近 24 小时（默认）、最近 7 天、本周至今、上个完整周或全部记录。
同页可清除本地诊断信息，并选择同时停止记录。

## 内测反馈与补交用量

周结选「上个完整周」，从北京时间周一零点起，到下一周周一零点之前。周中查看进度用
「本周至今」。「最近 7 天」按导出时刻回推 168 小时，可能跨周。

- 初次反馈用「导出诊断包」。对话默认不勾选。勾选后默认附上**本机保留的全部历史对话**，
  即使只选「最近 24 小时」或「上个完整周」，也会附上其他时段的对话和后台记录。
  如只想分享所选时段的文字，切换到「仅选定时段」。检查内容后再私下分享。
- 只补用量用「仅导出用量」。即使已勾选对话，凭证 ZIP 也只有 `manifest.json`、
  `usage-summary.json` 和 `usage.jsonl`。其中有时间、模型、来源、对话标识和计费数字，
  不包含聊天正文、运行日志和设备信息。费用由本地价表估算。
- 从 0.2.6 起，清单版本为 5。筛选范围包含 `windowStartIso`，不含 `windowEndIso`。
  上周的结束时间早于生成时间 `generatedAt`。选全部时无开始时间。周选项在清单中为
  `thisWeek` 和 `lastWeek`。`usageOnly` 标识用量凭证。账本只保留当前文件和上一归档，
  `usageReadErrors` 为真时有读档错误或坏行，请复核。导出成功不保证更早记录没有被清理。
- `conversationScope` 单独标出对话范围。`none` 不附对话，`window` 按上述时间范围筛选消息，
  `all` 包含截至导出时本机保留的全部历史会话，不恢复已删除或清理的记录。上周的账本可与本周的对话同时出现。
  `containsConversations` 和 `conversationCount` 表示实际是否有记录和主对话数量。
- 诊断包和凭证中的用量来自同一本账。补交时不要叠加重叠记录。对话中的用量只用于定位任务。

## 隐私边界

未勾选对话时，诊断包不复制：

- 录音；
- 识别文本；
- 热词内容；
- 窗口标题、进程列表；
- `config.json`、完整本机路径或下载代理地址。

包内 `history-metadata.json` 只保留识别耗时、结果、错误码、文本长度和是否曾保存
音频；不会复制历史原文或 WAV。识别记录 ADR 070 第 1 期起是语音输入插件的（读的是插件数据目录里的
`records/records.jsonl`），文件名照旧。`kotone.log` 是经过二次脱敏的副本，兼容清理升级
前曾写入日志的状态 payload 和用户主目录。

勾选对话时，`conversations/` 可能包含语音转写、玩家和伙伴的文字、提醒文案和后台任务信息。
选择「仅选定时段」时主对话与后台记录按消息时间裁剪。两种范围都不附带截图、工具入参、工具结果正文、隐藏推理及上下文摘要。
常见 Key 和用户主目录会被掩码，其他个人信息仍可能出现在文字里，分享前请检查。
运行环境与模型状态是导出时的快照。上周的诊断包不附带当前插件状态和近期插件日志。

## 包内文件

| 文件 | 内容 |
| --- | --- |
| `manifest.json` | 报告编号、包格式版本、应用版本、隐私声明 |
| `usage-summary.json`、`usage.jsonl` | 用量分类汇总、逐笔用量及估算费用 |
| `conversations/` | 仅在选择对话后生成，含对话索引、按 `conversationScope` 选择的主对话与后台记录 |
| `environment.json` | Windows/内核版本、CPU 架构、是否提权 |
| `runtime.json` | 引擎、模型、热键、麦克风、Profile 与运行状态白名单 |
| `models.json` | 模型 ID、大小与就绪状态 |
| `history-metadata.json` | 最近 50 条识别记录（语音输入插件的）的脱敏指标 |
| `events.csv` | 最近最多 20,000 条 PM4Py 兼容流程事件 |
| `kotone.log` | 最近 1 MB 脱敏运行日志 |

`events.csv` 的前三列遵循 PM4Py 约定：

- `case:concept:name`
- `concept:name`
- `time:timestamp`

其余列是引擎、模型、Profile、交互模式、结果、稳定错误码和耗时等低敏属性。

## 测试批次收集

遇到问题时，请用户把诊断包发给测试群管理员。为避免只收到失败用户的数据造成
选择偏差，每轮测试结束时还应让所有测试用户统一导出一次，无问题也提交。

诊断包可能包含一段重叠的本地事件历史；分析脚本会按 case、activity、timestamp
和 app session 去重。

## 离线 PM4Py 分析

安装分析依赖：

```powershell
python -m pip install pm4py
```

合并一个目录下的所有诊断包并生成流程图：

```powershell
python scripts/analyze_diagnostics.py C:\path\to\bundles --out .tmp\process-mining
```

只合并数据、不调用 PM4Py/Graphviz：

```powershell
python scripts/analyze_diagnostics.py C:\path\to\bundles --out .tmp\process-mining --merge-only
```

输出包括合并事件、路径变体、汇总、直接跟随图和归纳流程树。PM4Py 只作为开发侧
离线工具使用，不打包进 Kotone，也不会产生网络上传。
