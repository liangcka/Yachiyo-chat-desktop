import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { EditorFileTab } from "../../app/use-editor-workspace";
import { exitDesktopApp, onExitRequested, setExitGuard } from "../../services/desktop-bridge";
import { confirmExit } from "../../services/exit-guard";
import { ExitGuard } from "./ExitGuard";

vi.mock("../../services/desktop-bridge", () => ({ exitDesktopApp: vi.fn(), onExitRequested: vi.fn(), setExitGuard: vi.fn() }));

const tab = (path: string): EditorFileTab => ({ kind: "file", key: path, workspace: "D:/demo", path, content: "改过", savedContent: "", bom: false, revision: 0, readOnly: false });

describe("退出确认", () => {
  let request = () => {};
  const onSave = vi.fn<(key: string) => Promise<boolean>>();
  const onSaveFailed = vi.fn();
  const show = (unsaved: string[], running = 0) => render(
    <ExitGuard ja={false} unsavedTabs={unsaved.map(tab)} running={running} onSave={onSave} onSaveFailed={onSaveFailed} />,
  );

  beforeEach(() => {
    vi.clearAllMocks();
    onSave.mockResolvedValue(true);
    vi.mocked(onExitRequested).mockImplementation(async (callback) => {
      request = callback;
      return () => {};
    });
  });

  it("只在有内容会丢失时打开守卫", () => {
    const { rerender } = show([]);
    expect(setExitGuard).toHaveBeenLastCalledWith(false);
    rerender(<ExitGuard ja={false} unsavedTabs={[]} running={1} onSave={onSave} onSaveFailed={onSaveFailed} />);
    expect(setExitGuard).toHaveBeenLastCalledWith(true);
  });

  it("列出未保存的文件，全部保存成功后退出", async () => {
    show(["src/a.ts", "b.ts", "c.ts", "d.ts"], 2);
    await act(async () => request());
    expect(screen.getByRole("alertdialog")).toHaveTextContent("a.ts、b.ts、c.ts 等 4 个文件有未保存的修改。 还有 2 个任务正在运行，退出后会中断。", { normalizeWhitespace: true });
    fireEvent.click(screen.getByRole("button", { name: "全部保存并退出" }));
    await waitFor(() => expect(exitDesktopApp).toHaveBeenCalledExactlyOnceWith(true));
    expect(onSave.mock.calls.map(([key]) => key)).toEqual(["src/a.ts", "b.ts", "c.ts", "d.ts"]);
  });

  it("有文件保存失败时取消退出，其余文件仍会保存", async () => {
    onSave.mockResolvedValueOnce(false);
    show(["a.ts", "b.ts"]);
    await act(async () => request());
    fireEvent.click(screen.getByRole("button", { name: "全部保存并退出" }));
    await waitFor(() => expect(onSaveFailed).toHaveBeenCalledExactlyOnceWith("a.ts"));
    expect(onSave).toHaveBeenCalledTimes(2);
    expect(exitDesktopApp).not.toHaveBeenCalled();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("可以不保存直接退出，也可以取消", async () => {
    show(["a.ts"]);
    vi.mocked(setExitGuard).mockClear();
    await act(async () => request());
    // 收到请求就回应，原生层据此判断界面没有卡死
    expect(setExitGuard).toHaveBeenCalledExactlyOnceWith(true);
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(exitDesktopApp).not.toHaveBeenCalled();
    await act(async () => request());
    fireEvent.click(screen.getByRole("button", { name: "不保存退出" }));
    await waitFor(() => expect(exitDesktopApp).toHaveBeenCalledWith(true));
    expect(onSave).not.toHaveBeenCalled();
  });

  it("只有任务在运行时默认焦点在取消上", async () => {
    show([], 1);
    await act(async () => request());
    expect(screen.getByRole("button", { name: "取消" })).toHaveFocus();
    expect(screen.queryByRole("button", { name: "全部保存并退出" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "中断任务并退出" }));
    await waitFor(() => expect(exitDesktopApp).toHaveBeenCalledWith(true));
  });

  it("安装更新等操作复用同一个确认；没有要确认的内容时不打扰", async () => {
    const { rerender } = show([]);
    await expect(confirmExit()).resolves.toBe(true);
    rerender(<ExitGuard ja={false} unsavedTabs={[tab("a.ts")]} running={0} onSave={onSave} onSaveFailed={onSaveFailed} />);
    const first = confirmExit();
    const second = confirmExit();
    await expect(first).resolves.toBe(false);
    fireEvent.click(await screen.findByRole("button", { name: "取消" }));
    await expect(second).resolves.toBe(false);
  });

  it("有未保存的修改时阻止页面刷新", () => {
    const unload = () => {
      const event = new Event("beforeunload", { cancelable: true });
      window.dispatchEvent(event);
      return event.defaultPrevented;
    };
    const { rerender } = show(["a.ts"]);
    expect(unload()).toBe(true);
    rerender(<ExitGuard ja={false} unsavedTabs={[]} running={1} onSave={onSave} onSaveFailed={onSaveFailed} />);
    expect(unload()).toBe(false);
  });
});
