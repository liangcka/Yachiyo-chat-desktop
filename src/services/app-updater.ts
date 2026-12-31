import type { Update } from "@tauri-apps/plugin-updater";
import { useCallback, useState } from "react";
import { isDesktopApp } from "./app-platform";
import { openExternalUrl } from "./desktop-bridge";
import { confirmExit } from "./exit-guard";

export type AppUpdateState =
  | { kind: "idle" }
  | { kind: "downloading"; percent?: number }
  | { kind: "installing" }
  | { kind: "failed" };

/** 已经下载、用户还没同意安装的更新包：再次开始时不必重新下载 */
let downloadedUpdate: Update | undefined;

async function downloadLatestUpdate(onProgress: (percent: number | undefined) => void): Promise<Update | undefined> {
  const { check } = await import("@tauri-apps/plugin-updater");
  const update = await check().catch(() => null);
  if (update === null) return undefined;

  let total: number | undefined;
  let downloaded = 0;
  await update.download((event) => {
    if (event.event === "Started") {
      total = event.data.contentLength;
      onProgress(total ? 0 : undefined);
    } else if (event.event === "Progress") {
      downloaded += event.data.chunkLength;
      onProgress(total ? Math.min(100, Math.round((downloaded / total) * 100)) : undefined);
    }
  });
  return update;
}

/**
 * 下载并安装最新的签名安装包，完成后重启应用。
 * 发布未生成签名包（latest.json 不存在）、离线或非桌面端时返回 unavailable，由调用方退回打开下载页；
 * 下载中断或签名校验失败会抛错，不会安装任何未通过校验的文件。
 */
export async function installLatestUpdate(
  onProgress: (percent: number | undefined) => void,
): Promise<"installed" | "postponed" | "unavailable"> {
  if (!isDesktopApp()) return "unavailable";
  const update = downloadedUpdate ?? (await downloadLatestUpdate(onProgress));
  if (update === undefined) return "unavailable";
  downloadedUpdate = update;
  // 安装会结束当前进程。下载期间仍可能产生修改或启动任务，所以安装前才由用户决定
  if (!(await confirmExit())) return "postponed";
  downloadedUpdate = undefined;
  await update.install();
  const { relaunch } = await import("@tauri-apps/plugin-process");
  await relaunch();
  return "installed";
}

/** 通知条与设置页共用的更新流程：优先应用内安装，没有签名包时打开 Release 页面 */
export function useAppUpdateInstaller(releaseUrl: string | undefined): {
  state: AppUpdateState;
  start: () => Promise<void>;
} {
  const [state, setState] = useState<AppUpdateState>({ kind: "idle" });

  const start = useCallback(async () => {
    setState({ kind: "downloading" });
    try {
      const result = await installLatestUpdate((percent) => {
        setState(percent === 100 ? { kind: "installing" } : { kind: "downloading", percent });
      });
      if (result !== "installed") setState({ kind: "idle" });
      if (result === "unavailable" && releaseUrl !== undefined) await openExternalUrl(releaseUrl);
    } catch {
      setState({ kind: "failed" });
    }
  }, [releaseUrl]);

  return { state, start };
}
