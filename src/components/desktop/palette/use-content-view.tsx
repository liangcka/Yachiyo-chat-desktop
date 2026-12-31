import { useEffect, useMemo, useState } from "react";
import type { EditorLocation } from "../../../app/use-editor-workspace";
import { searchWorkspaceContent, type ContentFile, type ContentQuery, type ContentSummary } from "../../../services/desktop-bridge";
import { FileTypeIcon } from "../../FileTypeIcon";
import type { PaletteView } from "./view";

export type ContentOptions = Omit<ContentQuery, "text">;

/** 本次启动内最后一次搜索的内容，再次打开搜索时带入 */
let lastSearch = "";

export function lastContentSearch(): string {
  return lastSearch;
}

/** 停止输入这么久（毫秒）后才开始搜索 */
const DEBOUNCE = 160;

interface SearchState {
  /** 结果属于哪一次查询 */
  key: string;
  files: readonly ContentFile[];
  outcome?: ContentSummary | { error: string };
}

/** 边搜边显示：结果按文件逐批到达；查询变化时中止旧的搜索，在新结果到达前保留旧结果 */
function useContentSearch(workspace: string | null, query: ContentQuery): { state: SearchState; current: boolean } {
  const { text, caseSensitive, wholeWord, regex } = query;
  const key = JSON.stringify([workspace, text, caseSensitive, wholeWord, regex]);
  const [state, setState] = useState<SearchState>({ key: "", files: [] });
  useEffect(() => {
    if (workspace === null || text === "") return;
    let current = true;
    let running = false;
    // 每次搜索的第一条消息都从空列表开始：清空后重搜同一个词时，不能接在上一次的结果后面
    let first = true;
    const update = (change: (previous: SearchState) => SearchState) => {
      if (!current) return;
      const fresh = first;
      first = false;
      setState((previous) => change(fresh ? { key, files: [] } : previous));
    };
    const timer = window.setTimeout(() => {
      running = true;
      lastSearch = text;
      void searchWorkspaceContent(workspace, { text, caseSensitive, wholeWord, regex }, (files) => {
        update((previous) => ({ ...previous, files: [...previous.files, ...files] }));
      }).then((outcome) => {
        running = false;
        update((previous) => ({ ...previous, outcome }));
      });
    }, DEBOUNCE);
    return () => {
      current = false;
      window.clearTimeout(timer);
      if (running) void searchWorkspaceContent(workspace, { text: "", caseSensitive: false, wholeWord: false, regex: false }, () => {});
    };
  }, [key, workspace, text, caseSensitive, wholeWord, regex]);
  return { state, current: state.key === key };
}

/** regex 库的报错有好几行，只取说明原因的最后一句 */
function errorText(error: string, ja: boolean): string {
  const reason = /error: (.+)$/mu.exec(error)?.[1];
  if (reason === undefined) return error;
  return ja ? `正規表現が正しくありません：${reason}` : `正则表达式有误：${reason}`;
}

export function useContentView(
  active: boolean,
  workspace: string | null,
  query: ContentQuery,
  onOpen: (path: string, location: EditorLocation) => void,
  ja: boolean,
): PaletteView {
  const { state, current } = useContentSearch(active ? workspace : null, query);
  const { files, outcome } = state;
  const sections = useMemo(() => files.map((file) => {
    const nameStart = file.path.lastIndexOf("/") + 1;
    return {
      key: file.path,
      heading: (
        <>
          <FileTypeIcon path={file.path} className="command-palette__icon" size={13} />
          <span className="command-palette__label">{file.path.slice(nameStart)}</span>
          <span className="command-palette__detail">{file.path.slice(0, Math.max(0, nameStart - 1))}</span>
          <span className="command-palette__count">{file.matches.length}</span>
        </>
      ),
      items: file.matches.map((match) => ({
        key: `${file.path}:${match.line}:${match.column}`,
        run: () => onOpen(file.path, { line: match.line, column: match.column, endLine: match.line, endColumn: match.endColumn }),
        content: (
          <>
            <span className="command-palette__line">{match.line}</span>
            <code className="command-palette__code">{match.text.slice(0, match.start)}<mark>{match.text.slice(match.start, match.end)}</mark>{match.text.slice(match.end)}</code>
          </>
        ),
      })),
    };
  }), [files, onOpen]);

  if (!active || workspace === null) return { sections: [] };
  if (query.text === "") return { sections: [], empty: ja ? "プロジェクト内の文字列を検索します" : "输入要在项目里查找的内容" };
  const searching = ja ? "検索中…" : "正在搜索…";
  if (!current) return { sections, stale: true, empty: searching, status: searching };
  if (outcome === undefined) return { sections, empty: searching, status: searching };
  if ("error" in outcome) return { sections: [], empty: errorText(outcome.error, ja) };
  const { matches, files: count, limited } = outcome;
  return {
    sections,
    empty: ja ? "一致する内容はありません" : "没有找到匹配的内容",
    status: matches === 0 ? undefined : limited
      ? (ja ? `結果が多いため、先頭の ${matches} 件だけを表示しています` : `结果很多，只显示前 ${matches} 处`)
      : (ja ? `${count} ファイル、${matches} 件` : `${count} 个文件，${matches} 处`),
  };
}
