import { useCallback, useSyncExternalStore } from "react";
import type { GitRejection } from "../../services/git-client";

export type CommitNotice =
  | { kind: "committed"; hash: string; subject: string; warning?: string }
  | { kind: "rejected"; reason: GitRejection; output: string }
  | { kind: "error"; text: string }
  /** previous 是生成之前输入框里的内容 */
  | { kind: "drafted"; truncated: boolean; previous: string };

export interface CommitSession {
  readonly message: string;
  /** 正在进行的操作，stop 中止它 */
  readonly task?: { readonly kind: "commit" | "draft"; readonly stop: () => void };
  readonly notice?: CommitNotice;
}

const EMPTY: CommitSession = { message: "" };
const sessions = new Map<string, CommitSession>();
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

/**
 * 每个项目一份的提交草稿与进度。放在组件之外：切换标签或项目会卸载面板，
 * 写了一半的说明不能丢，耗时的提交回来后仍要能看到结果或中止
 */
export function useCommitSession(workspace: string): [CommitSession, (patch: Partial<CommitSession>) => void] {
  const session = useSyncExternalStore(subscribe, () => sessions.get(workspace) ?? EMPTY);
  const update = useCallback((patch: Partial<CommitSession>) => {
    sessions.set(workspace, { ...(sessions.get(workspace) ?? EMPTY), ...patch });
    listeners.forEach((listener) => listener());
  }, [workspace]);
  return [session, update];
}
