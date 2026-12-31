import { beforeEach, describe, expect, it, vi } from "vitest";
import { notifyRun, onRunNoticeOpened, runNoticesEnabled, setRunNoticesEnabled, type RunNotice } from "./run-notices";

const platform = vi.hoisted(() => ({ desktop: true }));
const tauri = vi.hoisted(() => ({
  invoke: vi.fn<(command: string, args: Record<string, unknown>) => Promise<void>>(async () => undefined),
  listen: vi.fn<(event: string, handler: (event: { payload: string }) => void) => Promise<() => void>>(async () => () => undefined),
}));

vi.mock("./app-platform", () => ({ isDesktopApp: () => platform.desktop }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: tauri.listen }));

const notice = (extra: Partial<RunNotice> = {}): RunNotice => ({ conversationId: "conv-1", title: "修复登录", kind: "complete", locale: "zh-CN", ...extra });

describe("任务的系统通知", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    platform.desktop = true;
  });

  it("只写标题与状态；等待审批标为需要处理", async () => {
    await notifyRun(notice());
    await notifyRun(notice({ kind: "approval", locale: "ja-JP" }));
    expect(tauri.invoke.mock.calls).toEqual([
      ["notify_run", { conversationId: "conv-1", title: "修复登录", body: "已完成", urgent: false }],
      ["notify_run", { conversationId: "conv-1", title: "修复登录", body: "承認を待っています", urgent: true }],
    ]);
  });

  it("用户关闭了通知或在浏览器里时不发送", async () => {
    setRunNoticesEnabled(false);
    expect(runNoticesEnabled()).toBe(false);
    await notifyRun(notice());
    setRunNoticesEnabled(true);
    platform.desktop = false;
    await notifyRun(notice());
    expect(tauri.invoke).not.toHaveBeenCalled();
  });

  it("系统拒绝通知时不影响任务", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    tauri.invoke.mockRejectedValueOnce("notifications disabled");
    await expect(notifyRun(notice({ kind: "failed" }))).resolves.toBeUndefined();
    expect(warn).toHaveBeenCalledOnce();
  });

  it("点击通知后交回对话编号", async () => {
    const opened = vi.fn();
    await onRunNoticeOpened(opened);
    expect(tauri.listen).toHaveBeenCalledWith("run-notice-opened", expect.any(Function));
    tauri.listen.mock.calls[0]![1]({ payload: "conv-9" });
    expect(opened).toHaveBeenCalledExactlyOnceWith("conv-9");
  });
});
