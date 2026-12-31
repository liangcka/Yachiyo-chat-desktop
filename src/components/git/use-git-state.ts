import { useCallback, useEffect, useRef, useState } from "react";
import { listGitCommits, readGitLineCounts, readGitState, type GitCommit, type GitState } from "../../services/git-client";
import { subscribeWorkspaceFilesChanged } from "../../services/workspace-events";
import type { LineCount } from "../editor/diff-merge";

const RECENT_COMMITS = 8;

export interface GitSnapshot {
  readonly workspace: string;
  readonly state: GitState | { error: string };
  /** 每读取一次加一，差异视图据此重新读取文件 */
  readonly version: number;
}

export interface GitStatus {
  readonly snapshot: GitSnapshot | undefined;
  readonly reload: () => void;
}

export interface GitDetails {
  /** 键为 `staged:路径` 或 `unstaged:路径`；没有行数的文件为 null */
  readonly counts: ReadonlyMap<string, LineCount | null>;
  readonly commits: readonly GitCommit[];
}

const NO_DETAILS: GitDetails = { counts: new Map(), commits: [] };

/** 仓库状态，顶栏与 Git 面板共用；工作区有变化时重新读取 */
export function useGitState(workspace: string | null): GitStatus {
  const [snapshot, setSnapshot] = useState<GitSnapshot>();
  const load = useRef<() => void>(() => undefined);
  const reload = useCallback(() => load.current(), []);

  useEffect(() => {
    if (workspace === null) return;
    let cancelled = false;
    let reading = false;
    let stale = false;
    // 大仓库的一次状态查询可能要几秒：同一时刻只查一次，期间的变化合并到下一次
    const read = async (): Promise<void> => {
      stale = true;
      if (reading) return;
      reading = true;
      while (stale && !cancelled) {
        stale = false;
        const state = await readGitState(workspace);
        if (!cancelled) setSnapshot((previous) => ({ workspace, state, version: (previous?.version ?? 0) + 1 }));
      }
      reading = false;
    };
    load.current = () => void read();
    void read();

    const unsubscribe = subscribeWorkspaceFilesChanged((event) => {
      if (event.workspace === workspace) void read();
    });
    return () => {
      cancelled = true;
      load.current = () => undefined;
      unsubscribe();
    };
  }, [workspace]);

  return { snapshot: snapshot?.workspace === workspace ? snapshot : undefined, reload };
}

/** 行数与最近的提交比状态慢，只在面板打开时读取，列表先显示出来 */
export function useGitDetails(snapshot: GitSnapshot | undefined): GitDetails {
  const [details, setDetails] = useState(NO_DETAILS);
  useEffect(() => {
    if (snapshot === undefined) return;
    const { state, workspace } = snapshot;
    if ("error" in state || state.kind !== "ready") return;
    let cancelled = false;
    void Promise.all([
      state.files.length > 0 ? readGitLineCounts(workspace) : [],
      state.head !== null ? listGitCommits(workspace, RECENT_COMMITS) : [],
    ]).then(([lines, commits]) => {
      if (cancelled) return;
      setDetails({
        counts: new Map("error" in lines ? [] : lines.map((file) => [`${file.staged ? "staged" : "unstaged"}:${file.path}`, file.lines ?? null])),
        commits: "error" in commits ? [] : commits,
      });
    });
    return () => { cancelled = true; };
  }, [snapshot]);
  return details;
}
