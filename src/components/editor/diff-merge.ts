import { applyPatch, diffLines, reversePatch, structuredPatch } from "diff";

/* ── hunk 模型与计算 ─────────────────────────────────────── */

export type DiffLineType = "ctx" | "add" | "del";

export interface DiffHunkLine {
  type: DiffLineType;
  text: string;
}

export interface ReviewHunk {
  /** 原文件起始行（1-based） */
  oldStart: number;
  /** 新文件起始行（1-based） */
  newStart: number;
  lines: DiffHunkLine[];
}

const HUNK_CONTEXT = 3;
/** 逐行比较最多占用界面这么久（毫秒） */
const HUNK_TIMEOUT = 800;

/** 逐块差异。整份重新生成的大文件（锁文件、数据文件）可能算不完，此时返回 undefined，调用方只提供整个文件的操作 */
export function toReviewHunks(original: string, modified: string): ReviewHunk[] | undefined {
  const patch = structuredPatch("", "", original, modified, "", "", { context: HUNK_CONTEXT, timeout: HUNK_TIMEOUT });
  return patch?.hunks.map((hunk) => ({
    oldStart: hunk.oldStart,
    newStart: hunk.newStart,
    // `\ No newline at end of file` 为 jsdiff 的元信息行，不属于内容，直接丢弃
    lines: hunk.lines
      .filter((line) => !line.startsWith("\\"))
      .map((line) => ({
        type: line.startsWith("+") ? ("add" as const) : line.startsWith("-") ? ("del" as const) : ("ctx" as const),
        text: line.slice(1),
      })),
  }));
}

export interface LineCount {
  readonly added: number;
  readonly removed: number;
}

/** 差异过大时放弃计算，不占住界面 */
const COUNT_LIMITS = { maxEditLength: 1500, timeout: 50 };

/** 统计增删行数；差异过大、算不完时返回 undefined，调用方不得当作零 */
export function countChangedLines(before: string, after: string): LineCount | undefined {
  const lineCount = (text: string): number => (text === "" ? 0 : text.split("\n").length - (text.endsWith("\n") ? 1 : 0));
  // 整份新增或删除不必比较
  if (before === "" || after === "") return { added: lineCount(after), removed: lineCount(before) };
  const parts = diffLines(before, after, COUNT_LIMITS);
  if (parts === undefined) return undefined;
  let added = 0;
  let removed = 0;
  for (const part of parts) {
    if (part.added) added += part.count;
    else if (part.removed) removed += part.count;
  }
  return { added, removed };
}

/* ── 按块撤销 ─────────────────────────────────────────── */

/**
 * 撤销所选块：从当前内容出发，把所选块还原为基线一侧，未选择的块保持现状。
 * 块的编号与 toReviewHunks(baseline, current) 一致；补丁无法套用（内容已变化）时返回 undefined，
 * 调用方不得退回整体覆盖
 */
export function revertSelectedHunks(baseline: string, current: string, selected: readonly boolean[]): string | undefined {
  const patch = structuredPatch("", "", baseline, current, "", "", { context: HUNK_CONTEXT });
  const chosen = { ...patch, hunks: patch.hunks.filter((_, index) => selected[index] === true) };
  if (chosen.hunks.length === 0) return current;
  const result = applyPatch(current, reversePatch(chosen));
  return result === false ? undefined : result;
}
