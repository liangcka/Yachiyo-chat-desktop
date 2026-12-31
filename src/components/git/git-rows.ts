import type { GitChange, GitFile, GitRepository, GitSelection } from "../../services/git-client";

/** 列表里的一行；暂存之后又修改过的文件在两组里各有一行 */
export interface GitRow {
  readonly key: string;
  readonly group: "conflict" | "staged" | "unstaged";
  readonly path: string;
  readonly originalPath?: string;
  readonly change: GitChange | "conflict";
  readonly nested: boolean;
}

export const GIT_GROUPS = ["conflict", "staged", "unstaged"] as const;

export function toRows(files: readonly GitFile[]): GitRow[] {
  const rows: GitRow[] = [];
  const add = (group: GitRow["group"], file: GitFile, change: GitRow["change"]): void => {
    rows.push({
      key: `${group}:${file.path}`, group, path: file.path, change, nested: file.nested,
      // 旧路径属于发生重命名的那一侧
      ...(change === "renamed" && file.originalPath !== undefined ? { originalPath: file.originalPath } : {}),
    });
  };
  for (const file of files) {
    if (file.conflict) add("conflict", file, "conflict");
    if (file.staged !== undefined) add("staged", file, file.staged);
    if (file.unstaged !== undefined) add("unstaged", file, file.unstaged);
  }
  return rows.sort((a, b) => GIT_GROUPS.indexOf(a.group) - GIT_GROUPS.indexOf(b.group));
}

const SECRET_NAME = /^(?:\.env(?:\..+)?|.+\.(?:pem|key|p12|pfx|jks|keystore)|id_(?:rsa|dsa|ecdsa|ed25519)|credentials(?:\.json)?|\.npmrc|\.pypirc|\.netrc)$/iu;
const SECRET_SAMPLE = /\.(?:example|sample|template|dist)$/iu;

/** 按文件名判断是否可能存有密钥 */
export function looksSecret(path: string): boolean {
  const name = path.slice(path.lastIndexOf("/") + 1);
  return SECRET_NAME.test(name) && !SECRET_SAMPLE.test(name);
}

/** 用户的选择：从任务审阅带来的文件，以及逐行的改动 */
export interface GitPicks {
  readonly paths?: ReadonlySet<string>;
  readonly overrides: ReadonlyMap<string, boolean>;
}

export const NO_PICKS: GitPicks = { overrides: new Map() };

/** 这一行涉及的文件：重命名同时涉及旧路径 */
export function rowPaths({ path, originalPath }: GitRow): string[] {
  return originalPath === undefined ? [path] : [path, originalPath];
}

/** 冲突未解决的文件与嵌套的仓库不能从这里提交 */
export function canPick(row: GitRow): boolean {
  return row.group !== "conflict" && !row.nested;
}

/**
 * 计算选中的行。默认沿用暂存区；什么都没有暂存时选中全部改动，但不包括可能存有密钥的新文件，
 * 文件多到列不全时也不包括新文件（通常是漏掉了 .gitignore）
 */
export function pickedRows(repository: GitRepository, rows: readonly GitRow[], picks: GitPicks): ReadonlySet<string> {
  const hasStaged = rows.some((row) => row.group === "staged");
  const picked = new Set<string>();
  for (const row of rows) {
    if (!canPick(row)) continue;
    const byDefault = picks.paths !== undefined
      ? rowPaths(row).some((path) => picks.paths?.has(path))
      : hasStaged ? row.group === "staged" : row.change !== "untracked" || (repository.omitted === 0 && !looksSecret(row.path));
    if (picks.overrides.get(row.key) ?? byDefault) picked.add(row.key);
  }
  // 工作区里的版本已经包含暂存的部分，不能只要后来的改动
  for (const row of rows) {
    if (row.group === "staged" && picked.has(`unstaged:${row.path}`)) picked.add(row.key);
  }
  return picked;
}

/** 勾选或取消一组行；取消已暂存的部分时，包含它的工作区版本也随之取消 */
export function togglePicks(picks: GitPicks, rows: readonly GitRow[], checked: boolean): GitPicks {
  const overrides = new Map(picks.overrides);
  for (const row of rows) {
    if (!canPick(row)) continue;
    overrides.set(row.key, checked);
    if (!checked && row.group === "staged") overrides.set(`unstaged:${row.path}`, false);
  }
  return { ...picks, overrides };
}

export function toSelection(rows: readonly GitRow[], picked: ReadonlySet<string>): GitSelection {
  const pathsIn = (group: GitRow["group"]): string[] =>
    rows.filter((row) => row.group === group && picked.has(row.key)).flatMap(rowPaths);
  return { staged: pathsIn("staged"), worktree: pathsIn("unstaged") };
}

export function countFiles(rows: readonly GitRow[], picked: ReadonlySet<string>): number {
  return new Set(rows.filter((row) => picked.has(row.key)).map((row) => row.path)).size;
}

/** 游离状态下用提交的短哈希代替分支名 */
export function branchName({ branch, head }: Pick<GitRepository, "branch" | "head">, ja: boolean): string {
  return branch ?? `${ja ? "デタッチ" : "游离"} ${head?.slice(0, 7) ?? ""}`;
}

export function describeChange(change: GitRow["change"], ja: boolean): string {
  switch (change) {
    case "added": return ja ? "追加" : "新增";
    case "untracked": return ja ? "新規ファイル" : "新文件";
    case "modified": return ja ? "変更" : "修改";
    case "deleted": return ja ? "削除" : "删除";
    case "renamed": return ja ? "名前変更" : "重命名";
    case "conflict": return ja ? "競合" : "冲突";
  }
}
