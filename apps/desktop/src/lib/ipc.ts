/**
 * 桌面 IPC 的公共入口：保持类型化命令封装与既有导出兼容。
 * 契约定义在 ipc/contracts，dev:web 的内存实现位于 ipc/browserMock。
 */
import { invoke } from "@tauri-apps/api/core";
import defaultLolBlocklistCsv from "../../../../crates/kotone-postprocess/assets/lol-zh-cn-starter.csv?raw";
import * as browserMock from "./ipc/browserMock";
import type {
  PipelineConfig,
  PostProcessingTestResult,
  Settings,
  HearingStatus,
  StartupOptions,
  ModelsDirInfo,
  ModelsDirMigration,
  DeleteOutcome,
  SettingsPatch,
  AudioDevice,
  EngineInfo,
  PostProcessorInfo,
  Connection,
  ConnectionInfo,
  ConnectionPreset,
  GameProfile,
  ConsoleChatStatus,
  ModelInfo,
  ModelInstallGuide,
  CatalogModel,
  CatalogDeleteOutcome,
  ModelCategory,
  CompanionCheck,
  CompanionStatus,
  HistoryRecord,
  HotwordMergeReport,
  ElevationStatus,
  HotkeyStatus,
  HotkeyCheck,
  HotkeyTable,
  HotkeyBinding,
  HotkeyBindingOptions,
  InputEnvironmentCheck,
  ResourceUsage,
  DiagnosticExportResult,
  DiagnosticWindow,
  OverlayHealth,
  OverlayStateSnapshot,
} from "./ipc/contracts";
import { modelsDirPathError } from "./ipc/contracts";
import { m } from "./paraglide/messages.js";

export * from "./ipc/contracts";

/** 是否运行在 Tauri WebView 中（否则为纯浏览器调试） */
export const isTauri: boolean =
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

// ================================================================
// 命令封装（与 lib.rs invoke_handler 注册名一致）
// ================================================================

/** 冒烟测试：验证 IPC 通路 */
export async function ping(): Promise<string> {
  if (!isTauri) return browserMock.ping();
  return invoke<string>("ping");
}

/** 当前进程的新手向导启动策略（CLI: --onboarding=auto|always|never）。 */
export async function getStartupOptions(): Promise<StartupOptions> {
  if (!isTauri) return browserMock.getStartupOptions();
  return invoke<StartupOptions>("get_startup_options");
}

export async function getSettings(): Promise<Settings> {
  if (!isTauri) return browserMock.getSettings();
  return invoke<Settings>("get_settings");
}

export async function getOverlayHealth(): Promise<OverlayHealth> {
  if (!isTauri) return browserMock.getOverlayHealth();
  return invoke<OverlayHealth>("get_overlay_health");
}

export async function getOverlayState(): Promise<OverlayStateSnapshot | null> {
  if (!isTauri) return browserMock.getOverlayState();
  return invoke<OverlayStateSnapshot | null>("get_overlay_state");
}

export async function listPostProcessors(): Promise<PostProcessorInfo[]> {
  if (!isTauri) return browserMock.listPostProcessors();
  return invoke<PostProcessorInfo[]>("list_post_processors");
}

export async function listConnectionPresets(): Promise<ConnectionPreset[]> {
  if (!isTauri) return browserMock.listConnectionPresets();
  return invoke<ConnectionPreset[]>("list_connection_presets");
}

export async function listConnections(): Promise<ConnectionInfo[]> {
  if (!isTauri) return browserMock.listConnections();
  return invoke<ConnectionInfo[]>("list_connections");
}

/** 模型配置里的 Key（`secret` 字段）存进凭据库了没有（ADR 048；不返回 Key 本身）。 */
export async function modelSecretSaved(modelId: string): Promise<boolean> {
  if (!isTauri) return browserMock.modelSecretSaved(modelId);
  return invoke<boolean>("model_secret_saved", { modelId });
}

export async function upsertConnection(
  connection: Connection,
  apiKey?: string,
): Promise<Settings> {
  if (!isTauri) return browserMock.upsertConnection(connection, apiKey);
  return invoke<Settings>("upsert_connection", { connection, apiKey: apiKey ?? null });
}

export async function deleteConnection(id: string): Promise<Settings> {
  if (!isTauri) return browserMock.deleteConnection(id);
  return invoke<Settings>("delete_connection", { id });
}

/**
 * 独立试跑一条 pipeline，不写历史、不触发输入注入，也不受总开关影响。
 * 显式传入 pipeline 可保证结果对应设置页当前展示的步骤快照。
 */
export async function testPostProcessing(
  text: string,
  pipeline?: PipelineConfig,
): Promise<PostProcessingTestResult> {
  if (!isTauri) return browserMock.testPostProcessing(text, pipeline);
  return invoke<PostProcessingTestResult>("test_post_processing", { text, pipeline });
}

/** 启动时损坏配置的恢复提示；只返回一次，浏览器演示模式恒为 null。 */
export async function getSettingsLoadWarning(): Promise<string | null> {
  if (!isTauri) return browserMock.getSettingsLoadWarning();
  return invoke<string | null>("get_settings_load_warning");
}

export async function updateSettings(patch: SettingsPatch): Promise<Settings> {
  if (!isTauri) return browserMock.updateSettings(patch);
  return invoke<Settings>("update_settings", { patch });
}

/** 用户拖动悬浮窗后保存当前位置并切换为 custom。 */
export async function saveOverlayPosition(): Promise<Settings> {
  if (!isTauri) return browserMock.saveOverlayPosition();
  return invoke<Settings>("save_overlay_position");
}

/** 悬浮窗按下左键后跟着光标挪，松开就停，再把前台还给玩家原来在用的窗口（后端 `drag_overlay`）。 */
export async function dragOverlay(): Promise<void> {
  if (!isTauri) return;
  return invoke<void>("drag_overlay");
}

/** 鼠标移到悬浮窗上：记下玩家正在用的窗口（点完悬浮窗把前台还给它）。 */
export async function overlayPointerEnter(): Promise<void> {
  if (!isTauri) return;
  return invoke<void>("overlay_pointer_enter");
}

/** 点完悬浮窗：前台还在悬浮窗上就还给玩家原来在用的窗口（游戏）。 */
export async function overlayGiveBack(): Promise<void> {
  if (!isTauri) return;
  return invoke<void>("overlay_give_back");
}

export async function listAudioDevices(): Promise<AudioDevice[]> {
  if (!isTauri) return browserMock.listAudioDevices();
  return invoke<AudioDevice[]>("list_audio_devices");
}

export async function setAudioDevice(id: string): Promise<void> {
  if (!isTauri) return browserMock.setAudioDevice(id);
  return invoke<void>("set_audio_device", { id });
}

export async function listSttEngines(): Promise<EngineInfo[]> {
  if (!isTauri) return browserMock.listSttEngines();
  return invoke<EngineInfo[]>("list_stt_engines");
}

export async function setSttEngine(id: string): Promise<void> {
  if (!isTauri) return browserMock.setSttEngine(id);
  return invoke<void>("set_stt_engine", { id });
}

export async function getEngineOptions(id: string): Promise<unknown> {
  if (!isTauri) return browserMock.getEngineOptions(id);
  return invoke<unknown>("get_engine_options", { id });
}

export async function listProfiles(): Promise<GameProfile[]> {
  if (!isTauri) return browserMock.listProfiles();
  return invoke<GameProfile[]>("list_profiles");
}

export async function saveProfile(profile: GameProfile): Promise<void> {
  if (!isTauri) return browserMock.saveProfile(profile);
  return invoke<void>("save_profile", { profile });
}

/** Preview 状态下确认发送（ADR-006：预览只读，始终发送预览文本） */
export async function confirmSend(): Promise<void> {
  if (!isTauri) return browserMock.confirmSend();
  return invoke<void>("confirm_send");
}

/** 取消当前会话（任意状态回 Idle） */
export async function cancelSession(): Promise<void> {
  if (!isTauri) return browserMock.cancelSession();
  return invoke<void>("cancel_session");
}

// ---------- 提权（UIPI 方案） ----------

/** 导出 profile 热词到 UTF-8 文本（每行一词条），返回条数 */
export async function exportHotwords(profileId: string, path: string): Promise<number> {
  if (!isTauri) return browserMock.exportHotwords(profileId, path);
  return invoke<number>("export_hotwords", { profileId, path });
}

/** 导出内置屏蔽词表到 UTF-8 CSV（两列：屏蔽词,替换词），返回规则条数。 */
export async function exportBuiltinBlocklist(path: string): Promise<number> {
  if (!isTauri) return browserMock.exportBuiltinBlocklist(path);
  return invoke<number>("export_builtin_blocklist", { path });
}

/** 内置屏蔽词表 CSV 原文（用于浏览器端 mock 下载导出）。 */
export function builtinBlocklistCsv(): string {
  return defaultLolBlocklistCsv;
}

/** 从 UTF-8 文本导入热词（合并去重），返回合并报告 */
export async function importHotwords(profileId: string, path: string): Promise<HotwordMergeReport> {
  if (!isTauri) return browserMock.importHotwords(profileId, path);
  return invoke<HotwordMergeReport>("import_hotwords", { profileId, path });
}

/** 导出整包 profile 为 .zip 配置包（profile.json + icon.*） */
export async function exportProfile(profileId: string, path: string): Promise<void> {
  if (!isTauri) return browserMock.exportProfile(profileId, path);
  return invoke<void>("export_profile", { profileId, path });
}

/** 导入 .zip 配置包：后端生成新随机 id 落盘，返回导入后的 profile */
export async function importProfile(path: string): Promise<GameProfile> {
  if (!isTauri) return browserMock.importProfile(path);
  return invoke<GameProfile>("import_profile", { path });
}

/** 删除 profile：内置 = 恢复出厂；导入的 = 永久删除。返回动作类型 */
export async function deleteProfile(profileId: string): Promise<"reset" | "deleted"> {
  if (!isTauri) return browserMock.deleteProfile(profileId);
  const out = await invoke<{ kind: "reset" | "deleted" }>("delete_profile", { profileId });
  return out.kind;
}

/** 读取 profile 图标字节（无图标 → 空）；前端按 icon 扩展名推断 mime 建 Blob URL */
export async function getProfileIcon(profileId: string): Promise<Uint8Array> {
  if (!isTauri) return browserMock.getProfileIcon(profileId);
  const bytes = await invoke<number[]>("get_profile_icon", { profileId });
  return new Uint8Array(bytes);
}

/** 控制台通道（ADR 032）开关的状态：找不找得到游戏目录、autoexec.cfg 里有没有那一行、游戏开没开 */
export async function consoleChatStatus(profileId: string): Promise<ConsoleChatStatus> {
  if (!isTauri) return browserMock.consoleChatStatus(profileId);
  return invoke<ConsoleChatStatus>("console_chat_status", { profileId });
}

/** 打开 / 关闭控制台通道：往游戏 cfg 目录写 autoexec.cfg 那一行和 kotone_say.cfg（游戏开着时拒绝） */
export async function consoleChatSet(profileId: string, enabled: boolean): Promise<ConsoleChatStatus> {
  if (!isTauri) return browserMock.consoleChatSet(profileId, enabled);
  return invoke<ConsoleChatStatus>("console_chat_set", { profileId, enabled });
}

/** 游戏兼容状态：自身/游戏提权状态 + 激活 profile 的独占全屏状态 */
export async function getElevationStatus(): Promise<ElevationStatus> {
  if (!isTauri) return browserMock.getElevationStatus();
  return invoke<ElevationStatus>("get_elevation_status");
}

/** 以管理员身份重启（弹 UAC；成功后当前进程退出，调用方无需后续操作） */
export async function restartAsAdmin(): Promise<void> {
  if (!isTauri) return browserMock.restartAsAdmin();
  return invoke<void>("restart_as_admin");
}

/** 读取「开机自动启动」系统真实状态（HKCU Run 键 Kotone 值是否存在） */
export async function getAutostartEnabled(): Promise<boolean> {
  if (!isTauri) return browserMock.getAutostartEnabled();
  return invoke<boolean>("get_autostart_enabled");
}

/** 设置「开机自动启动」：写入 / 删除 HKCU Run 键（值名与 NSIS 卸载清理一致） */
export async function setAutostartEnabled(enabled: boolean): Promise<void> {
  if (!isTauri) return browserMock.setAutostartEnabled(enabled);
  await invoke<void>("set_autostart_enabled", { enabled });
}

/** 试听内置提示音（设置页「音效」tab）：record/send + 音效 id（缺省按事件默认） */
export async function previewSfx(kind: "record" | "send", soundId?: string): Promise<void> {
  if (!isTauri) return browserMock.previewSfx(kind, soundId);
  await invoke<void>("preview_sfx", { kind, soundId: soundId ?? null });
}

/** 热键注册状态（registered/key/error/backend + 具名辅助热键），设置页热键分区展示占用冲突 */
export async function getHotkeyStatus(): Promise<HotkeyStatus> {
  if (!isTauri) return browserMock.getHotkeyStatus();
  return invoke<HotkeyStatus>("get_hotkey_status");
}

/** 主动输入环境自检；可在引导页到达热键步骤时调用，不要求先启动录入。 */
export async function checkInputEnvironment(): Promise<InputEnvironmentCheck> {
  if (!isTauri) return browserMock.checkInputEnvironment();
  return invoke<InputEnvironmentCheck>("check_input_environment");
}

/** 当前进程的 CPU / 内存占用（调用方按 ~2s 间隔轮询） */
export async function getResourceUsage(): Promise<ResourceUsage> {
  if (!isTauri) return browserMock.getResourceUsage();
  return invoke<ResourceUsage>("get_resource_usage");
}

/** 导出诊断 ZIP；包内不含录音、识别文本或热词。 */
export async function exportDiagnostics(
  path: string,
  window: DiagnosticWindow = "all",
): Promise<DiagnosticExportResult> {
  if (!isTauri) return browserMock.exportDiagnostics(path, window);
  return invoke<DiagnosticExportResult>("export_diagnostics", { path, window });
}

/** 清除本地流程事件与 kotone.log。stopRecording 时同时关闭后续记录。 */
export async function clearDiagnostics(stopRecording: boolean): Promise<void> {
  if (!isTauri) return browserMock.clearDiagnostics(stopRecording);
  await invoke<void>("clear_diagnostics", { stopRecording });
}

/** 将前端已处理/未处理异常写入后端持久日志；后端负责脱敏和截断。 */
export async function logFrontendError(context: string, message: string): Promise<void> {
  if (!isTauri) return browserMock.logFrontendError(context, message);
  return invoke<void>("log_frontend_error", { context, message });
}

/** 「设置 → 热键」：全部热键，每一项带冲突和在哪改（ADR 040；冲突只在后端查） */
export async function getHotkeyTable(): Promise<HotkeyTable> {
  if (!isTauri) return browserMock.getHotkeyTable();
  return invoke<HotkeyTable>("get_hotkey_table");
}

/**
 * 把 `except` 这一项改成 `key` 之前查一次（后端查，ADR 040 D6）：和谁冲突（别的热键、Esc、游戏配置的聊天键和
 * 控制台触发键），以及这个键游戏里常不常用。`except` 是正在改的那一项的 id（不和自己比）。
 */
export async function checkHotkey(key: string, except?: string, when?: string): Promise<HotkeyCheck> {
  if (!isTauri) return browserMock.checkHotkey(key, except, when);
  return invoke<HotkeyCheck>("check_hotkey", { key, except: except ?? null, when: when ?? null });
}

/**
 * 改呼叫键 / 说话某一个键的方式、什么时候管用（ADR 054）。`id` 是表里那一行的 id（第 2 个起 `<命令>~<n>`）；
 * 不传的不改。第一个键的方式写进她的「唤醒」页 / 语音输入页那个全局字段（说话的“自动”写在那一条上）。
 */
export async function setHotkeyOptions(id: string, options: { mode?: string; when?: string }): Promise<Settings> {
  if (!isTauri) return browserMock.setHotkeyOptions(id, options);
  return invoke<Settings>("set_hotkey_options", { id, mode: options.mode ?? null, when: options.when ?? null });
}

/** 给一个命令再加一个键（ADR 054：比如侧键按住只在游戏里，原来的键留着）。 */
export async function addHotkey(command: string, key: string, options: { mode?: string; when?: string } = {}): Promise<Settings> {
  if (!isTauri) return browserMock.addHotkey(command, key, options);
  return invoke<Settings>("add_hotkey", { command, key, mode: options.mode ?? null, when: options.when ?? null });
}

/**
 * 「设置 → 热键」里改一个键（ADR 040 D3：热键只在那一页改；新手引导第一次设呼叫键也走这里）。`id` 是表里那一行的 id
 * （命令名 `kotone.call`、自己加的 `custom.<id>`；第 1 期的 id、`quick-message-n` 也认），`key` 空 = 清掉。后端查冲突：新造成的冲突不让存，错误里说清楚和谁撞了。
 */
export async function setHotkey(id: string, key: string): Promise<Settings> {
  if (!isTauri) return browserMock.setHotkey(id, key);
  return invoke<Settings>("set_hotkey", { id, key });
}

/** 「设置 → 热键」“加一个”能选的工具（带这时的权限：直接能按 / 要确认 / 不能绑）和页面（ADR 040 第 3 期）。 */
export async function getHotkeyBindingOptions(): Promise<HotkeyBindingOptions> {
  if (!isTauri) return browserMock.getHotkeyBindingOptions();
  return invoke<HotkeyBindingOptions>("hotkey_binding_options");
}

/**
 * 加一条 / 改一条自己加的热键（`entry` 是热键表的一条：`say` / `tool` + `args` / `page`，可选 `label`，改的时候带 `id`）。
 * `confirm` = 玩家按了“允许并保存”：要问的工具同一次确认（D9）。冲突、校验在后端，错误说人话。
 */
export async function saveCustomHotkey(entry: HotkeyBinding, confirm: boolean): Promise<Settings> {
  if (!isTauri) return browserMock.saveCustomHotkey(entry, confirm);
  return invoke<Settings>("save_custom_hotkey", { entry, confirm });
}

/** 删掉一条自己加的热键（`id` 是表里那一行的 id，`custom.<id>`）。 */
export async function removeCustomHotkey(id: string): Promise<Settings> {
  if (!isTauri) return browserMock.removeCustomHotkey(id);
  return invoke<Settings>("remove_custom_hotkey", { id });
}

/** 「设置 → 热键」的确认（D9）：这一条调的工具要问，记下它会做的事，按的时候不再问。只有这里能确认。 */
export async function confirmHotkey(id: string): Promise<Settings> {
  if (!isTauri) return browserMock.confirmHotkey(id);
  return invoke<Settings>("confirm_hotkey", { id });
}

/** 开始热键捕获（设置页「点击录入」）；结果经 kotone://hotkey-capture 事件推送 */
export async function startHotkeyCapture(): Promise<void> {
  if (!isTauri) return browserMock.startHotkeyCapture();
  return invoke<void>("start_hotkey_capture");
}

/** 取消进行中的热键捕获（组件销毁/重新点击的兜底） */
export async function cancelHotkeyCapture(): Promise<void> {
  if (!isTauri) return browserMock.cancelHotkeyCapture();
  return invoke<void>("cancel_hotkey_capture");
}

/** “听”的全量状态（ADR 056：就绪 + 本地模型相位 + restartNeeded + 当前引擎/模型/模式） */
export async function getHearingStatus(): Promise<HearingStatus> {
  if (!isTauri) return browserMock.getHearingStatus();
  return invoke<HearingStatus>("hearing_status");
}

/** 加载本地模型（进度经 kotone://hearing 推送）；加载着且 restartNeeded 时重新加载。在线识别没有这一步：就绪直接返回，没 Key 报原因 */
export async function loadHearing(): Promise<HearingStatus> {
  if (!isTauri) return browserMock.loadHearing();
  return invoke<HearingStatus>("hearing_load");
}

/** 卸下本地模型：取消会话 → 释放模型内存；没加载时幂等 */
export async function unloadHearing(): Promise<HearingStatus> {
  if (!isTauri) return browserMock.unloadHearing();
  return invoke<HearingStatus>("hearing_unload");
}

export async function getModelsDir(): Promise<ModelsDirInfo> {
  if (!isTauri) return browserMock.getModelsDir();
  return invoke<ModelsDirInfo>("get_models_dir");
}

/** 切换模型目录（后端先迁移旧目录内容再写配置；空串 = 恢复默认） */
export async function setModelsDir(dir: string): Promise<ModelsDirMigration> {
  const pathError = modelsDirPathError(dir.trim());
  if (pathError) throw new Error(pathError);
  if (!isTauri) return browserMock.setModelsDir(dir);
  return invoke<ModelsDirMigration>("set_models_dir", { dir });
}

/** 删除已下载模型/运行时；active 模型被删时回退默认 */
export async function deleteModel(id: string): Promise<DeleteOutcome> {
  if (!isTauri) return browserMock.deleteModel(id);
  return invoke<DeleteOutcome>("delete_model", { id });
}

/** 在系统文件管理器中打开模型目录 */
export async function openModelsDir(): Promise<void> {
  if (!isTauri) return browserMock.openModelsDir();
  return invoke<void>("open_models_dir");
}

/** 在系统文件管理器中打开历史记录目录（P2-⑨） */
export async function openHistoryDir(): Promise<void> {
  if (!isTauri) return browserMock.openHistoryDir();
  return invoke<void>("open_history_dir");
}

/** 在系统默认浏览器打开外部链接（dev:web 直接 window.open 新标签页） */
export async function openExternal(url: string): Promise<void> {
  if (!isTauri) return browserMock.openExternal(url);
  return invoke<void>("open_external", { url });
}

/** 全部引擎的模型清单（downloaded 标记） */
export async function listModels(): Promise<ModelInfo[]> {
  if (!isTauri) return browserMock.listModels();
  return invoke<ModelInfo[]>("list_models");
}

/** 下载模型/运行时（进度经 kotone://download 事件推送：{ id, downloaded, total }） */
export async function downloadModel(id: string): Promise<void> {
  if (!isTauri) return browserMock.downloadModel(id);
  return invoke<void>("download_model", { id });
}

/** 取消进行中的模型下载（幂等；已下载部分保留可续传） */
export async function cancelDownload(): Promise<void> {
  if (!isTauri) return browserMock.cancelDownload();
  return invoke<void>("cancel_download");
}

/** 自动下载失败后的手动安装指引（官方页 + 目标目录 + 文件清单） */
export async function getModelInstallGuide(id: string): Promise<ModelInstallGuide> {
  if (!isTauri) return browserMock.getModelInstallGuide(id);
  return invoke<ModelInstallGuide>("get_model_install_guide", { id });
}

/** 在资源管理器中打开该模型应放置的目录 */
export async function openModelDestDir(id: string): Promise<void> {
  if (!isTauri) return browserMock.openModelDestDir(id);
  return invoke<void>("open_model_dest_dir", { id });
}

/** 切换引擎的活动模型（Running 时置 restartNeeded，不自动重启） */
export async function setActiveModel(engineId: string, modelId: string): Promise<void> {
  if (!isTauri) return browserMock.setActiveModel(engineId, modelId);
  return invoke<void>("set_active_model", { engineId, modelId });
}

// ---------- 统一模型清单：OCR / TTS（ASR 仍用上面的接口） ----------

export async function listCatalogModels(category: ModelCategory): Promise<CatalogModel[]> {
  if (!isTauri) return browserMock.listCatalogModels(category);
  return invoke<CatalogModel[]>("list_catalog_models", { category });
}

/** 下载本地 OCR / TTS 模型（进度同样经 kotone://download 推送） */
export async function downloadCatalogModel(category: ModelCategory, id: string): Promise<void> {
  if (!isTauri) return browserMock.downloadCatalogModel(category, id);
  return invoke<void>("download_catalog_model", { category, id });
}

/** 从本地目录导入模型文件（逐文件校验 SHA-256） */
export async function importCatalogModel(category: ModelCategory, id: string, dir: string): Promise<void> {
  if (!isTauri) return browserMock.importCatalogModel(category, id, dir);
  return invoke<void>("import_catalog_model", { category, id, dir });
}

export async function deleteCatalogModel(category: ModelCategory, id: string): Promise<CatalogDeleteOutcome> {
  if (!isTauri) return browserMock.deleteCatalogModel(category, id);
  return invoke<CatalogDeleteOutcome>("delete_catalog_model", { category, id });
}

/** 选用某个 OCR / TTS 模型，返回更新后的设置 */
export async function activateCatalogModel(category: ModelCategory, id: string): Promise<Settings> {
  if (!isTauri) return browserMock.activateCatalogModel(category, id);
  return invoke<Settings>("activate_catalog_model", { category, id });
}

export async function getCatalogInstallGuide(category: ModelCategory, id: string): Promise<ModelInstallGuide> {
  if (!isTauri) return browserMock.getCatalogInstallGuide(category, id);
  return invoke<ModelInstallGuide>("get_catalog_install_guide", { category, id });
}

export async function openCatalogModelDir(category: ModelCategory, id: string): Promise<void> {
  if (!isTauri) return browserMock.openCatalogModelDir(category, id);
  return invoke<void>("open_catalog_model_dir", { category, id });
}

// ---------- Kotone 陪玩 ----------

/** 测试琴音所选的 AI 连接（读一次模型列表，不花 token；不支持时发一次短对话），结果写进设置 */
export async function companionSelfCheck(): Promise<CompanionCheck> {
  if (!isTauri) return browserMock.companionSelfCheck();
  return invoke<CompanionCheck>("companion_self_check");
}

/** 单独测某一条连接（一次付费请求）。只有它是琴音在用的连接时，结果才写进设置。 */
export async function connectionSelfCheck(id: string): Promise<CompanionCheck> {
  if (!isTauri) return browserMock.connectionSelfCheck(id);
  return invoke<CompanionCheck>("connection_self_check", { id });
}

/** 本机检测到的游戏（注册表与启动器清单，不扫全盘）。 */
export interface InstalledGame {
  id: string;
  name: string;
  source: "steam" | "tencent" | "riot" | "hoyoplay" | "epic" | "wegame" | "uninstall" | string;
  installDir: string;
  /** 可以填进启动路径的命令；null = 不知道怎么启动 */
  launch: string | null;
  processNames: string[];
  needsAdmin: boolean;
}

export async function installedGames(query?: string): Promise<InstalledGame[]> {
  if (!isTauri) return browserMock.installedGames(query);
  return invoke<InstalledGame[]>("installed_games", { query: query ?? null });
}
/** 游戏的图标（主程序的图标，PNG 字节）；先调过 installedGames 才认得 id。 */
export async function gameIcon(id: string): Promise<Uint8Array | null> {
  if (!isTauri) return null;
  const bytes = await invoke<number[] | null>("game_icon", { id });
  return bytes ? new Uint8Array(bytes) : null;
}
/** 用检测到的启动方式打开游戏。 */
export async function launchInstalledGame(id: string): Promise<void> {
  if (!isTauri) throw new Error(m.shell_ipc_launch_game_preview());
  await invoke("launch_installed_game", { id });
}

/** 服务商的模型列表（`GET /models`，不花 token）；supported=false 表示服务商没有列表接口。 */
export interface ConnectionModels { supported: boolean; models: string[] }

export async function connectionModels(id: string): Promise<ConnectionModels> {
  if (!isTauri) return browserMock.connectionModels(id);
  return invoke<ConnectionModels>("connection_models", { id });
}

/** 陪玩是否可用：AI 连接 / 自检 / OCR 模型 / 快捷消息 / profile */
export async function companionStatus(): Promise<CompanionStatus> {
  if (!isTauri) return browserMock.companionStatus();
  return invoke<CompanionStatus>("companion_status");
}

/** 清除当前 profile 记录的聊天框位置（回到整窗识别） */
export async function companionClearChatRegion(): Promise<void> {
  if (!isTauri) return browserMock.companionClearChatRegion();
  return invoke<void>("companion_clear_chat_region");
}

// ---------- 识别历史（历史记录页） ----------

/** 识别历史列表（新→旧） */
export async function getHistory(): Promise<HistoryRecord[]> {
  if (!isTauri) return browserMock.getHistory();
  return invoke<HistoryRecord[]>("get_history");
}

/** 清空全部识别历史（含音频文件；调用方负责二次确认） */
export async function clearHistory(): Promise<void> {
  if (!isTauri) return browserMock.clearHistory();
  return invoke<void>("clear_history");
}

/** 删除单条历史记录（带录音且不再被其他记录引用时一并删除对应 wav；记录不存在幂等） */
export async function deleteHistoryRecord(sessionId: string, ts: string): Promise<void> {
  if (!isTauri) return browserMock.deleteHistoryRecord(sessionId, ts);
  return invoke<void>("delete_history_record", { sessionId, ts });
}

/** 读取历史记录随附的音频（相对 history/audio/ 的文件名 → wav 字节） */
export async function readHistoryAudio(fileName: string): Promise<Uint8Array> {
  if (!isTauri) return browserMock.readHistoryAudio(fileName);
  const bytes = await invoke<number[]>("read_history_audio", { fileName });
  return new Uint8Array(bytes);
}
