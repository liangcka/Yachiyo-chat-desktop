import { Columns2, FileCode2, Loader2, Rows3 } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { readWorkspaceFile, type WorkspaceFileView } from "../../services/desktop-bridge";
import { readGitVersion } from "../../services/git-client";
import { toReviewHunks, type LineCount, type ReviewHunk } from "../editor/diff-merge";
import { HunkControls, HunkList } from "../editor/HunkList";
import { LineCounts } from "../editor/LineCounts";
import { PathLabel } from "../editor/PathLabel";
import { useHunkView } from "../editor/use-hunk-view";
import { CompareView } from "./CompareView";
import { describeChange, type GitRow } from "./git-rows";

interface Sides { before: WorkspaceFileView; after: WorkspaceFileView }

const ABSENT: WorkspaceFileView = { present: false, content: "", lossless: true, bom: false };
const NO_HUNKS: ReadonlyArray<ReviewHunk> = [];

/** 已暂存：HEAD 与暂存区相比；未暂存：暂存区与工作区相比；冲突：HEAD 与带冲突标记的工作区相比 */
async function readSides(workspace: string, row: GitRow): Promise<Sides | { error: string }> {
  const isNew = row.change === "added" || row.change === "untracked";
  const [before, after] = await Promise.all([
    isNew ? ABSENT : readGitVersion(workspace, row.originalPath ?? row.path, row.group === "unstaged"),
    row.change === "deleted" ? ABSENT : row.group === "staged" ? readGitVersion(workspace, row.path, true) : readWorkspaceFile(workspace, row.path),
  ]);
  if ("error" in before) return before;
  if ("error" in after) return after;
  return { before, after };
}

const withoutCarriageReturns = (text: string): string => text.replace(/\r\n/gu, "\n");

export interface GitDiffProps {
  workspace: string;
  row: GitRow;
  /** 变化即重新读取内容 */
  version: number;
  count: LineCount | null | undefined;
  resolvedTheme: "light" | "dark";
  ja: boolean;
  onOpenFile?: (path: string) => void;
}

export function GitDiff({ workspace, row, version, count, resolvedTheme, ja, onOpenFile }: GitDiffProps) {
  const t = (zh: string, jp: string) => (ja ? jp : zh);
  const [loaded, setLoaded] = useState<{ key: string; sides: Sides | { error: string } }>();
  const [compare, setCompare] = useState(false);

  useEffect(() => {
    if (row.nested) return;
    let cancelled = false;
    void readSides(workspace, row).then((sides) => {
      if (!cancelled) setLoaded({ key: row.key, sides });
    });
    return () => { cancelled = true; };
    // row 每次读取状态都是新对象，version 已经覆盖它的变化
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workspace, row.key, version]);

  // 换文件时不短暂显示上一个文件
  const sides = loaded?.key === row.key ? loaded.sides : undefined;
  const content = sides !== undefined && !("error" in sides) ? sides : undefined;
  const lossless = content !== undefined && content.before.lossless && content.after.lossless;
  // 仓库里通常是 LF，Windows 工作区可能是 CRLF，Git 自己也不把它算作改动
  const before = useMemo(() => withoutCarriageReturns(content?.before.content ?? ""), [content]);
  const after = useMemo(() => withoutCarriageReturns(content?.after.content ?? ""), [content]);
  const hunks = useMemo(() => (lossless ? toReviewHunks(before, after) : NO_HUNKS), [lossless, before, after]);
  const comparable = lossless && hunks?.length !== 0;
  const [view, listRef] = useHunkView(compare ? NO_HUNKS : hunks ?? NO_HUNKS, row.key);

  const body = () => {
    if (row.nested) {
      return <p className="review-content__placeholder">{t("这是另一个 Git 仓库，请在它自己的目录里查看与提交。", "これは別の Git リポジトリです。そのフォルダーで確認・コミットしてください。")}</p>;
    }
    if (sides === undefined) return <div className="review-content__loading task-review__loading"><Loader2 size={16} className="review-spin" /></div>;
    if ("error" in sides) return <p className="review-content__placeholder" role="alert">{sides.error}</p>;
    if (!sides.before.present && row.group !== "conflict" && row.change !== "added" && row.change !== "untracked") {
      return <p className="review-content__placeholder" role="alert">{t("读取不到改动之前的内容。", "変更前の内容を読み込めませんでした。")}</p>;
    }
    if (!lossless) return <p className="review-content__placeholder">{t("不是 UTF-8 文本，不显示差异。", "UTF-8 テキストではないため差分を表示しません。")}</p>;
    if (compare) return <CompareView path={row.path} before={before} after={after} resolvedTheme={resolvedTheme} />;
    if (hunks === undefined) return <p className="review-content__placeholder">{t("改动太大，没有逐块显示。可以切换到整份对比。", "変更が大きすぎるため、ブロックごとの表示を省略しました。ファイル全体の比較に切り替えられます。")}</p>;
    if (hunks.length === 0) {
      return (
        <p className="review-content__placeholder">
          {sides.before.content !== sides.after.content
            ? t("只有换行符不同，文字没有变化。", "改行コードだけが異なり、文字に変更はありません。")
            : t("文字没有变化，可能只改了文件名或权限。", "文字に変更はありません。名前または権限だけの変更の可能性があります。")}
        </p>
      );
    }
    return (
      <HunkList
        key={row.key}
        view={view}
        listRef={listRef}
        path={row.path}
        before={before}
        after={after}
        ja={ja}
        whole={!sides.before.present || !sides.after.present}
      />
    );
  };

  const compareLabel = compare ? t("只看改动部分", "変更箇所だけを表示") : t("整份对比", "ファイル全体を比較");
  const openLabel = t("在编辑器中打开", "エディターで開く");
  return (
    <div className="review-content">
      <header className="task-review__head">
        <p className="task-review__path" title={row.originalPath === undefined ? row.path : `${row.originalPath} → ${row.path}`}>
          <PathLabel path={row.path} />
          <LineCounts count={count ?? undefined} ja={ja} />
          <span className="task-review__source">
            {row.group === "staged" ? t("已暂存", "ステージ済み") : null}
            {row.group === "unstaged" ? describeChange(row.change, ja) : null}
            {row.group === "conflict" ? t("冲突未解决", "競合が未解決") : null}
          </span>
        </p>
        <div className="task-review__tools">
          {compare ? null : <HunkControls view={view} ja={ja} />}
          <span className="hunk-controls git-diff__tools">
            {comparable || compare ? (
              <button type="button" aria-label={compareLabel} title={compareLabel} onClick={() => setCompare(!compare)}>
                {compare ? <Rows3 size={14} /> : <Columns2 size={14} />}
              </button>
            ) : null}
            {onOpenFile !== undefined && row.change !== "deleted" && !row.nested ? (
              <button type="button" aria-label={openLabel} title={openLabel} onClick={() => onOpenFile(row.path)}><FileCode2 size={14} /></button>
            ) : null}
          </span>
        </div>
      </header>
      {body()}
    </div>
  );
}
