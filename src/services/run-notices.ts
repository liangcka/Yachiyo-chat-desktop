import type { Locale } from "../domain/chat";
import { isDesktopApp } from "./app-platform";

/** 值得把用户叫回来的变化；用户自己停止的任务不提醒 */
export type RunNoticeKind = "complete" | "failed" | "approval";

export interface RunNotice {
  readonly conversationId: string;
  readonly title: string;
  readonly kind: RunNoticeKind;
  readonly locale: Locale;
}

const STORAGE_KEY = "yachiyo-run-notices";
const OPENED_EVENT = "run-notice-opened";

/** 通知可能显示在锁屏上，只写状态，不带对话内容 */
const BODY: Readonly<Record<RunNoticeKind, Readonly<Record<Locale, string>>>> = {
  complete: { "zh-CN": "已完成", "ja-JP": "完了しました" },
  failed: { "zh-CN": "没有完成，打开查看原因", "ja-JP": "完了できませんでした。開いて原因を確認してください" },
  approval: { "zh-CN": "等待你的审批", "ja-JP": "承認を待っています" },
};

export function runNoticesEnabled(): boolean {
  try {
    return localStorage.getItem(STORAGE_KEY) !== "false";
  } catch {
    return true;
  }
}

export function setRunNoticesEnabled(enabled: boolean): void {
  try {
    localStorage.setItem(STORAGE_KEY, String(enabled));
  } catch {
    /* 存储不可用时保持默认开启 */
  }
}

/** 窗口在前台时后端不会真的发送，因为网页自己的焦点状态并不可靠 */
export async function notifyRun({ conversationId, title, kind, locale }: RunNotice): Promise<void> {
  if (!isDesktopApp() || !runNoticesEnabled()) return;
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("notify_run", { conversationId, title, body: BODY[kind][locale], urgent: kind === "approval" });
  } catch (error) {
    console.warn("[run-notices] 系统通知发送失败", error);
  }
}

/** 用户点击了通知；窗口此时已经回到前台 */
export async function onRunNoticeOpened(handler: (conversationId: string) => void): Promise<() => void> {
  if (!isDesktopApp()) return () => undefined;
  const { listen } = await import("@tauri-apps/api/event");
  return listen<string>(OPENED_EVENT, (event) => handler(event.payload));
}
