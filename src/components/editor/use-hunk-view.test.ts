import { act, renderHook } from "@testing-library/react";
import { expect, it } from "vitest";
import type { ReviewHunk } from "./diff-merge";
import { useHunkView } from "./use-hunk-view";

const hunk = (start: number, count: number): ReviewHunk => ({
  oldStart: start,
  newStart: start,
  lines: Array.from({ length: count }, () => ({ type: "add" as const, text: "" })),
});

it("跳转到还没有显示的块时把它一并显示出来，换文件后从头开始", () => {
  const hunks = [hunk(1, 1500), hunk(2000, 1000)];
  const { result, rerender } = renderHook(({ file }) => useHunkView(hunks, file), { initialProps: { file: "a.ts" } });
  expect(result.current[0]).toMatchObject({ current: 0, rows: 2000 });
  act(() => result.current[0].jump(1));
  expect(result.current[0]).toMatchObject({ current: 1, rows: 2500 });
  rerender({ file: "b.ts" });
  expect(result.current[0]).toMatchObject({ current: 0, rows: 2000 });
});
