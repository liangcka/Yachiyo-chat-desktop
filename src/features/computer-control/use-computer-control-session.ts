import { useEffect, useMemo, useRef, useState } from "react";
import type { ChatMessage } from "../../domain/chat";
import {
  controlHudEmergencyStop,
  hideControlOverlay,
  onControlOverlayStateChange,
  onEmergencyStopControl,
  showControlOverlay,
  type ControlOverlayState,
} from "../../services/desktop-bridge";
import { deriveControlSession, type ComputerControlSession } from "./control-tools";

export interface ComputerControlSessionSource {
  readonly messages: readonly ChatMessage[];
  readonly streaming?: unknown;
  readonly phase: string;
  readonly pendingPermission?: { readonly toolName?: string } | null;
  readonly stop: () => Promise<unknown> | void;
}

/**
 * 主窗口侧的电脑控制会话：结合消息流、审批状态与后端接管/熔断状态同步系统级双窗 HUD，
 * 并响应后端全局硬急停广播与主窗口内 Esc 键。
 */
export function useComputerControlSession(source: ComputerControlSessionSource): ComputerControlSession | null {
  const running = source.streaming !== undefined || source.phase === "streaming";
  const awaitingPermission = source.pendingPermission !== undefined && source.pendingPermission !== null;
  const awaitingComputerPermission =
    awaitingPermission && (source.pendingPermission?.toolName?.startsWith("mcp__windows_mcp__") ?? false);

  const [backendState, setBackendState] = useState<ControlOverlayState | null>(null);

  const derived = useMemo(() => {
    const base = deriveControlSession({ messages: source.messages, running, awaitingPermission });
    if (base !== null) return base;
    if (running && (awaitingComputerPermission || backendState?.active === true)) {
      return { paused: awaitingPermission || backendState?.paused === true };
    }
    return null;
  }, [source.messages, running, awaitingPermission, awaitingComputerPermission, backendState?.active, backendState?.paused]);

  const active = derived !== null;
  const paused = derived?.paused ?? false;

  // 流式期间消息每次增量都会变化，只在会话开关或审批暂停状态变化时同步后端；后端独立维护接管与协助暂停态
  useEffect(() => {
    if (active) {
      void showControlOverlay(paused);
    } else {
      void hideControlOverlay();
    }
  }, [active, paused]);

  useEffect(() => () => void hideControlOverlay(), []);

  const stopRef = useRef(source.stop);
  useEffect(() => {
    stopRef.current = source.stop;
  }, [source.stop]);

  useEffect(() => {
    let disposed = false;
    let unlistenState: (() => void) | undefined;
    let unlistenStop: (() => void) | undefined;

    void onControlOverlayStateChange((next) => {
      if (!disposed) setBackendState(next);
    }).then((fn) => {
      if (disposed) fn();
      else unlistenState = fn;
    });

    void onEmergencyStopControl(() => void stopRef.current()).then((fn) => {
      if (disposed) fn();
      else unlistenStop = fn;
    });

    return () => {
      disposed = true;
      unlistenState?.();
      unlistenStop?.();
    };
  }, []);

  useEffect(() => {
    if (!active) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      void controlHudEmergencyStop();
      void stopRef.current();
    };
    window.addEventListener("keydown", handleKeyDown, { capture: true });
    return () => window.removeEventListener("keydown", handleKeyDown, { capture: true });
  }, [active]);

  return useMemo(() => {
    if (derived === null) return null;
    if (backendState === null || !backendState.active) return derived;
    return {
      paused: derived.paused || backendState.paused,
      status: backendState.status,
      pauseReason: backendState.pauseReason,
      detail: backendState.detail,
      actionSummary: backendState.actionSummary,
      sessionAutoApprove: backendState.sessionAutoApprove,
    };
  }, [derived, backendState]);
}
