import { useMemo } from "react";
import type { Locale } from "../../domain/chat";
import { CodeTokens } from "../../features/highlight/CodeText";
import { languageOfPath } from "../../features/highlight";
import { useHighlight } from "../../features/highlight/use-highlight";
import { toReviewHunks } from "../editor/diff-merge";
import "../../styles/agent-tools.css";

function snippet(value: unknown): string | undefined {
  return typeof value === "string" ? value.replace(/\r\n/gu, "\n") : undefined;
}

export function EditFileDiff({ args, locale }: { args?: Record<string, unknown>; locale: Locale }) {
  const old = snippet(args?.old_string);
  const next = snippet(args?.new_string);
  const hunks = useMemo(() => old !== undefined && next !== undefined ? toReviewHunks(old, next) : [], [old, next]);
  // 前后两侧各自整段着色再按行取用，跨行的注释与字符串才不会串色
  const path = args?.path ?? args?.file_path;
  const language = (typeof path === "string" ? languageOfPath(path) : undefined) ?? "";
  const oldLines = useHighlight(old ?? "", language);
  const nextLines = useHighlight(next ?? "", language);
  if (old === undefined || next === undefined) return null;
  const isJa = locale === "ja-JP";
  const label = isJa ? "変更箇所のプレビュー" : "片段改动预览";
  return (
    <section className="edit-file-diff" aria-label={label}>
      <div className="edit-file-diff__header">
        <span>{label}</span>
        {args?.replace_all === true ? <span>{isJa ? "一致箇所をすべて置換" : "替换所有匹配处"}</span> : null}
      </div>
      <div className="edit-file-diff__body" role="region" aria-label={isJa ? "差分の行" : "差异行"}>
        {hunks === undefined ? <p>{isJa ? "変更が大きいため比較を省略しました" : "改动太大，没有逐行比较"}</p> : hunks.length === 0 ? <p>{isJa ? "内容の差分はありません" : "片段内容无差异"}</p> : hunks.map((hunk) => {
          let oldLine = hunk.oldStart;
          let newLine = hunk.newStart;
          return <div key={`${hunk.oldStart}-${hunk.newStart}`}>
            <div className="edit-file-diff__range">@@ -{hunk.oldStart} +{hunk.newStart} @@</div>
            {hunk.lines.map((line, index) => {
              const oldNo = line.type === "add" ? "" : oldLine++;
              const newNo = line.type === "del" ? "" : newLine++;
              const tokens = newNo === "" ? oldLines?.[Number(oldNo) - 1] : nextLines?.[newNo - 1];
              return <div className={`edit-file-diff__line edit-file-diff__line--${line.type}`} key={index}>
                <span className="edit-file-diff__number" aria-hidden="true">{oldNo}</span>
                <span className="edit-file-diff__number" aria-hidden="true">{newNo}</span>
                <span className="edit-file-diff__sign">{line.type === "add" ? "+" : line.type === "del" ? "−" : " "}</span>
                <code>{tokens !== undefined && line.text ? <CodeTokens line={tokens} /> : line.text || " "}</code>
              </div>;
            })}
          </div>;
        })}
      </div>
    </section>
  );
}
