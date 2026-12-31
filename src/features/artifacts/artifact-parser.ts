import type { ChatMessage, MessageStatus } from "../../domain/chat";

export type ArtifactType = "html" | "svg" | "mermaid" | "react" | "markdown";
export type ArtifactSourceKind = "tag" | "fence";

export interface ArtifactParserOptions {
  /** 是否解析 `<antArtifact>` / `<artifact>` 自定义标签（默认 true） */
  readonly enableTags?: boolean;
  /** 允许从标准 Markdown 代码块提取的产物类型（默认 html / svg / mermaid / react） */
  readonly enabledCodeTypes?: ReadonlyArray<ArtifactType>;
  /** 标准代码块提取为产物的最小行数门槛（仅闭合后判定，默认 1） */
  readonly minCodeLines?: number;
  /** 流式未闭合时是否提前识别为 streaming 产物（默认 true） */
  readonly allowUnclosedStreaming?: boolean;
}

export interface ParsedArtifactBlock {
  readonly id: string;
  readonly hasExplicitId: boolean;
  readonly hasExplicitTitle: boolean;
  readonly type: ArtifactType;
  readonly mimeType: string;
  readonly title: string;
  readonly language: string;
  readonly code: string;
  readonly closed: boolean;
  readonly sourceKind: ArtifactSourceKind;
  readonly lineCount: number;
  readonly rawLength: number;
  readonly startOffset: number;
  readonly endOffset: number;
}

export type MessageContentPart =
  | { readonly kind: "markdown"; readonly text: string }
  | { readonly kind: "artifact"; readonly artifact: ParsedArtifactBlock };

export interface ParseMessageArtifactsResult {
  readonly parts: ReadonlyArray<MessageContentPart>;
  readonly artifacts: ReadonlyArray<ParsedArtifactBlock>;
  /** 文本末尾存在尚未收到 `>` 的半截自定义开标签 */
  readonly hasPendingTag: boolean;
}

export interface ArtifactVersion {
  readonly version: number;
  readonly isLatest: boolean;
  readonly artifactId: string;
  readonly messageId: string;
  readonly messageCreatedAt: number;
  readonly messageStatus: MessageStatus;
  readonly type: ArtifactType;
  readonly mimeType: string;
  readonly title: string;
  readonly hasExplicitTitle: boolean;
  readonly language: string;
  readonly code: string;
  readonly closed: boolean;
  /** 仅当语法未闭合且所属消息仍处于 streaming 时为 true */
  readonly isStreaming: boolean;
  readonly sourceKind: ArtifactSourceKind;
  readonly lineCount: number;
}

export interface ArtifactRecord {
  readonly id: string;
  readonly title: string;
  readonly hasExplicitTitle: boolean;
  readonly type: ArtifactType;
  readonly mimeType: string;
  readonly versions: ReadonlyArray<ArtifactVersion>;
  readonly latestVersion: ArtifactVersion;
  readonly updatedAt: number;
}

const DEFAULT_ENABLED_CODE_TYPES: ReadonlyArray<ArtifactType> = [
  "html",
  "svg",
  "mermaid",
  "react",
];

const MIME_BY_TYPE: Record<ArtifactType, string> = {
  html: "text/html",
  svg: "image/svg+xml",
  mermaid: "application/vnd.ant.mermaid",
  react: "application/vnd.ant.react",
  markdown: "text/markdown",
};

const DEFAULT_LANGUAGE_BY_TYPE: Record<ArtifactType, string> = {
  html: "html",
  svg: "svg",
  mermaid: "mermaid",
  react: "tsx",
  markdown: "markdown",
};

const DEFAULT_TITLE_BY_TYPE: Record<ArtifactType, string> = {
  html: "HTML",
  svg: "SVG",
  mermaid: "Mermaid",
  react: "React",
  markdown: "Markdown",
};

/**
 * 将自定义标签 type/language 或围栏语言标识归一化为内部 ArtifactType。
 */
export function normalizeArtifactType(raw: string | undefined): ArtifactType | undefined {
  if (!raw) return undefined;
  const value = raw.trim().toLowerCase();
  if (!value) return undefined;

  if (value === "html" || value === "htm" || value === "text/html") {
    return "html";
  }
  if (value === "svg" || value === "image/svg+xml") {
    return "svg";
  }
  if (value === "mermaid" || value === "mmd" || value === "application/vnd.ant.mermaid") {
    return "mermaid";
  }
  if (
    value === "react" ||
    value === "jsx" ||
    value === "tsx" ||
    value === "react-jsx" ||
    value === "react-tsx" ||
    value === "application/vnd.ant.react"
  ) {
    return "react";
  }
  if (value === "markdown" || value === "md" || value === "text/markdown") {
    return "markdown";
  }
  return undefined;
}

export function artifactMimeType(type: ArtifactType): string {
  return MIME_BY_TYPE[type];
}

export function artifactFileExtension(type: ArtifactType, language?: string): string {
  switch (type) {
    case "html":
      return "html";
    case "svg":
      return "svg";
    case "mermaid":
      return "mmd";
    case "react": {
      const lang = language?.trim().toLowerCase();
      return lang === "jsx" || lang === "react-jsx" ? "jsx" : "tsx";
    }
    case "markdown":
      return "md";
  }
}

/**
 * 在聊天流中判断是否将代码块折叠为交互卡片：
 * 自定义标签及较大型可视化产物折叠展示，短小行内示例保留原生代码块体验。
 */
export function shouldCollapseArtifactInChat(artifact: ParsedArtifactBlock): boolean {
  if (artifact.sourceKind === "tag") return true;
  if (artifact.type === "mermaid" || artifact.type === "svg") return artifact.lineCount >= 2 || artifact.code.length >= 60;
  return artifact.lineCount >= 8 || artifact.code.length >= 280;
}

function countLines(text: string): number {
  if (!text) return 0;
  let count = 1;
  for (let i = 0; i < text.length; i += 1) {
    if (text.charCodeAt(i) === 10) count += 1;
  }
  return count;
}

function parseAttributes(rawAttrs: string): Record<string, string> {
  const attrs: Record<string, string> = {};
  const attrRegex = /([a-zA-Z_][a-zA-Z0-9_-]*)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))/gu;
  let match: RegExpExecArray | null;
  while ((match = attrRegex.exec(rawAttrs)) !== null) {
    const key = match[1].toLowerCase();
    const val = match[2] ?? match[3] ?? match[4] ?? "";
    attrs[key] = val;
  }
  return attrs;
}

function inferTitleFromCode(type: ArtifactType, code: string): string | undefined {
  if (type === "html" || type === "svg") {
    const titleMatch = /<title[^>]*>([^<]{1,80})<\/title>/iu.exec(code);
    const candidate = titleMatch?.[1]?.trim();
    if (candidate) return candidate;
  }
  if (type === "react") {
    const exportFn = /export\s+default\s+(?:async\s+)?function\s+([A-Z][A-Za-z0-9_]*)/u.exec(code);
    if (exportFn?.[1]) return exportFn[1];
    const fnDecl = /(?:^|\n)\s*(?:export\s+)?function\s+([A-Z][A-Za-z0-9_]*)\s*\(/u.exec(code);
    if (fnDecl?.[1]) return fnDecl[1];
    const constDecl = /(?:^|\n)\s*(?:export\s+)?const\s+([A-Z][A-Za-z0-9_]*)\s*(?::[^=]+)?=\s*(?:\(|React\.memo|memo)/u.exec(code);
    if (constDecl?.[1]) return constDecl[1];
  }
  return undefined;
}

function stripOptionalCodeFence(content: string): string {
  const trimmed = content.replace(/^\n+|\n+$/gu, "");
  const openMatch = /^(?:```|~~~)[^\n]*\n/u.exec(trimmed);
  if (!openMatch) return content;
  const rest = trimmed.slice(openMatch[0].length);
  const closeMatch = /\n(?:```|~~~)\s*$/u.exec(rest);
  if (closeMatch) {
    return rest.slice(0, closeMatch.index);
  }
  return rest;
}

function findTagOpenEnd(text: string, startAfterName: number): number {
  let quote: string | null = null;
  for (let i = startAfterName; i < text.length; i += 1) {
    const ch = text[i];
    if (quote !== null) {
      if (ch === quote && text[i - 1] !== "\\") {
        quote = null;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === ">") {
      return i;
    }
  }
  return -1;
}

interface FenceMatch {
  readonly index: number;
  readonly fenceChar: "`" | "~";
  readonly fenceLength: number;
  readonly info: string;
  readonly headerEnd: number;
}

function findNextFence(text: string, fromIndex: number): FenceMatch | undefined {
  const regex = /(?:^|\n)[ \t]{0,3}(`{3,}|~{3,})([^\n]*)/gu;
  regex.lastIndex = fromIndex;
  const match = regex.exec(text);
  if (!match) return undefined;
  const leadingNewline = match[0].startsWith("\n") ? 1 : 0;
  const fenceStart = match.index + leadingNewline;
  const marker = match[1];
  const fenceChar = marker[0] as "`" | "~";
  const info = match[2].trim();
  const lineEnd = text.indexOf("\n", match.index + match[0].length);
  const headerEnd = lineEnd === -1 ? text.length : lineEnd + 1;
  return {
    index: fenceStart,
    fenceChar,
    fenceLength: marker.length,
    info,
    headerEnd,
  };
}

function findClosingFence(
  text: string,
  fromIndex: number,
  fenceChar: "`" | "~",
  minLength: number,
): { readonly contentEnd: number; readonly blockEnd: number } | undefined {
  const escaped = fenceChar === "`" ? "`" : "~";
  const closeRegex = new RegExp(`(?:^|\\n)[ \\t]{0,3}${escaped}{${minLength},}[ \\t]*(?=\\n|$)`, "gu");
  closeRegex.lastIndex = fromIndex;
  const match = closeRegex.exec(text);
  if (!match) return undefined;
  const contentEnd = match.index;
  const afterMarker = match.index + match[0].length;
  const blockEnd = text[afterMarker] === "\n" ? afterMarker + 1 : afterMarker;
  return { contentEnd, blockEnd };
}

interface TagMatch {
  readonly index: number;
  readonly tagName: string;
  readonly afterNameIndex: number;
}

/** 写在行内代码里的标签是示例文字，不是产物 */
function isInsideInlineCode(text: string, index: number): boolean {
  const lineStart = text.lastIndexOf("\n", index - 1) + 1;
  const lineEnd = text.indexOf("\n", index);
  const line = text.slice(lineStart, lineEnd === -1 ? text.length : lineEnd);
  for (const span of line.matchAll(/(?<!`)(`+)(?!`)(.+?)(?<!`)\1(?!`)/gu)) {
    const start = lineStart + span.index;
    if (start < index && index < start + span[0].length) return true;
  }
  return false;
}

function findNextArtifactTag(text: string, fromIndex: number): TagMatch | undefined {
  const regex = /<(antartifact|artifact)(?=[\s>/]|$)/giu;
  regex.lastIndex = fromIndex;
  let match = regex.exec(text);
  while (match && isInsideInlineCode(text, match.index)) match = regex.exec(text);
  if (!match) return undefined;
  return {
    index: match.index,
    tagName: match[1],
    afterNameIndex: match.index + match[0].length,
  };
}

function slugTitle(title: string): string {
  return title
    .trim()
    .toLowerCase()
    .replace(/\s+/gu, "-")
    .replace(/[^a-z0-9\u4e00-\u9fa5\u3040-\u30ff_-]/gu, "");
}

function parseFenceInfo(info: string): {
  readonly rawLang: string;
  readonly type: ArtifactType | undefined;
  readonly explicitId: string | undefined;
  readonly explicitTitle: string | undefined;
} {
  if (!info) {
    return { rawLang: "", type: undefined, explicitId: undefined, explicitTitle: undefined };
  }
  const firstSpace = info.search(/\s/u);
  const rawLang = (firstSpace === -1 ? info : info.slice(0, firstSpace)).trim();
  const rest = firstSpace === -1 ? "" : info.slice(firstSpace + 1);
  const attrs = rest ? parseAttributes(rest) : {};
  const type = normalizeArtifactType(attrs.type ?? rawLang);
  const explicitId = (attrs.identifier ?? attrs.id ?? attrs.artifact)?.trim() || undefined;
  const explicitTitle = attrs.title?.trim() || undefined;
  return { rawLang, type, explicitId, explicitTitle };
}

function resolveArtifactIdentity(params: {
  readonly type: ArtifactType;
  readonly explicitId?: string;
  readonly explicitTitle?: string;
  readonly code: string;
  readonly messageId: string;
  readonly blockIndex: number;
}): {
  readonly id: string;
  readonly hasExplicitId: boolean;
  readonly title: string;
  readonly hasExplicitTitle: boolean;
} {
  const { type, explicitId, explicitTitle, code, messageId, blockIndex } = params;
  const inferred = inferTitleFromCode(type, code);
  const title = explicitTitle ?? inferred ?? DEFAULT_TITLE_BY_TYPE[type];
  const hasExplicitTitle = Boolean(explicitTitle);

  if (explicitId) {
    return { id: explicitId, hasExplicitId: true, title, hasExplicitTitle };
  }
  if (explicitTitle) {
    const slug = slugTitle(explicitTitle);
    const id = slug ? `title:${type}:${slug}` : `${messageId}-artifact-${blockIndex}`;
    return { id, hasExplicitId: false, title, hasExplicitTitle: true };
  }
  return {
    id: `${messageId}-artifact-${blockIndex}`,
    hasExplicitId: false,
    title,
    hasExplicitTitle: false,
  };
}

function appendMarkdownPart(parts: MessageContentPart[], text: string): void {
  if (!text) return;
  const last = parts.at(-1);
  if (last?.kind === "markdown") {
    parts[parts.length - 1] = { kind: "markdown", text: last.text + text };
  } else {
    parts.push({ kind: "markdown", text });
  }
}

/**
 * 从单条消息文本中单遍提取可预览 Artifact 及可继续交由 Markdown 渲染的切片。
 * 保证与旧普通代码块（ts/js/python/bash 等）完全向后兼容。
 */
export function parseMessageArtifacts(
  rawText: string,
  options: ArtifactParserOptions & {
    readonly messageId?: string;
    readonly messageStatus?: MessageStatus;
  } = {},
): ParseMessageArtifactsResult {
  const text = rawText.replace(/\r\n?/gu, "\n");
  if (!text) {
    return { parts: [], artifacts: [], hasPendingTag: false };
  }

  const enableTags = options.enableTags ?? true;
  const enabledCodeTypes = new Set<ArtifactType>(options.enabledCodeTypes ?? DEFAULT_ENABLED_CODE_TYPES);
  const minCodeLines = Math.max(1, options.minCodeLines ?? 1);
  const allowUnclosedStreaming = options.allowUnclosedStreaming ?? true;
  const messageId = options.messageId ?? "msg";

  const parts: MessageContentPart[] = [];
  const artifacts: ParsedArtifactBlock[] = [];
  let hasPendingTag = false;
  let cursor = 0;
  let blockIndex = 0;

  while (cursor < text.length) {
    const nextFence = findNextFence(text, cursor);
    const nextTag = enableTags ? findNextArtifactTag(text, cursor) : undefined;

    if (!nextFence && !nextTag) {
      appendMarkdownPart(parts, text.slice(cursor));
      break;
    }

    const useTag =
      nextTag !== undefined && (nextFence === undefined || nextTag.index < nextFence.index);

    if (useTag && nextTag) {
      if (nextTag.index > cursor) {
        appendMarkdownPart(parts, text.slice(cursor, nextTag.index));
      }

      const openEnd = findTagOpenEnd(text, nextTag.afterNameIndex);
      if (openEnd === -1) {
        // 标签头部尚未输出完整（流式过程中），暂不将其作为普通文本闪现
        hasPendingTag = true;
        break;
      }

      const rawAttrs = text.slice(nextTag.afterNameIndex, openEnd);
      const attrs = parseAttributes(rawAttrs);
      const bodyStart = text[openEnd + 1] === "\n" ? openEnd + 2 : openEnd + 1;

      const closeRegex = new RegExp(`</${nextTag.tagName}\\s*>`, "iu");
      const remaining = text.slice(bodyStart);
      const closeMatch = closeRegex.exec(remaining);

      if (!closeMatch && !allowUnclosedStreaming) {
        appendMarkdownPart(parts, text.slice(nextTag.index));
        break;
      }

      const closed = closeMatch !== null;
      const rawBody = closed ? remaining.slice(0, closeMatch.index) : remaining;
      const code = stripOptionalCodeFence(rawBody.replace(/\n$/u, ""));
      const type = normalizeArtifactType(attrs.type ?? attrs.language) ?? "html";
      const language = attrs.language?.trim() || DEFAULT_LANGUAGE_BY_TYPE[type];
      const identity = resolveArtifactIdentity({
        type,
        explicitId: (attrs.identifier ?? attrs.id)?.trim() || undefined,
        explicitTitle: attrs.title?.trim() || undefined,
        code,
        messageId,
        blockIndex,
      });
      blockIndex += 1;

      const endOffset = closed ? bodyStart + closeMatch.index + closeMatch[0].length : text.length;
      const artifact: ParsedArtifactBlock = {
        id: identity.id,
        hasExplicitId: identity.hasExplicitId,
        hasExplicitTitle: identity.hasExplicitTitle,
        type,
        mimeType: artifactMimeType(type),
        title: identity.title,
        language,
        code,
        closed,
        sourceKind: "tag",
        lineCount: countLines(code),
        rawLength: endOffset - nextTag.index,
        startOffset: nextTag.index,
        endOffset,
      };
      artifacts.push(artifact);
      parts.push({ kind: "artifact", artifact });
      cursor = endOffset;
      continue;
    }

    if (nextFence) {
      if (nextFence.index > cursor) {
        appendMarkdownPart(parts, text.slice(cursor, nextFence.index));
      }

      const closing = findClosingFence(
        text,
        nextFence.headerEnd,
        nextFence.fenceChar,
        nextFence.fenceLength,
      );

      if (!closing && !allowUnclosedStreaming) {
        appendMarkdownPart(parts, text.slice(nextFence.index));
        break;
      }

      const closed = closing !== undefined;
      const rawCode = text.slice(
        nextFence.headerEnd,
        closed ? closing.contentEnd : text.length,
      );
      const code = rawCode.replace(/^\n+|\n+$/gu, "");
      const endOffset = closed ? closing.blockEnd : text.length;
      const info = parseFenceInfo(nextFence.info);
      const lineCount = countLines(code);

      const qualifiesAsArtifact =
        info.type !== undefined &&
        enabledCodeTypes.has(info.type) &&
        (!closed || lineCount >= minCodeLines);

      if (qualifiesAsArtifact && info.type) {
        const identity = resolveArtifactIdentity({
          type: info.type,
          explicitId: info.explicitId,
          explicitTitle: info.explicitTitle,
          code,
          messageId,
          blockIndex,
        });
        blockIndex += 1;

        const artifact: ParsedArtifactBlock = {
          id: identity.id,
          hasExplicitId: identity.hasExplicitId,
          hasExplicitTitle: identity.hasExplicitTitle,
          type: info.type,
          mimeType: artifactMimeType(info.type),
          title: identity.title,
          language: info.rawLang || DEFAULT_LANGUAGE_BY_TYPE[info.type],
          code,
          closed,
          sourceKind: "fence",
          lineCount,
          rawLength: endOffset - nextFence.index,
          startOffset: nextFence.index,
          endOffset,
        };
        artifacts.push(artifact);
        parts.push({ kind: "artifact", artifact });
      } else {
        appendMarkdownPart(parts, text.slice(nextFence.index, endOffset));
      }

      cursor = endOffset;
    }
  }

  return { parts, artifacts, hasPendingTag };
}

/**
 * 从会话消息列表中提取并按 Artifact ID 聚合多版本演进历史。
 */
export function extractConversationArtifacts(
  messages: ReadonlyArray<ChatMessage>,
  options: ArtifactParserOptions = {},
): ArtifactRecord[] {
  const groups = new Map<
    string,
    {
      id: string;
      versions: ArtifactVersion[];
      updatedAt: number;
    }
  >();

  for (const message of messages) {
    if (message.role !== "assistant" || !message.text) continue;
    const { artifacts } = parseMessageArtifacts(message.text, {
      ...options,
      messageId: message.id,
      messageStatus: message.status,
    });
    for (const item of artifacts) {
      let group = groups.get(item.id);
      if (!group) {
        group = { id: item.id, versions: [], updatedAt: message.createdAt };
        groups.set(item.id, group);
      }
      const versionNumber = group.versions.length + 1;
      const version: ArtifactVersion = {
        version: versionNumber,
        isLatest: true,
        artifactId: item.id,
        messageId: message.id,
        messageCreatedAt: message.createdAt,
        messageStatus: message.status,
        type: item.type,
        mimeType: item.mimeType,
        title: item.title,
        hasExplicitTitle: item.hasExplicitTitle,
        language: item.language,
        code: item.code,
        closed: item.closed,
        isStreaming: !item.closed && message.status === "streaming",
        sourceKind: item.sourceKind,
        lineCount: item.lineCount,
      };
      if (group.versions.length > 0) {
        const prev = group.versions[group.versions.length - 1]!;
        group.versions[group.versions.length - 1] = { ...prev, isLatest: false };
      }
      group.versions.push(version);
      group.updatedAt = Math.max(group.updatedAt, message.createdAt);
    }
  }

  const records: ArtifactRecord[] = [];
  for (const group of groups.values()) {
    const latest = group.versions[group.versions.length - 1]!;
    records.push({
      id: group.id,
      title: latest.title,
      hasExplicitTitle: latest.hasExplicitTitle,
      type: latest.type,
      mimeType: latest.mimeType,
      versions: group.versions,
      latestVersion: latest,
      updatedAt: group.updatedAt,
    });
  }
  return records;
}
