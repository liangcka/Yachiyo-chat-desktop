import { expect, it } from "vitest";
import { parsePaletteQuery } from "./query";

it("前缀决定模式，全角符号同样有效", () => {
  expect(parsePaletteQuery("App")).toEqual({ mode: "file", text: "App" });
  expect(parsePaletteQuery("> 新建 ")).toEqual({ mode: "command", text: "新建" });
  expect(parsePaletteQuery("》终端")).toEqual({ mode: "command", text: "终端" });
  expect(parsePaletteQuery("% a  b")).toEqual({ mode: "content", text: " a  b" });
  expect(parsePaletteQuery("％目标")).toEqual({ mode: "content", text: "目标" });
});

it("文件名后可以带行号与列号", () => {
  expect(parsePaletteQuery("App.tsx:12")).toEqual({ mode: "file", text: "App.tsx", line: 12 });
  expect(parsePaletteQuery("src/App.tsx:12:3")).toEqual({ mode: "file", text: "src/App.tsx", line: 12, column: 3 });
  expect(parsePaletteQuery("App.tsx:")).toEqual({ mode: "file", text: "App.tsx" });
  expect(parsePaletteQuery("App.tsx：7")).toEqual({ mode: "file", text: "App.tsx", line: 7 });
  expect(parsePaletteQuery("D:\\app\\main.ts")).toEqual({ mode: "file", text: "D:\\app\\main.ts" });
});

it("冒号开头跳到当前文件的行，第 0 行按第 1 行处理", () => {
  expect(parsePaletteQuery(":")).toEqual({ mode: "line", text: "" });
  expect(parsePaletteQuery(":42")).toEqual({ mode: "line", text: "", line: 42 });
  expect(parsePaletteQuery("：42，8")).toEqual({ mode: "line", text: "", line: 42, column: 8 });
  expect(parsePaletteQuery(":0")).toEqual({ mode: "line", text: "", line: 1 });
});
