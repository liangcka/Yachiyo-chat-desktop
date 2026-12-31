import type { WorkspaceFileView } from "./desktop-bridge";

/** 界面里的 Git 操作（对应 Rust 的 tools/repository.rs）。路径一律相对项目目录 */

export type GitChange = "added" | "modified" | "deleted" | "renamed" | "untracked";

export interface GitFile {
  path: string;
  /** 重命名之前的路径 */
  originalPath?: string;
  /** 暂存之后又修改过的文件两项都有 */
  staged?: GitChange;
  unstaged?: GitChange;
  conflict: boolean;
  /** 子模块或嵌套的另一个仓库 */
  nested: boolean;
}

export type GitOperation = "merge" | "rebase" | "cherry_pick" | "revert";

export interface GitRepository {
  kind: "ready";
  /** 游离 HEAD 时为 null */
  branch: string | null;
  /** 新仓库还没有提交时为 null */
  head: string | null;
  upstream: string | null;
  ahead: number | null;
  behind: number | null;
  /** 进行到一半的合并或变基，此时不能只提交一部分 */
  operation: GitOperation | null;
  files: GitFile[];
  /** 超出上限而没有列出的文件数 */
  omitted: number;
  /** 项目是仓库的子目录时，在其他目录里已暂存的文件数 */
  stagedElsewhere: number;
}

export type GitState = { kind: "gitMissing" } | { kind: "notRepository" } | GitRepository;

export interface GitFileLines {
  path: string;
  staged: boolean;
  /** 二进制或过大的文件没有行数 */
  lines?: { added: number; removed: number };
}

export interface GitCommit {
  hash: string;
  shortHash: string;
  author: string;
  /** Unix 秒 */
  time: number;
  subject: string;
}

/** 提交的内容：staged 取暂存区里的版本，worktree 取工作区里的版本 */
export interface GitSelection {
  staged: string[];
  worktree: string[];
}

export type GitRejection = "identity" | "empty" | "hook" | "cancelled" | "timed_out" | "git";

export type GitCommitResult =
  | { status: "committed"; commit: GitCommit; warning?: string }
  | { status: "rejected"; reason: GitRejection; output: string };

/** 撰写提交说明所需的材料 */
export interface CommitMaterial {
  summary: string;
  diff: string;
  /** 差异过长，只包含一部分 */
  truncated: boolean;
  recent: string[];
}

type Failure = { error: string };

async function call<T>(command: string, args: Record<string, unknown>): Promise<T | Failure> {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<T>(command, args);
  } catch (error) {
    return { error: String(error) };
  }
}

export const readGitState = (workspace: string) => call<GitState>("get_git_state", { workspace });

export const readGitLineCounts = (workspace: string) => call<GitFileLines[]>("get_git_line_counts", { workspace });

/** 文件在 HEAD（staged 为 false）或暂存区里的内容；不存在时 present 为 false */
export const readGitVersion = (workspace: string, path: string, staged: boolean) =>
  call<WorkspaceFileView>("read_git_version", { workspace, path, staged });

export const listGitCommits = (workspace: string, limit: number) => call<GitCommit[]>("list_git_commits", { workspace, limit });

/** hidden 中的文件只提供文件名 */
export const readCommitMaterial = (workspace: string, selection: GitSelection, hidden: string[]) =>
  call<CommitMaterial>("read_commit_material", { workspace, selection, hidden });

/** 提交可能要等钩子跑完，期间可用同一个 id 中止 */
export const commitGit = (workspace: string, selection: GitSelection, message: string, id: string) =>
  call<GitCommitResult>("commit_git", { workspace, selection, message, id });

export const cancelGitCommit = (id: string) => call<boolean>("cancel_git_commit", { id });
