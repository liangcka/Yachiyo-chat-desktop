import { useEffect, useRef, useState } from "react";
import { highlightLines, peekHighlight, type CodeLine } from "./index";

/** 输出中的代码每隔这么久重新着色一次 */
const LIVE_INTERVAL_MS = 350;

interface Result {
  readonly code: string;
  readonly language: string;
  readonly lines: ReadonlyArray<CodeLine>;
}

/** 新增的部分还没着色时，前面的行沿用上次结果，最后一行起按纯文本显示 */
function extend(result: Result, code: string): ReadonlyArray<CodeLine> {
  const lastLine = result.code.lastIndexOf("\n") + 1;
  return [...result.lines.slice(0, -1), ...code.slice(lastLine).split("\n").map((text) => (text ? [{ text }] : []))];
}

/**
 * 着色结果到达前返回 undefined，由调用方显示同样排版的纯文本。
 * live 表示代码仍在输出，此时限频着色，避免拖慢输出。
 */
export function useHighlight(code: string, language: string, live = false): ReadonlyArray<CodeLine> | undefined {
  const [result, setResult] = useState<Result | undefined>(() => {
    const lines = peekHighlight(code, language);
    return lines === undefined ? undefined : { code, language, lines };
  });
  const latest = useRef(code);
  useEffect(() => { latest.current = code; }, [code]);

  const settledCode = live ? undefined : code;
  useEffect(() => {
    let cancelled = false;
    let painted: string | undefined;
    const paint = (): void => {
      const source = settledCode ?? latest.current;
      if (source === painted) return;
      painted = source;
      void highlightLines(source, language).then((lines) => {
        if (!cancelled && lines !== undefined) setResult({ code: source, language, lines });
      });
    };
    paint();
    if (settledCode !== undefined) return () => { cancelled = true; };
    const timer = setInterval(paint, LIVE_INTERVAL_MS);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [settledCode, language]);

  if (result === undefined || result.language !== language) return undefined;
  if (result.code === code) return result.lines;
  return result.code && code.startsWith(result.code) ? extend(result, code) : undefined;
}
