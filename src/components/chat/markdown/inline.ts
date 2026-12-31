/** Markdown 行内解析：纯函数，不依赖 React */
import { findCodeEnd, runLength } from "../../../domain/markdown-code";
import { parseFileTarget, type FileTarget } from "./file-target";

export type Inline =
  | { readonly type: "text"; readonly text: string }
  | { readonly type: "code"; readonly text: string }
  | { readonly type: "strong" | "em" | "del"; readonly children: ReadonlyArray<Inline> }
  | { readonly type: "link"; readonly href: string; readonly children: ReadonlyArray<Inline> }
  | { readonly type: "file"; readonly target: FileTarget; readonly children: ReadonlyArray<Inline> }
  /** 八千代动作神态：（微笑）、(点头) */
  | { readonly type: "emote"; readonly text: string };

export interface InlineOptions {
  readonly emotes: boolean;
  /** 这段文字仍在输出，末尾的语法可能还没写完 */
  readonly unfinished: boolean;
}

const EMOTE = /(?:\([^\n()`[\]*]{1,30}[\u4e00-\u9fa5\u3040-\u30ff][^\n()`[\]*]{0,10}\)|（[^\n（）`[\]*]{1,30}[\u4e00-\u9fa5\u3040-\u30ff][^\n（）`[\]*]{0,10}）)/uy;
const AUTOLINK = /<([a-zA-Z][a-zA-Z\d+.-]{1,31}:[^\s<>]*)(>|$)/uy;
// 中文里网址后面常常不留空格，遇到汉字、假名和全角标点就算结束
const BARE_URL = /(?:https?:\/\/|mailto:)[^\s<>"'`|\\^{}\u2018-\u201f\u3000-\u30ff\u3400-\u9fff\uff00-\uffef]+/iuy;
const WORD = /[\p{L}\p{N}_]/u;

function matchAt(pattern: RegExp, source: string, index: number): RegExpExecArray | null {
  pattern.lastIndex = index;
  return pattern.exec(source);
}

/** 首尾各有一个空格时去掉，这样才能写出以反引号开头或结尾的代码 */
function trimCode(code: string): string {
  return code.length > 2 && code.startsWith(" ") && code.endsWith(" ") && code.trim() ? code.slice(1, -1) : code;
}

/**
 * 反斜杠转义。Windows 路径里的反斜杠要保留：`.`、`-`、`(` 等只有不紧跟在字母后面时才算转义，
 * 开头的 `\\服务器` 也原样保留。
 */
function escapedChar(source: string, index: number): string | undefined {
  const next = source[index + 1];
  if (next === undefined) return undefined;
  if (next === "\\") return WORD.test(source[index + 2] ?? "") && !/\S/u.test(source[index - 1] ?? "") ? undefined : "\\";
  if (/[_*`[\]~<>|#]/u.test(next)) return next;
  if (/[.\-()!+{}:]/u.test(next)) return /[\p{L}:]/u.test(source[index - 1] ?? "") ? undefined : next;
  return undefined;
}

export function safeHref(raw: string): string | undefined {
  if (!/^(?:https?:\/\/|mailto:)/iu.test(raw)) return undefined;
  try {
    new URL(raw);
    return raw;
  } catch {
    return undefined;
  }
}

/** 去掉网址末尾属于句子的标点；括号只在不成对时去掉 */
function trimUrl(url: string): string {
  let end = url.length;
  while (end > 0) {
    const last = url[end - 1];
    const body = url.slice(0, end);
    const unbalanced = (last === ")" && body.split(")").length > body.split("(").length)
      || (last === "]" && body.split("]").length > body.split("[").length);
    if (!unbalanced && !/[.,;:!?*_~]/u.test(last)) break;
    end -= 1;
  }
  return url.slice(0, end);
}

interface RawLink {
  readonly label: string;
  /** 还没写完时没有目标 */
  readonly target?: string;
  readonly end: number;
}

/** 读取 `[文字](目标 "标题")`，open 指向左方括号 */
function readLink(source: string, open: number, unfinished: boolean): RawLink | undefined {
  let depth = 0;
  let close = -1;
  for (let index = open; index < source.length && close === -1; index += 1) {
    const char = source[index];
    if (char === "\\") index += 1;
    else if (char === "`") {
      const run = runLength(source, index);
      const end = findCodeEnd(source, index + run, run);
      index = (end === -1 ? index : end) + run - 1;
    } else if (char === "[") depth += 1;
    else if (char === "]" && --depth === 0) close = index;
  }
  if (close === -1 || source[close + 1] !== "(") return undefined;
  const label = source.slice(open + 1, close);
  let index = close + 2;
  while (source[index] === " ") index += 1;
  let target = "";
  if (source[index] === "<") {
    const end = source.indexOf(">", index);
    if (end === -1) return unfinished ? { label, end: source.length } : undefined;
    target = source.slice(index + 1, end);
    index = end + 1;
  } else {
    let nested = 0;
    for (; index < source.length; index += 1) {
      const char = source[index];
      if (char === " " || (char === ")" && nested === 0)) break;
      if (char === "(") nested += 1;
      else if (char === ")") nested -= 1;
      target += char;
    }
  }
  const tail = /^\s*(?:"[^"]*"|'[^']*'|\([^()]*\))?\s*\)/u.exec(source.slice(index));
  if (tail === null) return unfinished ? { label, end: source.length } : undefined;
  return { label, target, end: index + tail[0].length };
}

function decodePath(target: string): string {
  try {
    return decodeURIComponent(target);
  } catch {
    return target;
  }
}

/** 找到能闭合强调的标记位置：前面不能是空白，下划线后面还必须是词边界 */
function findEmphasisEnd(source: string, from: number, char: string, size: number): number {
  let index = from;
  while (index < source.length) {
    if (source[index] === "\\") {
      index += 2;
      continue;
    }
    const run = runLength(source, index);
    if (source[index] === "`") {
      const end = findCodeEnd(source, index + run, run);
      index = end === -1 ? index + run : end + run;
      continue;
    }
    if (source[index] === char) {
      const closes = size === 1 ? run === 1 || run === 3 : run >= size;
      const boundary = char !== "_" || !WORD.test(source[index + run] ?? "");
      if (closes && boundary && index > from && !/\s/u.test(source[index - 1])) return index + run - size;
      index += run;
      continue;
    }
    index += 1;
  }
  return -1;
}

function readEmphasis(source: string, index: number, options: InlineOptions): { token: Inline; end: number } | undefined {
  const char = source[index];
  const run = runLength(source, index);
  if (char === "~" ? run !== 2 : run > 3) return undefined;
  const before = source[index - 1] ?? "";
  if (!/\S/u.test(source[index + run] ?? "")) return undefined;
  if (char === "_" && WORD.test(before)) return undefined;
  // 2*3*4 这样夹在字母数字之间的单个星号是乘号
  if (char === "*" && run === 1 && /[A-Za-z0-9]/u.test(before)) return undefined;
  const close = findEmphasisEnd(source, index + run, char, run);
  // 正在输出的加粗先按加粗显示，等收尾的星号到了也不会跳动
  const open = close === -1 && options.unfinished && char === "*" && run === 2;
  if (close === -1 && !open) return undefined;
  // __init__ 这类双下划线名字在代码对话里远比下划线加粗常见
  if (char === "_" && run === 2 && /^[a-z]+(?:_[a-z]+)*$/u.test(source.slice(index + run, close))) return undefined;
  const children = parseInline(source.slice(index + run, open ? source.length : close), { emotes: options.emotes, unfinished: open });
  const token: Inline = char === "~" ? { type: "del", children }
    : run === 1 ? { type: "em", children }
    : run === 2 ? { type: "strong", children }
    : { type: "strong", children: [{ type: "em", children }] };
  return { token, end: open ? source.length : close + run };
}

export function parseInline(source: string, options: InlineOptions): Inline[] {
  const tokens: Inline[] = [];
  let buffer = "";
  let index = 0;
  const emit = (token: Inline, end: number): void => {
    if (buffer) tokens.push({ type: "text", text: buffer });
    buffer = "";
    tokens.push(token);
    index = end;
  };
  const literal = (end: number): void => {
    buffer += source.slice(index, end);
    index = end;
  };

  while (index < source.length) {
    const char = source[index];

    if (char === "\\") {
      const escaped = escapedChar(source, index);
      if (escaped === undefined) literal(index + 1);
      else {
        buffer += escaped;
        index += 2;
      }
      continue;
    }

    if (char === "`") {
      const run = runLength(source, index);
      const end = findCodeEnd(source, index + run, run);
      if (end !== -1) emit({ type: "code", text: trimCode(source.slice(index + run, end)) }, end + run);
      else if (options.unfinished && run === 1 && index + 1 < source.length) emit({ type: "code", text: source.slice(index + 1) }, source.length);
      else literal(index + run);
      continue;
    }

    if (char === "<") {
      const match = matchAt(AUTOLINK, source, index);
      if (match !== null && (match[2] || options.unfinished)) {
        const href = match[2] ? safeHref(match[1]) : undefined;
        const end = index + match[0].length;
        if (href !== undefined) emit({ type: "link", href, children: [{ type: "text", text: match[1] }] }, end);
        else if (!match[2]) {
          buffer += match[1];
          index = end;
        } else literal(end);
        continue;
      }
    }

    if (char === "[" || (char === "!" && source[index + 1] === "[")) {
      const link = readLink(source, char === "!" ? index + 1 : index, options.unfinished);
      if (link !== undefined) {
        const children = parseInline(link.label, { emotes: false, unfinished: false });
        const href = link.target === undefined ? undefined : safeHref(link.target);
        const target = link.target === undefined || href !== undefined ? undefined : parseFileTarget(decodePath(link.target));
        // items[0](event) 是代码不是链接，去掉括号会丢内容
        if (href === undefined && target === undefined && /[\w)\]]/u.test(source[index - 1] ?? "")) {
          literal(index + 1);
          continue;
        }
        if (href !== undefined) emit({ type: "link", href, children }, link.end);
        else if (target !== undefined) emit({ type: "file", target, children }, link.end);
        else {
          // 不可点击的目标只保留文字，不把地址当正文展示
          if (buffer) tokens.push({ type: "text", text: buffer });
          buffer = "";
          tokens.push(...children);
          index = link.end;
        }
        continue;
      }
    }

    if ((char === "h" || char === "H" || char === "m" || char === "M") && !/[A-Za-z0-9]/u.test(source[index - 1] ?? "")) {
      const match = matchAt(BARE_URL, source, index);
      const reachesEnd = match !== null && index + match[0].length === source.length;
      if (match !== null && !(reachesEnd && options.unfinished)) {
        const text = trimUrl(match[0]);
        const href = safeHref(text);
        if (href !== undefined) {
          emit({ type: "link", href, children: [{ type: "text", text }] }, index + text.length);
          continue;
        }
      }
      if (match !== null) {
        literal(index + match[0].length);
        continue;
      }
    }

    if (char === "*" || char === "_" || char === "~") {
      const emphasis = readEmphasis(source, index, options);
      if (emphasis !== undefined) emit(emphasis.token, emphasis.end);
      else literal(index + runLength(source, index));
      continue;
    }

    if (options.emotes && (char === "(" || char === "（")) {
      const match = matchAt(EMOTE, source, index);
      if (match !== null) {
        emit({ type: "emote", text: match[0] }, index + match[0].length);
        continue;
      }
    }

    literal(index + 1);
  }
  if (buffer) tokens.push({ type: "text", text: buffer });
  return tokens;
}
