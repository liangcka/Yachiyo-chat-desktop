import { describe, expect, it } from "vitest";
import {
  countChangedLines,
  revertSelectedHunks,
  toReviewHunks,
} from "./diff-merge";

describe("toReviewHunks 与按块撤销的编号一致", () => {
  // 两处相距足够远（> 2*context+1）的修改，确保产出 2 个独立 hunk
  const original = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j",
    "k", "l", "m", "n", "o", "p", "q", "r", "s", "t",
  ].join("\n");
  const modified = [
    "a", "B", "c", "d", "e", "f", "g", "h", "i", "j",
    "k", "l", "m", "n", "o", "X", "q", "r", "s", "t",
  ].join("\n");

  it("toReviewHunks 产出带类型的行", () => {
    const hunks = toReviewHunks(original, modified)!;
    expect(hunks.length).toBe(2);
    const allLines = hunks.flatMap((h) => h.lines);
    expect(allLines.some((l) => l.type === "del" && l.text === "b")).toBe(true);
    expect(allLines.some((l) => l.type === "add" && l.text === "B")).toBe(true);
    expect(allLines.some((l) => l.type === "del" && l.text === "p")).toBe(true);
    expect(allLines.some((l) => l.type === "add" && l.text === "X")).toBe(true);
  });

  it("不撤销 = 当前内容，全部撤销 = 基线", () => {
    const hunks = toReviewHunks(original, modified)!;
    expect(revertSelectedHunks(original, modified, hunks.map(() => false))).toBe(modified);
    expect(revertSelectedHunks(original, modified, hunks.map(() => true))).toBe(original);
  });

  it("按 toReviewHunks 的编号只撤销所选块", () => {
    const hunks = toReviewHunks(original, modified)!;
    expect(hunks.length).toBe(2);
    // 撤销第一个块（B→b），第二个块（X）保持现状
    expect(revertSelectedHunks(original, modified, [true, false])).toBe(modified.replace("B", "b"));
    // 撤销第二个块（X→p），第一个块（B）保持现状
    expect(revertSelectedHunks(original, modified, [false, true])).toBe(modified.replace("X", "p"));
  });

  it("相邻多行增删混合场景保持行号正确", () => {
    const o = ["1", "2", "3", "4", "5"].join("\n");
    const m = ["1", "2", "x", "y", "z", "4", "5"].join("\n");
    const hunks = toReviewHunks(o, m)!;
    expect(revertSelectedHunks(o, m, hunks.map(() => true))).toBe(o);
    expect(revertSelectedHunks(o, m, hunks.map(() => false))).toBe(m);
  });

  it("空 diff 产生空 hunk 集合，撤销恒等", () => {
    const hunks = toReviewHunks("same\ncontent\n", "same\ncontent\n")!;
    expect(hunks).toEqual([]);
    expect(revertSelectedHunks("same\ncontent\n", "same\ncontent\n", [])).toBe("same\ncontent\n");
  });
});

describe("revertSelectedHunks", () => {
  const baseline = Array.from({ length: 40 }, (_, index) => `line ${index + 1}`).join("\n").replace("line 20", "line 20 用户的修改") + "\n";
  const current = baseline.replace("line 2\n", "line 2 Agent 一\n").replace("line 38\n", "line 38 Agent 二\n");

  it("只撤销所选块，基线中的用户修改与未选块保持现状", () => {
    const hunks = toReviewHunks(baseline, current)!;
    expect(hunks).toHaveLength(2);
    const result = revertSelectedHunks(baseline, current, [true, false]);
    expect(result).toBe(baseline.replace("line 38\n", "line 38 Agent 二\n"));
    expect(result).toContain("line 20 用户的修改");
  });

  it("不选择任何块时内容不变，全选则回到基线", () => {
    expect(revertSelectedHunks(baseline, current, [false, false])).toBe(current);
    expect(revertSelectedHunks(baseline, current, [true, true])).toBe(baseline);
  });

  it("保留文件末尾换行的差异与 CRLF", () => {
    expect(revertSelectedHunks("a\r\nb", "a\r\nb\r\nc\r\n", [true])).toBe("a\r\nb");
  });
});


describe("countChangedLines", () => {
  it("与差异视图的增删行一致，末尾有没有换行都不多算", () => {
    expect(countChangedLines("a\nb\nc", "a\nd\ne\nc")).toEqual({ added: 2, removed: 1 });
    expect(countChangedLines("a\nb\n", "a\nb\n")).toEqual({ added: 0, removed: 0 });
    expect(countChangedLines("", "一\n二\n")).toEqual({ added: 2, removed: 0 });
    expect(countChangedLines("一\n二", "")).toEqual({ added: 0, removed: 2 });
  });

  it("整份新增的大文件直接计数；改动过大时放弃，不给出错误的数字", () => {
    const lines = (tag: string, count: number): string => Array.from({ length: count }, (_, index) => `${tag}${index}`).join("\n");
    expect(countChangedLines("", lines("a", 20000))).toEqual({ added: 20000, removed: 0 });
    expect(countChangedLines(lines("a", 4000), lines("b", 4000))).toBeUndefined();
  });
});
