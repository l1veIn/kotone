/*
 * 地基·听（ADR 056）状态的唯一前端副本（对齐 settingsStore 模式）：
 * - 初始 getHearingStatus() 拉一次；
 * - 之后靠总线上的 `hearing.status`（`kotone://bus`）全量推送对齐（就绪、本地模型加载 / 卸下进度、
 *   引擎/模型切换导致的 restartNeeded 变化都由壳推送）。
 * 浏览器（dev:web）环境下用 ipc mock 的内存态，不监听事件。
 */

import { derived, writable } from "svelte/store";
import { onBus } from "../bus";
import { getHearingStatus, isTauri, type HearingStatus } from "../ipc";
import { subscribeBrowserRuntime } from "../ipc/browserMock";
import { asrReadiness } from "../ipc/contracts";

export const runtimeStore = writable<HearingStatus | null>(null);

/** 语音识别就绪状态（ADR 028、056：只有本地识别才有「加载」）。 */
export const asrStore = derived(runtimeStore, (status) => asrReadiness(status));
/** 当前是本地识别：界面上才出现启动按钮、启动快捷键、全局状态。 */
export const asrLocalStore = derived(runtimeStore, (status) => status?.asrLocal ?? false);

let initialization: Promise<() => void> | null = null;

/**
 * 初始化 store：拉取当前状态 + 订阅总线上的 `hearing.status`（经 `kotone://bus`，ADR 057；以前是 `kotone://hearing`）。
 * 重复调用安全（只订阅一次）；返回取消函数。
 */
export function initRuntime(): Promise<() => void> {
  if (!initialization) {
    initialization = subscribeRuntime().catch((error) => {
      initialization = null;
      throw error;
    });
  }
  return initialization;
}

async function subscribeRuntime(): Promise<() => void> {
  let revision = 0;
  let active = true;
  let unlisten: (() => void) | undefined;
  const accept = (status: HearingStatus) => {
    if (!active) return;
    revision++;
    runtimeStore.set(status);
  };
  unlisten = isTauri
    ? await onBus<HearingStatus>(["hearing.status"], (e) => accept(e.data))
    : subscribeBrowserRuntime(accept);
  const snapshotRevision = revision;
  try {
    const snapshot = await getHearingStatus();
    if (revision === snapshotRevision) runtimeStore.set(snapshot);
  } catch {
    /* 状态拉取失败保持 null，UI 按「未知」展示 */
  }
  return () => {
    if (!active) return;
    active = false;
    unlisten?.();
    initialization = null;
  };
}
