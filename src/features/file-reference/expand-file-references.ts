import { fencedCode, splitMarkdownCode } from "../../domain/markdown-code";
import { executeDesktopAgentTool } from "../../services/desktop-bridge";
import { splitMessageAttachments } from "./attachments";

/** 单文件引用注入上限（字节），超出截断并标注 */
export const FILE_REFERENCE_LIMIT_BYTES = 32 * 1024;

/**
 * @引用语法：行首或空白/括号后的 `@路径`，路径须含扩展名（避免 email 误匹配），
 * 末尾可以带 `:行` 或 `:起始行-结束行`，只引用文件的一部分。
 */
const FILE_REFERENCE_PATTERN = /(?:^|[\s([{<"'、，。；：！？（）「」『』【】《》])@(?:"([^"\r\n]+)"(:\d+(?:-\d+)?)?|([^\s@"'()（）「」『』【】《》，。；：！？]+))/gu;

/** 不加引号时会被当作引用结尾的字符 */
const NEEDS_QUOTES = /[\s@'()（）「」『』【】《》，。；：！？]/u;

/** 不加引号也能认出是文件：带扩展名或目录，或者像 README、LICENSE 那样全大写 */
function looksLikePath(path: string): boolean {
  return path.includes(".") || path.includes("/") || /^[A-Z][A-Z0-9_-]+$/u.test(path);
}

/** 1 起始的行号，两端都包含 */
export interface LineRange {
  start: number;
  end: number;
}

/** 生成能被 extractFileReferences 识别的引用 */
export function formatFileReference(path: string, range?: LineRange): string {
  const lines = range === undefined ? "" : range.start === range.end ? `:${range.start}` : `:${range.start}-${range.end}`;
  return `@${NEEDS_QUOTES.test(path) || !looksLikePath(path) ? `"${path}"` : path}${lines}`;
}

/**
 * 提取文本中的全部 @ 引用（去重保序），行号范围保留在末尾。
 * 代码里的 @ 是语法示例、注解或包名，附件里的 @ 是文件自己的内容，都不能当成引用，
 * 否则会把用户没有打算附带的本机文件一起发出去
 */
export function extractFileReferences(text: string): string[] {
  const seen = new Set<string>();
  const prose = splitMarkdownCode(splitMessageAttachments(text).text).filter((part) => !part.code).map((part) => part.text).join("\n");
  for (const match of prose.matchAll(FILE_REFERENCE_PATTERN)) {
    const raw = match[1] !== undefined ? match[1] + (match[2] ?? "") : match[3];
    if (raw === undefined) continue;
    if (match[1] === undefined && !looksLikePath(raw.replace(/:\d+(?:-\d+)?$/u, ""))) continue;
    const normalized = raw.replace(/\\/g, "/");
    if (!seen.has(normalized)) seen.add(normalized);
  }
  return [...seen];
}

export function hasFileReferences(text: string): boolean {
  return extractFileReferences(text).length > 0;
}

function truncateContent(content: string): string {
  if (content.length <= FILE_REFERENCE_LIMIT_BYTES) return content;
  return `${content.slice(0, FILE_REFERENCE_LIMIT_BYTES)}\n…[内容已截断：原始 ${content.length} 字节]`;
}

export type FileContentReader = (path: string) => Promise<string | undefined>;

async function expandReference(reference: string, readFile: FileContentReader): Promise<string> {
  const match = /^(.+?):(\d+)(?:-(\d+))?$/u.exec(reference);
  const path = match?.[1] ?? reference;
  const content = await readFile(path);
  if (content === undefined || content.length === 0) {
    return `【引用文件 ${path}】\n（无法读取：文件不存在于工作区或读取失败）`;
  }
  if (match === null) return `【引用文件 ${path}】\n${fencedCode(truncateContent(content))}`;

  const lines = content.replace(/\r\n/gu, "\n").split("\n");
  const first = Number(match[2]);
  const last = Math.min(Number(match[3] ?? first), lines.length);
  if (first < 1 || first > last) return `【引用文件 ${path}】\n（没有第 ${first} 行：文件共 ${lines.length} 行）`;
  return `【引用文件 ${path} 第 ${first === last ? first : `${first}-${last}`} 行】\n${fencedCode(truncateContent(lines.slice(first - 1, last).join("\n")))}`;
}

/**
 * 展开消息文本中的 @ 引用：正文原样保留，文件内容以结构化块追加在末尾。
 * 读取失败或不存在于工作区的引用以占位标注，不中断发送。
 */
export async function expandFileReferences(
  text: string,
  readFile: FileContentReader,
): Promise<string> {
  const references = extractFileReferences(text);
  if (references.length === 0) return text;

  const blocks = await Promise.all(references.map((reference) => expandReference(reference, readFile)));

  return `${text}\n\n${blocks.join("\n\n")}`;
}

/** 桌面端读取器：经工具沙箱 read_file 读取运行所属工作区内的文件（含边界校验），不跟随界面当前项目 */
export function createDesktopFileReader(workspace: string | null): FileContentReader {
  return async (path) => {
    const res = await executeDesktopAgentTool("read_file", { path }, workspace);
    return res.isError ? undefined : res.output;
  };
}
