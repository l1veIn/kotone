// 别处（引导结束、语音输入的“让 Kotone 帮我配置”）请聊天页预填或自动发送一句话。
// `autoSend = true` 时聊天页就绪后立刻发出（用于首次填完 Key 后的琴音主动把脉引导）；
// 普通字符串或 `autoSend = false` 时只预填进输入框，由玩家自己点发送。
import { writable } from "svelte/store";

export type PendingPrompt = string | { text: string; autoSend?: boolean; source?: "chat" | "onboarding" };

export const pendingPrompt = writable<PendingPrompt | null>(null);
