// 跳到某个设置的位置（聊天里的工具卡片“琴音改了 xxx → 去看看”）。
// 位置用设置说明（crates/kotone-core/src/config/foundation.rs）里的写法：
// 「琴音 → 唤醒 → 呼叫键」「设置 → 模型 → 语音识别」「聊天页 → 她用的模型」……
// 旧版本写进对话里的位置（「琴音 → 设置 → 呼叫」「设置 → 其他热键」「设置 → 怎么叫她」等）也认，跳到它们的新位置（ADR 028）。
// 设置窗口（Settings.svelte）订阅这里的请求并切页面 / 分页 / 滚到分组。
import { writable } from "svelte/store";
import { m } from "../paraglide/messages.js";
import { MARKET_MIGRATIONS } from "../pluginMigrations";

/**
 * 角色页（左侧栏「游戏陪玩」里她的那一项）的分页：聊天，角色 · 记忆 · 技能，以及从「设置」搬来的
 * 唤醒（`call`）· 交互（`reply`）· 权限 · 用量（交接第十一节第 8 条，2026-11-25）。分页 ID 沿用原来设置里的。
 */
export type CompanionSection = "call" | "reply" | "permissions" | "usage";
export type AssistantSection = "chat" | "identity" | "memory" | "skills" | CompanionSection;

export const COMPANION_SECTIONS: readonly CompanionSection[] = ["call", "reply", "permissions", "usage"];
export function isCompanionSection(value: string): value is CompanionSection {
  return (COMPANION_SECTIONS as readonly string[]).includes(value);
}

/** 聊天页输入框旁的“她用的模型”菜单（原「设置 → 她怎么回答 → 她用的模型」）。 */
export const CHAT_MODEL_ANCHOR = "chat-model";

export type AutomationTab = "overview" | "rules" | "activity";

export type PageTarget =
  | { page: "automation"; tab?: AutomationTab; anchor?: string }
  | { page: "game" | "about"; anchor?: string }
  /** 左侧栏的“全部页面”（排顺序、显示 / 隐藏；ADR 034 第六节）。 */
  | { page: "sidebar-pages" }
  /** 角色页的一个分页；`anchor` 是分页里的分组（聊天页上是 `chat-model`：打开选模型的菜单）。 */
  | { page: "assistant"; section: AssistantSection; anchor?: string }
  /** 「设置」的一页。旧的 `call` / `reply` / `usage` 也还认：落到角色页（见 normalizeTarget）；`permissions` 是「设置 → 权限」
   *  （ADR 059 第 3 期从角色页挪回来）。 */
  | { page: "advanced"; tab: string; anchor?: string }
  /** 左侧栏的「插件」：每个插件一张卡片（ADR 038）。 */
  | { page: "plugins" }
  /** 一个插件的 App（从「插件」的卡片点开）；`params` 是打开在 App 的哪里（插件自己认）。 */
  | { page: "plugin"; id: string; params?: Record<string, unknown> }
  /** 填 Key 的引导。 */
  | { page: "setup-key" };

/** 左侧栏的“全部页面”开着（侧栏的“⋯”、聊天里“去看看：左侧栏 → ⋯”）。 */
export const sidebarPagesOpen = writable(false);

/** 「设置」的分页（页面 ID 不变）。 */
export const ADVANCED_TABS: Record<string, string> = {
  // i18n-ignore-start：设置位置的词：要和后端 config/foundation.rs（设置说明表）写的位置一字不差（玩家点“去看看”时据此跳转），不是界面文字
  "模型": "models", "API 连接": "connections", "声音": "sound", "调参": "tuning", "外观": "appearance", "聊天": "chat", "系统": "system",
  "浏览器": "browser", "热键": "hotkeys",
  // 「设置 → 权限」（ADR 059 第 3 期：权限只有一张表）
  "权限": "permissions",
  // 旧写法：「音效」；陪玩那一排（「设置 → 怎么叫她 / 她怎么回答 / 用量」）搬进了角色页，normalizeTarget 落过去
  "音效": "sound", "怎么叫她": "call", "她怎么回答": "reply", "用量": "usage",
};

/** 分页里的分组锚点（第三段）。 */
const ADVANCED_ANCHORS: Record<string, Record<string, string>> = {
  models: { "语音识别": "models-asr", "文字识别": "models-ocr", "语音合成": "models-tts", "联网搜索": "models-search" },
  chat: { "聊天流": "chat-stream-settings", "悬浮窗": "bubble-settings", "气泡": "bubble-settings" },
  system: { "停下": "system-stop" },
};

/** 角色页的唤醒、交互里的分组锚点（第三段）。“她用的模型”搬到了聊天页输入框旁（`chat-model`）。 */
const COMPANION_ANCHORS: Record<string, Record<string, string>> = {
  call: { "呼叫键": "settings-call-hotkey", "语音唤醒": "settings-call-wake", "快捷指令": "companion-title", "通话": "settings-call-hotkey" },
  reply: {
    "悬浮窗": "settings-reply-bubble", "声音与弹幕": "settings-reply-output", "回答方式": "settings-reply-output",
    "她用的模型": CHAT_MODEL_ANCHOR,
    // 旧写法（以前的小节名；以前的对话里还引用着）：气泡、推送、消息提示都并进了悬浮窗（ADR 043 D6）
    "气泡": "settings-reply-bubble", "推送": "settings-reply-bubble", "消息提示": "settings-reply-bubble",
    "AI 连接": CHAT_MODEL_ANCHOR, "对话气泡": "settings-reply-bubble", "自动卡片": "settings-reply-bubble",
  },
};
/** 原来「设置 → 她怎么回答」里“她用的模型”那一组的锚点（旧的跳转请求里还有）。 */
const OLD_MODEL_ANCHOR = "settings-reply-ai";
/** 原来「琴音 → 交互」里悬浮窗那一组的锚点：现已搬至「设置 → 聊天」。 */
const OLD_BUBBLE_ANCHOR = "settings-reply-bubble";

/** 角色页的分页 + 分组；她用的模型落到聊天页，悬浮窗落到「设置 → 聊天」。 */
export function companionTarget(section: CompanionSection, anchor?: string): PageTarget {
  if (anchor === CHAT_MODEL_ANCHOR || anchor === OLD_MODEL_ANCHOR) return { page: "assistant", section: "chat", anchor: CHAT_MODEL_ANCHOR };
  if (anchor === OLD_BUBBLE_ANCHOR) return { page: "advanced", tab: "chat", anchor: "bubble-settings" };
  return { page: "assistant", section, ...(anchor ? { anchor } : {}) };
}

/**
 * 旧的页面目标落到新位置：「设置」里原来的 call / reply / permissions / usage（`ui.open ui://kotone/settings/call`、
 * 旧对话里的“去看看”、各处的“去设置”）→ 角色页的同名分页。所有跳转（openTarget、openLocation）都经过这里。
 */
export function normalizeTarget(target: PageTarget): PageTarget {
  // `permissions` 现在就是「设置 → 权限」（ADR 059 第 3 期），不再落到角色页
  if (target.page === "advanced" && target.tab !== "permissions" && isCompanionSection(target.tab)) return companionTarget(target.tab, target.anchor);
  return target;
}

/** 语音识别归本体（交接第十一节第 6 条）：换模型、启动 / 停止、启动热键、自动启动都在「设置 → 模型 → 语音识别」。
 * 旧位置「语音输入 → 输入 → 语音识别」（以前的对话里引用着）也跳到这里。 */
const ASR_SETTINGS: PageTarget = { page: "advanced", tab: "models", anchor: "models-asr" };

/** 角色页的分页（「琴音 → 唤醒」）。“她是谁”是“角色”的旧名；“怎么叫她”“她怎么回答”是唤醒、交互在「设置」里时的旧名。 */
const ROLE_TABS: Record<string, AssistantSection> = {
  "她是谁": "identity", "角色": "identity", "记忆": "memory", "技能": "skills", "聊天": "chat",
  "唤醒": "call", "交互": "reply", "权限": "permissions", "用量": "usage",
  "怎么叫她": "call", "她怎么回答": "reply",
};

/** 旧版「琴音 → 设置 → 分组」/「琴音 → 交流」：现在的位置（角色页的分页；她用的模型在聊天页）。 */
const OLD_COMPANION_GROUPS: Record<string, { tab: CompanionSection; anchor?: string }> = {
  "她用的模型": { tab: "reply", anchor: CHAT_MODEL_ANCHOR },
  "AI 连接": { tab: "reply", anchor: CHAT_MODEL_ANCHOR },
  "呼叫": { tab: "call", anchor: "settings-call-hotkey" },
  "语音唤醒": { tab: "call", anchor: "settings-call-wake" },
  "快捷指令": { tab: "call", anchor: "companion-title" },
  "回答": { tab: "reply", anchor: "settings-reply-output" },
  "回答方式": { tab: "reply", anchor: "settings-reply-output" },
  "气泡": { tab: "reply", anchor: "settings-reply-bubble" },
  "对话气泡": { tab: "reply", anchor: "settings-reply-bubble" },
  "弹幕": { tab: "reply", anchor: "settings-reply-output" },
  "权限": { tab: "permissions" },
  "用量": { tab: "usage" },
};

/** 插件的中文名 → 插件 id（「插件 → 英雄联盟」）：名字照插件的清单（plugin.toml 的 name）。
 * 改过名的插件，旧名字（以前的对话里引用着）也认：「音乐」→「网易云音乐」（交接第十一节第 7 条，id 还是 music）。 */
const PLUGIN_NAMES: Record<string, string> = {
  ...Object.fromEntries(MARKET_MIGRATIONS.map(({ oldName, id }) => [oldName, id])),
  "音乐": "music",
  // 游戏语音的文字第 4 步 3c 起在插件自己的 messages/en.json 里（中文是键，没有 zh-CN.json 了，ADR 068），名字照清单写在这里（新名“开黑语音”和旧名“游戏语音”都认）
  "开黑语音": "game-voice",
  "游戏语音": "game-voice",
  "语音输入法": "voice-input",
  "语音输入": "voice-input",
  // 网易云音乐同样（第 4 步 4b 起没有 zh-CN.json）
  "网易云音乐": "music",
  // 同传同样（第 4 步 6b 起插件自己的文案是中文作键的 messages/en.json；6c 删了外壳里旧的 plugin_interpreter_*）
  "同传": "interpreter",
  // 别的插件（第 4 步 8e 起英雄联盟也是：插件的文字都是中文作键的 messages/en.json，没有 zh-CN.json 了）：名字照清单 plugin.toml
  // 开头那一行 `name = "…"`，构建时读好注入（vite.config.ts 的 pluginNames：只带名字，不把整份清单打进主界面，8e 审查）
  ...__PLUGIN_NAMES__,
};

// 「提醒助手」退掉了（ADR 052）：提醒在「自动化」里，旧写法跳到那里
const PAGES: Record<string, "automation" | "game" | "about"> = {
  "自动化": "automation", "游戏库": "game", "游戏列表": "game", "游戏": "game", "游戏适配": "game", "关于": "about", "提醒助手": "automation",
};

/** 旧版「设置 → 其他热键」里的热键现在分散在几处（「设置 → 热键」一页列出全部，ADR 040）；按第三段（热键名）分，认不出就去「设置 → 热键」。 */
function oldHotkeysTarget(name: string | undefined): PageTarget {
  if (name && /启动|停止 Kotone|本地语音识别/.test(name) && !/自动化|停下/.test(name)) return ASR_SETTINGS;
  if (name && /自动化|停下/.test(name)) return { page: "advanced", tab: "system", anchor: "system-stop" };
  return { page: "advanced", tab: "hotkeys" };
}

/** 「语音输入 → …」「插件 → 语音输入 → …」（以前的对话里引用着）：语音输入是插件了（ADR 070 第 1 期），落到「插件」里它的页面
 * （识别记录、文字处理两页）；写着“设置”的（以前的「语音输入 → 设置」、文字处理的流程）落到它的设置。里面的“语音识别”归本体，
 * 还跳到「设置 → 模型 → 语音识别」。 */
function voiceInputTarget(parts: string[]): PageTarget {
  if (parts.includes("语音识别")) return ASR_SETTINGS;
  const settings = parts.some((part) => part === "设置" || part === "流程" || part === "管理流程");
  return settings ? { page: "plugin", id: "voice-input", params: { view: "settings" } } : { page: "plugin", id: "voice-input" };
}

function parseOne(where: string): PageTarget | null {
  const parts = where.split("→").map((part) => part.trim()).filter(Boolean);
  const [first, second, third] = parts;
  if (!first) return null;
  // 游戏语音搬进了插件（ADR 038 第 4 步）：旧位置「设置 → 她怎么回答 → 游戏语音」「琴音 → 设置 → 游戏语音」跳到插件页
  if ((third === "游戏语音" || third === "开黑语音") && (second === "她怎么回答" || second === "设置")) return { page: "plugin", id: "game-voice" };
  // 音乐页成了放歌插件的页面（ADR 038 第 4 步）：旧位置「音乐」跳到插件页
  if (first === "音乐") return { page: "plugin", id: "music" };
  if (first === "琴音" || first === "琴音陪玩" || first === "角色") {
    if (second === "设置") {
      const group = third ? OLD_COMPANION_GROUPS[third] : undefined;
      return companionTarget(group?.tab ?? "call", group?.anchor);
    }
    if (second === "交流") return companionTarget("call", "settings-call-hotkey");
    // 「琴音 → 唤醒 → 呼叫键」「琴音 → 交互 → 悬浮窗」「琴音 → 记忆」
    const section = ROLE_TABS[second ?? "角色"] ?? "identity";
    if (isCompanionSection(section)) return companionTarget(section, third ? COMPANION_ANCHORS[section]?.[third] : undefined);
    return { page: "assistant", section };
  }
  // 「聊天页 → 她用的模型」：输入框旁的模型菜单（2026-11-25 从「设置 → 她怎么回答」搬回来）
  if (first === "聊天页" || first === "聊天") {
    return second ? { page: "assistant", section: "chat", anchor: CHAT_MODEL_ANCHOR } : { page: "assistant", section: "chat" };
  }
  // 「左侧栏 → ⋯」= 全部页面（ADR 034）
  if (first === "左侧栏" || first === "侧边栏") return { page: "sidebar-pages" };
  // 「插件 → 英雄联盟」= 插件的 App；只写「插件」= 左侧栏的「插件」（ADR 038）
  if (first === "插件") {
    // 「插件 → 英雄联盟 / 游戏语音」：取第一个认得出的
    // 「插件 → 语音输入 → …」：语音输入又是插件了（ADR 070），见下面的 voiceInputTarget
    if (second === "语音输入" || second === "语音输入法") return voiceInputTarget(parts);
    const id = second?.split("/").map((name) => PLUGIN_NAMES[name.trim()]).find(Boolean);
    return id ? { page: "plugin", id } : { page: "plugins" };
  }
  if (first === "设置") {
    if (second === "其他热键") return oldHotkeysTarget(third);
    // 旧位置「设置 → 插件（→ 英雄联盟）」：插件搬到了左侧栏的「插件」（ADR 038）
    if (second === "插件") {
      const id = third?.split("/").map((name) => PLUGIN_NAMES[name.trim()]).find(Boolean);
      return id ? { page: "plugin", id } : { page: "plugins" };
    }
    // 旧位置「设置 → 权限 → 放歌」（浏览器放歌时选网站的地方）：放歌现在在放歌插件的音乐页（ADR 034、038）
    if (second === "权限" && third === "放歌") return { page: "plugin", id: "music" };
    const tab = ADVANCED_TABS[second ?? "系统"] ?? "system";
    // 旧位置「设置 → 怎么叫她 / 她怎么回答 / 用量」：角色页的唤醒 / 交互 / 用量（「设置 → 权限」就是那一张权限表，ADR 059 第 3 期）
    if (tab !== "permissions" && isCompanionSection(tab)) return companionTarget(tab, third ? COMPANION_ANCHORS[tab]?.[third] : undefined);
    return { page: "advanced", tab, anchor: third ? ADVANCED_ANCHORS[tab]?.[third] : undefined };
  }
  if (first === "语音输入" || first === "语音输入法") return voiceInputTarget(parts);
  // 原来的「通用」随 ADR 056 删掉了：只有里面的“语音识别”（归本体）还跳到「设置 → 模型 → 语音识别」
  if (first === "通用") return parts.includes("语音识别") ? ASR_SETTINGS : null;
  if (first === "自动化" || first === "提醒助手") {
    if (!second) return { page: "automation" };
    if (second === "概览") return { page: "automation", tab: "overview" };
    if (second === "最近活动" || second === "活动") return { page: "automation", tab: "activity" };
    if (second === "触发规则" || second === "规则" || second === "程序库") {
      return { page: "automation", tab: "rules", ...(third ? { anchor: third } : {}) };
    }
    return { page: "automation", tab: "rules", anchor: second };
  }
  const page = PAGES[first];
  return page ? { page } : null;
}

/** 设置说明里的位置 → 页面目标；认不出返回 null。「A，或 B」只取第一个认得出的。 */
export function parseLocation(where: string): PageTarget | null {
  for (const option of where.split(/，或|,\s*或|；或/)) {
    const target = parseOne(option);
    if (target) return target;
  }
  return null;
}

/** 改了东西、但结果里没有 effects.locations 的工具：按工具名给“改了什么、在哪”。只读的工具不给。 */
const TOOL_LOCATIONS: Record<string, [string, string]> = {
  "models.activate": [m.shell_nav_changed_models(), "设置 → 模型"],
  "models.download": [m.shell_nav_changed_models(), "设置 → 模型"],
  "models.delete": [m.shell_nav_changed_models(), "设置 → 模型"],
  "models.dir.set": [m.shell_nav_changed_models_dir(), "设置 → 模型"],
  "speech.model.download": [m.shell_nav_changed_tts_model(), "琴音 → 交互 → 声音与弹幕"],
  "connections.upsert": [m.shell_nav_changed_connections(), "设置 → API 连接"],
  "connections.delete": [m.shell_nav_changed_connections(), "设置 → API 连接"],
  "connections.request_key": [m.shell_nav_changed_connections(), "设置 → API 连接"],
  "game-voice.install": [m.shell_nav_changed_voice_chat(), "插件 → 开黑语音"],
  "game-voice.default_mic": [m.shell_nav_changed_default_mic(), "插件 → 开黑语音"],
  "wake.model.download": [m.shell_nav_changed_wake_model(), "琴音 → 唤醒 → 语音唤醒"],
  "skill.manage": [m.shell_nav_changed_skills(), "琴音 → 技能"],
  "memory": [m.shell_nav_changed_memory(), "琴音 → 记忆"],
  "soul.write": [m.shell_nav_changed_soul(), "琴音 → 角色"],
  "automation.save": [m.shell_nav_changed_automation(), "自动化"],
  "radial.set_slot": [m.shell_nav_changed_radial(), "设置 → 热键"],
  "radial.clear_slot": [m.shell_nav_changed_radial(), "设置 → 热键"],
};

/** 一次完成的工具调用改了哪些设置、在界面上的哪里（聊天里显示成可点的链接）。 */
export function changedLocations(tool: string, content: string | null | undefined, args?: string): { label: string; page: string }[] {
  // 换 / 下载模型：按类别说清是哪种模型
  if (tool.startsWith("models.") && tool !== "models.list") {
    let category = "";
    try { category = String((JSON.parse(args ?? "{}") as { category?: string }).category ?? ""); } catch { category = ""; }
    const kind = ({ asr: "语音识别", ocr: "文字识别", tts: "语音合成", search: "联网搜索" } as Record<string, string>)[category];
    const label = ({
      asr: m.shell_nav_changed_asr_model(), ocr: m.shell_nav_changed_ocr_model(),
      tts: m.shell_nav_changed_tts_model(), search: m.shell_nav_changed_search(),
    } as Record<string, string>)[category];
    if (kind && label) return [{ label, page: `设置 → 模型 → ${kind}` }];
  // i18n-ignore-end
  }
  let parsed: unknown = null;
  try { parsed = content ? JSON.parse(content) : null; } catch { parsed = null; }
  const locations = (parsed as { effects?: { locations?: { label: string; page: string }[] } } | null)?.effects?.locations;
  if (Array.isArray(locations) && locations.length) return locations.filter((l) => parseLocation(l.page));
  const known = TOOL_LOCATIONS[tool];
  return known ? [{ label: known[0], page: known[1] }] : [];
}

export const navigationRequest = writable<{ target: PageTarget; n: number } | null>(null);
let counter = 0;

export function openLocation(where: string): boolean {
  const target = parseLocation(where);
  if (!target) return false;
  navigationRequest.set({ target, n: ++counter });
  return true;
}

/** 直接打开某个页面目标（侧栏以外的入口：聊天页的“去设置”、`ui.open` 等）。旧目标落到新位置。 */
export function openTarget(target: PageTarget) {
  navigationRequest.set({ target: normalizeTarget(target), n: ++counter });
}
