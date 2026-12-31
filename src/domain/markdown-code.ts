import { codeBlockLines } from "./markdown-blocks";

/** 从 index 起连续有几个相同的字符 */
export function runLength(source: string, index: number): number {
  let end = index + 1;
  while (source[end] === source[index]) end += 1;
  return end - index;
}

/** 找到长度恰好相同的反引号；更长或更短的都属于代码内容 */
export function findCodeEnd(source: string, from: number, run: number): number {
  let index = source.indexOf("`", from);
  while (index !== -1) {
    const length = runLength(source, index);
    if (length === run) return index;
    index = source.indexOf("`", index + length);
  }
  return -1;
}

/** 围栏比正文里最长的一串反引号多一个，正文自带的围栏不会提前结束代码块 */
export function fencedCode(text: string, language = ""): string {
  const longest = (text.match(/`+/gu) ?? []).reduce((max, run) => Math.max(max, run.length), 2);
  const fence = "`".repeat(longest + 1);
  return `${fence}${language}\n${text}\n${fence}`;
}

type Push = (code: boolean, text: string) => void;

/** 一行正文里的行内代码。落单的反引号和用反斜杠转义的反引号都是普通文字 */
function splitLine(line: string, push: Push): void {
  let from = 0;
  let index = line.indexOf("`");
  while (index !== -1) {
    let slashes = 0;
    while (index - slashes > from && line[index - slashes - 1] === "\\") slashes += 1;
    const run = slashes % 2 === 1 ? 1 : runLength(line, index);
    const end = slashes % 2 === 1 ? -1 : findCodeEnd(line, index + run, run);
    if (end === -1) {
      index = line.indexOf("`", index + run);
      continue;
    }
    push(false, line.slice(from, index));
    push(true, line.slice(index, end + run));
    from = end + run;
    index = line.indexOf("`", from);
  }
  push(false, line.slice(from));
}

/** 按显示时的规则把 Markdown 文字切成代码（代码块连同围栏，以及行内代码）与其余部分，依次拼起来就是原文 */
export function splitMarkdownCode(text: string): { readonly code: boolean; readonly text: string }[] {
  const parts: { code: boolean; text: string }[] = [];
  const push: Push = (code, piece) => {
    const last = parts.at(-1);
    if (last?.code === code) last.text += piece;
    else if (piece) parts.push({ code, text: piece });
  };
  const lines = text.split("\n");
  const blocks = codeBlockLines(lines.map((line) => line.replace(/\r$/u, "")));
  lines.forEach((line, row) => {
    const source = row === lines.length - 1 ? line : `${line}\n`;
    if (blocks[row]) push(true, source);
    else splitLine(source, push);
  });
  return parts;
}

/** 去掉联网回复里的 [n] 引用标记。代码里的 [0] 是下标，必须原样保留 */
export function stripCitationMarkers(text: string): string {
  return splitMarkdownCode(text).map((part) => (part.code ? part.text : part.text.replace(/\[\d{1,2}\]/gu, ""))).join("");
}
