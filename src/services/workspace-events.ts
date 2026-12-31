/**
 * 工作区文件变化通知：Agent 写入、撤销改动、恢复检查点或保存文件后广播，
 * 文件树、编辑器、任务改动与检查点各自刷新，避免显示过期内容
 */
export interface WorkspaceFilesChanged {
  workspace: string;
  /** 变化的相对路径；缺省表示整个工作区（如恢复检查点） */
  paths?: string[];
}

type Listener = (event: WorkspaceFilesChanged) => void;

const listeners = new Set<Listener>();

export function emitWorkspaceFilesChanged(event: WorkspaceFilesChanged): void {
  for (const listener of [...listeners]) {
    try {
      listener(event);
    } catch (error) {
      // 单个订阅者出错不影响其他订阅者刷新，但要留下记录
      console.error("[workspace-events] 订阅者处理失败", error);
    }
  }
}

/** Agent 一轮里常连续写多个文件，间隔很短的通知合并成一次 */
const MERGE_MS = 120;
/** 键为工作区；值为 undefined 表示整个工作区都可能变化 */
const queued = new Map<string, ReadonlySet<string> | undefined>();
let queueTimer: ReturnType<typeof setTimeout> | undefined;

export function queueWorkspaceFilesChanged({ workspace, paths }: WorkspaceFilesChanged): void {
  const everything = paths === undefined || (queued.has(workspace) && queued.get(workspace) === undefined);
  queued.set(workspace, everything ? undefined : new Set([...(queued.get(workspace) ?? []), ...paths]));
  queueTimer ??= setTimeout(() => {
    queueTimer = undefined;
    const events = [...queued];
    queued.clear();
    for (const [target, changed] of events) {
      emitWorkspaceFilesChanged(changed === undefined ? { workspace: target } : { workspace: target, paths: [...changed] });
    }
  }, MERGE_MS);
}

/** 在窗口内的不同区域之间点击也可能触发 focus，短时间内不重复刷新 */
const FOCUS_INTERVAL_MS = 1000;

/** 其他程序的改动没有通知：窗口重新获得焦点时按整个工作区刷新，不轮询 */
export function refreshOnWindowFocus(workspace: string): () => void {
  let focusedAt = Date.now();
  const onFocus = (): void => {
    if (Date.now() - focusedAt < FOCUS_INTERVAL_MS) return;
    focusedAt = Date.now();
    emitWorkspaceFilesChanged({ workspace });
  };
  window.addEventListener("focus", onFocus);
  return () => window.removeEventListener("focus", onFocus);
}

export function subscribeWorkspaceFilesChanged(listener: Listener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
