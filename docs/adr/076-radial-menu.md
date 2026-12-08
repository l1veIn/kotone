# ADR 076：快捷轮盘（热键 1-to-N 空间升级，复用覆盖层穿透层）

落在：**地基**（Harness 公共设施 · 热键与覆盖层）。玩家按住一个触发热键在光标处（或屏幕中心）展开扇形快捷轮盘，向目标扇区甩动鼠标或按数字键 `1–8` 后松开即刻触发对应动作；轮盘本身直接作为覆盖层穿透窗口的新图层渲染，不新增物理窗口、不含任何具体游戏知识。

状态：已采纳（2026-12-08）· 依赖：ADR 058、059、062、063、073、074、075

## 玩家能看到什么变化

- **一键扩展成一盘（1-to-N 空间升级）**：不用再硬记十几个组合键。按住单个轮盘热键，光标周围展开 4 / 6 / 8 个扇区的快捷轮盘（最多支持 1 级子菜单）；甩鼠标或按数字键 `1–8` 选中后松开热键即触发——支持 `<80ms` 盲甩直出，也支持锁准星 FPS 场景下不松鼠标直接按键选扇区。
- **随前台游戏自动切换轮盘方案**：切进某款游戏时自动切到为该游戏配置的那一组扇区（或子菜单）；切回桌面时切回通用轮盘。
- **不抢焦点、不进截图、不被打断**：轮盘弹出时绝不抢走游戏键盘/鼠标焦点，不进 `game.look` 截图与录屏，且受独占全屏保护自动退避；按「停下」热键（ADR 062）时立即无条件撤下，不误触发任何扇区动作。
- **可由伙伴代调**：轮盘配置纳入统一配置目录（ADR 073），支持自然语言让伙伴增删调整扇区、修改外观与灵敏度，并同步刷新设置页。

## 现状（照代码核实，2026-12-08）

- **热键系统（ADR 063）是 1-to-1 点对点绑定的**：
  - `crates/kotone-core/src/hotkey_custom.rs` 与 `apps/desktop/src-tauri/src/foundation/hotkey_run.rs` 中，每条自定义热键只绑定一个动作（`Action::Say` / `Action::Automation` / 历史遗留 `Action::Tool`）；
  - `apps/desktop/src-tauri/src/foundation/hotkey.rs` 已支持低级键鼠钩子（`WH_KEYBOARD_LL` + `WH_MOUSE_LL`）与按住/松开边沿（`HookEvent::NamedHold` / `Press`），但按下-松开之间只有生命周期信号（`ThisKey`），没有「按住期间的空间指针采样 / 数字键选区 → 松开分派」机制。
- **覆盖层穿透窗已具备共享底座（ADR 074）**：
  - `crates/kotone-core/src/overlay/model.rs` 的 `Layer` 目前包含 `Danmaku`、`Annotations` 与预留 `Media`，`Layers` 按图层占用状态控制穿透窗显隐（全空时调 `hide_window` 实现零 GPU/帧率开销）；
  - `apps/desktop/src-tauri/src/foundation/overlay/mod.rs` 维护统一的全屏穿透窗 `PASSTHROUGH`（`overlay`），继承 `SW_SHOWNA`、`WDA_EXCLUDEFROMCAPTURE`、`cover_foreground_monitor`、独占全屏隐藏（`on_exclusive_fullscreen`）和「停下」入口 `clear_transient`；
  - 前端 `apps/desktop/src/routes/overlay/Overlay.svelte` 已在同一窗口内按图层渲染 `Danmaku.svelte` 与 `Annotations.svelte`。
- **缺口**：
  - 动作一多就会耗尽好按的单键/组合键，且每次新增一个快捷命令都要重新记键位、查冲突；
  - 没有一个无需切出游戏、无需抢占焦点的轻量空间选择器来统一承载多条自动化、快捷喊话/问伙伴或常用工具预设；
  - `floating` / `overlay` 等无边框覆盖窗在 Windows 上仅靠 `decorations: false` 会在创建或首次显示瞬间偶发原生标题栏闪现，需在建窗与准备阶段从 Win32 样式根除（本阶段同步修复 `window.rs` 的 `strip_window_frame`）。

## 设计

### 1. 热键的 1-to-N 空间升级（ADR 063 扩展）

- **按住展开、松开触发**：
  - 轮盘触发键复用 `foundation/hotkey.rs` 的按住/松开边沿能力：按下触发键立即记录光标锚点并打开轮盘；松开触发键时按当前命中扇区触发对应动作并收起轮盘；
  - **双模选区（鼠标盲甩 + 键盘数字键）**：
    - **鼠标甩动**：轮盘按光标与中心锚点的极坐标角度选区，支持 `<80ms` 盲甩直出（按下后快速甩出并松开，即使界面帧尚未完全动画展开也按后端实时光标坐标判定命中扇区）；
    - **键盘 `1–8` 直选**：针对 FPS 等锁死准星或鼠标无法自由移动的场景，轮盘展开期间按下数字键 `1–8` 直接锁定/触发对应编号扇区；`Esc` 或「停下」直接取消本次轮盘不触发。
  - **层级约束**：支持 **4 / 6 / 8** 个扇区，最多 **1 级子菜单**（鼠标悬停/停留或点击进入子盘，松开触发子扇区；不搞多层嵌套以免拖慢肌肉记忆）。

### 2. 复用 `overlay` 穿透窗，零新增物理窗口

- **新增图层 `Layer::RadialMenu`**：
  - 在 `kotone_core::overlay::model::Layer` 增加 `RadialMenu`（`Layers` 同步扩充对应槽位），渲染落入现有的全屏穿透页 `apps/desktop/src/routes/overlay/`，**不创建第 3 个物理窗口**；
  - 仍保持全屏鼠标穿透（`set_ignore_cursor_events(true)`），所有鼠标位移与按键采样由 Rust 地基钩子/光标轮询直接驱动并向前端广播状态（扇区列表、当前高亮索引、子菜单层级、锚点坐标），不向游戏抢任何输入焦点；
  - 自动继承覆盖层全部保障：`SW_SHOWNA` / `WS_EX_NOACTIVATE` 不抢焦点、`WDA_EXCLUDEFROMCAPTURE` 不进自身截图与录屏、无内容（含轮盘关闭且弹幕/标注皆空）时立即 `hide_window` 做到平时零开销、独占全屏（`attention::exclusive_fullscreen`）自动隐藏与保护。

### 3. 几何与交互规范（Fitts 定律与防误触）

- **中心死区取消（~38px）**：光标距离轮盘锚点半径小于死区阈值（默认约 `38px` 逻辑像素）时视为「未选择 / 取消」，松开触发键安全退出而不误触任何动作。
- **外圈无限锁区（Fitts's Law）**：一旦越过死区半径，仅按 `atan2(dy, dx)` 将角度均分到 4 / 6 / 8 个扇区，**不设外半径上限**——玩家甩鼠标无论甩多远都稳稳锁住对应扇区，支持肌肉记忆盲操。
- **屏幕边缘钳制（Screen-Edge Clamping）**：当玩家按下触发键时光标靠近显示器边缘（例如角落位置），轮盘渲染中心向屏幕安全区域内钳制，确保外环与标签完整留在显示器工作区内不裁切，同时坐标采样基准与显示锚点对齐。

### 4. 地基零游戏知识与自动切盘

- 地基（`crates/` 与 `apps/desktop/`）绝不硬编码任何具体游戏 id、游戏插件 id 或预设动作。
- 按游戏自动切换轮盘方案时，轮盘调度只读取共享世界状态表（ADR 075）中游戏库暴露的前台游戏标识（即通过 `kotone_core::known_games::foreground()` 读取 `game-library` 状态命名空间的 `foreground`），在配置中查找匹配的方案；无前台游戏或未配专属方案时回退默认通用方案。

### 5. 权限与「停下」契约

- 轮盘扇区支持三类动作，权限完全对齐热键（ADR 059 / ADR 063），绑定与执行前不额外发明独立权限模型：
  1. **运行自动化**：以 `Caller::Player` 发起（与 `hotkey_run::start_automation` 一致），其内部工具调用遵循「自动化」页已确认状态；
  2. **调用预设工具**：走 `kotone_agent::permissions::hotkey_standing` 与 `Caller::hotkey()` 判定，需要每次询问或禁止的工具不能经轮盘静默触发；
  3. **叫伙伴（可带预设提示词）**：直接走伙伴会话调用（与快捷指令 `kotone.call` 一致）。
- **「停下」即时撤回（ADR 062）**：触发全局「停下」热键或调用 `foundation/overlay::clear_transient` 时，若轮盘正处于展开状态，立即取消本次会话、清空 `Layer::RadialMenu` 并隐藏穿透窗，保证绝不触发已高亮扇区。

### 6. 配置目录与前端同步（ADR 073）

- 配置持久化在设置结构下的 `radialMenu`（对应配置目录键前缀 `kotone.radial_menu.*`，ADR 073），含开关、触发热键/方式、布局扇区数（4/6/8）、死区半径、主题外观、默认方案与按游戏 id 映射的轮盘方案表；
- 任何经配置目录或设置界面发生的改动，统一触发 `kotone://settings-changed` 事件通知前端设置页与运行时热更新。

## 文件挪到哪

| 现在 | 之后 |
|---|---|
| `crates/kotone-core/src/overlay/model.rs`（`Layer` 仅含 3 项） | 扩充 `Layer::RadialMenu` 及对应的 `Layers` 状态位；新增 `kotone-core/src/radial_menu/`（或 `overlay/radial/`）放纯配置模型、极坐标命中算法、边缘钳制与盲甩采样逻辑 |
| `crates/kotone-core/src/config/foundation.rs` | 注册 `radialMenu` / `kotone.radial_menu.*` 配置目录字段与校验（ADR 073） |
| `apps/desktop/src-tauri/src/foundation/hotkey.rs`、`hotkey_run.rs` | 接入轮盘触发键的按下/松开状态机、鼠标移动与 `1–8` 键捕获、盲甩结算与权限分派 |
| `apps/desktop/src-tauri/src/foundation/overlay/mod.rs` | 新增轮盘状态同步与 `clear_transient` 撤回联动（`Layer::RadialMenu`） |
| `apps/desktop/src-tauri/src/window.rs`、`startup.rs`、`foundation/overlay/floating/mod.rs` | 新增 `strip_window_frame` / `borderless_popup_style` 根除 `overlay` 与 `floating` 的 Win32 原生标题栏闪现 |
| `apps/desktop/src/routes/overlay/Overlay.svelte` | 挂入 `RadialMenu.svelte` 图层（与 `Danmaku`、`Annotations` 同窗共底），设置页增加轮盘配置入口 |

## 分几期

1. **ADR 立项与覆盖层无边框窗口闪现根除（本期）**：落地 ADR 076 及其在目录与锚点文档中的索引；在 `window.rs` 实现 `borderless_popup_style` / `strip_window_frame` 与单元测试，并在 `startup.rs`（`overlay` 与 `floating` 创建时）及 `floating/mod.rs`（`prepare` 时）强制剥离原生标题栏样式。
2. **核心模型与几何引擎（`kotone-core`）**：实现轮盘配置结构（4/6/8 扇区、1 级子菜单、按游戏映射）、`Layer::RadialMenu`、极坐标 `atan2` 无限外圈命中、`~38px` 死区、屏幕边缘钳制与 `<80ms` 盲甩单元测试，并登记 `kotone.radial_menu.*` 至配置目录。
3. **热键钩子、覆盖层调度与权限分派（桌面端）**：接通触发键按下/松开、光标与 `1–8` 数字键捕获、`known_games::foreground()` 切盘、三类动作权限校验与 `clear_transient`「停下」撤回，同时不引入任何 `companion` 反向依赖与游戏硬编码。
4. **前端轮盘渲染与设置页集成**：在 `routes/overlay/` 实现轻量零常驻开销的 `RadialMenu.svelte`，接入 `kotone://settings-changed` 与设置页可视化编辑，完成真机盲甩、FPS 数字键直选、不进截图与「停下」撤回验收。

## 怎么验收

- **单元测试**：
  - `window::tests`：验证 `borderless_popup_style` 能完整剥除 `WS_OVERLAPPEDWINDOW` 标题栏/边框位并置位 `WS_POPUP`，保留 `WS_VISIBLE | WS_CLIPSIBLINGS | WS_CLIPCHILDREN`，具备幂等性，且十六进制掩码与 Win32 `WS_*` 常量一致；
  - 几何与采样：`~38px` 死区内返回无选中（取消）；死区外任意距离按 `atan2` 精确落入 4 / 6 / 8 扇区；贴近屏幕四角时渲染中心自动钳制回安全区；`<80ms` 急速按下-甩动-松开序列稳定命中目标扇区；
  - 权限与停下：轮盘调工具受 `hotkey_standing` 约束（需询问/禁止项被拒），`clear_transient` 立刻撤回已展开轮盘且不触发动作。
- **真机验收**：
  - 启动与首次弹出 `floating` / `overlay` 时不再出现任何瞬间白色原生标题栏闪现；
  - 在无边框游戏中按住轮盘键甩鼠标并松开（含 `<80ms` 快速盲甩）与按 `1–8` 键均能准确触发自动化/喊话/工具，焦点不离游戏；
  - 轮盘展开期间调 `game.look` 截图看不到轮盘本身；按「停下」热键立即无副作用撤下；
  - 切换不同前台游戏时轮盘自动切到对应游戏的方案；空闲关闭后穿透窗完全隐藏、零帧率损耗。

## 风险

- **极速盲甩下前端渲染滞后于手速**：玩家 `<80ms` 完成按下→甩动→松开时，WebView2 可能还未绘出第一帧，若由前端判定扇区必丢动作。**应对**：命中判定完全留在 Rust 地基侧按物理光标位移与采样时间窗实时结算，前端仅负责同步呈现视觉反馈。
- **锁准星 FPS 游戏中鼠标位移无屏幕坐标变化**：部分 FPS 锁定光标在屏幕中心（仅通过 Raw Input 读相对位移）或禁止指针离开中心。**应对**：内置 `1–8` 数字键直选作为一等交互路径，玩家无需动鼠标即可单键选择扇区。
- **触发键与游戏常用键或系统输入锁冲突**：轮盘热键若与游戏自身按键冲突会导致吞键或误触。**应对**：沿用 `hotkey_table.rs` 统一冲突检查机制，并在展开与取消时保持输入状态干净重置，避免粘滞按键。

## 已定决策（2026-12-08）

- ✅ **不新建第 3 个覆盖层物理窗口**：直接扩展 `overlay` 全屏穿透窗的逻辑图层（`Layer::RadialMenu`），共享 `SW_SHOWNA`、`WDA_EXCLUDEFROMCAPTURE`、空层隐藏与独占全屏退避机制。
- ✅ **保留双模触发与 1 级子菜单上限**：同时支持鼠标极坐标盲甩（`<80ms`）与键盘 `1–8` 选区；扇区支持 4 / 6 / 8 格，最多 1 级子菜单。
- ✅ **同阶段修复无边框窗口标题栏闪现**：经由 `window.rs` 的 `strip_window_frame` 在窗口创建（`startup.rs`）与准备（`floating::prepare`）阶段同步剥除 Win32 非客户区样式并置位 `WS_POPUP`。
