import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { readGitState, type GitState } from "../../services/git-client";
import { emitWorkspaceFilesChanged } from "../../services/workspace-events";
import { useGitState } from "./use-git-state";

vi.mock("../../services/git-client", () => ({ readGitState: vi.fn(), readGitLineCounts: vi.fn(), listGitCommits: vi.fn() }));

const clean: GitState = { kind: "notRepository" };

describe("仓库状态的读取", () => {
  beforeEach(() => vi.resetAllMocks());

  it("同一时刻只查询一次，期间的多次变化合并为下一次", async () => {
    const waiting: ((state: GitState) => void)[] = [];
    vi.mocked(readGitState).mockImplementation(() => new Promise((resolve) => waiting.push(resolve)));
    const { result } = renderHook(() => useGitState("D:/alpha"));
    act(() => {
      emitWorkspaceFilesChanged({ workspace: "D:/alpha" });
      emitWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["a.ts"] });
      result.current.reload();
    });
    expect(readGitState).toHaveBeenCalledTimes(1);

    await act(async () => waiting[0]!(clean));
    expect(result.current.snapshot?.version).toBe(1);
    expect(readGitState).toHaveBeenCalledTimes(2);
    await act(async () => waiting[1]!(clean));
    expect(result.current.snapshot?.version).toBe(2);
    expect(readGitState).toHaveBeenCalledTimes(2);
  });

  it("切换项目后立刻不再显示旧项目，也不采用迟到的结果", async () => {
    let finishAlpha: (state: GitState) => void = () => undefined;
    vi.mocked(readGitState).mockResolvedValueOnce(clean).mockImplementationOnce(() => new Promise((resolve) => { finishAlpha = resolve; }));
    const { result, rerender } = renderHook(({ workspace }: { workspace: string | null }) => useGitState(workspace), { initialProps: { workspace: "D:/alpha" as string | null } });
    await waitFor(() => expect(result.current.snapshot?.workspace).toBe("D:/alpha"));
    act(() => result.current.reload());

    vi.mocked(readGitState).mockResolvedValue({ kind: "gitMissing" });
    rerender({ workspace: "D:/beta" });
    expect(result.current.snapshot).toBeUndefined();
    await waitFor(() => expect(result.current.snapshot).toMatchObject({ workspace: "D:/beta", state: { kind: "gitMissing" } }));
    await act(async () => finishAlpha(clean));
    expect(result.current.snapshot).toMatchObject({ workspace: "D:/beta", state: { kind: "gitMissing" } });

    const calls = vi.mocked(readGitState).mock.calls.length;
    rerender({ workspace: null });
    act(() => result.current.reload());
    expect(result.current.snapshot).toBeUndefined();
    expect(readGitState).toHaveBeenCalledTimes(calls);
  });
});
