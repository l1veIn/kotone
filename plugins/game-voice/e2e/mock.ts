// dev:web（浏览器预览、Playwright）里的游戏语音（ADR 020、068，第 4 步 3c 起页面是插件自己的 MCP App）：插件清单照 plugin.toml
// （清单里写的中文就是键，英文在 messages/en.json），工具照插件 crate 回（src/voice_chat.rs 的样子）。驱动和 Windows 默认麦克风是模拟的
// （预览开始时没装 VB-CABLE），录音设备是两个示例；自己的麦克风、音量读插件的设置 `plugins.game-voice.settings`
// （`include_mic` / `mic_device` / `mic_gain`，宿主照清单画的表单存进去）。页面上的“说一句”跑插件带的自动化“试说一句”
// （`kotone.automation.run`，见 `gameVoiceRunAutomation`）：它经地基的入口 `game_voice.say` 说，预览里入口直接交给插件的方法。
// 设置表单（宿主照清单画的）见 `gameVoiceSettingsForm`。
// apps/desktop/src/lib/ipc/pluginsMock.ts 引它；页面本身（app/home.html、app/cards/said.html）由 vite.config.ts 的 mcpAppsDevServer 给。
import en from "../messages/en.json";
import type { PluginManifest, PluginToolResult, PluginVisibility } from "$lib/plugins";

// i18n-ignore-start：下面的中文是插件 crate 自己的字（清单里的中文就是键，英文在 messages/en.json；工具的回执照 Rust 原样回）和示例
// 设备名，不是宿主界面的字；一直到文件末尾
export const GAME_VOICE_ID = "game-voice";
export const HOME_PAGE = "ui://game-voice/home";
export const SAID_CARD = "ui://game-voice/cards/said";
/** 页面、卡片 → 代理地址里的那一段（和后端一样是 uri 的最后一段；卡片的文件在 app/cards/ 下）。 */
export const GAME_VOICE_PAGES: Record<string, string> = { [HOME_PAGE]: "home", [SAID_CARD]: "said" };
/** 对队友说话的工具：自动化“试说一句”经它说。 */
export const GAME_VOICE_SAY = "game-voice.say";
/** 插件带的自动化（automations/*.luau 的 id）：页面能跑的（`kotone.automation.run`）只有这些。 */
export const GAME_VOICE_AUTOMATIONS = ["said", "echo", "try-say"];
/** “试说一句”默认说的（automations/try-say.luau 的参数 `text` 的默认值）。 */
export const TRY_SAY_TEXT = "这是开黑语音测试。";

export const gameVoiceManifest: PluginManifest = {
  id: GAME_VOICE_ID,
  name: "开黑语音",
  description: "她用虚拟麦克风（VB-CABLE）替你在开黑语音里对队友说话；你的麦克风也一起转进去，游戏里把麦克风选成 CABLE Output 就行",
  games: [],
  adapter: null,
  enabledByDefault: false,
  sources: [],
  pages: [],
  // 清单 [[events]]（后端 `builtin::event_specs` 放进 `plugins_list` 的清单里）
  events: [
    { type: "game-voice.said", label: "她对队友说了一句", data: { text: "她说的话", atMs: "什么时候说的（Unix 时间，毫秒）", recent: "这一串连着的话" }, needs: [] },
  ],
};

/** `plugins_list` 里走插件桥的内置插件多出来的那些（后端 `builtin::describe`）：翻译、页面、旧地址。 */
export const gameVoiceBridge = {
  i18n: { default: "zh-CN", messages: { en } },
  pages: [{ uri: HOME_PAGE, title: "开黑语音" }],
  library: false,
  // 工具的显示名（清单 [[tools]] title；界面找不到中文名时用）
  tools: [
    { name: "game-voice.status", title: "开黑语音的状态" },
    { name: "game-voice.install", title: "安装虚拟麦克风" },
    { name: "game-voice.default_mic", title: "改 Windows 默认麦克风" },
    { name: "game-voice.test", title: "试一下虚拟麦克风" },
    { name: "game-voice.mics", title: "列出录音设备" },
    { name: "game-voice.say", title: "说给队友听" },
    { name: "game-voice.changer_set", title: "设置变声器" },
    { name: "game-voice.changer_status", title: "变声器状态" },
    { name: "game-voice.rvc_download", title: "下载 RVC 组件" },
    { name: "game-voice.rvc_cleanup", title: "清理 RVC 组件" },
    { name: "game-voice.rvc_voice_import", title: "导入 RVC 声线" },
    { name: "game-voice.rvc_voice_rename", title: "重命名 RVC 声线" },
    { name: "game-voice.rvc_voice_delete", title: "删除 RVC 声线" },
    { name: "game-voice.rvc_voice_update", title: "调整 RVC 声线参数" },
    { name: "game-voice.cleanup", title: "改回默认麦克风" },
  ],
  oldPages: { "ui://kotone/game-voice/home": HOME_PAGE, "ui://kotone/game-voice/said": SAID_CARD },
};

const EVERYONE: PluginVisibility[] = ["model", "app"];
export const gameVoiceTools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  ...["status", "install", "default_mic", "test", "changer_set", "changer_status"].map((n) => ({ name: `game-voice.${n}`, needs: [], visibility: EVERYONE, page: null })),
  { name: "game-voice.say", needs: [], visibility: ["model"] as PluginVisibility[], page: null },
  ...["mics", "rvc_download", "rvc_cleanup", "rvc_voice_import", "rvc_voice_rename", "rvc_voice_delete", "rvc_voice_update"].map((n) => ({ name: `game-voice.${n}`, needs: [], visibility: ["app"] as PluginVisibility[], page: null })),
];

/** 插件页「设置」里宿主照清单画的表单（后端 `plugin_settings_form` 的样子，和 plugin.toml 的字段一致）。 */
export function gameVoiceSettingsForm() {
  const key = (id: string) => `plugin.${GAME_VOICE_ID}.${id}`;
  const withMic = { field: key("include_mic"), equals: true };
  return {
    plugin: GAME_VOICE_ID,
    version: 1,
    groups: [],
    fields: [
      { key: key("include_mic"), kind: "boolean", label: "混入我的麦克风", description: "开着：你的真麦克风一起转进虚拟麦克风，游戏里只选 CABLE Output 也能正常开麦；关了：虚拟麦克风里只有她的声音", default: true, required: false, common: true, tags: ["麦克风", "转发", "混音"] },
      { key: key("mic_device"), kind: "string", label: "我的麦克风", description: "转发哪个录音设备：default = 跟随 Windows 默认（默认被改成 CABLE Output 时改用上一个默认的真麦克风），或者写设备名", default: "default", required: false, common: true, showIf: withMic, tags: ["麦克风", "设备"] },
      { key: key("mic_gain"), kind: "number", label: "我的麦克风音量", description: "转进虚拟麦克风时你自己声音的音量，百分比（100 = 原样，最大 400）", default: 100, min: 0, max: 400, required: false, common: true, showIf: withMic, tags: ["音量", "麦克风"] },
      { key: key("changer_mode"), kind: "enum", label: "变声模式", description: "实时变声模式：off 原声（关闭）、dsp 音效预设、rvc AI 变声（RVC）", default: "off", options: ["off", "dsp", "rvc"], required: false, common: true, tags: ["变声", "模式"] },
      { key: key("changer_preset"), kind: "enum", label: "变声预设", description: "实时变声效果：off 原声（关闭）、loli 萝莉（升调）、uncle 大叔（降调）、robot 机器人、radio 无线电、ethereal 空灵混响", default: "off", options: ["off", "loli", "uncle", "robot", "radio", "ethereal"], required: false, common: true, tags: ["变声", "音效"] },
      { key: key("changer_pitch"), kind: "number", label: "音高微调（半音）", description: "在预设基础上额外微调音高，范围 -12 到 +12 半音（0 = 不微调）", default: 0, min: -12, max: 12, required: false, common: true, tags: ["变声", "音高"] },
      { key: key("changer_monitor"), kind: "boolean", label: "本地耳返试听", description: "把变声后的麦克风声音同时送到默认播放设备试听（建议佩戴耳机，以免公放形成回环啸叫）", default: false, required: false, common: true, tags: ["变声", "耳返"] },
    ],
    values: { include_mic: true, mic_device: "default", mic_gain: 100, changer_mode: "off", changer_preset: "off", changer_pitch: 0, changer_monitor: false },
    secrets: {},
  };
}

const CABLE_INPUT = "CABLE Input (VB-Audio Virtual Cable)";
const CABLE_OUTPUT = "CABLE Output (VB-Audio Virtual Cable)";
const USB_MIC = "麦克风 (USB Audio)";
const HEADSET_MIC = "耳机麦克风 (Headset)";
const ATTRIBUTION = "VB-CABLE 是 VB-Audio 的捐赠软件（https://vb-cable.com），安装即表示同意它的许可；欢迎到官网捐助作者。";
const TEST_OK = "通了：游戏或语音软件的麦克风选 CABLE Output，队友就能听到";
const NOT_INSTALLED = "还没有安装 VB-CABLE（game-voice.install）";

/** 模拟的系统：装没装 VB-CABLE、Windows 默认麦克风是不是 CABLE、记没记着原来的、变声器。 */
const PRESET_INFO: Record<string, { label: string; baseSemitones: number }> = {
  off: { label: "原声（关闭）", baseSemitones: 0 },
  loli: { label: "萝莉（升调）", baseSemitones: 4.5 },
  uncle: { label: "大叔（降调）", baseSemitones: -4.0 },
  robot: { label: "机器人", baseSemitones: 0 },
  radio: { label: "无线电", baseSemitones: 0 },
  ethereal: { label: "空灵混响", baseSemitones: 0 },
};
type MockVoiceParams = {
  pitchSemitones: number;
  rmsMixRate: number;
  silenceThresholdDb: number;
  f0Engine: "fcpe" | "rmvpe";
  device: "auto" | "cpu";
};
type MockVoice = {
  id: string;
  name: string;
  modelPath: string;
  sampleRate: number;
  description: string;
  signatureSummary: string;
  source: string;
  createdAtMs: number;
  verified: boolean;
  params: MockVoiceParams;
};

const defaultVoiceParams = (): MockVoiceParams => ({
  pitchSemitones: 0,
  rmsMixRate: 0.25,
  silenceThresholdDb: -50,
  f0Engine: "fcpe",
  device: "auto",
});

const preview = {
  installed: false,
  defaultIsCable: false,
  restorable: false,
  mode: "off" as "off" | "dsp" | "rvc",
  preset: "off",
  pitchSemitones: 0,
  monitor: false,
  rvc: {
    runtimeReady: false,
    contentvecReady: false,
    fcpeReady: false,
    rmvpeReady: false,
    downloadState: { status: "idle" } as Record<string, unknown>,
    activeVoiceId: null as string | null,
    voices: [] as MockVoice[],
    activeParams: defaultVoiceParams(),
    inferMs: 0,
    activeDevice: null as string | null,
    fallbackCount: 0,
    silenceSkipped: 0,
  },
};

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const ok = (data: unknown): PluginToolResult =>
  ({ content: { status: "ok", text: JSON.stringify(data) }, structuredContent: data as Record<string, unknown> });

type Prefs = { include_mic?: unknown; mic_device?: unknown; mic_gain?: unknown; changer_mode?: unknown; changer_preset?: unknown; changer_pitch?: unknown; changer_monitor?: unknown };

function syncRvcTelemetry() {
  if (preview.mode === "rvc" && preview.rvc.activeVoiceId && preview.rvc.runtimeReady && preview.rvc.contentvecReady && preview.rvc.fcpeReady) {
    const cpu = preview.rvc.activeParams.device === "cpu";
    preview.rvc.activeDevice = cpu ? "CPU" : "DirectML";
    preview.rvc.inferMs = cpu ? 28 : 14;
    preview.rvc.silenceSkipped = 3;
    preview.rvc.fallbackCount = 0;
  } else {
    preview.rvc.activeDevice = null;
    preview.rvc.inferMs = 0;
  }
}

function rvcState(): Record<string, unknown> {
  const active = preview.rvc.voices.find((v) => v.id === preview.rvc.activeVoiceId) ?? null;
  const demoInstalled = preview.rvc.voices.some((v) => v.id === "kikoto-mahiro-v2");
  return {
    runtimeReady: preview.rvc.runtimeReady,
    contentvecReady: preview.rvc.contentvecReady,
    fcpeReady: preview.rvc.fcpeReady,
    rmvpeReady: preview.rvc.rmvpeReady,
    modelsReady: preview.rvc.contentvecReady && preview.rvc.fcpeReady,
    downloadState: preview.rvc.downloadState,
    activeVoiceId: active ? active.id : null,
    activeVoiceName: active ? active.name : null,
    needsVoice: !active,
    voices: preview.rvc.voices,
    demoVoices: [
      {
        id: "kikoto-mahiro-v2",
        name: "黄琴まひろ（开源示例 RVC v2）",
        description: "w-okada 开源 RVC v2 示例声线（40kHz，下载后自动校验 ONNX 签名）",
        sampleRate: 40000,
        installed: demoInstalled,
      },
    ],
    inferMs: preview.rvc.inferMs,
    activeDevice: preview.rvc.activeDevice,
    fallbackCount: preview.rvc.fallbackCount,
    silenceSkipped: preview.rvc.silenceSkipped,
    workerRunning: preview.mode === "rvc" && !!active && preview.rvc.runtimeReady,
    lastError: null,
    activeParams: preview.rvc.activeParams,
  };
}

function changerState(): Record<string, unknown> {
  syncRvcTelemetry();
  const meta = PRESET_INFO[preview.preset] ?? PRESET_INFO.off;
  const effective = Math.max(-12, Math.min(12, meta.baseSemitones + preview.pitchSemitones));
  const rvc = rvcState();
  return {
    enabled: preview.mode !== "off",
    mode: preview.mode,
    preset: preview.preset,
    presetLabel: meta.label,
    pitchSemitones: preview.pitchSemitones,
    effectiveSemitones: effective,
    monitor: preview.monitor,
    micLevel: preview.installed ? 0.25 : 0,
    companionDucking: false,
    needsVoice: preview.mode === "rvc" && rvc.needsVoice === true,
    presets: Object.entries(PRESET_INFO).map(([id, v]) => ({ id, label: v.label, baseSemitones: v.baseSemitones })),
    rvc,
  };
}

/** `game-voice.status`（插件开着才调得到：开着 = 转发开着）。 */
function status(prefs: Prefs): Record<string, unknown> {
  const includeMic = prefs.include_mic !== false;
  const micDeviceId = typeof prefs.mic_device === "string" && prefs.mic_device.trim() ? prefs.mic_device.trim() : "default";
  const mic = preview.defaultIsCable ? CABLE_OUTPUT : USB_MIC;
  const changer = changerState();
  return {
    driverInstalled: preview.installed,
    installing: false,
    devices: preview.installed ? { cableInput: CABLE_INPUT, cableOutput: CABLE_OUTPUT } : { cableInput: null, cableOutput: null },
    enabled: true,
    includeMic,
    micDeviceId,
    micGain: typeof prefs.mic_gain === "number" ? prefs.mic_gain : 100,
    running: preview.installed,
    // 跟随 Windows 默认、默认被改成 CABLE Output 时用上一个默认的真麦克风（和 router.rs 一样）
    activeMic: preview.installed && includeMic ? (micDeviceId === "default" ? USB_MIC : micDeviceId) : null,
    error: preview.installed ? null : NOT_INSTALLED,
    windowsDefaultMic: { id: "mic", name: mic },
    windowsCommunicationsMic: { id: "mic", name: mic },
    windowsDefaultIsCable: preview.defaultIsCable,
    canRestoreDefaultMic: preview.restorable,
    ttsCanSpeak: true,
    micLevel: changer.micLevel,
    companionDucking: false,
    changer,
    wakeModelReady: true,
    channelShare: {
      enabled: false,
      active: false,
      listeningProcesses: [],
      mirrorDevice: preview.installed ? CABLE_INPUT : null,
      mirrorReady: preview.installed,
      permissionMode: "full",
    },
    attribution: ATTRIBUTION,
  };
}

/** 游戏语音的工具和入口 `game_voice.say`（插件开着时；开关由 pluginsMock 先看）。`prefs`：插件现在的设置。认不得的是 null。 */
export async function gameVoiceCall(tool: string, args: Record<string, unknown>, prefs: Prefs): Promise<PluginToolResult | null> {
  switch (tool) {
    case "game-voice.status":
      return ok(status(prefs));
    case "game-voice.install":
      await wait(400);
      preview.installed = true;
      return ok({ installed: true, needsReboot: false });
    case "game-voice.default_mic": {
      if (args.use !== "cable" && args.use !== "restore") throw new Error("use 只能是 cable 或 restore");
      if (args.use === "cable") {
        if (!preview.installed) throw new Error("没有找到 CABLE Output：先安装 VB-CABLE");
        preview.defaultIsCable = true;
        preview.restorable = true;
        return ok({ defaultMic: CABLE_OUTPUT, restorable: true });
      }
      if (!preview.restorable) throw new Error("没有记下原来的默认麦克风（Kotone 没有改过它）");
      preview.defaultIsCable = false;
      preview.restorable = false;
      return ok({ defaultMic: USB_MIC, restored: true });
    }
    case "game-voice.test":
      if (!preview.installed) throw new Error(NOT_INSTALLED);
      await wait(300);
      return ok({ ok: true, peak: 0.3, note: TEST_OK });
    case "game-voice.mics":
      return ok({ mics: [{ name: USB_MIC, isDefault: !preview.defaultIsCable }, { name: HEADSET_MIC, isDefault: false }] });
    case GAME_VOICE_SAY: {
      const text = typeof args.text === "string" ? args.text.trim() : "";
      if (!text) throw new Error("text 不能为空、不超过 200 字");
      if (!preview.installed) throw new Error(NOT_INSTALLED);
      return ok({ sent: true, durationMs: 1200 });
    }
    case "game-voice.changer_status":
      return ok(changerState());
    case "game-voice.changer_set": {
      const modeArg = typeof args.mode === "string" ? args.mode : null;
      const presetArg = typeof args.preset === "string" && args.preset in PRESET_INFO ? args.preset : null;
      const voiceIdArg = typeof args.voiceId === "string" && args.voiceId.trim() ? args.voiceId.trim() : null;
      const voiceNameArg = typeof args.voiceName === "string" && args.voiceName.trim() ? args.voiceName.trim() : null;
      const pitchArg = typeof args.pitchSemitones === "number" && Number.isFinite(args.pitchSemitones)
        ? Math.max(-12, Math.min(12, args.pitchSemitones))
        : null;
      const rmsArg = typeof args.rmsMixRate === "number" && Number.isFinite(args.rmsMixRate)
        ? Math.max(0, Math.min(1, args.rmsMixRate))
        : null;
      const silArg = typeof args.silenceThresholdDb === "number" && Number.isFinite(args.silenceThresholdDb)
        ? Math.max(-80, Math.min(-20, args.silenceThresholdDb))
        : null;
      const f0Arg = args.f0Engine === "fcpe" || args.f0Engine === "rmvpe" ? args.f0Engine : null;
      const devArg = args.device === "auto" || args.device === "cpu" ? args.device : null;

      if (voiceIdArg || voiceNameArg) {
        const q = (voiceIdArg ?? voiceNameArg ?? "").toLowerCase();
        const found = preview.rvc.voices.find((v) => v.id === voiceIdArg)
          ?? preview.rvc.voices.find((v) => v.name.toLowerCase() === q)
          ?? preview.rvc.voices.find((v) => v.name.toLowerCase().includes(q) || v.id.toLowerCase().includes(q));
        if (!found) throw new Error(`找不到 RVC 声线「${voiceIdArg ?? voiceNameArg}」`);
        preview.mode = "rvc";
        preview.rvc.activeVoiceId = found.id;
        preview.rvc.activeParams = { ...found.params };
        if (pitchArg !== null) found.params.pitchSemitones = pitchArg;
        if (rmsArg !== null) found.params.rmsMixRate = rmsArg;
        if (silArg !== null) found.params.silenceThresholdDb = silArg;
        if (f0Arg !== null) found.params.f0Engine = f0Arg;
        if (devArg !== null) found.params.device = devArg;
        preview.rvc.activeParams = { ...found.params };
      } else if (modeArg === "rvc") {
        preview.mode = "rvc";
        const target = preview.rvc.voices.find((v) => v.id === preview.rvc.activeVoiceId) ?? preview.rvc.voices[0] ?? null;
        if (target) {
          preview.rvc.activeVoiceId = target.id;
          preview.rvc.activeParams = { ...target.params };
        } else {
          preview.rvc.activeVoiceId = null;
        }
      } else if (modeArg === "off" || (!modeArg && presetArg === "off" && (!pitchArg || Math.abs(pitchArg) <= 1e-4))) {
        preview.mode = "off";
        preview.preset = "off";
        preview.pitchSemitones = 0;
      } else if (presetArg) {
        preview.preset = presetArg;
        if (pitchArg !== null) preview.pitchSemitones = pitchArg;
        preview.mode = preview.preset !== "off" || Math.abs(preview.pitchSemitones) > 1e-4 ? "dsp" : "off";
      } else if (modeArg === "dsp") {
        preview.mode = "dsp";
        if (pitchArg !== null) preview.pitchSemitones = pitchArg;
        if (preview.preset === "off" && Math.abs(preview.pitchSemitones) <= 1e-4) preview.preset = "loli";
      } else if (preview.mode === "rvc" || rmsArg !== null || silArg !== null || f0Arg !== null || devArg !== null) {
        preview.mode = "rvc";
        if (pitchArg !== null) preview.rvc.activeParams.pitchSemitones = pitchArg;
        if (rmsArg !== null) preview.rvc.activeParams.rmsMixRate = rmsArg;
        if (silArg !== null) preview.rvc.activeParams.silenceThresholdDb = silArg;
        if (f0Arg !== null) preview.rvc.activeParams.f0Engine = f0Arg;
        if (devArg !== null) preview.rvc.activeParams.device = devArg;
        const active = preview.rvc.voices.find((v) => v.id === preview.rvc.activeVoiceId);
        if (active) active.params = { ...preview.rvc.activeParams };
      } else if (pitchArg !== null) {
        preview.pitchSemitones = pitchArg;
        if (preview.mode === "off" && Math.abs(pitchArg) > 1e-4) preview.mode = "dsp";
      }

      if (typeof args.monitor === "boolean") preview.monitor = args.monitor;
      return ok(changerState());
    }
    case "game-voice.rvc_download": {
      const target = String(args.target ?? "all").toLowerCase();
      if (target === "all") {
        preview.rvc.downloadState = { status: "downloading", stage: "runtime", asset: "Microsoft.ML.OnnxRuntime.DirectML 1.20.1", completed: 1, total: 3 };
        await wait(220);
        preview.rvc.downloadState = { status: "downloading", stage: "models", asset: "vec-768-layer-12.onnx", completed: 2, total: 3 };
        await wait(220);
        preview.rvc.downloadState = { status: "downloading", stage: "models", asset: "fcpe.onnx", completed: 3, total: 3 };
        await wait(160);
        preview.rvc.runtimeReady = true;
        preview.rvc.contentvecReady = true;
        preview.rvc.fcpeReady = true;
        preview.rvc.downloadState = { status: "ready" };
        return ok({ downloading: false, completed: true, voice: null, rvc: rvcState() });
      }
      if (target === "runtime") {
        preview.rvc.runtimeReady = true;
      } else if (target === "contentvec") {
        preview.rvc.contentvecReady = true;
      } else if (target === "fcpe") {
        preview.rvc.fcpeReady = true;
      } else if (target === "rmvpe") {
        preview.rvc.rmvpeReady = true;
      } else if (target === "demo") {
        await wait(200);
        const existing = preview.rvc.voices.find((v) => v.id === "kikoto-mahiro-v2");
        const demo: MockVoice = existing ?? {
          id: "kikoto-mahiro-v2",
          name: "黄琴まひろ（开源示例 RVC v2）",
          modelPath: "data/rvc/voices/kikoto-mahiro-v2.onnx",
          sampleRate: 40000,
          description: "w-okada 开源 RVC v2 示例声线（40kHz，下载后自动校验 ONNX 签名）",
          signatureSummary: "RVC v2 · 40000 Hz · 输入(phone, phone_lengths, pitch, pitchf, ds, rnd) · 输出(audio)",
          source: "demo",
          createdAtMs: Date.now(),
          verified: true,
          params: defaultVoiceParams(),
        };
        if (!existing) preview.rvc.voices.push(demo);
        if (!preview.rvc.activeVoiceId) {
          preview.rvc.activeVoiceId = demo.id;
          preview.rvc.activeParams = { ...demo.params };
        }
        preview.rvc.downloadState = { status: "ready" };
        return ok({ downloading: false, completed: true, voice: demo, rvc: rvcState() });
      }
      preview.rvc.downloadState = { status: "ready" };
      return ok({ downloading: false, completed: true, voice: null, rvc: rvcState() });
    }
    case "game-voice.rvc_cleanup": {
      const target = String(args.target ?? "all").toLowerCase();
      if (target === "runtime" || target === "all") preview.rvc.runtimeReady = false;
      if (target === "models" || target === "all") {
        preview.rvc.contentvecReady = false;
        preview.rvc.fcpeReady = false;
        preview.rvc.rmvpeReady = false;
      }
      if (target === "all") {
        preview.rvc.voices = [];
        preview.rvc.activeVoiceId = null;
        if (preview.mode === "rvc") preview.mode = "off";
      }
      preview.rvc.downloadState = { status: "idle" };
      return ok({ cleaned: target, rvc: rvcState(), changer: changerState() });
    }
    case "game-voice.rvc_voice_import": {
      const rawPath = typeof args.path === "string" ? args.path.trim() : "";
      if (!rawPath) throw new Error("请提供本地 .onnx 模型文件路径");
      if (!rawPath.toLowerCase().endsWith(".onnx")) throw new Error("声线模型必须是 .onnx 文件");
      const file = rawPath.split(/[/\\]/).pop() ?? "voice.onnx";
      const stem = file.replace(/\.onnx$/i, "");
      const baseSlug = stem.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "rvc-voice";
      let id = baseSlug;
      let idx = 2;
      while (preview.rvc.voices.some((v) => v.id === id)) id = `${baseSlug}-${idx++}`;
      const lower = rawPath.toLowerCase();
      const sampleRate = lower.includes("48k") || lower.includes("48000") ? 48000 : lower.includes("32k") || lower.includes("32000") ? 32000 : 40000;
      const name = typeof args.name === "string" && args.name.trim() ? args.name.trim() : stem;
      const entry: MockVoice = {
        id,
        name,
        modelPath: `data/rvc/voices/${id}.onnx`,
        sampleRate,
        description: `本地导入（${file}）`,
        signatureSummary: `RVC v2 · ${sampleRate} Hz · 输入(phone, phone_lengths, pitch, pitchf, ds, rnd) · 输出(audio)`,
        source: "local",
        createdAtMs: Date.now(),
        verified: true,
        params: defaultVoiceParams(),
      };
      preview.rvc.voices.push(entry);
      if (!preview.rvc.activeVoiceId) {
        preview.rvc.activeVoiceId = entry.id;
        preview.rvc.activeParams = { ...entry.params };
      }
      return ok({ voice: entry, rvc: rvcState() });
    }
    case "game-voice.rvc_voice_rename": {
      const id = String(args.id ?? "");
      const name = String(args.name ?? "").trim();
      if (!name) throw new Error("声线名称不能为空");
      const entry = preview.rvc.voices.find((v) => v.id === id);
      if (!entry) throw new Error(`找不到声线「${id}」`);
      entry.name = name;
      return ok({ voice: entry, rvc: rvcState() });
    }
    case "game-voice.rvc_voice_delete": {
      const id = String(args.id ?? "");
      const idx = preview.rvc.voices.findIndex((v) => v.id === id);
      if (idx < 0) throw new Error(`找不到声线「${id}」`);
      preview.rvc.voices.splice(idx, 1);
      if (preview.rvc.activeVoiceId === id) preview.rvc.activeVoiceId = null;
      return ok({ deleted: id, rvc: rvcState() });
    }
    case "game-voice.rvc_voice_update": {
      const id = String(args.id ?? "");
      const entry = preview.rvc.voices.find((v) => v.id === id);
      if (!entry) throw new Error(`找不到声线「${id}」`);
      if (typeof args.pitchSemitones === "number") entry.params.pitchSemitones = Math.max(-12, Math.min(12, args.pitchSemitones));
      if (typeof args.rmsMixRate === "number") entry.params.rmsMixRate = Math.max(0, Math.min(1, args.rmsMixRate));
      if (typeof args.silenceThresholdDb === "number") entry.params.silenceThresholdDb = Math.max(-80, Math.min(-20, args.silenceThresholdDb));
      if (args.f0Engine === "fcpe" || args.f0Engine === "rmvpe") entry.params.f0Engine = args.f0Engine;
      if (args.device === "auto" || args.device === "cpu") entry.params.device = args.device;
      if (preview.rvc.activeVoiceId === id) preview.rvc.activeParams = { ...entry.params };
      return ok({ voice: entry, rvc: rvcState(), changer: changerState() });
    }
    default:
      return null;
  }
}

/** 预览里“试说一句”经入口说过的话（测试看）：`window.__kotoneGameVoiceSaid`。 */
const saidLines: string[] = typeof window !== "undefined"
  ? ((window as unknown as { __kotoneGameVoiceSaid?: string[] }).__kotoneGameVoiceSaid ??= [])
  : [];

/** 页面跑插件带的一条自动化（后端 `automation::grants::page_run`，开关、实例开没开由 pluginsMock 先看）：“试说一句”经入口说一句
 * （参数 `text`，没改过是默认那句）；别的不在页面上跑。 */
export async function gameVoiceRunAutomation(automation: string, values: Record<string, unknown>, prefs: Prefs): Promise<PluginToolResult> {
  if (automation !== "try-say") throw new Error(`game-voice.${automation} 不在页面上跑`);
  const text = typeof values.text === "string" && values.text.trim() ? values.text : TRY_SAY_TEXT;
  try {
    await gameVoiceCall(GAME_VOICE_SAY, { text }, prefs);
    saidLines.push(text);
  } catch {
    // 跑起来以后没说成：和后端一样记在这一次的运行记录里，页面拿到的是“安排好了”
  }
  return { content: { status: "ok", text: JSON.stringify({ runId: `preview-${saidLines.length}`, status: "running" }) } };
}
// i18n-ignore-end
