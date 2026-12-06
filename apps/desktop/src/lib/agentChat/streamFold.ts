// 主聊天流「局内轻流水」自动收纳（纯视图层分组：不改存储、不改模型上下文、不影响悬浮窗 MiniChat）。
import type { ChatStreamFold } from "../ipc/contracts";
import type { Turn } from "./timeline";

export interface FoldCategoryCount {
  label: string;
  count: number;
}

export type TranscriptItem =
  | { kind: "turn"; turn: Turn }
  | { kind: "folded"; id: string; turns: Turn[]; counts: FoldCategoryCount[] };

/**
 * 判断一轮是否属于“局内轻流水”：
 * - 必须是纯通知/一行字或无 UI 页面的轻卡片（无玩家消息、无助手块、未在进行中）；
 * - 带配置回执（含撤销按钮）的不折；
 * - 带插件页面 / 交互 UI（`push.card`，例如开局战绩、这局总结、选人、带重发按钮的语音输入失败卡）的不折。
 */
export function isLightStreamTurn(turn: Turn): boolean {
  const push = turn.push;
  if (!push) return false;
  if (turn.user || turn.blocks.length > 0 || turn.active) return false;
  if (push.receipt) return false;
  if (push.card) return false;
  return true;
}

/** 统计这段轻流水里各类来源/标题的条数，按条数降序（同条数按首次出现顺序）。 */
export function summarizeCounts(turns: readonly Turn[]): FoldCategoryCount[] {
  const map = new Map<string, number>();
  for (const turn of turns) {
    const push = turn.push;
    if (!push) continue;
    const label = push.title.trim() || push.pluginName.trim() || push.plugin;
    map.set(label, (map.get(label) ?? 0) + 1);
  }
  return [...map.entries()]
    .sort((a, b) => b[1] - a[1])
    .map(([label, count]) => ({ label, count }));
}

/** 把前 3 类拼成 “A 6 · B 5 · C 3”，超出 3 类合为 “其他 N”。 */
export function formatFoldBreakdown(
  counts: readonly FoldCategoryCount[],
  formatItem: (label: string, count: number) => string,
  formatOther: (count: number) => string,
): string {
  if (!counts.length) return "";
  const top = counts.slice(0, 3).map((item) => formatItem(item.label, item.count));
  const rest = counts.slice(3).reduce((sum, item) => sum + item.count, 0);
  if (rest > 0) top.push(formatOther(rest));
  return top.join(" · ");
}

/** 统计整段对话里轻流水条数（`hide` 模式提示用）。 */
export function countLightStreamTurns(turns: readonly Turn[]): number {
  let count = 0;
  for (const turn of turns) {
    if (isLightStreamTurn(turn)) count += 1;
  }
  return count;
}

function makeFolded(group: Turn[]): Extract<TranscriptItem, { kind: "folded" }> {
  return {
    kind: "folded",
    // 锚定到组内第一条轻流水的稳定 turn.id：尾段追加新轻流水或转为历史段时 id 不变，用户手动展开的状态不会丢失。
    id: `fold:${group[0].id}`,
    turns: group,
    counts: summarizeCounts(group),
  };
}

/**
 * 按模式把 `Turn[]` 整理成主聊天页渲染项：
 * - `expand`：全部展开；
 * - `hide`：隐藏所有轻流水，只留主内容；
 * - `after_turn`：最底部尾段保持全展开，前面历史连续轻流水（长度 ≥ 2）折成一条胶囊；
 * - `live`：历史连续轻流水（长度 ≥ 2）整段折成一条胶囊；最底部尾段长度 > 2 时保留最后 2 条展开、前面 N - 2 条折成一条胶囊。
 */
export function foldTurns(turns: readonly Turn[], mode: ChatStreamFold): TranscriptItem[] {
  if (mode === "expand") {
    return turns.map((turn) => ({ kind: "turn", turn }));
  }
  if (mode === "hide") {
    const out: TranscriptItem[] = [];
    for (const turn of turns) {
      if (!isLightStreamTurn(turn)) out.push({ kind: "turn", turn });
    }
    return out;
  }

  const out: TranscriptItem[] = [];
  let run: Turn[] = [];

  const flush = (isTail: boolean) => {
    if (!run.length) return;
    if (!isTail) {
      if (run.length >= 2) {
        out.push(makeFolded(run));
      } else {
        out.push({ kind: "turn", turn: run[0] });
      }
    } else if (mode === "after_turn") {
      for (const turn of run) out.push({ kind: "turn", turn });
    } else {
      // mode === "live"
      if (run.length > 2) {
        const folded = run.slice(0, run.length - 2);
        const kept = run.slice(-2);
        out.push(makeFolded(folded));
        for (const turn of kept) out.push({ kind: "turn", turn });
      } else {
        for (const turn of run) out.push({ kind: "turn", turn });
      }
    }
    run = [];
  };

  for (const turn of turns) {
    if (isLightStreamTurn(turn)) {
      run.push(turn);
    } else {
      flush(false);
      out.push({ kind: "turn", turn });
    }
  }
  flush(true);

  return out;
}
