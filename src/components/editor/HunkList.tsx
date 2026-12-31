import { ChevronDown, ChevronUp, WrapText } from "lucide-react";
import { memo, useMemo, type CSSProperties, type ReactNode, type RefObject } from "react";
import { languageOfPath, type CodeLine } from "../../features/highlight";
import { CodeTokens } from "../../features/highlight/CodeText";
import { useHighlight } from "../../features/highlight/use-highlight";
import type { ReviewHunk } from "./diff-merge";
import type { HunkView } from "./use-hunk-view";
import "./hunk-list.css";

/** 逐块跳转与自动换行 */
export function HunkControls({ view, ja }: { view: HunkView; ja: boolean }) {
  const previous = ja ? "前の変更ブロック" : "上一个改动块";
  const next = ja ? "次の変更ブロック" : "下一个改动块";
  const wrap = ja ? "折り返し" : "自动换行";
  return (
    <span className="hunk-controls">
      {view.hunks.length > 1 ? <>
        <button type="button" onClick={() => view.jump(-1)} aria-label={previous} title={`${previous} (Shift+F7)`}><ChevronUp size={14} /></button>
        <span className="hunk-controls__position" role="status">{view.current + 1}/{view.hunks.length}</span>
        <button type="button" onClick={() => view.jump(1)} aria-label={next} title={`${next} (F7)`}><ChevronDown size={14} /></button>
      </> : null}
      <button type="button" onClick={view.toggleWrap} aria-pressed={view.wrap} aria-label={wrap} title={wrap}><WrapText size={14} /></button>
    </span>
  );
}

const SIGN = { ctx: " ", add: "+", del: "−" } as const;

const HunkLines = memo(function HunkLines({ hunk, oldLines, newLines }: {
  hunk: ReviewHunk;
  oldLines: ReadonlyArray<CodeLine> | undefined;
  newLines: ReadonlyArray<CodeLine> | undefined;
}) {
  let nextOld = hunk.oldStart;
  let nextNew = hunk.newStart;
  return <>{hunk.lines.map((line, index) => {
    const oldNo = line.type === "add" ? undefined : nextOld++;
    const newNo = line.type === "del" ? undefined : nextNew++;
    const tokens = newNo !== undefined ? newLines?.[newNo - 1] : oldNo !== undefined ? oldLines?.[oldNo - 1] : undefined;
    return (
      <div key={index} className={`hunk-line hunk-line--${line.type}`}>
        <span className="hunk-line__gutter">
          <i aria-hidden="true">{oldNo}</i>
          <i aria-hidden="true">{newNo}</i>
          <b>{SIGN[line.type]}</b>
        </span>
        <code>{tokens !== undefined && line.text ? <CodeTokens line={tokens} /> : line.text || " "}</code>
      </div>
    );
  })}</>;
});

/** 按行数上限截取要显示的块 */
function takeRows(hunks: ReadonlyArray<ReviewHunk>, rows: number): { shown: ReviewHunk[]; hidden: number } {
  const shown: ReviewHunk[] = [];
  let left = rows;
  let hidden = 0;
  for (const hunk of hunks) {
    if (hunk.lines.length <= left) shown.push(hunk);
    else {
      if (left > 0) shown.push({ ...hunk, lines: hunk.lines.slice(0, left) });
      hidden += hunk.lines.length - Math.max(0, left);
    }
    left -= hunk.lines.length;
  }
  return { shown, hidden };
}

export interface HunkListProps {
  view: HunkView;
  listRef: RefObject<HTMLDivElement | null>;
  path: string;
  /** 两侧的完整内容：整份着色后按行取用，跨行的注释与字符串才不会串色 */
  before: string;
  after: string;
  ja: boolean;
  /** 整份新增或删除的文件只有一块，不显示块标题 */
  whole?: boolean;
  isPicked?: (index: number) => boolean;
  /** 块标题右侧的操作 */
  renderPick?: (index: number) => ReactNode;
}

export function HunkList({ view, listRef, path, before, after, ja, whole = false, isPicked, renderPick }: HunkListProps) {
  const language = languageOfPath(path) ?? "";
  const oldLines = useHighlight(before, language);
  const newLines = useHighlight(after, language);
  const { shown, hidden } = useMemo(() => takeRows(view.hunks, view.rows), [view.hunks, view.rows]);
  const lastLine = view.hunks.reduce((last, hunk) => Math.max(last, hunk.oldStart + hunk.lines.length, hunk.newStart + hunk.lines.length), 0);
  return (
    <div
      ref={listRef}
      className={`hunk-list${view.wrap ? " hunk-list--wrap" : ""}`}
      style={{ "--line-digits": Math.max(2, String(lastLine).length) } as CSSProperties}
      role="region"
      aria-label={ja ? "差分" : "差异"}
      onScroll={view.followScroll}
    >
      <div className="hunk-list__canvas">
        {shown.map((hunk, index) => (
          <article key={`${hunk.oldStart}-${hunk.newStart}`} data-hunk className={`hunk${isPicked?.(index) ? " hunk--picked" : ""}`}>
            {whole ? null : (
              <header className="hunk__head">
                <div className="hunk__bar">
                  <span className="hunk__range">@@ -{hunk.oldStart} +{hunk.newStart} @@</span>
                  {renderPick?.(index)}
                </div>
              </header>
            )}
            <HunkLines hunk={hunk} oldLines={oldLines} newLines={newLines} />
          </article>
        ))}
        {hidden > 0 ? (
          <button type="button" className="hunk-list__more" onClick={view.showMore}>
            {ja ? `残り ${hidden} 行。続きを表示` : `还有 ${hidden} 行，继续显示`}
          </button>
        ) : null}
      </div>
    </div>
  );
}
