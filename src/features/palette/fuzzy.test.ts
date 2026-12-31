import { describe, expect, it } from "vitest";
import { fuzzyMatch } from "./fuzzy";

const highlighted = (text: string, query: string) => fuzzyMatch(text, query)?.positions.map((index) => text[index]).join("");
const score = (text: string, query: string) => fuzzyMatch(text, query)?.score ?? Number.NEGATIVE_INFINITY;

describe("模糊匹配", () => {
  it("字符按顺序出现即命中，不区分大小写", () => {
    expect(fuzzyMatch("src/app/ChatController.ts", "scc")?.positions).toEqual([0, 8, 12]);
    expect(highlighted("CommandPalette.tsx", "cptsx")).toBe("CPtsx");
    expect(fuzzyMatch("README.md", "xyz")).toBeUndefined();
    expect(fuzzyMatch("abc", "cba")).toBeUndefined();
  });

  it("在多种对齐中选择单词开头和连续的一种", () => {
    // 目录里的 c、p 也能凑出 cp，但文件名中驼峰开头的 C、P 更像用户的意思
    const path = "capital/CommandPalette";
    expect(fuzzyMatch(path, "cp", path.toLowerCase(), 8)?.positions).toEqual([8, 15]);
    expect(fuzzyMatch("xaxbabc", "abc")?.positions).toEqual([4, 5, 6]);
  });

  it("连续命中与单词开头的分数更高", () => {
    expect(score("use-editor.ts", "editor")).toBeGreaterThan(score("e-d-i-t-o-r.ts", "editor"));
    expect(score("moon-phase.ts", "phase")).toBeGreaterThan(score("moonxphase.ts", "phase"));
  });

  it("空格分隔的各段都要命中，顺序不限", () => {
    expect(fuzzyMatch("src/lunar/moon.test.ts", "moon lunar")?.positions).toEqual([4, 5, 6, 7, 8, 10, 11, 12, 13]);
    expect(fuzzyMatch("src/lunar/moon.ts", "moon solar")).toBeUndefined();
    expect(fuzzyMatch("任意", "  ")).toEqual({ score: 0, positions: [] });
  });

  it("支持中文，转小写后长度会变的文字不误报位置", () => {
    expect(fuzzyMatch("修正最近笔记的排序", "笔记排序")?.positions).toEqual([4, 5, 7, 8]);
    expect(fuzzyMatch("İstanbul", "stan")).toBeUndefined();
  });
});
