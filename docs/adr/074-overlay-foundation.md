# ADR 074：覆盖层归地基（弹幕、悬浮窗、屏幕标注与避让区共底）

落在：**地基**（输出·覆盖层）。和听觉通道只有「一个说话队列」（ADR 061）对称，视觉覆盖通道统一收进地基的「覆盖层（Overlay）」：弹幕、悬浮轻提示、屏幕标注共用同一套透明不抢焦点渲染、游戏窗口坐标系、避让区（例如避开右下角小地图）、TTL 自动消失和「停下」一键清屏；未来扩展轻量媒体层（如画中画/贴图）也落在这里。

状态：已采纳（2026-11-30）· 第 2 步第 10 期（056 第 4 期之后）· 依赖：ADR 058、059、060、061、062

## 玩家能看到什么变化

- 可以设**避让区**（例如 heroes/LoL 右下角小地图区域），悬浮窗、弹幕、标注都会自动绕开，不再挡关键游戏画面。
- 新增**屏幕标注**能力：伙伴或自动化可以直接在游戏或桌面画面上画框、圆圈、箭头和短文字提示（点击完全穿透、不抢焦点、几秒后自动消失），适合指路、标位置、圈重点。
- 按「停下」时，屏幕上所有临时弹幕和标注瞬间清空，不会留着挡视野。
- 弹幕和悬浮窗平时用起来和现在一样，只是底层合并进同一套覆盖层调度。

## 现状（照代码核实，2026-11-30）

- **屏幕上的视觉覆盖散在三处**：
  1. **悬浮窗**：`apps/desktop/src-tauri/src/floating/{mod,model,place}.rs` + `bubble.rs` + `apps/desktop/src/routes/floating/`。不抢焦点（`WS_EX_NOACTIVATE` + `SW_SHOWNA`）、不进截图（`WDA_EXCLUDEFROMCAPTURE`）、能点能拖；
  2. **弹幕窗**：`companion/assistant.rs`（`present_danmaku` 等，ADR 061 将迁至 `foundation/output/danmaku.rs`）+ `apps/desktop/src/routes/danmaku/`。整块屏幕大的透明点击穿透窗口，只画顶部一条弹幕；
  3. **角落排版与显隐守卫**：`foundation/screen_corner.rs` 里还留着已删语音输入条的 `ORDER: [&str; 2] = ["overlay", "floating"]`；`foundation/attention.rs` 管独占全屏 / 演示模式隐藏（`floating_hidden`、`popup_blocked`）；`window.rs` 管 `SW_SHOWNA` / `hide_window`。
- **缺口**：
  - 没有全屏穿透层上的通用绘制原语（标注画框/箭头/文字），以后再加新视觉能力容易各自再起透明窗口、互相遮挡；
  - 没有“避让区（avoid zones）”概念，右下角推送小窗经常挡到小地图，只能手动拖走；
  - 坐标只有屏幕角和逻辑像素，没有复用 ADR 060 `GameSession` 的“前台游戏窗口相对坐标”。

## 设计

### 两层一底，统一调度

`kotone-core::overlay`（纯状态、图层模型、坐标换算、避让区计算、TTL 与限流）+ `foundation/overlay/`（桌面窗口接线）：

1. **穿透层（全屏透明、点击穿透、永不抢焦点、`WDA_EXCLUDEFROMCAPTURE`）**
   - 由现在的弹幕全屏透明窗升级而来，一个窗口承载全部非交互视觉图层，按逻辑图层叠放：
     - `danmaku`：顶部轨道飘字（原弹幕）；
     - `annotations`：矢量标注（矩形框、圆圈、箭头、高亮遮罩、短文字标签）；
     - `media`（预留槽位，0.2.0 不实现）：未来如有刚需再接无焦点贴图 / 极轻画中画，不在此版引入视频解码开销。
   - **全穿透**：鼠标和键盘事件 100% 穿透到底层游戏，绝不拦截点击。
2. **可交互角窗（`floating`）**
   - 保留为覆盖层体系下的交互子窗（玩家需要点卡片按钮、点 ×、拖动、在小窗打字，不能全穿透）。
   - 显示器跟随、独占全屏自动隐藏（`attention::floating_hidden`）、避让区躲避、`WDA_EXCLUDEFROMCAPTURE` 全部统一由 `foundation/overlay/` 调度；删掉 `screen_corner.rs` 里残留的 `"overlay"` 输入条逻辑。

### 坐标系与避让区

- **两种坐标空间**：
  - `screen`：当前游戏所在显示器的归一化坐标 `[0.0, 1.0]`（分辨率和 DPI 无关）；
  - `game`：前台游戏窗口客户区的归一化坐标 `[0.0, 1.0]`，复用 ADR 060 `GameSession` 的窗口矩形——这样伙伴调完 `game.look` 看到某个按钮在 `(0.82, 0.91)`，可以直接按同一坐标系在上面画圈。
- **避让区（`avoid_zones`）**：
  - 结构为一组命名矩形 `{id, space: screen|game, rect, label}`（例如英雄联盟默认声明右下角小地图 `{id: "minimap", space: "game", rect: [0.82, 0.72, 1.0, 1.0]}`）。
  - 游戏插件可在清单声明该游戏的默认避让区；玩家和伙伴可通过配置（ADR 073 `kotone.overlay.avoid_zones`）增删改。
  - 悬浮窗自动停靠、弹幕轨道自动避开避让区；显式指定坐标的 `overlay.draw` 默认也检查避让区（允许调用方显式标 `allow_in_avoid_zone = true`，例如真的要圈小地图上的龙坑）。

### 能力目录（登记进 ADR 058，走 ADR 059 权限表）

| 能力 | 影响 | 出口 | 说明 |
|---|---|---|---|
| `danmaku` | 动本机 | 四出口 | 名字与参数照 ADR 061 不变，底层改为向覆盖层 `danmaku` 图层投递 |
| `overlay.draw` | 动本机 | 四出口 | 在穿透层绘制一组图形：`shapes`（`rect` / `circle` / `arrow` / `text` / `highlight`）、`space`（`screen` \| `game`）、`key?`（同 `key` 原地更新）、`ttl_ms`（默认 5000，上限 30000，超时自动消失）、`color?` |
| `overlay.clear` | 动本机 | 四出口 | 按 `key` 清除指定标注，或不带参数清除当前 `Caller` 自己画的全部内容 |

- **第三方插件归档**：`overlay.draw` 与 `danmaku` 同属第一档输出（ADR 067），但地基强约束上限：
  - 每个调用方同时在屏的图形数上限（例如 12 个）；
  - 单次非透明填充面积上限（防止恶意插件糊死屏幕）；
  - 频率上限与事件/卡片一致（每秒 20 次），超限丢弃并记日志。
- **「停下」接入（ADR 062）**：地基暴露 `overlay.clear_transient()`，一次清掉所有弹幕和穿透层标注（不强行销毁玩家正在拖/输入文字的悬浮窗，只收起临时气泡）。

### 性能与游戏安全红线

- **绝不抢焦点**：严格走 `window.rs` 的 `SW_SHOWNA` / `WS_EX_NOACTIVATE`；
- **绝不注入游戏进程**：纯桌面透明合成窗，不 Hook DirectX/Vulkan，不碰反作弊红线（代价是独占全屏不显示，照现状降级为纯语音，玩家用无边框窗口即可看到）；
- **无内容时真正隐藏**：穿透层在 `danmaku` 和 `annotations` 都为空时调用 `hide_window` + 停止重绘循环，保证平时打游戏零 GPU / 零帧率损耗；
- **不进自身截图**：穿透层与悬浮窗一律设 `WDA_EXCLUDEFROMCAPTURE`，避免伙伴 `game.look` 认到自己画的框陷入循环。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `foundation/output/danmaku.rs`（ADR 061 刚拆出） | 并入 `foundation/overlay/danmaku.rs` |
| `apps/desktop/src-tauri/src/floating/` | 挪进 `foundation/overlay/floating/`（或由 `foundation/overlay/mod.rs` 统一调度） |
| `foundation/screen_corner.rs` | 删掉残留 `"overlay"` 槽位，避让逻辑并进 `kotone-core/src/overlay/layout.rs` |
| （新） | `kotone-core/src/overlay/{mod,model,layout,limits}.rs`（图层模型、避让区、TTL、限流） |
| `apps/desktop/src/routes/danmaku/` | 升级为 `apps/desktop/src/routes/overlay/`（同时渲染弹幕轨与 SVG/Canvas 标注层） |

## 分几期

1. **地基收拢与避让区**：建 `kotone-core::overlay` 和 `foundation/overlay/`；把弹幕窗和 `floating` 显隐/避让调度收拢进来；清掉 `screen_corner.rs` 旧残留；接入 ADR 062 的 `clear_transient()`；支持全局和按游戏的 `avoid_zones`。
2. **屏幕标注原语**：前端穿透页加矢量标注图层（SVG/Canvas）；`overlay.draw` / `overlay.clear` 登记进 ADR 058 能力目录，接上 `game` 相对坐标系、TTL 自动清理、面积/数量限流。
3. **无内容零开销验收**：确认空闲隐藏、不抢焦点、不进 `game.look` 截图。

## 怎么验收

- 单元测试：避让区计算（悬浮窗与右下角小地图避让区重叠时自动挪开）；TTL 到期自动移除；单调用方超过 12 个图形或面积超限时被截断/拒绝；`clear_transient()` 一次清掉弹幕和标注。
- 真机：
  - 在无边框游戏里调用 `overlay.draw` 画一个框和一个箭头，鼠标点击框内区域能正常穿透到游戏操作，焦点不丢；
  - 紧接着调 `game.look` 截屏，截图里看不到刚才画的框；
  - 5 秒后标注自动消失，穿透窗隐藏；
  - 标注还在时按「停下」热键，弹幕和标注立刻消失。

## 风险

- **无边框 vs 独占全屏**：桌面透明窗在真正独占全屏游戏上不可见，这是不注入游戏进程、守反作弊红线的必然取舍；独占全屏时保持 `attention::floating_hidden` 自动隐藏并退回语音，文档里写清楚。
- **频繁重绘影响游戏帧率**：标注层只在收到更新或 TTL 到期时重绘，不常驻 60fps 动画循环；空层时立即隐藏 WebView2 控制器。

## 玩家定的（2026-11-30）

✅ **在 0.2.0 里的施工时机**：提前到**第 2 步末尾（056 第 4 期之后）**，趁现在刚到 ADR 060 直接把覆盖层地基立稳，第 4 步重写语音输入、英雄联盟等插件时就能直接用上避让区和 `overlay.draw`。

✅ **0.2.0 覆盖层原语范围**：0.2.0 只实现「弹幕 + 避让区 + 矢量标注（框/圆/箭头/高亮/文字）」，「覆盖层播视频 / 画中画（`overlay.media`）」只留协议槽位，放到 0.3.0 以后有明确刚需再做。
