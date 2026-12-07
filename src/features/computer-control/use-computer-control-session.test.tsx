import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatMessage } from "../../domain/chat";
import type { ControlOverlayState } from "../../services/desktop-bridge";
import { useComputerControlSession } from "./use-computer-control-session";

const bridge = vi.hoisted(() => ({
  show: vi.fn<(paused: boolean) => Promise<boolean>>(async () => true),
  hide: vi.fn(async () => true),
  stopHud: vi.fn(async () => true),
  pushState: undefined as ((state: ControlOverlayState) => void) | undefined,
  triggerStop: undefined as (() => void) | undefined,
}));

vi.mock("../../services/desktop-bridge", () => ({
  showControlOverlay: bridge.show,
  hideControlOverlay: bridge.hide,
  controlHudEmergencyStop: bridge.stopHud,
  onControlOverlayStateChange: vi.fn(async (cb: (state: ControlOverlayState) => void) => {
    bridge.pushState = cb;
    return () => {
      bridge.pushState = undefined;
    };
  }),
  onEmergencyStopControl: vi.fn(async (cb: () => void) => {
    bridge.triggerStop = cb;
    return () => {
      bridge.triggerStop = undefined;
    };
  }),
}));

function Harness(props: {
  readonly messages: readonly ChatMessage[];
  readonly phase: string;
  readonly pendingPermission?: { readonly toolName?: string } | null;
  readonly stop: () => void;
}) {
  const session = useComputerControlSession(props);
  return (
    <div data-testid="session" data-active={session !== null} data-paused={session?.paused ?? false} data-status={session?.status ?? ""} />
  );
}

const clickMessage: ChatMessage = {
  id: "m1",
  conversationId: "c1",
  role: "assistant",
  text: "点击",
  status: "streaming",
  createdAt: 1,
  toolSteps: [{ id: "t1", name: "mcp__windows_mcp__click", argumentsJson: "{}" }],
};

describe("useComputerControlSession", () => {
  beforeEach(() => {
    bridge.show.mockClear();
    bridge.hide.mockClear();
    bridge.stopHud.mockClear();
  });

  it("按执行态与审批态调用 showControlOverlay(paused)，并支持后端接管态合入", async () => {
    const stop = vi.fn();
    const { rerender, getByTestId } = render(
      <Harness messages={[clickMessage]} phase="streaming" pendingPermission={null} stop={stop} />,
    );

    expect(bridge.show).toHaveBeenCalledWith(false);
    expect(getByTestId("session")).toHaveAttribute("data-active", "true");
    expect(getByTestId("session")).toHaveAttribute("data-paused", "false");

    await waitFor(() => expect(bridge.pushState).toBeDefined());
    act(() =>
      bridge.pushState?.({
        active: true,
        paused: true,
        status: "paused_takeover",
        pauseReason: "takeover",
        actionSummary: "正在输入",
      }),
    );

    expect(getByTestId("session")).toHaveAttribute("data-paused", "true");
    expect(getByTestId("session")).toHaveAttribute("data-status", "paused_takeover");

    rerender(<Harness messages={[clickMessage]} phase="idle" pendingPermission={null} stop={stop} />);
    expect(bridge.hide).toHaveBeenCalled();
    expect(getByTestId("session")).toHaveAttribute("data-active", "false");
  });

  it("在仅执行 look 但触发首次接管或熔断弹窗时保持控制会话激活，Esc 与后端急停同步触发", async () => {
    const stop = vi.fn();
    const lookOnly: ChatMessage = {
      id: "m2",
      conversationId: "c1",
      role: "assistant",
      text: "观察",
      status: "streaming",
      createdAt: 1,
      toolSteps: [{ id: "t2", name: "mcp__windows_mcp__look", argumentsJson: "{}" }],
    };

    const { getByTestId } = render(
      <Harness
        messages={[lookOnly]}
        phase="streaming"
        pendingPermission={{ toolName: "mcp__windows_mcp__look" }}
        stop={stop}
      />,
    );

    expect(bridge.show).toHaveBeenCalledWith(true);
    expect(getByTestId("session")).toHaveAttribute("data-active", "true");

    fireEvent.keyDown(window, { key: "Escape" });
    expect(bridge.stopHud).toHaveBeenCalledTimes(1);
    expect(stop).toHaveBeenCalledTimes(1);

    await waitFor(() => expect(bridge.triggerStop).toBeDefined());
    act(() => bridge.triggerStop?.());
    expect(stop).toHaveBeenCalledTimes(2);
  });
});
