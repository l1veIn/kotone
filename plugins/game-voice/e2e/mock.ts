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
    { name: "game-voice.cleanup", title: "改回默认麦克风" },
  ],
  oldPages: { "ui://kotone/game-voice/home": HOME_PAGE, "ui://kotone/game-voice/said": SAID_CARD },
};

const EVERYONE: PluginVisibility[] = ["model", "app"];
export const gameVoiceTools: { name: string; needs: string[]; visibility: PluginVisibility[]; page: string | null }[] = [
  ...["status", "install", "default_mic", "test", "changer_set", "changer_status"].map((n) => ({ name: `game-voice.${n}`, needs: [], visibility: EVERYONE, page: null })),
  { name: "game-voice.say", needs: [], visibility: ["model"] as PluginVisibility[], page: null },
  { name: "game-voice.mics", needs: [], visibility: ["app"], page: null },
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
      { key: key("changer_preset"), kind: "enum", label: "变声预设", description: "实时变声效果：off 原声（关闭）、loli 萝莉（升调）、uncle 大叔（降调）、robot 机器人、radio 无线电、ethereal 空灵混响", default: "off", options: ["off", "loli", "uncle", "robot", "radio", "ethereal"], required: false, common: true, tags: ["变声", "音效"] },
      { key: key("changer_pitch"), kind: "number", label: "音高微调（半音）", description: "在预设基础上额外微调音高，范围 -12 到 +12 半音（0 = 不微调）", default: 0, min: -12, max: 12, required: false, common: true, tags: ["变声", "音高"] },
      { key: key("changer_monitor"), kind: "boolean", label: "本地耳返试听", description: "把变声后的麦克风声音同时送到默认播放设备试听（建议佩戴耳机，以免公放形成回环啸叫）", default: false, required: false, common: true, tags: ["变声", "耳返"] },
    ],
    values: { include_mic: true, mic_device: "default", mic_gain: 100, changer_preset: "off", changer_pitch: 0, changer_monitor: false },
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
const preview = { installed: false, defaultIsCable: false, restorable: false, preset: "off", pitchSemitones: 0, monitor: false };

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const ok = (data: unknown): PluginToolResult =>
  ({ content: { status: "ok", text: JSON.stringify(data) }, structuredContent: data as Record<string, unknown> });

type Prefs = { include_mic?: unknown; mic_device?: unknown; mic_gain?: unknown; changer_preset?: unknown; changer_pitch?: unknown; changer_monitor?: unknown };

function changerState(): Record<string, unknown> {
  const meta = PRESET_INFO[preview.preset] ?? PRESET_INFO.off;
  const effective = Math.max(-12, Math.min(12, meta.baseSemitones + preview.pitchSemitones));
  return {
    enabled: preview.preset !== "off" || Math.abs(preview.pitchSemitones) > 1e-4,
    preset: preview.preset,
    presetLabel: meta.label,
    pitchSemitones: preview.pitchSemitones,
    effectiveSemitones: effective,
    monitor: preview.monitor,
    micLevel: preview.installed ? 0.25 : 0,
    companionDucking: false,
    presets: Object.entries(PRESET_INFO).map(([id, v]) => ({ id, label: v.label, baseSemitones: v.baseSemitones })),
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
      if (typeof args.preset === "string" && args.preset in PRESET_INFO) preview.preset = args.preset;
      if (typeof args.pitchSemitones === "number" && Number.isFinite(args.pitchSemitones)) {
        preview.pitchSemitones = Math.max(-12, Math.min(12, args.pitchSemitones));
      }
      if (typeof args.monitor === "boolean") preview.monitor = args.monitor;
      return ok(changerState());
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
