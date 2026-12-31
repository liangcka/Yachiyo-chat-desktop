import type { HLJSApi } from "highlight.js";
import { EMBEDDED, LANGUAGES, resolveLanguage } from "./languages";

export { languageOfPath, resolveLanguage } from "./languages";

export interface CodeToken {
  readonly text: string;
  readonly className?: string;
}

export type CodeLine = ReadonlyArray<CodeToken>;

/** 超过上限按纯文本显示，避免一段巨大的日志拖住界面 */
const MAX_BYTES = 100 * 1024;
const MAX_LINES = 3000;
const CACHE_ENTRIES = 160;
const CACHE_CHARS = 3_000_000;

const cache = new Map<string, { readonly lines: ReadonlyArray<CodeLine>; readonly size: number }>();
let cachedChars = 0;
let core: Promise<HLJSApi> | undefined;
const loading = new Map<string, Promise<void>>();

function cacheKey(code: string, language: string): string {
  return `${language}\u0000${code}`;
}

function remember(key: string, lines: ReadonlyArray<CodeLine>): void {
  cache.set(key, { lines, size: key.length });
  cachedChars += key.length;
  for (const [oldest, entry] of cache) {
    if (cache.size <= CACHE_ENTRIES && cachedChars <= CACHE_CHARS) break;
    cache.delete(oldest);
    cachedChars -= entry.size;
  }
}

/** 已经算过的结果直接取用，消息滚出再滚回时不会闪一下纯文本 */
export function peekHighlight(code: string, name: string): ReadonlyArray<CodeLine> | undefined {
  const language = resolveLanguage(name);
  return language === undefined ? undefined : cache.get(cacheKey(code, language))?.lines;
}

function withinLimits(code: string): boolean {
  if (code.length > MAX_BYTES) return false;
  let lines = 1;
  for (let index = code.indexOf("\n"); index !== -1; index = code.indexOf("\n", index + 1)) lines += 1;
  return lines <= MAX_LINES && new TextEncoder().encode(code).length <= MAX_BYTES;
}

async function loadCore(): Promise<HLJSApi> {
  core ??= import("highlight.js/lib/core").then((module) => module.default);
  return core;
}

async function loadLanguage(name: string): Promise<HLJSApi> {
  const hljs = await loadCore();
  await Promise.all([name, ...(EMBEDDED[name] ?? [])].map((id) => {
    let pending = loading.get(id);
    if (pending === undefined) {
      pending = LANGUAGES[id]().then((module) => hljs.registerLanguage(id, module.default));
      loading.set(id, pending);
      // 下载失败不缓存，下次再试
      pending.catch(() => loading.delete(id));
    }
    return pending;
  }));
  return hljs;
}

const ENTITIES: Readonly<Record<string, string>> = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#x27;": "'" };

/** 把高亮结果的 HTML 转成按行的片段。只认 span 与固定的几个实体，不经过 innerHTML */
function toLines(html: string): CodeLine[] {
  const lines: CodeToken[][] = [[]];
  const scopes: string[] = [];
  for (const match of html.matchAll(/<span class="([^"]*)">|<\/span>|[^<]+/gu)) {
    if (match[1] !== undefined) scopes.push(match[1]);
    else if (match[0] === "</span>") scopes.pop();
    else {
      const className = scopes.at(-1);
      match[0].replace(/&(?:amp|lt|gt|quot|#x27);/gu, (entity) => ENTITIES[entity]).split("\n").forEach((text, index) => {
        if (index > 0) lines.push([]);
        if (text) lines[lines.length - 1].push(className === undefined ? { text } : { text, className });
      });
    }
  }
  return lines;
}

/**
 * 对整段代码着色并按行返回，跨行的字符串与注释因此能正确延续。
 * 语言未知、代码过大或语法包加载失败时返回 undefined，调用方继续显示纯文本。
 */
export async function highlightLines(code: string, name: string): Promise<ReadonlyArray<CodeLine> | undefined> {
  const language = resolveLanguage(name);
  if (language === undefined || !withinLimits(code)) return undefined;
  const key = cacheKey(code, language);
  const known = cache.get(key);
  if (known !== undefined) {
    // 重新插入使最近用过的排到末尾
    cache.delete(key);
    cache.set(key, known);
    return known.lines;
  }
  try {
    const hljs = await loadLanguage(language);
    const lines = toLines(hljs.highlight(code, { language, ignoreIllegals: true }).value);
    if (!cache.has(key)) remember(key, lines);
    return lines;
  } catch {
    return undefined;
  }
}
