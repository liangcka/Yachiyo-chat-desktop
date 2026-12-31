import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useEditorWorkspace } from "./use-editor-workspace";
import { readWorkspaceFile, writeWorkspaceFile, type WorkspaceFileView } from "../services/desktop-bridge";
import { emitWorkspaceFilesChanged } from "../services/workspace-events";
import { recentFiles } from "../features/palette/file-index";

vi.mock("../services/desktop-bridge", () => ({ readWorkspaceFile: vi.fn(), writeWorkspaceFile: vi.fn() }));

function file(content: string, digest = `d-${content}`, extra: Partial<WorkspaceFileView> = {}): WorkspaceFileView {
  return { present: true, content, digest, lossless: true, bom: false, ...extra };
}

describe("编辑器工作区", () => {
  beforeEach(() => {
    vi.mocked(readWorkspaceFile).mockReset();
    vi.mocked(writeWorkspaceFile).mockReset();
  });

  it("项目内的绝对路径与 ./ 开头的路径对应同一个标签，并记入最近打开", async () => {
    localStorage.clear();
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("内容")).mockResolvedValueOnce(undefined as never);
    const { result } = renderHook(() => useEditorWorkspace("D:\\alpha"));
    await act(() => result.current.openFile("d:\\Alpha\\src\\a.ts", { focus: true }));
    expect(result.current.reveal).toMatchObject({ key: result.current.activeTab!.key });
    await act(() => result.current.openFile("./src/a.ts"));
    expect(result.current.tabs.map((tab) => tab.path)).toEqual(["src/a.ts"]);
    expect(recentFiles("D:\\alpha")).toEqual(["src/a.ts"]);
  });

  it("可以打开另一个项目的文件，切换过去后显示；打不开的文件从最近记录去掉", async () => {
    localStorage.clear();
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("内容")).mockResolvedValueOnce({ present: false, content: "", lossless: true, bom: false });
    const { result, rerender } = renderHook(({ workspace }) => useEditorWorkspace(workspace), { initialProps: { workspace: "D:/alpha" as string | null } });
    await act(() => result.current.openFile("b.ts", { workspace: "D:/beta", location: { line: 2 } }));
    expect(result.current.tabs).toEqual([]);
    rerender({ workspace: "D:/beta" });
    expect(result.current.activeTab?.path).toBe("b.ts");
    act(() => result.current.closeTab(result.current.activeTab!.key));
    await act(() => result.current.openFile("b.ts"));
    expect(recentFiles("D:/beta")).toEqual([]);
  });

  it("回滚后清空标签，再次打开从磁盘读取恢复内容", async () => {
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("修改前")).mockResolvedValueOnce(file("检查点内容"));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("src/index.ts"));
    const key = result.current.activeTab!.key;
    act(() => result.current.updateContent(key, "未保存修改"));
    expect(result.current.dirtyCount).toBe(1);
    act(() => result.current.resetTabs());
    expect(result.current.tabs).toEqual([]);
    expect(result.current.activePath).toBeNull();
    await act(() => result.current.openFile("src/index.ts"));
    expect(result.current.activeTab?.content).toBe("检查点内容");
    expect(result.current.dirtyCount).toBe(0);
  });

  it("自己保存触发的变化通知不算冲突，可以连续保存；没有变化的标签不重新加载", async () => {
    const disk = new Map([["a.ts", "原文"], ["b.ts", "另一个"]]);
    vi.mocked(readWorkspaceFile).mockImplementation(async (_workspace, path) => file(disk.get(path)!));
    vi.mocked(writeWorkspaceFile).mockImplementation(async (_workspace, path, content) => {
      disk.set(path, content);
      return { ok: true, digest: `d-${content}` };
    });
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("b.ts"));
    await act(() => result.current.openFile("a.ts"));
    const key = result.current.activeTab!.key;
    for (const content of ["第一次", "第二次"]) {
      act(() => result.current.updateContent(key, content));
      await act(async () => { expect(await result.current.saveTab(key)).toBe(true); });
      await waitFor(() => expect(readWorkspaceFile).toHaveBeenLastCalledWith("D:/alpha", "a.ts"));
      await act(async () => {});
      expect(result.current.activeTab?.conflict).toBeUndefined();
    }
    await act(async () => emitWorkspaceFilesChanged({ workspace: "D:/alpha" }));
    expect(result.current.tabs.map((tab) => tab.revision)).toEqual([0, 0]);
  });

  it("保存失败时记下原因，修改保留，再次保存成功后清除", async () => {
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("原文"));
    vi.mocked(writeWorkspaceFile)
      .mockResolvedValueOnce({ ok: false, conflict: false, error: "拒绝访问。" })
      .mockResolvedValueOnce({ ok: true, digest: "d-2" });
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("a.ts"));
    const key = result.current.activeTab!.key;
    act(() => result.current.updateContent(key, "改过"));
    await act(async () => { expect(await result.current.saveTab(key)).toBe(false); });
    expect(result.current.activeTab).toMatchObject({ content: "改过", savedContent: "原文", saveError: "拒绝访问。" });
    await act(async () => { expect(await result.current.saveTab(key)).toBe(true); });
    expect(result.current.activeTab?.saveError).toBeUndefined();
    expect(result.current.unsavedTabs).toEqual([]);
  });

  it("恢复时仍在读取的旧文件不会重新打开", async () => {
    let completeRead: ((value: WorkspaceFileView) => void) | undefined;
    vi.mocked(readWorkspaceFile).mockImplementationOnce(() => new Promise((resolve) => { completeRead = resolve; }));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    let pending: Promise<boolean> | undefined;
    act(() => { pending = result.current.openFile("src/old.ts"); });
    act(() => result.current.resetTabs());
    await act(async () => {
      completeRead?.(file("旧文件"));
      await pending;
    });
    expect(result.current.tabs).toEqual([]);
    expect(result.current.activePath).toBeNull();
  });

  it("不同项目的同名文件是两个标签，保存写回标签所属的项目并核对版本", async () => {
    vi.mocked(readWorkspaceFile).mockImplementation(async (workspace) => file(`${workspace} 的内容`, `digest-${workspace}`));
    vi.mocked(writeWorkspaceFile).mockResolvedValue({ ok: true, digest: "digest-after-save" });
    const { result, rerender } = renderHook(({ workspace }) => useEditorWorkspace(workspace), {
      initialProps: { workspace: "D:/alpha" as string | null },
    });
    await act(() => result.current.openFile("README.md"));
    const alphaKey = result.current.activeTab!.key;
    act(() => result.current.updateContent(alphaKey, "alpha 未保存修改"));

    rerender({ workspace: "D:/beta" });
    expect(result.current.tabs).toEqual([]);
    await act(() => result.current.openFile("README.md"));
    expect(result.current.activeTab?.content).toBe("D:/beta 的内容");
    expect(result.current.activeTab?.key).not.toBe(alphaKey);
    // 当前项目没有修改，但退出确认要算上其他项目里的
    expect(result.current.dirtyCount).toBe(0);
    expect(result.current.unsavedTabs.map((tab) => tab.key)).toEqual([alphaKey]);

    await act(async () => { await result.current.saveTab(alphaKey); });
    expect(writeWorkspaceFile).toHaveBeenLastCalledWith("D:/alpha", "README.md", "alpha 未保存修改", "digest-D:/alpha", false);

    rerender({ workspace: "D:/alpha" });
    expect(result.current.tabs.map((tab) => tab.workspace)).toEqual(["D:/alpha"]);
    expect(result.current.activeTab).toMatchObject({ content: "alpha 未保存修改", digest: "digest-after-save" });
    expect(result.current.dirtyCount).toBe(0);
  });

  it("磁盘版本已变化时保存标记冲突且不覆盖，重新加载后才可继续", async () => {
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("原文")).mockResolvedValueOnce(file("别处的修改"));
    vi.mocked(writeWorkspaceFile).mockResolvedValue({ ok: false, conflict: true, error: "文件 'a.ts' 已在别处被修改" });
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("a.ts"));
    const key = result.current.activeTab!.key;
    act(() => result.current.updateContent(key, "我的修改"));
    await act(async () => { expect(await result.current.saveTab(key)).toBe(false); });
    expect(result.current.activeTab?.conflict).toContain("已在别处被修改");
    await act(async () => { expect(await result.current.saveTab(key)).toBe(false); });
    expect(writeWorkspaceFile).toHaveBeenCalledTimes(1);

    await act(() => result.current.reloadTab(key));
    expect(result.current.activeTab).toMatchObject({ content: "别处的修改", savedContent: "别处的修改", revision: 1 });
    expect(result.current.activeTab?.conflict).toBeUndefined();
  });

  it("磁盘较慢时连按保存：后一次等前一次写完再核对，不把自己的内容当成别处的修改", async () => {
    vi.mocked(readWorkspaceFile).mockResolvedValue(file("原文", "d0"));
    let disk = "d0";
    vi.mocked(writeWorkspaceFile).mockImplementation(async (_workspace, _path, content, expected) => {
      await new Promise((resolve) => setTimeout(resolve, 5));
      if (expected !== disk) return { ok: false, conflict: true, error: "已在别处被修改" };
      disk = `d-${content}`;
      return { ok: true, digest: disk };
    });
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("a.ts"));
    const key = result.current.activeTab!.key;
    act(() => result.current.updateContent(key, "一"));
    await act(async () => {
      const first = result.current.saveTab(key);
      result.current.updateContent(key, "二");
      expect(result.current.isSaved(key, "二")).toBe(false);
      expect(await Promise.all([first, result.current.saveTab(key), result.current.saveTab(key)])).toEqual([true, true, true]);
    });
    expect(result.current.activeTab).toMatchObject({ content: "二", savedContent: "二", digest: "d-二" });
    expect(result.current.activeTab?.conflict).toBeUndefined();
    expect(result.current.isSaved(key, "二")).toBe(true);
    // 排队期间内容又变了：写入的是后来的内容，等着“二”写完的一方不能当作已经存好
    expect(result.current.isSaved(key, "一")).toBe(false);
  });

  it("重新加载读取失败时保留标签和未保存的内容，并说明原因", async () => {
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("原文")).mockResolvedValue({ error: "网络路径不可用" });
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("a.ts"));
    const key = result.current.activeTab!.key;
    act(() => result.current.updateContent(key, "我的修改"));
    await act(async () => { expect(await result.current.reloadTab(key)).toBe("网络路径不可用"); });
    expect(result.current.activeTab).toMatchObject({ content: "我的修改", savedContent: "原文" });

    // 提示条已经在显示冲突时，换成这次失败的原因
    vi.mocked(writeWorkspaceFile).mockResolvedValue({ ok: false, conflict: true, error: "已在别处被修改" });
    await act(async () => { await result.current.saveTab(key); });
    await act(async () => { await result.current.reloadTab(key); });
    expect(result.current.activeTab?.conflict).toBe("网络路径不可用");
  });

  it("重新加载期间又输入的内容不会丢，文件已被删除时也不关闭标签；再点一次才放弃", async () => {
    let answer!: (view: Awaited<ReturnType<typeof readWorkspaceFile>>) => void;
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("原文", "d0"));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("a.ts"));
    const key = result.current.activeTab!.key;
    const reloadWhileTyping = async (view: Awaited<ReturnType<typeof readWorkspaceFile>>, typed: string) => {
      vi.mocked(readWorkspaceFile).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
      await act(async () => {
        const reloading = result.current.reloadTab(key);
        result.current.updateContent(key, typed);
        answer(view);
        await reloading;
      });
    };
    act(() => result.current.updateContent(key, "不要了"));
    await reloadWhileTyping(file("别处的版本", "d1"), "刚输入的一");
    expect(result.current.activeTab).toMatchObject({ content: "刚输入的一", conflict: expect.stringContaining("已在别处被修改") });
    await reloadWhileTyping({ present: false, content: "", lossless: true, bom: false }, "刚输入的二");
    expect(result.current.activeTab).toMatchObject({ content: "刚输入的二", conflict: expect.stringContaining("已在别处被修改") });

    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("别处的版本", "d1"));
    await act(async () => { await result.current.reloadTab(key); });
    expect(result.current.activeTab).toMatchObject({ content: "别处的版本", savedContent: "别处的版本", digest: "d1" });
    expect(result.current.activeTab?.conflict).toBeUndefined();
  });

  it("读到的是自己正在写入的内容时，不当成别处的修改", async () => {
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("原文", "d0"));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("a.ts"));
    const key = result.current.activeTab!.key;
    let answer!: (view: Awaited<ReturnType<typeof readWorkspaceFile>>) => void;
    let written!: (value: Awaited<ReturnType<typeof writeWorkspaceFile>>) => void;
    vi.mocked(readWorkspaceFile).mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
    vi.mocked(writeWorkspaceFile).mockReturnValueOnce(new Promise((resolve) => { written = resolve; }));
    act(() => emitWorkspaceFilesChanged({ workspace: "D:/alpha" }));
    await act(async () => {
      result.current.updateContent(key, "我写的");
      const saving = result.current.saveTab(key);
      await Promise.resolve();
      answer(file("我写的", "d1"));
      await Promise.resolve();
      written({ ok: true, digest: "d1" });
      expect(await saving).toBe(true);
    });
    expect(result.current.activeTab).toMatchObject({ content: "我写的", savedContent: "我写的", digest: "d1" });
    expect(result.current.activeTab?.conflict).toBeUndefined();
  });

  it("正在查看的文件在磁盘上被删除后显示相邻的标签；关闭别的标签不影响当前标签", async () => {
    vi.mocked(readWorkspaceFile).mockImplementation(async (_workspace, path) => file(path));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    for (const path of ["a.ts", "b.ts", "c.ts"]) await act(() => result.current.openFile(path));
    const [a] = result.current.tabs;
    act(() => { result.current.setActive(a!.key); result.current.closeTab(result.current.tabs[2]!.key); });
    expect(result.current.activePath).toBe("a.ts");

    vi.mocked(readWorkspaceFile).mockResolvedValue({ present: false, content: "", lossless: true, bom: false });
    await act(async () => emitWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["a.ts"] }));
    expect(result.current.tabs.map((tab) => tab.path)).toEqual(["b.ts"]);
    expect(result.current.activePath).toBe("b.ts");
  });

  it("非 UTF-8 文件以只读打开，避免保存时改变编码", async () => {
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("你好", "d", { lossless: false }));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("gbk.txt"));
    expect(result.current.activeTab).toMatchObject({ readOnly: true, readOnlyReason: "encoding" });
  });

  it("文件在别处被修改后：未修改的标签自动重新加载，有未保存修改的标签标记冲突", async () => {
    vi.mocked(readWorkspaceFile)
      .mockResolvedValueOnce(file("a 原文"))
      .mockResolvedValueOnce(file("b 原文"))
      .mockResolvedValue(file("撤销后的内容", "d-new"));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("a.ts"));
    await act(() => result.current.openFile("b.ts"));
    const bKey = result.current.tabs.find((tab) => tab.path === "b.ts")!.key;
    act(() => result.current.updateContent(bKey, "b 未保存"));

    act(() => emitWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["a.ts", "b.ts"] }));
    await waitFor(() => expect(result.current.tabs.find((tab) => tab.path === "a.ts")?.content).toBe("撤销后的内容"));
    await waitFor(() => expect(result.current.tabs.find((tab) => tab.path === "b.ts")?.conflict).toBeDefined());
    expect(result.current.tabs.find((tab) => tab.path === "b.ts")?.content).toBe("b 未保存");
  });

  it("别处的修改又被撤回后冲突自动解除，可以继续保存", async () => {
    vi.mocked(readWorkspaceFile).mockResolvedValueOnce(file("原文")).mockResolvedValueOnce(file("任务的修改")).mockResolvedValueOnce(file("原文"));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("a.ts"));
    act(() => result.current.updateContent(result.current.activeTab!.key, "我的修改"));
    await act(async () => emitWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["a.ts"] }));
    expect(result.current.activeTab?.conflict).toBeDefined();
    await act(async () => emitWorkspaceFilesChanged({ workspace: "D:/alpha", paths: ["a.ts"] }));
    expect(result.current.activeTab).toMatchObject({ content: "我的修改", conflict: undefined });
  });

  it("打开读不到的文件时返回 false，正在查看的标签不变", async () => {
    vi.mocked(readWorkspaceFile).mockImplementation(async (_workspace, path) => (path === "src/a.ts" ? file("a") : { ...file(""), present: false }));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("src/a.ts"));
    let opened: boolean | undefined;
    await act(async () => { opened = await result.current.openFile("src/missing.ts", { location: { line: 3 } }); });
    expect(opened).toBe(false);
    expect(result.current.activePath).toBe("src/a.ts");
    expect(result.current.reveal).toBeNull();
  });

  it("读取较慢的旧请求完成后只加入标签，不抢走后来打开的标签", async () => {
    let completeSlow: ((value: WorkspaceFileView) => void) | undefined;
    vi.mocked(readWorkspaceFile).mockImplementation((_workspace, path) => (path === "src/slow.ts"
      ? new Promise((resolve) => { completeSlow = resolve; })
      : Promise.resolve(file("fast"))));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    let slow: Promise<boolean> | undefined;
    act(() => { slow = result.current.openFile("src/slow.ts", { location: { line: 9 } }); });
    await act(() => result.current.openFile("src/fast.ts", { location: { line: 2 } }));
    await act(async () => {
      completeSlow?.(file("slow"));
      await slow;
    });
    expect(result.current.tabs.map((tab) => tab.path)).toEqual(["src/fast.ts", "src/slow.ts"]);
    expect(result.current.activePath).toBe("src/fast.ts");
    expect(result.current.reveal?.location).toEqual({ line: 2 });
  });

  it("已打开的文件再次跳到同一位置时给出新的定位请求", async () => {
    vi.mocked(readWorkspaceFile).mockResolvedValue(file("a"));
    const { result } = renderHook(() => useEditorWorkspace("D:/alpha"));
    await act(() => result.current.openFile("src/a.ts", { location: { line: 5, column: 2 } }));
    const first = result.current.reveal;
    await act(() => result.current.openFile("src\\a.ts", { location: { line: 5, column: 2 } }));
    expect(result.current.reveal).toMatchObject({ key: result.current.activeTab!.key, location: { line: 5, column: 2 } });
    expect(result.current.reveal?.sequence).toBeGreaterThan(first!.sequence);
    expect(readWorkspaceFile).toHaveBeenCalledTimes(1);
  });

  it("没有项目时不读取文件", async () => {
    const { result } = renderHook(() => useEditorWorkspace(null));
    await act(() => result.current.openFile("README.md"));
    expect(readWorkspaceFile).not.toHaveBeenCalled();
    expect(result.current.tabs).toEqual([]);
  });
});
