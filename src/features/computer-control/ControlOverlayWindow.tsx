import { useEffect, useRef, useState } from "react";
import { LOCALE_MIRROR_KEY } from "../../i18n/locale-context";
import {
  controlHudAbort,
  controlHudEmergencyStop,
  controlHudResume,
  getControlOverlayState,
  onControlOverlayStateChange,
  onOverlayCursorAction,
  onOverlayCursorMove,
  toggleComputerControlSessionAuto,
  type ControlOverlayState,
  type OverlayCursorPosition,
} from "../../services/desktop-bridge";
import "../../styles/fullscreen-control-overlay.css";

const INACTIVE: ControlOverlayState = { active: false, paused: false };
const MAX_RIPPLES = 4;
const RIPPLE_DURATION_MS = 460;

interface ClickRipple {
  readonly id: number;
  readonly x: number;
  readonly y: number;
}

/** 独立窗口拿不到主窗口 React 上下文；主窗口把语言偏好镜像到同源 localStorage */
function readMirroredLocale(): string | null {
  try {
    return localStorage.getItem(LOCALE_MIRROR_KEY);
  } catch {
    return null;
  }
}

/** 将后端推送的多屏物理/逻辑像素坐标换算为当前窗口内的 CSS 逻辑坐标 */
function toCssCoords(position: OverlayCursorPosition): { x: number; y: number } {
  if (
    typeof position.logicalX === "number" &&
    Number.isFinite(position.logicalX) &&
    typeof position.logicalY === "number" &&
    Number.isFinite(position.logicalY)
  ) {
    return { x: position.logicalX, y: position.logicalY };
  }
  const scale = (typeof window !== "undefined" ? window.devicePixelRatio : 1) || 1;
  return { x: position.x / scale, y: position.y / scale };
}

function resolveStatusText(state: ControlOverlayState, ja: boolean): string {
  switch (state.status) {
    case "paused_takeover":
      return ja ? "操作を引き継ぎました · 続行または中止" : "人工已接管，点击继续或中止";
    case "paused_uipi":
      return ja ? "管理者権限ウィンドウを検出 · 手動処理後に続行" : "高权限窗口拦截，请协助后继续";
    case "paused_stalled":
      return ja ? "画面変化なしのため一時停止 · ご確認ください" : "画面停滞已熔断，请协助确认";
    case "paused_permission":
      return ja ? "実行承認待ち" : "等待授权确认";
    default:
      return ja ? "月見八千代が PC を操作しています" : "八千代正在控制你的电脑";
  }
}

function statusTone(state: ControlOverlayState): "running" | "paused" | "alert" {
  if (state.status === "paused_uipi" || state.status === "paused_stalled") return "alert";
  if (state.paused || state.status === "paused_takeover" || state.status === "paused_permission") return "paused";
  return "running";
}

export interface ControlOverlayWindowProps {
  /**
   * - `"overlay"`: 全屏鼠标穿透边框 + 八千代逻辑坐标光标 + 点击涟漪（不含任何可点击按钮）
   * - `"hud"`: 独立的顶部居中紧凑悬浮控制条（展示动作摘要、模式切换、红色急停与恢复/中止按钮）
   * - 缺省：按 `?window=hud` 自动判定，非 HUD 模式下保留旧单测所需的纯展示只读条且零按钮
   */
  readonly mode?: "overlay" | "hud";
}

/**
 * 系统级电脑控制双窗展示组件：
 * 全屏边框窗（Strict Pass-Through + `WDA_EXCLUDEFROMCAPTURE`）与顶部控制条窗物理分离，
 * 在不阻挡底层软件点击的同时确保紧急急停、人工接管恢复与模式切换可稳定响应。
 */
export function ControlOverlayWindow({ mode }: ControlOverlayWindowProps = {}) {
  const resolvedMode: "overlay" | "hud" =
    mode ??
    (typeof window !== "undefined" && window.location.search.includes("window=hud") ? "hud" : "overlay");
  const isHud = resolvedMode === "hud";
  const showLegacyBanner = !isHud && mode === undefined;

  const [state, setState] = useState<ControlOverlayState>(INACTIVE);
  const [ripples, setRipples] = useState<ClickRipple[]>([]);
  const [busyAction, setBusyAction] = useState(false);
  const cursorRef = useRef<HTMLDivElement>(null);
  const rippleIdRef = useRef(0);
  const rippleTimersRef = useRef<Set<ReturnType<typeof setTimeout>>>(new Set());

  useEffect(() => {
    const cls = isHud ? "hud-window" : "overlay-window";
    document.documentElement.classList.add(cls);
    document.body.classList.add(cls);
    return () => {
      document.documentElement.classList.remove(cls);
      document.body.classList.remove(cls);
    };
  }, [isHud]);

  useEffect(() => {
    let disposed = false;
    let pushed = false;
    let unlisten: (() => void) | undefined;
    void onControlOverlayStateChange((next) => {
      pushed = true;
      if (!disposed) {
        setState(next);
        setBusyAction(false);
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    void getControlOverlayState().then((current) => {
      if (!disposed && !pushed && current !== null) setState(current);
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  // 全屏穿透遮罩才需要高频同步光标与点击涟漪
  useEffect(() => {
    if (isHud || !state.active) return;
    let disposed = false;
    let unlistenMove: (() => void) | undefined;
    let unlistenAction: (() => void) | undefined;
    const rippleTimers = rippleTimersRef.current;

    void onOverlayCursorMove((position) => {
      const cursor = cursorRef.current;
      if (disposed || cursor === null) return;
      const { x, y } = toCssCoords(position);
      cursor.style.transform = `translate(${x}px, ${y}px)`;
      cursor.style.opacity = "1";
    }).then((fn) => {
      if (disposed) fn();
      else unlistenMove = fn;
    });

    void onOverlayCursorAction((position) => {
      if (disposed) return;
      const { x, y } = toCssCoords(position);
      const id = ++rippleIdRef.current;
      setRipples((prev) => [...prev.slice(-(MAX_RIPPLES - 1)), { id, x, y }]);
      const timer = setTimeout(() => {
        rippleTimers.delete(timer);
        if (!disposed) {
          setRipples((prev) => prev.filter((item) => item.id !== id));
        }
      }, RIPPLE_DURATION_MS);
      rippleTimers.add(timer);
    }).then((fn) => {
      if (disposed) fn();
      else unlistenAction = fn;
    });

    return () => {
      disposed = true;
      unlistenMove?.();
      unlistenAction?.();
      for (const timer of rippleTimers) {
        clearTimeout(timer);
      }
      rippleTimers.clear();
    };
  }, [isHud, state.active]);

  if (!state.active) return null;

  const ja = readMirroredLocale() === "ja-JP";
  const tone = statusTone(state);

  if (isHud) {
    const canResumeOrAbort =
      state.status === "paused_takeover" ||
      state.status === "paused_uipi" ||
      state.status === "paused_stalled" ||
      state.pauseReason === "takeover" ||
      state.pauseReason === "uipi" ||
      state.pauseReason === "stalled";
    const statusLabel =
      state.status === "paused_takeover"
        ? ja
          ? "引き継ぎ停止"
          : "已接管"
        : state.status === "paused_uipi"
          ? ja
            ? "権限境界"
            : "提权拦截"
          : state.status === "paused_stalled"
            ? ja
              ? "停止検知"
              : "停滞熔断"
            : state.paused
              ? ja
                ? "承認待ち"
                : "待确认"
              : ja
                ? "操作中"
                : "操控中";

    const headlineText = canResumeOrAbort
      ? resolveStatusText(state, ja)
      : state.actionSummary?.trim() || (ja ? "PC を操作しています" : "八千代正在控制你的电脑");

    const handleEmergencyStop = () => {
      setBusyAction(true);
      void controlHudEmergencyStop().finally(() => setBusyAction(false));
    };

    const handleResume = () => {
      setBusyAction(true);
      void controlHudResume().finally(() => setBusyAction(false));
    };

    const handleAbort = () => {
      setBusyAction(true);
      void controlHudAbort().finally(() => setBusyAction(false));
    };

    const handleToggleSessionAuto = () => {
      const next = !state.sessionAutoApprove;
      setState((prev) => ({ ...prev, sessionAutoApprove: next }));
      void toggleComputerControlSessionAuto(next);
    };

    return (
      <div className="control-hud-root" role="region" aria-label={ja ? "PC 操作コントロールバー" : "桌面操控悬浮控制条"}>
        <div className={`control-hud-pill control-hud-pill--${tone}`}>
          <span className={`control-hud__badge control-hud__badge--${tone}`}>
            <span className="control-hud__dot" aria-hidden="true" />
            <span>{statusLabel}</span>
          </span>

          <span className="control-hud__summary" title={state.detail || headlineText} aria-live="polite">
            {headlineText}
          </span>

          <div className="control-hud__controls">
            {canResumeOrAbort ? (
              <>
                <button
                  type="button"
                  className="control-hud__btn control-hud__btn--resume"
                  onClick={handleResume}
                  disabled={busyAction}
                >
                  {ja ? "続行" : "继续"}
                </button>
                <button
                  type="button"
                  className="control-hud__btn control-hud__btn--abort"
                  onClick={handleAbort}
                  disabled={busyAction}
                >
                  {ja ? "中止" : "中止"}
                </button>
              </>
            ) : (
              <button
                type="button"
                className={`control-hud__btn control-hud__btn--mode${state.sessionAutoApprove ? " is-active" : ""}`}
                onClick={handleToggleSessionAuto}
                aria-pressed={Boolean(state.sessionAutoApprove)}
                title={
                  state.sessionAutoApprove
                    ? ja
                      ? "通常操作を自動承認中（クリックで都度確認へ）"
                      : "常规交互本会话自动放行中，点击切回每步确认"
                    : ja
                      ? "都度確認モード（クリックで本セッション自動承認へ）"
                      : "当前每步确认（默认安全档），点击切到本会话自动放行"
                }
              >
                {state.sessionAutoApprove
                  ? ja
                    ? "セッション自動"
                    : "会话自动"
                  : ja
                    ? "都度確認"
                    : "每步确认"}
              </button>
            )}

            <button
              type="button"
              className="control-hud__btn control-hud__btn--stop"
              onClick={handleEmergencyStop}
              aria-label={ja ? "緊急停止" : "急停"}
              title={ja ? "緊急停止 (Esc / Ctrl+Alt+Backspace)" : "急停并立即释放按键 (Esc / Ctrl+Alt+Backspace)"}
            >
              {ja ? "緊急停止" : "急停"}
            </button>
          </div>
        </div>
      </div>
    );
  }

  const statusText = resolveStatusText(state, ja);
  const hintText = ja ? "Esc で操作をキャンセル" : "按 Esc 取消控制";

  return (
    <div className="fullscreen-control-window" role="alert" aria-live="assertive">
      <div
        className={`fullscreen-control-window__frame fullscreen-control-window__frame--${tone}`}
        aria-hidden="true"
      />

      {!state.paused && (
        <div ref={cursorRef} className="fullscreen-control-window__cursor" style={{ opacity: 0 }} aria-hidden="true">
          <svg width="18" height="24" viewBox="0 0 18 24">
            <path d="M1 1 L1 19 L6 14.5 L9.5 22 L12.5 20.7 L9 13.3 L15.5 13.3 Z" />
          </svg>
        </div>
      )}

      {ripples.map((ripple) => (
        <div
          key={ripple.id}
          className="fullscreen-control-window__ripple"
          style={{ transform: `translate(${ripple.x}px, ${ripple.y}px)` }}
          aria-hidden="true"
        />
      ))}

      {showLegacyBanner ? (
        <div className="fullscreen-control-window__banner">
          <span>{statusText}</span>
          <span className="fullscreen-control-window__hint">{hintText}</span>
        </div>
      ) : null}
    </div>
  );
}
