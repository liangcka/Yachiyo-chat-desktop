import { memo } from "react";
import type { CodeLine } from "./index";
import "./highlight.css";

/** 一行着色后的代码；行对象不变就不重新渲染，长代码边输出边着色时只更新末尾 */
export const CodeTokens = memo(function CodeTokens({ line, newline = false }: { line: CodeLine; newline?: boolean }) {
  return <>
    {line.map((token, index) => token.className === undefined
      ? token.text
      : <span key={index} className={token.className}>{token.text}</span>)}
    {newline ? "\n" : null}
  </>;
});

export function CodeText({ code, lines }: { code: string; lines?: ReadonlyArray<CodeLine> }) {
  if (lines === undefined) return <>{code}</>;
  return <>{lines.map((line, index) => <CodeTokens key={index} line={line} newline={index < lines.length - 1} />)}</>;
}
