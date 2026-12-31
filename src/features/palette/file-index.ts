import { listWorkspaceFiles } from "../../services/desktop-bridge";
import { fuzzyMatch } from "./fuzzy";

interface IndexedFile {
  path: string;
  lower: string;
  /** 文件名在 path 中的起点 */
  nameStart: number;
}

export interface FileIndex {
  files: readonly IndexedFile[];
  truncated: boolean;
}

export interface FileHit {
  path: string;
  /** 命中的字符在 path 中的下标 */
  positions: readonly number[];
}

export function indexFiles(paths: readonly string[], truncated = false): FileIndex {
  return { files: paths.map((path) => ({ path, lower: path.toLowerCase(), nameStart: path.lastIndexOf("/") + 1 })), truncated };
}

/** 各项目最近一次的文件清单：再次打开面板时先用它，同时在后台刷新 */
const indexes = new Map<string, FileIndex>();

export function cachedFileIndex(workspace: string | null): FileIndex | undefined {
  return workspace === null ? undefined : indexes.get(workspace);
}

export async function loadFileIndex(workspace: string): Promise<FileIndex | undefined> {
  const list = await listWorkspaceFiles(workspace);
  if (list === undefined) return undefined;
  const index = indexFiles(list.files, list.truncated);
  indexes.set(workspace, index);
  return index;
}

/** 按名字查找文件。整个文件名相符的排在最前，其次是以查询开头、全部命中都在文件名里的，再按匹配质量与路径长短 */
export function searchFiles(index: FileIndex, query: string, limit: number): FileHit[] {
  const wanted = query.trim().replace(/\\/gu, "/").replace(/^\.\//u, "").toLowerCase();
  const ranked: { hit: FileHit; score: number }[] = [];
  for (const file of index.files) {
    const match = fuzzyMatch(file.path, wanted, file.lower, file.nameStart);
    if (match === undefined) continue;
    const name = file.lower.slice(file.nameStart);
    const stem = name.includes(".", 1) ? name.slice(0, name.indexOf(".", 1)) : name;
    const bonus = name === wanted || stem === wanted ? 60 : name.startsWith(wanted) ? 40 : (match.positions[0] ?? 0) >= file.nameStart ? 20 : 0;
    ranked.push({ hit: { path: file.path, positions: match.positions }, score: match.score + bonus - file.path.length * 0.1 });
  }
  return ranked
    .sort((a, b) => b.score - a.score || (a.hit.path < b.hit.path ? -1 : 1))
    .slice(0, limit)
    .map((entry) => entry.hit);
}

const STORAGE_RECENT_FILES = "yachiyo-recent-files";
const RECENT_FILES = 30;
const RECENT_PROJECTS = 20;

type RecentFiles = [workspace: string, paths: string[]][];

function readRecents(): RecentFiles {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORAGE_RECENT_FILES) ?? "[]");
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((entry): entry is RecentFiles[number] =>
      Array.isArray(entry) && typeof entry[0] === "string" && Array.isArray(entry[1]) && entry[1].every((path: unknown) => typeof path === "string"));
  } catch {
    return [];
  }
}

/** 最近打开过的文件，最新的在前 */
export function recentFiles(workspace: string | null): string[] {
  return workspace === null ? [] : readRecents().find(([key]) => key === workspace)?.[1] ?? [];
}

function writeRecents(workspace: string, paths: string[]): void {
  const others = readRecents().filter(([key]) => key !== workspace);
  try {
    localStorage.setItem(STORAGE_RECENT_FILES, JSON.stringify([[workspace, paths], ...others].slice(0, RECENT_PROJECTS)));
  } catch {
    /* 存储受限时不记录 */
  }
}

export function rememberFile(workspace: string, path: string): void {
  writeRecents(workspace, [path, ...recentFiles(workspace).filter((entry) => entry !== path)].slice(0, RECENT_FILES));
}

/** 文件已经打不开（被删除或移动）时从最近记录中去掉 */
export function forgetFile(workspace: string, path: string): void {
  const paths = recentFiles(workspace);
  if (paths.includes(path)) writeRecents(workspace, paths.filter((entry) => entry !== path));
}
