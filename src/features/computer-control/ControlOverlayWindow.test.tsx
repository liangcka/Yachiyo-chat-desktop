import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ControlOverlayState, OverlayCursorPosition } from "../../services/desktop-bridge";
import { ControlOverlayWindow } from "./ControlOverlayWindow";

const bridge = vi.hoisted(() => ({
  current: null as ControlOverlayState | null,
  push: undefined as ((state: ControlOverlayState) => void) | undefined,
  moveCursor: undefined as ((position: OverlayCursorPosition) => void) | undefined,
  actionCursor: undefined as ((position: OverlayCursorPosition) => void) | undefined,
  emergencyStop: vi.fn(async () => true),
  resume: vi.fn(async () => true),
  abort: vi.fn(async () => true),
  toggleSessionAuto: vi.fn(async (enabled: boolean) => enabled),
}));

vi.mock("../../services/desktop-bridge", () => ({
  getControlOverlayState: vi.fn(async () => bridge.current),
  onControlOverlayStateChange: vi.fn(async (callback: (state: ControlOverlayState) => void) => {
    bridge.push = callback;
    return () => {
      bridge.push = undefined;
    };
  }),
  onOverlayCursorMove: vi.fn(async (callback: (position: OverlayCursorPosition) => void) => {
    bridge.moveCursor = callback;
    return () => {
      bridge.moveCursor = undefined;
    };
  }),
  onOverlayCursorAction: vi.fn(async (callback: (position: OverlayCursorPosition) => void) => {
    bridge.actionCursor = callback;
    return () => {
      bridge.actionCursor = undefined;
    };
  }),
  controlHudEmergencyStop: bridge.emergencyStop,
  controlHudResume: bridge.resume,
  controlHudAbort: bridge.abort,
  toggleComputerControlSessionAuto: bridge.toggleSessionAuto,
}));

function overlayCursor(): HTMLElement | null {
  return document.querySelector<HTMLElement>(".fullscreen-control-window__cursor");
}

function cursorRipples(): NodeListOf<HTMLElement> {
  return document.querySelectorAll<HTMLElement>(".fullscreen-control-window__ripple");
}

describe("ControlOverlayWindow", () => {
  beforeEach(() => {
    bridge.current = null;
    bridge.emergencyStop.mockClear();
    bridge.resume.mockClear();
    bridge.abort.mockClear();
    bridge.toggleSessionAuto.mockClear();
  });

  it("renders nothing until the control state turns active", () => {
    render(<ControlOverlayWindow />);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("shows the single-line status with the Esc hint and no buttons, and follows the cursor", async () => {
    bridge.current = { active: true, paused: false };
    render(<ControlOverlayWindow />);

    expect(await screen.findByText("八千代正在控制你的电脑")).toBeInTheDocument();
    expect(screen.getByText("按 Esc 取消控制")).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();

    await waitFor(() => expect(bridge.moveCursor).toBeDefined());
    bridge.moveCursor?.({ x: 120, y: 80 });
    expect(overlayCursor()?.style.transform).toBe("translate(120px, 80px)");
    expect(overlayCursor()?.style.opacity).toBe("1");

    // 后端提供按显示器 DPI 换算好的 logicalX/logicalY 时优先精确映射
    bridge.moveCursor?.({ x: 300, y: 200, logicalX: 200, logicalY: 133.5 });
    expect(overlayCursor()?.style.transform).toBe("translate(200px, 133.5px)");

    // 点击/动作坐标触发透明遮罩涟漪，不含可点击元素
    act(() => bridge.actionCursor?.({ x: 300, y: 200, logicalX: 200, logicalY: 133.5 }));
    expect(cursorRipples().length).toBe(1);
    expect(cursorRipples()[0]?.style.transform).toBe("translate(200px, 133.5px)");
  });

  it("keeps the status bar but hides the overlay cursor while paused, and disappears once inactive", async () => {
    render(<ControlOverlayWindow />);
    await waitFor(() => expect(bridge.push).toBeDefined());

    act(() => bridge.push?.({ active: true, paused: true }));
    expect(await screen.findByText("八千代正在控制你的电脑")).toBeInTheDocument();
    expect(overlayCursor()).toBeNull();

    act(() => bridge.push?.({ active: true, paused: false }));
    expect(overlayCursor()).not.toBeNull();

    act(() => bridge.push?.({ active: false, paused: false }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("mode='hud' 渲染动作摘要、模式切换与红色急停按钮", async () => {
    bridge.current = {
      active: true,
      paused: false,
      status: "running",
      actionSummary: "正在左键单击「保存」 (320, 180)",
      sessionAutoApprove: false,
    };
    render(<ControlOverlayWindow mode="hud" />);

    expect(await screen.findByText("正在左键单击「保存」 (320, 180)")).toBeInTheDocument();
    expect(screen.getByText("操控中")).toBeInTheDocument();

    const modeBtn = screen.getByRole("button", { name: "每步确认" });
    expect(modeBtn).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(modeBtn);
    expect(bridge.toggleSessionAuto).toHaveBeenCalledWith(true);

    const stopBtn = screen.getByRole("button", { name: "急停" });
    fireEvent.click(stopBtn);
    expect(bridge.emergencyStop).toHaveBeenCalledTimes(1);
  });

  it("mode='hud' 在人工接管暂停态展示提示与继续/中止按钮", async () => {
    render(<ControlOverlayWindow mode="hud" />);
    await waitFor(() => expect(bridge.push).toBeDefined());

    act(() =>
      bridge.push?.({
        active: true,
        paused: true,
        status: "paused_takeover",
        pauseReason: "takeover",
        actionSummary: "正在输入文本",
      }),
    );

    expect(await screen.findByText("人工已接管，点击继续或中止")).toBeInTheDocument();
    expect(screen.getByText("已接管")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "继续" }));
    expect(bridge.resume).toHaveBeenCalledTimes(1);

    await waitFor(() => expect(screen.getByRole("button", { name: "中止" })).not.toBeDisabled());
    fireEvent.click(screen.getByRole("button", { name: "中止" }));
    await waitFor(() => expect(bridge.abort).toHaveBeenCalledTimes(1));
  });

  it("mode='hud' 正确展现 UIPI 提权拦截与画面停滞熔断状态", async () => {
    render(<ControlOverlayWindow mode="hud" />);
    await waitFor(() => expect(bridge.push).toBeDefined());

    act(() =>
      bridge.push?.({
        active: true,
        paused: true,
        status: "paused_uipi",
        pauseReason: "uipi",
        detail: "目标窗口为管理员权限",
      }),
    );
    expect(await screen.findByText("高权限窗口拦截，请协助后继续")).toBeInTheDocument();
    expect(screen.getByText("提权拦截")).toBeInTheDocument();

    act(() =>
      bridge.push?.({
        active: true,
        paused: true,
        status: "paused_stalled",
        pauseReason: "stalled",
        detail: "连续 3 步无画面变化",
      }),
    );
    expect(await screen.findByText("画面停滞已熔断，请协助确认")).toBeInTheDocument();
    expect(screen.getByText("停滞熔断")).toBeInTheDocument();
  });
});
