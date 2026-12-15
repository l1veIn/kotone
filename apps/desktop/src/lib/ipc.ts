/**
 * 桌面 IPC 的公共入口：保持类型化命令封装与既有导出兼容。
 * 契约定义在 ipc/contracts，dev:web 的内存实现位于 ipc/browserMock。
 */
import { invoke } from "@tauri-apps/api/core";
import * as browserMock from "./ipc/browserMock";
import type {
  Settings,
  HearingStatus,
  StartupOptions,
  ModelsDirInfo,
  ModelsDirMigration,
  DeleteOutcome,
  SettingsPatch,
  AudioDevice,
  EngineInfo,
  Connection,
  ConnectionInfo,
  ConnectionPreset,
  ModelInfo,
  ModelInstallGuide,
  CatalogModel,
  CatalogDeleteOutcome,
  ModelCategory,
  CompanionCheck,
  CompanionStatus,
  ElevationStatus,
  HotkeyStatus,
  HotkeyCheck,
  HotkeyTable,
  HotkeyBinding,
  InputEnvironmentCheck,
  ResourceUsage,
  ResourceUsageDetail,
  OcrUnloadResult,
  DiagnosticExportResult,
  DiagnosticWindow,
  RadialFrame,
  RadialBindableTool,
} from "./ipc/contracts";
import { modelsDirPathError } from "./ipc/contracts";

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

/** 启动时损坏配置的恢复提示；只返回一次，浏览器演示模式恒为 null。 */
export async function getSettingsLoadWarning(): Promise<string | null> {
  if (!isTauri) return browserMock.getSettingsLoadWarning();
  return invoke<string | null>("get_settings_load_warning");
}

export async function updateSettings(patch: SettingsPatch): Promise<Settings> {
  if (!isTauri) return browserMock.updateSettings(patch);
  return invoke<Settings>("update_settings", { patch });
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

/** 游戏库认得的游戏（自动化“哪个游戏”的选择、插件信息里的游戏名用）：id、名字、进程名。游戏库自己的页面（插件的 MCP App）
 * 另调它的工具，不走这里（ADR 069 第 4 期）。 */
export interface KnownGame {
  id: string;
  name: string;
  processNames: string[];
}

export async function knownGames(): Promise<KnownGame[]> {
  if (!isTauri) return browserMock.knownGames();
  return invoke<KnownGame[]>("known_games");
}

// ---------- 提权（UIPI 方案） ----------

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

/** 右上角 Hover 明细卡片按需查询完整资源占用（进程树 + 本地模型状态） */
export async function getResourceUsageDetail(): Promise<ResourceUsageDetail> {
  if (!isTauri) return browserMock.getResourceUsageDetail();
  return invoke<ResourceUsageDetail>("get_resource_usage_detail");
}

/** 手动卸载本地文字识别模型（空闲立即释放，识别中则标记待卸） */
export async function unloadOcr(): Promise<OcrUnloadResult> {
  if (!isTauri) return browserMock.unloadOcr();
  return invoke<OcrUnloadResult>("unload_ocr");
}

/** 诊断包可附上含语音识别文字的对话。仅导出用量时始终排除对话。 */
export async function exportDiagnostics(
  path: string,
  window: DiagnosticWindow = "all",
  includeConversations = false,
  usageOnly = false,
  allConversations = false,
): Promise<DiagnosticExportResult> {
  const include = includeConversations && !usageOnly;
  const all = include && allConversations;
  if (!isTauri) return browserMock.exportDiagnostics(path, window, include, usageOnly, all);
  return invoke<DiagnosticExportResult>("export_diagnostics", {
    path,
    window,
    includeConversations: include,
    usageOnly,
    allConversations: all,
  });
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

/**
 * 加一条 / 改一条自己加的热键（ADR 063 只剩两种：`entry` 是叫她带一句话 `{key, say}` 或运行一条自动化
 * `{key, automation, args?, press?}`，可选 `label`，改的时候带 `id`）。冲突、校验在后端，错误说人话。
 */
export async function saveCustomHotkey(entry: HotkeyBinding): Promise<Settings> {
  if (!isTauri) return browserMock.saveCustomHotkey(entry);
  return invoke<Settings>("save_custom_hotkey", { entry });
}

/** 删掉一条自己加的热键（`id` 是表里那一行的 id，`custom.<id>`）。 */
export async function removeCustomHotkey(id: string): Promise<Settings> {
  if (!isTauri) return browserMock.removeCustomHotkey(id);
  return invoke<Settings>("remove_custom_hotkey", { id });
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

/** 加载本地模型（进度经总线上的 `hearing.status` 推送）；加载着且 restartNeeded 时重新加载。在线识别没有这一步：就绪直接返回，没 Key 报原因 */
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

// ---------- 快捷轮盘（ADR 076） ----------

export async function getRadialMenuState(): Promise<RadialFrame> {
  if (!isTauri) return browserMock.getRadialMenuState();
  return invoke<RadialFrame>("get_radial_menu_state");
}

export async function listRadialBindableTools(): Promise<RadialBindableTool[]> {
  if (!isTauri) return browserMock.listRadialBindableTools();
  return invoke<RadialBindableTool[]>("list_radial_bindable_tools");
}

export {
  checkPluginMarketUpdates,
  installPluginFromMarket,
  listPluginMarket,
  onPluginMarketProgress,
  uninstallMarketPlugin,
  type MarketCheckUpdatesResult,
  type MarketInstallResult,
  type MarketInstallSourceKind,
  type MarketListResult,
  type MarketPluginItem,
  type MarketProgress,
  type MarketProgressStage,
  type MarketUpdateItem,
} from "./pluginMarket";


