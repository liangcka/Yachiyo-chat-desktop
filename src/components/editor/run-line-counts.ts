import { useEffect, useState } from "react";
import { readRunChange, type RunFileChange } from "../../services/desktop-bridge";
import { countChangedLines, type LineCount } from "./diff-merge";

/** 文件再多就不逐份读取正文 */
const MAX_FILES = 40;
/** 前后两份内容合计超过这个长度不计算 */
const MAX_CHARS = 1_000_000;
const PARALLEL_READS = 4;
const CACHE_ENTRIES = 500;

/** 按内容摘要缓存：消息滚出再滚回时不必重新读取整份文件 */
const cache = new Map<string, LineCount>();

/** 算不出来时为 null：读不到、不是文本或过大 */
async function loadLineCount(workspace: string, runId: string, change: RunFileChange): Promise<LineCount | null> {
  const keyOf = (before: string | undefined, after: string | undefined): string => [workspace, runId, change.path, before, after].join("\u0000");
  const known = change.baseline.digest === undefined && change.current.digest === undefined
    ? undefined : cache.get(keyOf(change.baseline.digest, change.current.digest));
  if (known !== undefined) return known;
  const content = await readRunChange(workspace, runId, change.path);
  if ("error" in content) return null;
  const { baseline, current } = content;
  if (!baseline.lossless || !current.lossless || baseline.content.length + current.content.length > MAX_CHARS) return null;
  const count = countChangedLines(baseline.content.replace(/\r\n/gu, "\n"), current.content.replace(/\r\n/gu, "\n"));
  if (count !== undefined && (baseline.digest !== undefined || current.digest !== undefined)) {
    cache.set(keyOf(baseline.digest, current.digest), count);
    if (cache.size > CACHE_ENTRIES) cache.delete(cache.keys().next().value!);
  }
  return count ?? null;
}

const EMPTY: ReadonlyMap<string, LineCount | null> = new Map();

/** 一次运行里每个文件的增删行数。还没算完的文件不在结果里，算不出来的为 null */
export function useRunLineCounts(
  workspace: string | null, runId: string | undefined, changes: readonly RunFileChange[] | undefined,
): ReadonlyMap<string, LineCount | null> {
  const [loaded, setLoaded] = useState<{ key: string; counts: ReadonlyMap<string, LineCount | null> }>();
  const key = `${workspace}\u0000${runId}`;
  useEffect(() => {
    if (workspace === null || runId === undefined || changes === undefined || changes.length === 0 || changes.length > MAX_FILES) return;
    let cancelled = false;
    const counts = new Map<string, LineCount | null>();
    const queue = [...changes];
    const work = async (): Promise<void> => {
      for (let change = queue.shift(); change !== undefined && !cancelled; change = queue.shift()) {
        counts.set(change.path, await loadLineCount(workspace, runId, change));
      }
    };
    void Promise.all(Array.from({ length: PARALLEL_READS }, work)).then(() => {
      if (!cancelled) setLoaded({ key, counts });
    });
    return () => { cancelled = true; };
  }, [key, workspace, runId, changes]);
  return loaded?.key === key ? loaded.counts : EMPTY;
}

/** 合计；有任何一个文件算不出来就返回 undefined，不给出偏小的数字 */
export function totalLineCount(changes: readonly RunFileChange[], counts: ReadonlyMap<string, LineCount | null>): LineCount | undefined {
  let added = 0;
  let removed = 0;
  for (const change of changes) {
    const count = counts.get(change.path);
    if (count === undefined || count === null) return undefined;
    added += count.added;
    removed += count.removed;
  }
  return { added, removed };
}
