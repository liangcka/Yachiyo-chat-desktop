import type { LineCount } from "./diff-merge";
import "./line-counts.css";

/** 增删行数。没有差异时不显示，避免出现 +0 −0 */
export function LineCounts({ count, ja }: { count: LineCount | undefined; ja: boolean }) {
  if (count === undefined || (count.added === 0 && count.removed === 0)) return null;
  return (
    <span className="line-counts" title={ja ? `${count.added} 行追加、${count.removed} 行削除` : `新增 ${count.added} 行，删除 ${count.removed} 行`}>
      <span className="line-counts__added">+{count.added}</span>{" "}
      <span className="line-counts__removed">−{count.removed}</span>
    </span>
  );
}
