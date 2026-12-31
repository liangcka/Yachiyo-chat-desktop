import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { GitRepository, GitState } from "../../services/git-client";
import { BranchBadge } from "./BranchBadge";

const ready = (extra: Partial<GitRepository> = {}): GitRepository => ({
  kind: "ready", branch: "main", head: "1234567890".repeat(4), upstream: null, ahead: null, behind: null,
  operation: null, files: [], omitted: 0, stagedElsewhere: 0, ...extra,
});
const snapshot = (state: GitState | { error: string }) => ({ workspace: "D:/alpha", state, version: 1 });

describe("顶栏的分支", () => {
  it("显示分支与未提交的文件数，点击打开工作区 Git", () => {
    const onOpen = vi.fn();
    const files = [{ path: "a.ts", unstaged: "modified" as const, conflict: false, nested: false }];
    const { rerender } = render(<BranchBadge snapshot={snapshot(ready({ files }))} onOpen={onOpen} />);
    fireEvent.click(screen.getByRole("button", { name: "分支 main，1 个文件还没有提交。点击打开工作区 Git" }));
    expect(onOpen).toHaveBeenCalledTimes(1);

    // 没有逐一列出的文件也计入总数
    rerender(<BranchBadge snapshot={snapshot(ready({ files, omitted: 4000 }))} onOpen={onOpen} />);
    expect(screen.getByRole("button")).toHaveTextContent("main999+");
    rerender(<BranchBadge snapshot={snapshot(ready({ branch: null }))} onOpen={onOpen} />);
    expect(screen.getByRole("button", { name: "分支 游离 1234567，没有未提交的改动。点击打开工作区 Git" })).toHaveTextContent(/^游离 1234567$/u);
  });

  it("还没有读到状态、不是仓库或读取失败时不占位置", () => {
    const { container, rerender } = render(<BranchBadge snapshot={undefined} onOpen={vi.fn()} />);
    for (const state of [{ kind: "notRepository" }, { kind: "gitMissing" }, { error: "fatal" }] as const) {
      expect(container).toBeEmptyDOMElement();
      rerender(<BranchBadge snapshot={snapshot(state)} onOpen={vi.fn()} />);
    }
    expect(container).toBeEmptyDOMElement();
  });
});
