/** Markdown 块级解析：纯函数，不依赖 React */

export type CellAlign = "left" | "center" | "right" | undefined;

export interface ListItem {
  /** 有序列表保留原编号（含后面的点或括号），无序列表没有 */
  readonly number?: string;
  /** 任务清单的勾选状态，普通列表项没有 */
  readonly checked?: boolean;
  readonly blocks: ReadonlyArray<Block>;
}

export type Block =
  | { readonly type: "code"; readonly info: string; readonly code: string; readonly closed: boolean }
  | { readonly type: "heading"; readonly level: number; readonly text: string }
  | { readonly type: "rule" }
  | {
      readonly type: "table";
      readonly header: ReadonlyArray<string>;
      readonly aligns: ReadonlyArray<CellAlign>;
      readonly rows: ReadonlyArray<ReadonlyArray<string>>;
    }
  | { readonly type: "quote"; readonly blocks: ReadonlyArray<Block> }
  | { readonly type: "list"; readonly ordered: boolean; readonly items: ReadonlyArray<ListItem> }
  /** 一行正文 */
  | { readonly type: "line"; readonly text: string }
  /** 段落之间的间隙，连续空行只算一个 */
  | { readonly type: "spacer" };

const HEADING = /^(#{1,6})\s+(.*)$/u;
const RULE = /^(?:-{3,}|\*{3,}|_{3,})$/u;
const TABLE_DIVIDER = /^\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)*\|?$/u;
const FENCE = /^([ \t]*)(`{3,}|~{3,})(.*)$/u;
const LIST_MARKER = /^([ \t]*)([-*]|\d{1,9}[.)])([ \t]+)(.*)$/u;
const TASK_MARKER = /^\[([ xX])\][ \t]+(.*)$/u;
const TAB_WIDTH = 4;
/** 缩进达到这个宽度就算上一项的内容。模型在有序列表下常常只缩进两格 */
const NESTED_INDENT = 2;

interface Fence {
  readonly indent: number;
  readonly info: string;
  readonly closing: RegExp;
}

function indentWidth(line: string): number {
  let width = 0;
  for (const char of line) {
    if (char === " ") width += 1;
    else if (char === "\t") width += TAB_WIDTH;
    else break;
  }
  return width;
}

/** 去掉最多 width 列缩进；制表符只被占用一部分时，余下的列补成空格 */
function dedent(line: string, width: number): string {
  let index = 0;
  let removed = 0;
  while (removed < width && (line[index] === " " || line[index] === "\t")) {
    removed += line[index] === "\t" ? TAB_WIDTH : 1;
    index += 1;
  }
  return " ".repeat(Math.max(0, removed - width)) + line.slice(index);
}

function readFence(line: string): Fence | undefined {
  const match = FENCE.exec(line);
  if (match === null) return undefined;
  const [, indent, marker, info] = match;
  // 反引号围栏的附加信息里不能再有反引号，否则那是写在一行里的行内代码
  if (marker.startsWith("`") && info.includes("`")) return undefined;
  return {
    indent: indentWidth(indent),
    info: info.trim(),
    closing: new RegExp(`^[ \\t]*${marker[0]}{${marker.length},}[ \\t]*$`, "u"),
  };
}

interface Marker {
  readonly indent: number;
  readonly ordered: boolean;
  readonly number?: string;
  /** 正文相对行首的列宽，续行按它去掉缩进 */
  readonly width: number;
  readonly content: string;
}

function readMarker(line: string): Marker | undefined {
  const match = LIST_MARKER.exec(line);
  if (match === null) return undefined;
  const [, lead, marker, gap, content] = match;
  const indent = indentWidth(lead);
  const ordered = marker.length > 1;
  return {
    indent,
    ordered,
    ...(ordered ? { number: marker } : {}),
    width: indent + marker.length + (indentWidth(gap) > TAB_WIDTH ? 1 : indentWidth(gap)),
    content,
  };
}

/** 按竖线拆分单元格。转义的竖线和行内代码里的竖线属于内容 */
export function splitTableRow(row: string): string[] {
  const source = row.trim().replace(/^\|/u, "");
  const cells: string[] = [];
  let cell = "";
  let codeRun = 0;
  for (let index = 0; index < source.length; index += 1) {
    const char = source[index];
    if (char === "\\" && source[index + 1] === "|") {
      cell += "|";
      index += 1;
    } else if (char === "`") {
      let run = 1;
      while (source[index + run] === "`") run += 1;
      if (codeRun === 0) codeRun = source.indexOf("`".repeat(run), index + run) === -1 ? 0 : run;
      else if (codeRun === run) codeRun = 0;
      cell += "`".repeat(run);
      index += run - 1;
    } else if (char === "|" && codeRun === 0) {
      cells.push(cell.trim());
      cell = "";
    } else {
      cell += char;
    }
  }
  if (cell.trim() || cells.length === 0) cells.push(cell.trim());
  return cells;
}

function readAlign(divider: string): CellAlign {
  const left = divider.startsWith(":");
  const right = divider.endsWith(":");
  if (left && right) return "center";
  if (right) return "right";
  return left ? "left" : undefined;
}

function nextContentLine(lines: ReadonlyArray<string>, from: number): number {
  let index = from;
  while (index < lines.length && !lines[index].trim()) index += 1;
  return index;
}

/** 收集一个列表项的全部内容行（已去掉该项的缩进），rows 是它们各自在 lines 里的行号，next 是下一行的位置 */
function readItemLines(lines: ReadonlyArray<string>, start: number, listIndent: number, marker: Marker): { content: string[]; rows: number[]; next: number } {
  const content = [marker.content];
  const rows = [start];
  let fence = readFence(marker.content);
  let index = start + 1;
  while (index < lines.length) {
    const line = lines[index];
    if (fence !== undefined) {
      // 模型常常忘记给列表里的代码加缩进，因此围栏闭合之前的行都算在这一项里
      content.push(dedent(line, marker.width));
      rows.push(index);
      if (fence.closing.test(line)) fence = undefined;
      index += 1;
      continue;
    }
    if (!line.trim()) {
      const following = nextContentLine(lines, index);
      if (following >= lines.length || indentWidth(lines[following]) < listIndent + NESTED_INDENT) break;
      content.push("");
      rows.push(index);
      index = following;
      continue;
    }
    if (indentWidth(line) < listIndent + NESTED_INDENT) break;
    const inner = dedent(line, marker.width);
    fence = readFence(inner);
    content.push(inner);
    rows.push(index);
    index += 1;
  }
  return { content, rows, next: index };
}

/** 告知一个代码块（含围栏）所在的行，end 不含该行；嵌套在列表和引用里的也会换算到最外层 */
type ReportCode = (start: number, end: number) => void;

function readList(lines: ReadonlyArray<string>, start: number, first: Marker, reportCode: ReportCode): { block: Block; next: number } {
  const items: ListItem[] = [];
  let marker: Marker | undefined = first;
  let index = start;
  let next = start;
  while (marker !== undefined) {
    const item = readItemLines(lines, index, first.indent, marker);
    const task = TASK_MARKER.exec(item.content[0]);
    if (task !== null) item.content[0] = task[2];
    items.push({
      ...(marker.number !== undefined ? { number: marker.number } : {}),
      ...(task !== null ? { checked: task[1] !== " " } : {}),
      blocks: parseLines(item.content, (from, to) => reportCode(item.rows[from], item.rows[to - 1] + 1)).map(({ block }) => block),
    });
    next = item.next;
    index = nextContentLine(lines, next);
    const candidate = index < lines.length ? readMarker(lines[index]) : undefined;
    marker = candidate !== undefined && candidate.ordered === first.ordered && candidate.indent < first.indent + NESTED_INDENT
      ? candidate : undefined;
  }
  return { block: { type: "list", ordered: first.ordered, items }, next };
}

interface LineBlock {
  readonly block: Block;
  readonly start: number;
  /** 不含该行 */
  readonly end: number;
}

function parseLines(lines: ReadonlyArray<string>, reportCode: ReportCode): LineBlock[] {
  const blocks: LineBlock[] = [];
  let blank = false;
  const push = (block: Block, start: number, end: number): void => {
    // 代码块自带外边距，与它相邻的空行不再占位
    const previous = blocks.at(-1);
    if (blank && previous !== undefined && previous.block.type !== "code" && block.type !== "code") {
      blocks.push({ block: { type: "spacer" }, start: previous.end, end: start });
    }
    blank = false;
    blocks.push({ block, start, end });
  };

  let index = 0;
  while (index < lines.length) {
    const start = index;
    const line = lines[index];
    const trimmed = line.trim();
    index += 1;
    if (!trimmed) {
      blank = true;
      continue;
    }

    const fence = readFence(line);
    if (fence !== undefined) {
      const code: string[] = [];
      let closed = false;
      while (index < lines.length && !closed) {
        closed = fence.closing.test(lines[index]);
        if (!closed) code.push(dedent(lines[index], fence.indent));
        index += 1;
      }
      reportCode(start, index);
      push({ type: "code", info: fence.info, code: code.join("\n"), closed }, start, index);
      continue;
    }

    const marker = readMarker(line);
    if (marker !== undefined) {
      const list = readList(lines, start, marker, reportCode);
      push(list.block, start, list.next);
      index = list.next;
      continue;
    }

    const heading = HEADING.exec(trimmed);
    if (heading !== null) {
      push({ type: "heading", level: heading[1].length, text: heading[2].replace(/\s+#+$/u, "") }, start, index);
      continue;
    }

    if (RULE.test(trimmed)) {
      push({ type: "rule" }, start, index);
      continue;
    }

    // 表头行后紧跟分隔行才成立，流式输出中途不会误判
    const divider = lines[index]?.trim() ?? "";
    if (trimmed.includes("|") && divider.includes("|") && TABLE_DIVIDER.test(divider)) {
      index += 1;
      const rows: string[][] = [];
      while (index < lines.length && lines[index].includes("|")) rows.push(splitTableRow(lines[index++]));
      push({ type: "table", header: splitTableRow(trimmed), aligns: splitTableRow(divider).map(readAlign), rows }, start, index);
      continue;
    }

    if (trimmed.startsWith(">")) {
      const quoted: string[] = [];
      index = start;
      while (index < lines.length && lines[index].trimStart().startsWith(">")) {
        quoted.push(lines[index].trimStart().replace(/^>[ \t]?/u, ""));
        index += 1;
      }
      push({ type: "quote", blocks: parseLines(quoted, (from, to) => reportCode(start + from, start + to)).map(({ block }) => block) }, start, index);
      continue;
    }

    push({ type: "line", text: line }, start, index);
  }
  return blocks;
}

/** 每一行是否属于代码块（含围栏），判断与显示时完全一致 */
export function codeBlockLines(lines: ReadonlyArray<string>): boolean[] {
  const code = lines.map(() => false);
  if (lines.some((line) => /`{3}|~{3}/u.test(line))) parseLines(lines, (start, end) => code.fill(true, start, end));
  return code;
}

export interface SourceBlock {
  readonly block: Block;
  /** 在全文中的起始位置，同一个块在流式输出期间保持不变，用作列表键 */
  readonly start: number;
  readonly source: string;
}

export function parseBlocks(text: string, base = 0): SourceBlock[] {
  const lines = text.split("\n");
  const offsets: number[] = [];
  let offset = 0;
  for (const line of lines) {
    offsets.push(offset);
    offset += line.length + 1;
  }
  return parseLines(lines, () => undefined).map(({ block, start, end }) => ({
    block,
    start: base + offsets[start],
    source: text.slice(offsets[start], end < offsets.length ? offsets[end] : text.length),
  }));
}

/**
 * 逐帧追加文本时的增量解析。
 * 后续内容最多影响最后两个块（表头与分隔行、列表与下一个编号），因此只从倒数第二块重新解析，
 * 之前的块沿用同一个对象，配合 memo 组件就不会重复渲染。
 */
export function createBlockParser(): (text: string) => ReadonlyArray<SourceBlock> {
  let source = "";
  let blocks: ReadonlyArray<SourceBlock> = [];
  return (text) => {
    if (text === source) return blocks;
    let keep = 0;
    if (source && text.startsWith(source)) {
      let unstable = 2;
      keep = blocks.length;
      while (keep > 0 && unstable > 0) {
        keep -= 1;
        if (blocks[keep].block.type !== "spacer") unstable -= 1;
      }
    }
    const base = keep > 0 ? blocks[keep].start : 0;
    const previous = new Map(blocks.slice(keep).map((entry) => [entry.start, entry]));
    const tail = parseBlocks(text.slice(base), base).map((entry) => {
      const known = previous.get(entry.start);
      return known !== undefined && known.source === entry.source && known.block.type === entry.block.type ? known : entry;
    });
    blocks = [...blocks.slice(0, keep), ...tail];
    source = text;
    return blocks;
  };
}
