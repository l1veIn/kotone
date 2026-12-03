/*
 * UI 唯一数据源（docs/development.md §5.2 lib/stores/state.ts）。
 * 订阅“听”直接画到界面上的流（ADR 057：不走事件总线，`kotone://hearing/*`，后端 `kotone_stt::hearing::streams`）：
 *   "kotone://hearing/state"   { state, payload }  —— 状态机迁移（payload 携带文本/错误）
 *   "kotone://hearing/partial" { text }           —— 流式 partial；finalize 后也发一条最终文本
 *   "kotone://hearing/level"   { rms }            —— 录音 RMS 电平，驱动波形
 *
 * orchestrator 是唯一状态所有者（§4 设计要点 1），UI 不自行维护业务状态，
 * 这里只做事件 → store 的映射。浏览器（dev:web）环境下不监听事件，保持初值不炸。
 */

import { writable } from "svelte/store";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "../ipc";
import { m } from "../paraglide/messages.js";

/** “听”的流（ADR 057 第 3 期；以前是 `kotone://state`、`kotone://partial`、`kotone://level`）。 */
export const HEARING_STATE = "kotone://hearing/state";
export const HEARING_PARTIAL = "kotone://hearing/partial";
export const HEARING_LEVEL = "kotone://hearing/level";

export type KotoneState =
  | "idle"
  | "listening"
  | "transcribing"
  | "processing"
  | "preview"
  | "sending"
  | "success"
  | "error";

export interface AppState {
  state: KotoneState;
  /** 谁的会话：她的（assistant）、自动化的“听一句”（automation，ADR 056 第 4 期）；dictation 是空闲时的旧缺省值。 */
  purpose: "dictation" | "assistant" | "automation";
  /** 流式引擎的 partial 文本（录音中实时上屏；非流式引擎为空） */
  partialText: string;
  /** 最终/预览文本（preview / sending / success 的 payload.text） */
  finalText: string;
  /** 录音 RMS 电平（0..1），驱动波形 */
  level: number;
  /** listening 状态的可恢复降级提示（例如 VAD 不可用时改为手动结束） */
  warningMessage: string | null;
  /** error 状态的消息 */
  errorMessage: string | null;
  /** error 状态保留的文本（发送失败可重试；可能为空） */
  errorText: string | null;
  /** error 是否为「模拟输入被系统拦截」（安全软件/反作弊）；true 时弹排查引导弹窗 */
  inputBlocked: boolean;
  /** error 是否为 UIPI 提权问题（目标程序以更高权限运行）；true 时提示管理员运行 */
  needsElevation: boolean;
  // 以前还有当前聊天频道（`kotone://channel`）、文字处理正在跑哪一步、文字处理开关 / 切流程热键的瞬时提示
  // （`kotone://pp-status`）：后端早就不发了，ADR 070 第 1 期文字处理搬进语音输入插件，这几项和监听一起删了
}

const initial: AppState = {
  state: "idle",
  purpose: "dictation",
  partialText: "",
  finalText: "",
  level: 0,
  warningMessage: null,
  errorMessage: null,
  errorText: null,
  inputBlocked: false,
  needsElevation: false,
};

export const appState = writable<AppState>({ ...initial });

// ---------- 事件 payload 类型 ----------

interface StateEventPayload {
  state: KotoneState;
  payload?: {
    text?: string | null;
    message?: string | null;
    warning?: string | null;
    preserveText?: boolean | null;
    inputBlocked?: boolean | null;
    needsElevation?: boolean | null;
    purpose?: "dictation" | "assistant" | "automation";
    /** 自动化的“听一句”：谁在听（“自动化：名字”）。 */
    who?: string | null;
  } | null;
}

interface PartialEventPayload {
  text: string;
}

interface LevelEventPayload {
  rms: number;
}

// ---------- 状态事件 → store 映射 ----------

function applyStateEvent(ev: StateEventPayload): void {
  appState.update((s) => {
    const next: AppState = { ...s, state: ev.state };
    if (ev.payload?.purpose) next.purpose = ev.payload.purpose;
    else if (ev.state === "idle" || ev.state === "listening") next.purpose = "dictation";
    const text = ev.payload?.text ?? null;
    const message = ev.payload?.message ?? null;
    const warning = ev.payload?.warning ?? null;
    if (ev.state !== "listening") next.warningMessage = null;

    switch (ev.state) {
      case "idle":
        // 会话彻底结束：清空所有瞬态
        next.partialText = "";
        next.finalText = "";
        next.level = 0;
        next.warningMessage = null;
        next.errorMessage = null;
        next.errorText = null;
        next.inputBlocked = false;
        next.needsElevation = false;
        break;
      case "listening":
        // 新会话开始：清空上一轮残留
        next.partialText = text ?? (ev.payload?.preserveText === true ? s.partialText : "");
        next.finalText = "";
        next.warningMessage = warning;
        next.errorMessage = null;
        next.errorText = null;
        next.inputBlocked = false;
        next.needsElevation = false;
        break;
      case "transcribing":
        // 保留 partial 上屏内容，等待最终文本
        next.level = 0;
        break;
      case "processing":
        // 后处理展示识别原文；完成后 Preview/Sending 的 payload 会替换为可交付文本。
        next.level = 0;
        if (text) next.partialText = text;
        break;
      case "preview":
      case "sending":
      case "success":
        if (text) {
          next.finalText = text;
          next.partialText = text;
        }
        break;
      case "error":
        next.errorMessage = message ?? m.voice_error_unknown();
        next.inputBlocked = ev.payload?.inputBlocked === true;
        next.needsElevation = ev.payload?.needsElevation === true;
        if (text) next.errorText = text;
        break;
    }
    return next;
  });
}

// ---------- 事件订阅（Tauri 环境才启用） ----------

let unlistenAll: (() => void) | null = null;

/**
 * 订阅 Rust 侧三类事件；返回取消函数。
 * 非 Tauri 环境（浏览器 dev:web）直接返回 no-op，不抛错。
 * 重复调用安全（只订阅一次）。
 */
export async function initStateListeners(): Promise<() => void> {
  if (!isTauri) return () => {};
  if (unlistenAll) return unlistenAll;

  let stateRevision = 0;
  let disposed = false;
  const unlisteners = await Promise.all([
    listen<StateEventPayload>(HEARING_STATE, (e) => {
      stateRevision++;
      applyStateEvent(e.payload);
    }),
    listen<PartialEventPayload>(HEARING_PARTIAL, (e) => {
      stateRevision++;
      appState.update((s) => ({ ...s, partialText: e.payload.text }));
    }),
    listen<LevelEventPayload>(HEARING_LEVEL, (e) => {
      appState.update((s) => ({ ...s, level: e.payload.rms }));
    }),
  ]);

  unlistenAll = () => {
    disposed = true;
    for (const u of unlisteners) u();
    unlistenAll = null;
  };
  return unlistenAll;
}
