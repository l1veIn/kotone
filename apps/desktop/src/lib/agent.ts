// 内置琴音 Agent（ADR 014 / 015）：对话、事件与权限询问。
// 事件按 ACP 的会话更新设计（消息片段、思考片段、工具调用及状态、权限请求）。
// 后端：apps/desktop/src-tauri/src/companion/agent/mod.rs。浏览器预览只展示示例对话，不调用任何 AI。
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { isTauri } from "./ipc";
import { m } from "./paraglide/messages.js";
import { PREVIEW_PLUGIN_USAGE, previewPluginMessages } from "./ipc/pluginsMock";

export interface ToolCall { id: string; name: string; arguments: string }
/** 插件工具结果里给界面的那份（照 MCP Apps：structuredContent + 页面地址）。 */
export interface ToolDisplay { structuredContent?: unknown; ui: { uri: string; params?: Record<string, unknown> | null } }
/** `cachedInputTokens`：输入里命中服务商前缀缓存的部分；`cost` + `currency`：按 Kotone 价格表估的费用（DeepSeek 用人民币）。 */
export interface TokenUsage { inputTokens?: number; outputTokens?: number; cachedInputTokens?: number; reasoningTokens?: number; costUsd?: number; cost?: number; currency?: string }
export type Attachment =
  | { kind: "data"; label: string; text: string }
  | { kind: "image"; label: string; mime: string; data?: string };

export type AgentMessage =
  | { role: "user"; text: string; attachments?: Attachment[]; source?: string; atMs: number; context?: string }
  | { role: "assistant"; text: string; toolCalls?: ToolCall[]; reasoning?: string; usage?: TokenUsage; atMs: number }
  /** `display`：插件工具带页面的结果（ADR 038，照 MCP Apps）——给页面的数据和用哪个页面，只给界面，她看不到。 */
  /** `background`：这次调用超过 3 秒转到了后台（ADR 029 §一），Kotone 设的标记；`content` 是“在做”和后台那件事的名字。 */
  | { role: "tool"; callId: string; name: string; content: string; isError: boolean; untrusted: boolean; atMs: number; display?: ToolDisplay; background?: boolean }
  /** `compaction`：上下文压缩的检查点（摘要）；它之前的消息不再发给模型。 */
  /** `recap`：对局复盘的正文（`text` 是标题），只给玩家看。 */
  /** `push`：推送（ADR 043 D3），插件不叫她、自己发进聊天的一条（卡片 / 一行 / 语音）；只给界面。 */
  /** `card`：旧的自动卡片（ADR 039 D3，rc.9 及以前写的），只读旧的，照样画成卡片。 */
  | { role: "notice"; text: string; atMs: number; compaction?: string; usage?: TokenUsage; recap?: string; card?: AutoCardInfo; push?: PushRecord };

/** 旧的自动卡片（ADR 039 D3，rc.9 写在 Notice 的 `card` 里）。新的推送见 `PushRecord`。 */
export interface AutoCardInfo {
  plugin: string;
  pluginName: string;
  key: string;
  title: string;
  popup?: string;
  ui: ToolDisplay["ui"];
  structuredContent?: unknown;
}

/** 一行里一格的好坏（界面上的颜色）。 */
export type PushTone = "good" | "ok" | "bad";
export interface PushCell { text: string; tone?: PushTone }
/**
 * 卡片那条（后端 `kotone_core::output::card::Post::record`）：Notice 的 `push`（键名是存盘格式，以前插件的推送 ADR 043 D3 起的名字，
 * 不改）。谁放的（`plugin` / `pluginName`）、哪个自动化（`trigger`；`title` 是名字）、`key`（同一个 `plugin:key` 再放一次就是更新，
 * 原地重画；带提醒的挪到最后）；卡片 / 一行至少一样：`card` 和工具结果的 `display` 同一个形状（聊天里用同一个卡片组件）。
 * `voice` / `said`：以前插件推送的语音（几个说法、这次说的那句），只有旧对话里有，照样画。
 */
export interface PushRecord {
  plugin: string;
  pluginName: string;
  trigger: string;
  title: string;
  key: string;
  card?: { title: string; ui: ToolDisplay["ui"]; structuredContent?: unknown };
  line?: { cells: PushCell[] };
  voice?: string[];
  said?: string;
  /** 卡片的一句摘要（ADR 061 / 066）：悬浮窗、游戏里显示它（走插件桥的插件的卡片不在那里放页面）。有才写。 */
  summary?: string;
  /** 带页面的卡片的好坏（第 11b 期，`card` 的 `tone`）：摘要和卡片边上按它上色。带了才写；一行字的好坏在格里（`PushCell.tone`）。 */
  tone?: PushTone;
  /** 更新过才有。 */
  updatedAtMs?: number;
  /** 配置改动的回执（ADR 073 第 2 期，插件 id 是 `config`）：聊天里画成摘要 + 「撤销」，撤销以后原地变成“已撤销”。 */
  receipt?: ConfigReceipt;
}

/** 谁改的、谁撤销的（后端的 `Caller`）。 */
export type ConfigCaller =
  | { kind: "player" | "kotone" }
  | { kind: "companion"; background?: boolean }
  | { kind: "automation"; id: string }
  | { kind: "plugin"; id: string }
  | { kind: "externalAgent"; name: string; connection?: string | null };

/** 配置改动的回执（后端 `companion/agent/cards.rs` 的 `config_receipt_push`）。 */
export interface ConfigReceipt {
  changeId: string;
  by: ConfigCaller;
  /** 自动化、插件的名字（`by` 是这两种时后端带上；找不到名字是 id）。 */
  byName?: string | null;
  items: { key: string; label: string; before: unknown; after: unknown }[];
  /** 一句话：“把低紧急度提醒合并等待 300 → 800 毫秒”。 */
  summary: string;
  reason: string;
  /** 这次本身是撤销哪一次。 */
  reverts?: string | null;
  state: "applied" | "reverted";
  undoneBy?: ConfigCaller | null;
  undoneByName?: string | null;
  undoneChangeId?: string | null;
}

/** 回执上的「撤销」：玩家撤销那一次修改（后端 `config_undo` = 玩家调 `config.revert{change_id}`），回执原地更新成“已撤销”。 */
export async function configUndo(changeId: string): Promise<unknown> {
  if (!isTauri) throw new Error(PREVIEW_ERROR);
  return invoke("config_undo", { changeId });
}
/**
 * 推送的界面事件（`kotone://push`，后端 `agent/cards.rs` 的 `emit_push`）：聊天页和悬浮窗都听。
 * `posted`：这个 key 第一次推；`updated`：原地换掉同一个 `plugin:key` 的那条（位置不动、时间不变，哪里都不滚过去）；
 * `moved`：带“要提醒”的更新（ADR 043 D5 修订）——从原处拿掉同一个 `plugin:key` 的那条，这条（时间是挪的那一刻）放在最后；
 * `held` = 还没记进对话（她在忙），界面照样马上显示；`alert` = 带“要提醒”的更新（悬浮窗再弹一次；`moved` 总是 true）。
 * `done`：这条推送结束了（悬浮窗收起那一行，聊天里留着）。
 */
export type PushEvent =
  | { kind: "posted" | "updated" | "moved"; conversationId: string; plugin: string; trigger: string; key: string; held: boolean; alert: boolean; message: AgentMessage }
  | { kind: "done"; plugin: string; trigger: string; key: string };

/** 聊天里画推送用的样子：新的推送照原样；旧的自动卡片换成一条只有卡片的推送。不是推送时 null。 */
export function pushOf(message: AgentMessage): PushRecord | null {
  if (message.role !== "notice") return null;
  if (message.push) return message.push;
  const card = message.card;
  if (!card) return null;
  return {
    plugin: card.plugin, pluginName: card.pluginName, trigger: "", title: card.title, key: card.key,
    card: { title: card.title, ui: card.ui, structuredContent: card.structuredContent },
  };
}
/** 推送的标识：插件 + key（同一个标识再推一次就是更新）。不是推送时 null。 */
export function pushId(message: AgentMessage): string | null {
  const push = pushOf(message);
  return push ? `${push.plugin}:${push.key.trim()}` : null;
}
/** 推送给她的那一句（来源 `auto-card` 的用户消息；名字是只有自动卡片时起的，存盘的值不改）：界面不显示。 */
export const PUSH_NOTE_SOURCE = "auto-card";

/**
 * 交给后台做的事（ADR 029 第三节）：主会话用 `agent.start` 派出去，玩家只看到主会话里的一张卡片。
 * `waiting` = 在等玩家确认（`question` 是问的那句话）。
 */
export type SubagentStatus = "running" | "waiting" | "done" | "failed" | "stopped" | "interrupted";
export interface SubagentInfo {
  name: string;
  label: string;
  /** 它做事过程的那段隐藏对话。 */
  conversationId: string;
  status: SubagentStatus;
  /** done / failed 时的总结。 */
  summary?: string;
  startedAtMs: number;
  updatedAtMs: number;
  /** 已经做了几步。 */
  steps: number;
  question?: string;
  /** 不是派出去的，而是主会话的一个工具超过 3 秒转到后台接着做的（工具名，ADR 029 §一）：标题照工具卡片的叫法。 */
  tool?: string;
}
/**
 * 主会话里这一行工具超过 3 秒转到了后台（ADR 029 §一）：后台那件事的名字。只认工具消息上 Kotone 设的标记
 * `background`，不看结果长什么样——第三方工具正好返回 `{"background": true, "name": …}` 也不算（不然它会画成后台卡片，
 * 停止按钮会停掉真的后台任务）。名字在 Kotone 写的结果里。
 */
export function movedTaskName(tool: { background?: boolean; content: string | null | undefined }): string | null {
  if (tool.background !== true) return null;
  try {
    const value = JSON.parse(tool.content ?? "");
    return value && typeof value.name === "string" ? value.name : null;
  } catch { return null; }
}
/** 卡片上的确认按钮（`agent_subagent_answer`）。 */
export type SubagentAnswer = "allow-once" | "allow-conversation" | "deny";

/** `parent` / `label`：后台做事的过程（ADR 029），不出现在对话列表里。`subagents`：主会话派出去的事。 */
export interface Conversation { version: number; id: string; title: string; createdAtMs: number; updatedAtMs: number; messages: AgentMessage[]; parent?: string | null; label?: string | null; subagents?: SubagentInfo[] }
export interface ConversationSummary { id: string; title: string; createdAtMs: number; updatedAtMs: number; messageCount: number; parent?: string | null }

export type StopReason = { kind: "completed" | "truncated" | "step-limit" | "time-limit" | "cancelled" } | { kind: "failed"; message: string };
export type ToolStatus = "pending" | "in_progress" | "completed" | "failed";

export type AgentEvent =
  | { kind: "step"; step: number }
  | { kind: "chunk"; text: string }
  | { kind: "thought"; text: string }
  | { kind: "toolCall"; call: ToolCall }
  | { kind: "toolCallUpdate"; callId: string; status: ToolStatus; content: string | null }
  | { kind: "appended"; message: AgentMessage }
  | { kind: "compacted"; index: number; message: AgentMessage }
  /** 空回复已丢弃、重发了同样的请求。 */
  | { kind: "discarded" }
  | { kind: "finished"; stop: StopReason; acpStopReason: string | null }
  /** 派出去的一件事有了新状态（ADR 029）：按 name 更新 `conversation.subagents`。 */
  | { kind: "subagent"; info: SubagentInfo }
  | { kind: "idle" };

export interface PermissionRequest { callId: string; tool: string; title: string; reason: string; arguments: unknown }
/** 一次询问。`external`：外部 Agent 要做的（ADR 059 第 2 期）——哪个外部 Agent、哪条连接；中间的按钮是“这次连接都允许”。 */
export interface AgentAsk { askId: string; conversationId: string; request: PermissionRequest; external?: { agent: string; connection: string } }
export type Answer = "allow-once" | "allow-for-conversation" | "deny";

export type PermissionMode = "default" | "allow-all" | "read-only";
export type PermissionRule = "allow" | "ask" | "deny";
export interface Permissions { mode: PermissionMode; rules: Record<string, PermissionRule> }
export interface AgentState {
  current: string | null;
  running: string | null;
  conversations: ConversationSummary[];
  notReadyReason: string | null;
  permissions: Permissions;
}

/** agent_tools 的一项：琴音能用的工具、默认规则与用户设的规则（null = 按默认）。 */
export interface AgentTool {
  name: string;
  group: string;
  description: string;
  sideEffects: string[];
  defaultRule: "allow" | "ask";
  rule: PermissionRule | null;
  /** 始终提供给模型的核心工具（其余经 tools.find 启用）。 */
  core: boolean;
}

export const PREVIEW_ERROR = m.chat_preview_error();

// ---------- 浏览器预览数据（只在 isTauri = false 时使用） ----------

const t0 = Date.now() - 5 * 60_000;
const previewConversation: Conversation = {
  // i18n-ignore-start：浏览器预览的示例数据（真实应用里来自后端或玩家自己的数据），不是界面文字
  version: 1, id: "c-preview", title: "帮我做一个每秒按 Q 的自动化", createdAtMs: t0, updatedAtMs: t0 + 60_000,
  messages: [
    { role: "user", text: "帮我做一个每秒按 Q 的自动化", source: "chat", atMs: t0 },
    { role: "assistant", text: "好的，我先试运行一下，确认没问题再帮你保存。", atMs: t0 + 2_000,
      reasoning: "用户想要每秒按一次 Q。先用 automation.run 试运行，确认目标窗口正确再保存。",
      toolCalls: [{ id: "call-1", name: "automation.run", arguments: '{"name":"连按Q","source":"every(1000, function() key(\\"Q\\") end)"}' }],
      usage: { inputTokens: 1830, outputTokens: 96 } },
    { role: "tool", callId: "call-1", name: "automation.run", content: '{"status":"started","id":"run-7","target":"英雄联盟 (League of Legends.exe)"}', isError: false, untrusted: false, atMs: t0 + 9_000 },
    { role: "assistant", text: "已经开始了：**每秒按一次 Q**，按 `Ctrl+Shift+F12` 可以随时停止。\n\n要我把它保存下来吗？", atMs: t0 + 11_000,
      usage: { inputTokens: 1990, outputTokens: 41 } },
    { role: "user", text: "（系统消息，不是玩家说的话：自动化「连按Q」已停止。执行记录见附件；需要的话告诉玩家结果。）", source: "automation", atMs: t0 + 53_000,
      attachments: [{ kind: "data", label: "执行记录", text: '{"id":"run-7","status":"cancelled","durationMs":42000}' }] },
    { role: "assistant", text: "连按 Q 已经停了，一共跑了 42 秒。需要的话随时叫我再开。", atMs: t0 + 55_000 },
    { role: "user", text: "再帮我写个血量低于三成就自动喝药的脚本", source: "voice", atMs: t0 + 120_000 },
    { role: "assistant", text: "", atMs: t0 + 121_000,
      toolCalls: [{ id: "call-2", name: "agent.start", arguments: '{"name":"potion","label":"写喝药脚本","task":"写一个血量低于三成自动按 1 喝药的自动化"}' }] },
    { role: "tool", callId: "call-2", name: "agent.start", content: '{"name":"potion","label":"写喝药脚本","status":"running"}', isError: false, untrusted: false, atMs: t0 + 125_000 },
    { role: "assistant", text: "交给我，写好了告诉你。", atMs: t0 + 125_500 },
    { role: "user", text: '<agent-report name="potion" label="写喝药脚本" status="done">已保存为自动化《自动喝药》。</agent-report>', source: "agent-report", atMs: t0 + 190_000 },
    { role: "assistant", text: "喝药脚本写好了，保存成了《自动喝药》，要现在打开吗？", atMs: t0 + 191_000 },
    // 插件工具带页面的结果（ADR 038）：聊天里出插件的卡片（第 4 步 9e-1 起示例在各插件的 e2e/mock.ts，本体不写游戏 id）
    ...previewPluginMessages(t0),
  ],
  subagents: [{
    name: "potion", label: "写喝药脚本", conversationId: "c-preview-potion", status: "done",
    summary: "已保存为自动化《自动喝药》。血量条低于三成时按 1，每次之间至少隔 5 秒；按 Ctrl+Shift+F12 随时停。",
    startedAtMs: t0 + 121_000, updatedAtMs: t0 + 190_000, steps: 6,
  }],
};
/** 浏览器预览里“写喝药脚本”的过程。 */
const previewTaskMessages: AgentMessage[] = [
  { role: "user", text: "<player-request>再帮我写个血量低于三成就自动喝药的脚本</player-request>\n写一个血量低于三成自动按 1 喝药的自动化", atMs: t0 + 121_000 },
  { role: "assistant", text: "先看看血量条在哪。", atMs: t0 + 126_000, toolCalls: [{ id: "p-1", name: "game.look", arguments: "{}" }] },
  { role: "tool", callId: "p-1", name: "game.look", content: '{"window":"英雄联盟","found":"血量条在左下角"}', isError: false, untrusted: true, atMs: t0 + 130_000 },
  { role: "assistant", text: "", atMs: t0 + 150_000, toolCalls: [{ id: "p-2", name: "automation.save", arguments: '{"name":"自动喝药"}' }] },
  { role: "tool", callId: "p-2", name: "automation.save", content: '{"saved":true,"id":"auto-potion"}', isError: false, untrusted: false, atMs: t0 + 185_000 },
  { role: "assistant", text: "已保存为自动化《自动喝药》。血量条低于三成时按 1，每次之间至少隔 5 秒；按 Ctrl+Shift+F12 随时停。", atMs: t0 + 190_000 },
];
const preview = {
  current: previewConversation.id as string | null,
  conversations: [previewConversation],
  permissions: { mode: "default", rules: {} } as Permissions,
  hidden: [] as string[],
};
/** 浏览器预览的工具清单（与后端分组、默认规则一致的示例）。 */
const previewTools: Omit<AgentTool, "rule">[] = [
  { name: "say", group: "game", description: "对玩家说一句话（只有这里的字会念出来）", sideEffects: [], defaultRule: "allow", core: true },
  { name: "reminder.create", group: "game", description: "过一会儿提醒玩家", sideEffects: [], defaultRule: "allow", core: true },
  { name: "game_chat.send", group: "game", description: "把一句话打进游戏聊天框并发出", sideEffects: ["input"], defaultRule: "ask", core: true },
  { name: "game_chat.read", group: "game", description: "截取游戏窗口，识别聊天记录", sideEffects: [], defaultRule: "allow", core: true },
  // 游戏中心的 game.list / focus / launch 删了（ADR 069 第 4 期），游戏库插件的工具给她
  { name: "game-library.state", group: "game", description: "现在在玩什么", sideEffects: [], defaultRule: "allow", core: true },
  { name: "game-library.focus", group: "game", description: "切到游戏", sideEffects: ["window"], defaultRule: "allow", core: true },
  { name: "game-library.launch", group: "game", description: "启动游戏", sideEffects: ["process"], defaultRule: "ask", core: false },
  { name: "game.look", group: "game", description: "看游戏画面（截图 + 文字编号）", sideEffects: ["captures-screen"], defaultRule: "allow", core: true },
  { name: "game.act", group: "game", description: "在游戏里操作鼠标键盘（一步一步）", sideEffects: ["sends-game-input"], defaultRule: "ask", core: true },
  { name: "window.active", group: "screen", description: "看当前前台窗口", sideEffects: [], defaultRule: "allow", core: true },
  { name: "ocr.recognize", group: "screen", description: "识别屏幕上一块区域的文字", sideEffects: [], defaultRule: "allow", core: false },
  { name: "automation.list", group: "automation", description: "列出已保存的自动化", sideEffects: [], defaultRule: "allow", core: true },
  { name: "automation.run", group: "automation", description: "运行一段自动化（会按键、点鼠标）", sideEffects: ["input"], defaultRule: "ask", core: true },
  { name: "automation.stop", group: "automation", description: "停止正在运行的自动化", sideEffects: [], defaultRule: "allow", core: true },
  { name: "automation.save", group: "automation", description: "保存一段自动化", sideEffects: ["write"], defaultRule: "ask", core: true },
  { name: "settings.update", group: "settings", description: "修改 Kotone 设置", sideEffects: ["write"], defaultRule: "ask", core: false },
  // i18n-ignore-end
];

function summary(c: Conversation): ConversationSummary {
  return { id: c.id, title: c.title, createdAtMs: c.createdAtMs, updatedAtMs: c.updatedAtMs, messageCount: c.messages.length };
}

// ---------- 命令 ----------

export async function agentState(): Promise<AgentState> {
  if (!isTauri) {
    return {
      current: preview.current, running: null, notReadyReason: null,
      conversations: preview.conversations.map(summary),
      permissions: structuredClone(preview.permissions),
    };
  }
  return invoke("agent_state");
}
export async function agentConversation(id: string): Promise<Conversation | null> {
  if (!isTauri) {
    const found = preview.conversations.find((c) => c.id === id);
    return found ? structuredClone(found) : null;
  }
  return invoke("agent_conversation", { id });
}
/** 发一条消息；琴音正在回答时算“插话”（status = steered）。 */
export async function agentSend(
  text: string,
  conversationId?: string,
  source?: "chat" | "onboarding",
): Promise<{ status: "started" | "steered"; conversationId: string }> {
  if (!isTauri) throw new Error(PREVIEW_ERROR);
  return invoke("agent_send", { text, conversationId, source });
}
/** 停止当前这一轮（同时清掉没处理的插话 / 排队）。 */
export async function agentStop(): Promise<boolean> {
  return isTauri ? invoke("agent_stop") : false;
}
export async function agentAnswer(askId: string, answer: Answer): Promise<boolean> {
  return isTauri ? invoke("agent_answer", { askId, answer }) : false;
}
/** 下一条消息开始新对话（正在回答时报错）。 */
export async function agentNewConversation(): Promise<void> {
  if (isTauri) await invoke("agent_new_conversation");
  else preview.current = null;
}
export async function agentSelectConversation(id: string): Promise<void> {
  if (isTauri) await invoke("agent_select_conversation", { id });
  else preview.current = id;
}
export async function agentDeleteConversation(id: string): Promise<boolean> {
  if (isTauri) return invoke("agent_delete_conversation", { id });
  const before = preview.conversations.length;
  preview.conversations = preview.conversations.filter((c) => c.id !== id);
  if (preview.current === id) preview.current = null;
  return preview.conversations.length !== before;
}
/** 整体替换权限设置（设置补丁是递归合并的，删不掉单条规则，所以不用 update_settings）。 */
export async function agentSetPermissions(permissions: Permissions): Promise<Permissions> {
  if (isTauri) return invoke("agent_set_permissions", { permissions });
  preview.permissions = structuredClone(permissions);
  return structuredClone(preview.permissions);
}
/** 某个已保存的自动化交不交给琴音；返回新的隐藏列表。 */
export async function agentSetAutomationHidden(id: string, hidden: boolean): Promise<string[]> {
  if (isTauri) return invoke("agent_set_automation_hidden", { id, hidden });
  preview.hidden = preview.hidden.filter((x) => x !== id);
  if (hidden) preview.hidden.push(id);
  return [...preview.hidden];
}

/** 琴音能用的全部工具（设置页按工具设规则用）。 */
export async function agentTools(): Promise<AgentTool[]> {
  if (isTauri) return (await invoke<{ tools: AgentTool[] }>("agent_tools")).tools;
  return previewTools.map((tool) => ({ ...tool, rule: preview.permissions.rules[tool.name] ?? null }));
}

// ---------- 交给后台做的事（ADR 029 第三节） ----------

/** 一件事的过程（和聊天时间线同一种消息），卡片展开时读。 */
export async function agentSubagentMessages(conversationId: string, name: string): Promise<AgentMessage[]> {
  if (!isTauri) {
    const known = preview.conversations.find((c) => c.id === conversationId)?.subagents?.some((s) => s.name === name);
    return known ? structuredClone(previewTaskMessages) : [];
  }
  return (await invoke<{ messages: AgentMessage[] }>("agent_subagent_messages", { conversationId, name })).messages;
}
export async function agentSubagentStop(conversationId: string, name: string): Promise<void> {
  if (!isTauri) throw new Error(PREVIEW_ERROR);
  await invoke("agent_subagent_stop", { conversationId, name });
}
/** 程序重启后中断了的事：接着做。 */
export async function agentSubagentContinue(conversationId: string, name: string): Promise<void> {
  if (!isTauri) throw new Error(PREVIEW_ERROR);
  await invoke("agent_subagent_continue", { conversationId, name });
}
export async function agentSubagentAnswer(conversationId: string, name: string, answer: SubagentAnswer): Promise<void> {
  if (!isTauri) throw new Error(PREVIEW_ERROR);
  await invoke("agent_subagent_answer", { conversationId, name, answer });
}

/** 后端事件统一成 `kind`（约定里新事件写的是 `type`，两种都认）。 */
function normalizeEvent(event: AgentEvent | (Record<string, unknown> & { type?: string })): AgentEvent {
  const raw = event as Record<string, unknown>;
  if (raw.kind === undefined && typeof raw.type === "string") return { ...raw, kind: raw.type } as unknown as AgentEvent;
  return event as AgentEvent;
}

/** 浏览器预览里听对话事件的（[`previewAppend`] 发给它们）。 */
const previewAgentListeners = new Set<(conversationId: string, event: AgentEvent) => void>();

/**
 * 浏览器预览：往现在的对话里放一条消息，像后端发 `appended` 一样通知聊天页。给预览假后端模拟“自动化 `ask()` 交给她”那一条系统消息
 * （第 4 步 6b：同传首页的“开始”跑自带的自动化，plugins/interpreter/e2e/mock.ts）。桌面端不用。
 */
export function previewAppend(message: AgentMessage): void {
  if (isTauri) return;
  let conversation = preview.conversations.find((c) => c.id === preview.current);
  if (!conversation) {
    // i18n-ignore-start：浏览器预览的示例数据
    conversation = { version: 1, id: `c-preview-${Date.now()}`, title: "新对话", createdAtMs: message.atMs, updatedAtMs: message.atMs, messages: [] };
    // i18n-ignore-end
    preview.conversations.push(conversation);
    preview.current = conversation.id;
  }
  conversation.messages.push(structuredClone(message));
  conversation.updatedAtMs = message.atMs;
  for (const listener of previewAgentListeners) listener(conversation.id, { kind: "appended", message: structuredClone(message) });
}

export async function subscribeAgent(callback: (conversationId: string, event: AgentEvent) => void): Promise<UnlistenFn> {
  if (!isTauri) {
    previewAgentListeners.add(callback);
    return () => { previewAgentListeners.delete(callback); };
  }
  return listen<{ conversationId: string; event: AgentEvent }>("kotone://agent-event", (e) => callback(e.payload.conversationId, normalizeEvent(e.payload.event)));
}
/** 推送（ADR 043）：新的一条、原地更新、结束了。 */
export async function subscribePushes(callback: (event: PushEvent) => void): Promise<UnlistenFn> {
  if (!isTauri) return () => {};
  return listen<PushEvent>("kotone://push", (e) => callback(e.payload));
}
/** 某段对话里排着、还没记进对话的推送（新的，和排着的原地更新；她这一轮说完才记）：重新读对话时照样显示。 */
export async function agentHeldCards(id: string): Promise<AgentMessage[]> {
  if (!isTauri) return [];
  try {
    return (await invoke<AgentMessage[] | null>("agent_held_cards", { id })) ?? [];
  } catch {
    return [];
  }
}
/** 玩家点了消息提示（ADR 039 D4）：主窗口定位到那条推送。 */
export async function subscribeAutoCardFocus(callback: (focus: { conversationId: string; key: string }) => void): Promise<UnlistenFn> {
  if (!isTauri) return () => {};
  return listen<{ conversationId: string; key: string }>("kotone://auto-card-focus", (e) => callback(e.payload));
}
export async function subscribeAsks(onAsk: (ask: AgentAsk) => void, onResolved: (askId: string) => void): Promise<UnlistenFn> {
  if (!isTauri) return () => {};
  const a = await listen<AgentAsk>("kotone://agent-ask", (e) => onAsk(e.payload));
  const b = await listen<{ askId: string }>("kotone://agent-ask-resolved", (e) => onResolved(e.payload.askId));
  return () => { a(); b(); };
}

/** 问玩家（ADR 061 的输出 `ask_player`，现在是自动化程序里的 `ask_player()`）：一句话、几个选项（缺省“可以 / 不要”）、来源
 * （“自动化 · 名字”，后端给的原文）。卡片和外部 Agent 的确认卡片在同一处（`ExternalAgentAsks.svelte`）。 */
export interface PlayerQuestion { askId: string; text: string; choices: string[]; source: string }
export async function subscribePlayerQuestions(onAsk: (ask: PlayerQuestion) => void, onResolved: (askId: string) => void): Promise<UnlistenFn> {
  if (!isTauri) return () => {};
  const a = await listen<PlayerQuestion>("kotone://ask-player", (e) => onAsk(e.payload));
  const b = await listen<{ askId: string }>("kotone://ask-player-resolved", (e) => onResolved(e.payload.askId));
  return () => { a(); b(); };
}
/** 还在等的问题（主窗口晚打开也看得到：挂载时拉一次）。 */
export async function pendingPlayerQuestions(): Promise<PlayerQuestion[]> {
  if (!isTauri) return [];
  try {
    return (await invoke<PlayerQuestion[] | null>("ask_player_pending")) ?? [];
  } catch {
    return [];
  }
}
/** 玩家点了问玩家卡片上的一个选项；送达返回 true（卡片已收起、超时了是 false）。 */
export async function answerPlayerQuestion(askId: string, choice: string): Promise<boolean> {
  return isTauri ? invoke("ask_player_answer", { askId, choice }) : false;
}

/** 琴音请玩家粘贴某个服务商的 Key（connections.request_key）：Key 直接存进凭据库，不经过模型。 */
export interface KeyRequest {
  requestId: string; conversationId: string; provider: string; displayName: string;
  apiKeyUrl: string | null; connectionId: string; reason: string;
}
export async function subscribeKeyRequests(onRequest: (request: KeyRequest) => void, onResolved: (requestId: string) => void): Promise<UnlistenFn> {
  if (!isTauri) return () => {};
  const a = await listen<KeyRequest>("kotone://agent-key-request", (e) => onRequest(e.payload));
  const b = await listen<{ requestId: string }>("kotone://agent-key-request-resolved", (e) => onResolved(e.payload.requestId));
  return () => { a(); b(); };
}
/** 提交（apiKey 为空 = 不用了）。 */
export async function agentSubmitKey(request: KeyRequest, apiKey: string | null): Promise<{ saved: boolean; connectionId?: string }> {
  if (!isTauri) throw new Error(PREVIEW_ERROR);
  return invoke("agent_submit_key", { requestId: request.requestId, provider: request.provider, connectionId: request.connectionId || null, apiKey });
}

/** 琴音在主会话发起的结构化问答卡片（ask_user）。 */
export interface UserQuestionOption {
  label: string;
  description?: string | null;
}
export interface UserQuestionItem {
  id: string;
  header?: string | null;
  question: string;
  multiSelect: boolean;
  allowOther: boolean;
  options: UserQuestionOption[];
}
export interface UserQuestionRequest {
  requestId: string;
  conversationId: string;
  title?: string | null;
  questions: UserQuestionItem[];
}
export interface UserQuestionAnswer {
  id: string;
  question: string;
  selected: string[];
  otherText?: string;
}
export async function subscribeUserQuestions(
  onRequest: (request: UserQuestionRequest) => void,
  onResolved: (requestId: string) => void,
): Promise<UnlistenFn> {
  if (!isTauri) return () => {};
  const a = await listen<UserQuestionRequest>("kotone://agent-user-question", (e) => onRequest(e.payload));
  const b = await listen<{ requestId: string }>("kotone://agent-user-question-resolved", (e) => onResolved(e.payload.requestId));
  return () => { a(); b(); };
}
export async function agentPendingQuestions(): Promise<UserQuestionRequest[]> {
  return isTauri ? invoke("agent_pending_questions") : [];
}
export async function agentAnswerQuestion(
  requestId: string,
  answers: UserQuestionAnswer[] | null,
): Promise<{ answered: boolean }> {
  if (!isTauri) throw new Error(PREVIEW_ERROR);
  return invoke("agent_answer_question", { requestId, answers });
}

// ---------- 展示 ----------

/** 工具名的中文说明（卡片标题用；没有的显示原名）。 */
const toolLabels: Record<string, string> = {
  "tools.find": m.chat_tool_label_tools_find(),
  ask_user: m.chat_tool_label_ask_user(),
  "system.rig": m.chat_tool_label_system_rig(),
  "plugins.list": m.chat_tool_label_plugins_list(),
  "plugins.market": m.chat_tool_label_plugins_market(),
  "plugins.install": m.chat_tool_label_plugins_install(),
  "plugins.set_enabled": m.chat_tool_label_plugins_set_enabled(),
  say: m.chat_tool_label_say(),
  danmaku: m.chat_tool_label_danmaku(),
  "overlay.draw": m.chat_tool_label_overlay_draw(),
  "overlay.clear": m.chat_tool_label_overlay_clear(),
  "reply.say": m.chat_tool_label_reply_say(),
  "reminder.create": m.chat_tool_label_reminder_create(),
  "web.search": m.chat_tool_label_web_search(),
  "web.fetch": m.chat_tool_label_web_fetch(),
  "game_chat.send": m.chat_tool_label_game_chat_send(),
  "game_chat.read": m.chat_tool_label_game_chat_read(),
  "game_voice.say": m.chat_tool_label_game_voice_say(),
  // 开黑语音以前的工具 game_voice.say / voice_chat.*（第 4 步 3b 改名 game-voice.*，Phase 1 后 `game-voice.say` 直接做插件工具，显示名在插件清单里）：名字留着，存下来的旧对话里的调用照样显示中文名（和上面 game.* 一样）
  "voice_chat.status": m.chat_tool_label_voice_chat_status(),
  "voice_chat.install": m.chat_tool_label_voice_chat_install(),
  "voice_chat.default_mic": m.chat_tool_label_voice_chat_default_mic(),
  "voice_chat.say": m.chat_tool_label_game_voice_say(),
  "voice_chat.test": m.chat_tool_label_voice_chat_test(),
  // 网易云音乐以前的工具 music（第 4 步 4a 改名 music.player，新名字的显示名在插件清单里）：名字留着，存下来的旧对话里的调用照样显示
  // 中文名（和下面 game.* 一样）
  music: m.chat_tool_label_music(),
  "window.active": m.chat_tool_label_window_active(),
  "window.list": m.chat_tool_label_window_list(),
  // 游戏中心的 game.list / focus / launch / close / installed / state 删了（ADR 069 第 4 期，游戏库插件的工具接替）：名字留着，
  // 存下来的旧对话里的调用照样显示中文名
  "game.list": m.chat_tool_label_game_list(),
  "game.focus": m.chat_tool_label_game_focus(),
  "game.launch": m.chat_tool_label_game_launch(),
  "game.close": m.chat_tool_label_game_close(),
  "game.installed": m.chat_tool_label_game_installed(),
  "game.state": m.chat_tool_label_game_state(),
  "game.look": m.chat_tool_label_game_look(),
  "game.act": m.chat_tool_label_game_act(),
  "automation.list": m.chat_tool_label_automation_list(),
  "automation.get": m.chat_tool_label_automation_get(),
  "automation.run": m.chat_tool_label_automation_run(),
  "automation.runs": m.chat_tool_label_automation_runs(),
  "automation.stop": m.chat_tool_label_automation_stop(),
  "automation.save": m.chat_tool_label_automation_save(),
  "automation.delete": m.chat_tool_label_automation_delete(),
  "settings.get": m.chat_tool_label_settings_get(),
  "settings.update": m.chat_tool_label_settings_update(),
  "radial.list": m.chat_tool_label_radial_list(),
  "radial.set_slot": m.chat_tool_label_radial_set_slot(),
  "radial.clear_slot": m.chat_tool_label_radial_clear_slot(),
  "ocr.recognize": m.chat_tool_label_ocr_recognize(),
  "settings.describe": m.chat_tool_label_settings_describe(),
  "models.list": m.chat_tool_label_models_list(),
  "models.download": m.chat_tool_label_models_download(),
  "models.activate": m.chat_tool_label_models_activate(),
  "models.delete": m.chat_tool_label_models_delete(),
  "speech.model.download": m.chat_tool_label_speech_model_download(),
  "connections.list": m.chat_tool_label_connections_list(),
  "connections.presets": m.chat_tool_label_connections_presets(),
  "connections.request_key": m.chat_tool_label_connections_request_key(),
  "wake.status": m.chat_tool_label_wake_status(),
  "wake.model.download": m.chat_tool_label_wake_model_download(),
  // 工具改名 hearing.*（ADR 056），玩家看到的说法照旧
  "hearing.status": m.chat_tool_label_runtime_status(),
  "kotone.state": m.chat_tool_label_runtime_status(),
  "hearing.load": m.chat_tool_label_runtime_start(),
  "app.restart": m.chat_tool_label_app_restart(),
  "memory": m.chat_tool_label_memory(),
  "skill.view": m.chat_tool_label_skill_view(),
  "skill.manage": m.chat_tool_label_skill_manage(),
  "soul.write": m.chat_tool_label_soul_write(),
  "session.spawn": m.chat_tool_label_agent_start(),
  "session.send": m.chat_tool_label_session_send(),
  "session.list": m.chat_tool_label_agent_list(),
  "session.history": m.chat_tool_label_session_history(),
  "session.stop": m.chat_tool_label_agent_stop(),
  "agent.start": m.chat_tool_label_agent_start(),
  "agent.followup": m.chat_tool_label_agent_followup(),
  "agent.list": m.chat_tool_label_agent_list(),
  "agent.stop": m.chat_tool_label_agent_stop(),
  // 听某个程序（第 4 步 6c：以前她自己的“开始听”并进地基的 hearing.listen_app，存下来的旧对话读的时候改成新名字）
  "hearing.listen_app": m.chat_tool_label_hearing_listen_app(),
  // 以前的“不听了”（第 4 步 6c 删了，现在是 hearing.listen_app 带 stop，卡片上也写“不听了”，见 toolCallLabel）、同传显示一句的
  // 旧工具（6c 删了）：名字留着，存下来的旧对话里的调用照样显示中文名
  "voice.listen.stop": m.chat_tool_label_voice_listen_stop(),
  "interpreter.show": m.chat_tool_label_interpreter_show(),
  "ask": m.chat_tool_label_ask(),
  // ADR 030：后台在电脑上做事
  "shell.run": m.chat_tool_label_shell_run(),
  "file.read": m.chat_tool_label_file_read(),
  "file.write": m.chat_tool_label_file_write(),
  "file.edit": m.chat_tool_label_file_edit(),
  "file.find": m.chat_tool_label_file_find(),
};
export function toolLabel(name: string): string {
  if (name.startsWith("saved.")) return m.chat_tool_label_saved();
  return toolLabels[name] ?? name;
}
/** 聊天里一次工具调用的名字：同一个工具按参数说法不同的另说——hearing.listen_app 带 stop = true 是停掉她在听的，写“不听了”
 * （第 4 步 6c 记的，068 收尾）；参数读不出来（截断的 JSON）照工具名。 */
export function toolCallLabel(name: string, args: string | undefined): string {
  if (name === "hearing.listen_app") {
    try {
      if ((JSON.parse(args || "{}") as { stop?: unknown }).stop === true) return m.chat_tool_label_voice_listen_stop();
    } catch { /* 照工具名 */ }
  }
  return toolLabel(name);
}
/** 工具分组的中文名（agent_tools 的 group；没有的显示原名）。 */
export const toolGroupLabels: Record<string, string> = {
  game: m.chat_tool_group_game(),
  automation: m.chat_tool_group_automation(),
  screen: m.chat_tool_group_screen(),
  settings: m.chat_tool_group_settings(),
  models: m.chat_tool_group_models(),
  meta: m.chat_tool_group_meta(),
  computer: m.chat_tool_group_computer(),
  app: m.chat_tool_group_app(),
};
export function toolGroupLabel(group: string): string {
  return toolGroupLabels[group] ?? group;
}

export function stopText(stop: StopReason): string | null {
  switch (stop.kind) {
    case "completed": return null;
    case "truncated": return m.chat_stop_reason_truncated();
    case "step-limit": return m.chat_stop_reason_step_limit();
    case "time-limit": return m.chat_stop_reason_time_limit();
    case "cancelled": return m.chat_stop_reason_cancelled();
    case "failed": return m.chat_stop_reason_failed({ message: stop.message });
  }
}

/** 用户消息的来源说明；聊天窗口里打的字不显示。 */
export function sourceLabel(source: string | undefined): string | null {
  switch (source) {
    case undefined: case "": case "chat": case "onboarding": return null;
    case "assistant-text": return m.chat_source_assistant_text();
    // 唤醒词、回答完接着听（ADR 029）都是语音叫她，和呼叫键一样显示
    case "voice": case "wake-voice": return m.chat_source_voice();
    case "quick-command": return m.chat_source_quick_command();
    case "tool": return m.chat_source_tool();
    case "automation": return m.chat_source_automation();
    // 后台做完的事交回来（ADR 029）：卡片已经更新，这条不显示
    case "agent-report": return null;
    default: return source;
  }
}

/** 起手提示（ADR 014“已确认”）。 */
/** 聊天页的起手提示（ADR 028）。以冒号结尾的放进输入框让玩家接着写，其余直接发出。 */
export const starterPrompts = [
  { label: m.chat_starter_what_can_you_do(), text: m.chat_starter_what_can_you_do() },
  { label: m.chat_starter_setup_label(), text: m.chat_starter_setup_text() },
  { label: m.chat_starter_strong_heroes(), text: m.chat_starter_strong_heroes() },
  { label: m.chat_starter_song_label(), text: m.chat_starter_song_text() },
  { label: m.chat_starter_automation_label(), text: m.chat_starter_automation_text() },
  { label: m.chat_starter_reminder(), text: m.chat_starter_reminder() },
];

// ---------- 用量与费用（usage.jsonl，见 apps/desktop/src-tauri/src/foundation/usage.rs） ----------

export interface UsageTotals {
  requests: number; inputTokens: number; cacheHitTokens: number; outputTokens: number;
  characters: number; audioMs: number; images: number;
  hitRate: number | null; cost: Record<string, number>; unpriced: number;
}
export interface UsageSummary {
  today: UsageTotals; month: UsageTotals;
  byKind: { kind: string; label: string; totals: UsageTotals }[];
  byModel: { model: string; totals: UsageTotals }[];
  /** 本月按来源（ADR 067）；旧版本的后端没有这一项。 */
  bySource?: UsageSourceGroup[];
  /** 最近 60 天，每天的合计、按用途、按模型（旧的在前）。 */
  days: { day: string; totals: UsageTotals; byKind: { kind: string; label: string; totals: UsageTotals }[]; byModel: { model: string; totals: UsageTotals }[] }[];
  priceSource: string; note: string; ledger: string | null;
}

/** 谁花的（ADR 057 的调用方，后端 `kotone_core::catalog::Caller`）。 */
export type UsageCaller =
  | { kind: "player" }
  | { kind: "kotone" }
  | { kind: "companion"; background: boolean }
  | { kind: "automation"; id: string; author: { kind: "player" } | { kind: "companion" } | { kind: "plugin"; id: string } | { kind: "externalAgent"; name: string } }
  | { kind: "plugin"; id: string }
  | { kind: "externalAgent"; name: string };
/** 「用量」页按来源的一组（后端 `kotone_core::usage::SourceGroup`）：伙伴、每个插件（含它带的自动化）、你写的 / 她写的自动化、
 * 每个外部 Agent、你自己、Kotone 自己、以前的（没记来源，`source` 是 null）。 */
export interface UsageSourceGroup {
  group:
    | { kind: "companion" } | { kind: "plugin"; id: string } | { kind: "playerAutomations" } | { kind: "companionAutomations" }
    | { kind: "externalAgent"; name: string } | { kind: "player" } | { kind: "kotone" } | { kind: "legacy" };
  totals: UsageTotals;
  items: { source: UsageCaller | null; totals: UsageTotals }[];
}

/** 一段对话的费用按类别（ADR 029 / 玩家要求：语音合成与识别、读屏、联网搜索也记到对话上）。 */
export type CostCategory = "chat" | "voice" | "screen" | "search" | "background" | "other";
export interface CategoryTotals { category: CostCategory; label: string; totals: UsageTotals }
export interface ConversationCosts {
  conversationId: string;
  /** 整段对话按类别。 */
  total: CategoryTotals[];
  /** 每一轮（turn = 那一轮玩家那句话的时间 atMs）按类别；模型调用不分轮（每轮的模型用量在消息里）。 */
  turns: { turn: number; byCategory: CategoryTotals[] }[];
}

const emptyTotals = (): UsageTotals => ({ requests: 0, inputTokens: 0, cacheHitTokens: 0, outputTokens: 0, characters: 0, audioMs: 0, images: 0, hitRate: null, cost: {}, unpriced: 0 });

/** 一段对话的费用（读本机账本 usage.jsonl；sinceMs = 对话开始的时间）。读不到时为 null。 */
export async function usageConversation(id: string, sinceMs: number): Promise<ConversationCosts | null> {
  if (isTauri) return invoke<ConversationCosts | null>("usage_conversation", { id, sinceMs });
  if (id !== previewConversation.id) return null;
  const voice: UsageTotals = { ...emptyTotals(), requests: 2, characters: 60, audioMs: 4_000, cost: { CNY: 0.0094 } };
  const screen: UsageTotals = { ...emptyTotals(), requests: 1, images: 1, cost: { CNY: 0.0015 } };
  return {
    conversationId: id,
    // i18n-ignore-start：浏览器预览的示例数据（真实应用里来自后端或玩家自己的数据），不是界面文字
    total: [{ category: "voice", label: "语音", totals: voice }, { category: "screen", label: "读屏", totals: screen }],
    turns: [{ turn: previewConversation.messages[0].atMs, byCategory: [{ category: "voice", label: "语音", totals: voice }, { category: "screen", label: "读屏", totals: screen }] }],
  };
}

export interface UsageBalance {
  connectionName: string;
  balances: { currency: "CNY" | "USD"; amount: string }[];
}

/** 当前聊天连接的账户余额；只在打开费用详情时查询。 */
export async function usageBalance(): Promise<UsageBalance | null> {
  return isTauri ? invoke<UsageBalance | null>("usage_balance") : null;
}

export async function usageSummary(): Promise<UsageSummary> {
  if (isTauri) return invoke("usage_summary");
  const today: UsageTotals = { ...emptyTotals(), requests: 12, inputTokens: 182_000, cacheHitTokens: 171_000, outputTokens: 2_400, characters: 640, hitRate: 171_000 / 182_000, cost: { CNY: 0.0412 } };
  return {
    today, month: { ...today, requests: 230, inputTokens: 3_600_000, cacheHitTokens: 3_350_000, outputTokens: 51_000, characters: 9_800, audioMs: 420_000, images: 35, hitRate: 3_350_000 / 3_600_000, cost: { CNY: 0.92 } },
    byKind: [{ kind: "chat", label: "对话", totals: today }],
    byModel: [{ model: "deepseek/deepseek-flash", totals: today }],
    bySource: [
      { group: { kind: "companion" }, totals: today, items: [{ source: { kind: "companion", background: false }, totals: today }] },
      ...PREVIEW_PLUGIN_USAGE.map((source) => ({ group: source, totals: today, items: [{ source, totals: today }] })),
    ],
    days: [3, 2, 1, 0].map((ago) => {
      const day = new Date(Date.now() - ago * 86_400_000).toISOString().slice(0, 10);
      const totals = { ...today, requests: 10 + ago, cost: { CNY: 0.02 + ago * 0.01 } };
      return { day, totals, byKind: [{ kind: "chat", label: "对话", totals }], byModel: [{ model: "deepseek/deepseek-flash", totals }] };
    }),
    priceSource: "界面预览", note: "界面预览的示例数字", ledger: null,
    // i18n-ignore-end
  };
}
