import { Check, ChevronDown, ChevronUp, Code2, Copy, Eye, FileCode, FileText, GitFork, Globe, Image as ImageIcon, Loader2 } from "lucide-react";
import React, { memo, useContext, useState } from "react";
import {
  parseMessageArtifacts,
  shouldCollapseArtifactInChat,
  type ArtifactType,
  type ParsedArtifactBlock,
} from "../../features/artifacts/artifact-parser";
import { parseVideoLine } from "../../features/file-reference/video-links";
import { useLocale } from "../../i18n/locale-context";
import { ChatVideo } from "./ChatVideo";
import { OpenArtifactContext } from "./review-context";

export interface MarkdownContentProps {
  text: string;
  isAssistant?: boolean;
  messageId?: string;
  isStreaming?: boolean;
}

/** 复制代码块辅助按钮 */
function CopyCodeButton({ code }: { code: string }) {
  const ja = useLocale() === "ja-JP";
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch {
      // 容错防崩
    }
  };

  return (
    <button
      type="button"
      className="markdown-code-copy-btn"
      onClick={handleCopy}
      title={copied ? (ja ? "コピーしました" : "已复制") : ja ? "コードをコピー" : "复制代码"}
      aria-label={copied ? (ja ? "コピーしました" : "已复制") : ja ? "コードをコピー" : "复制代码"}
    >
      {copied ? (
        <>
          <Check size={12} className="markdown-code-copy-icon--success" />
          <span>{ja ? "コピー済み" : "已复制"}</span>
        </>
      ) : (
        <>
          <Copy size={12} />
          <span>{ja ? "コピー" : "复制"}</span>
        </>
      )}
    </button>
  );
}

function ArtifactCardIcon({ type }: { type: ArtifactType }) {
  switch (type) {
    case "html":
      return <Globe size={15} aria-hidden="true" />;
    case "svg":
      return <ImageIcon size={15} aria-hidden="true" />;
    case "mermaid":
      return <GitFork size={15} aria-hidden="true" />;
    case "react":
      return <FileCode size={15} aria-hidden="true" />;
    case "markdown":
      return <FileText size={15} aria-hidden="true" />;
  }
}

function artifactBadgeLabel(type: ArtifactType): string {
  switch (type) {
    case "html":
      return "HTML";
    case "svg":
      return "SVG";
    case "mermaid":
      return "Mermaid";
    case "react":
      return "React";
    case "markdown":
      return "Markdown";
  }
}

function ArtifactInlineCard({
  artifact,
  isStreaming,
}: {
  artifact: ParsedArtifactBlock;
  isStreaming: boolean;
}) {
  const ja = useLocale() === "ja-JP";
  const openArtifact = useContext(OpenArtifactContext);
  const [expanded, setExpanded] = useState(false);
  const generating = !artifact.closed && isStreaming;

  return (
    <div className="markdown-artifact-card" data-artifact-id={artifact.id}>
      <div className="markdown-artifact-card__row">
        <div className="markdown-artifact-card__icon">
          {generating ? (
            <Loader2 size={15} className="markdown-artifact-card__spin" aria-hidden="true" />
          ) : (
            <ArtifactCardIcon type={artifact.type} />
          )}
        </div>
        <div className="markdown-artifact-card__meta">
          <div className="markdown-artifact-card__title-line">
            <span className="markdown-artifact-card__title">{artifact.title}</span>
            <span className="markdown-artifact-card__badge">{artifactBadgeLabel(artifact.type)}</span>
          </div>
          <span className="markdown-artifact-card__sub">
            {generating
              ? ja ? `生成中 (${artifact.lineCount} 行)…` : `正在生成（${artifact.lineCount} 行）…`
              : ja ? `${artifact.lineCount} 行のコード` : `${artifact.lineCount} 行源码`}
          </span>
        </div>
        <div className="markdown-artifact-card__actions">
          {openArtifact ? (
            <button
              type="button"
              className="markdown-artifact-card__btn markdown-artifact-card__btn--primary"
              onClick={() => openArtifact({ artifactId: artifact.id })}
            >
              <Eye size={13} aria-hidden="true" />
              <span>{ja ? "プレビュー" : "在画布预览"}</span>
            </button>
          ) : null}
          <button
            type="button"
            className="markdown-artifact-card__btn"
            onClick={() => setExpanded((prev) => !prev)}
            aria-expanded={expanded}
            title={expanded ? (ja ? "コードを閉じる" : "收起源码") : ja ? "コードを表示" : "展开源码"}
          >
            <Code2 size={13} aria-hidden="true" />
            {expanded ? <ChevronUp size={12} aria-hidden="true" /> : <ChevronDown size={12} aria-hidden="true" />}
          </button>
        </div>
      </div>
      {expanded ? (
        <div className="markdown-artifact-card__source">
          <div className="markdown-code-header">
            <span className="markdown-code-lang">{artifact.language}</span>
            <CopyCodeButton code={artifact.code} />
          </div>
          <pre className="markdown-code-pre">
            <code>{artifact.code}</code>
          </pre>
        </div>
      ) : null}
    </div>
  );
}

/**
 * 解析内联格式：
 * 1. 行内代码 (`code`)
 * 2. 加粗 (**text**)
 * 3. 斜体 (*text*)
 * 4. 八千代动作神态 ((动作神态) 或 （动作神态），包含中日文字符)
 */
function renderInlineFormatting(line: string, isAssistant = false, emoteTitle = ""): React.ReactNode[] {
  const tokenRegex =
    /(`[^`]+`|\*\*[^*]+\*\*|\*[^*]+\*|(?:\([^\n()]{1,30}[\u4e00-\u9fa5\u3040-\u30ff][^\n()]{0,10}\)|（[^\n（）]{1,30}[\u4e00-\u9fa5\u3040-\u30ff][^\n（）]{0,10}）))/gu;

  const parts: React.ReactNode[] = [];
  let lastIndex = 0;
  let match: RegExpExecArray | null;

  while ((match = tokenRegex.exec(line)) !== null) {
    if (match.index > lastIndex) {
      parts.push(line.slice(lastIndex, match.index));
    }

    const token = match[0];
    const key = `inline-${match.index}`;

    if (token.startsWith("`") && token.endsWith("`") && token.length >= 2) {
      parts.push(
        <code key={key} className="markdown-inline-code">
          {token.slice(1, -1)}
        </code>,
      );
    } else if (token.startsWith("**") && token.endsWith("**") && token.length >= 4) {
      parts.push(
        <strong key={key} className="markdown-strong">
          {token.slice(2, -2)}
        </strong>,
      );
    } else if (token.startsWith("*") && token.endsWith("*") && token.length >= 2) {
      parts.push(
        <em key={key} className="markdown-em">
          {token.slice(1, -1)}
        </em>,
      );
    } else if (isAssistant && (token.startsWith("(") || token.startsWith("（"))) {
      // 八千代动作神态胶囊
      parts.push(
        <span key={key} className="yachiyo-emote-badge" title={emoteTitle}>
          {token}
        </span>,
      );
    } else {
      parts.push(token);
    }

    lastIndex = match.index + token.length;
  }

  if (lastIndex < line.length) {
    parts.push(line.slice(lastIndex));
  }

  return parts;
}

const HEADING_PATTERN = /^(#{1,6})\s+(.*)$/u;
const RULE_PATTERN = /^(?:-{3,}|\*{3,}|_{3,})$/u;
const TABLE_DIVIDER_PATTERN = /^\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)*\|?$/u;

type CellAlign = "left" | "center" | "right" | undefined;

function splitTableRow(row: string): string[] {
  return row.trim().replace(/^\|/u, "").replace(/\|$/u, "").split("|").map((cell) => cell.trim());
}

function readCellAlign(divider: string): CellAlign {
  const left = divider.startsWith(":");
  const right = divider.endsWith(":");
  if (left && right) return "center";
  if (right) return "right";
  return left ? "left" : undefined;
}

function parseTextSection(
  sectionText: string,
  keyPrefix: string,
  isAssistant: boolean,
  emoteTitle: string,
): React.ReactNode[] {
  const lines = sectionText.split("\n");
  // 代码块前后的空行由容器间距承担，段内连续空行只保留一个间隙
  while (lines.length > 0 && !lines[0].trim()) lines.shift();
  while (lines.length > 0 && !lines[lines.length - 1].trim()) lines.pop();
  const renderedNodes: React.ReactNode[] = [];
  let currentList: React.ReactNode[] = [];
  let isOrderedList = false;
  let previousBlank = false;

  const flushList = () => {
    if (currentList.length > 0) {
      const listKey = `list-${keyPrefix}-${renderedNodes.length}`;
      if (isOrderedList) {
        renderedNodes.push(
          <ol key={listKey} className="markdown-ol">
            {currentList}
          </ol>,
        );
      } else {
        renderedNodes.push(
          <ul key={listKey} className="markdown-ul">
            {currentList}
          </ul>,
        );
      }
      currentList = [];
    }
  };

  for (let lineIdx = 0; lineIdx < lines.length; lineIdx += 1) {
    const line = lines[lineIdx];
    const trimmed = line.trim();
    const followsBlank = previousBlank;
    previousBlank = !trimmed;

    // 无序列表项 (- 或 *)
    const unorderedMatch = /^[-*]\s+(.*)$/.exec(line.trimStart());
    if (unorderedMatch) {
      if (isOrderedList) flushList();
      isOrderedList = false;
      currentList.push(
        <li key={`li-${lineIdx}`} className="markdown-li">
          <span className="markdown-li__bullet" aria-hidden="true" />
          <div className="markdown-li__content">
            {renderInlineFormatting(unorderedMatch[1], isAssistant, emoteTitle)}
            {parseVideoLine(unorderedMatch[1]).links.map((link) => <ChatVideo key={link} link={link} />)}
          </div>
        </li>,
      );
      continue;
    }

    // 有序列表项 (1. , 2. )
    const orderedMatch = /^(\d+)\.\s+(.*)$/.exec(line.trimStart());
    if (orderedMatch) {
      if (!isOrderedList) flushList();
      isOrderedList = true;
      currentList.push(
        <li key={`oli-${lineIdx}`} className="markdown-ol-li">
          <span className="markdown-ol-li__num">{orderedMatch[1]}.</span>
          <div className="markdown-li__content">
            {renderInlineFormatting(orderedMatch[2], isAssistant, emoteTitle)}
            {parseVideoLine(orderedMatch[2]).links.map((link) => <ChatVideo key={link} link={link} />)}
          </div>
        </li>,
      );
      continue;
    }

    // 遇到非列表行，清空积累的列表
    flushList();

    if (!trimmed) {
      // 空行，提供段落间隙
      if (!followsBlank) renderedNodes.push(<div key={`sp-${lineIdx}`} className="markdown-spacer" />);
      continue;
    }

    const headingMatch = HEADING_PATTERN.exec(trimmed);
    if (headingMatch) {
      const level = headingMatch[1].length;
      renderedNodes.push(
        React.createElement(
          `h${level}`,
          { key: `h-${keyPrefix}-${lineIdx}`, className: `markdown-heading markdown-heading--${level}` },
          renderInlineFormatting(headingMatch[2], isAssistant, emoteTitle),
        ),
      );
      continue;
    }

    if (RULE_PATTERN.test(trimmed)) {
      renderedNodes.push(<hr key={`hr-${keyPrefix}-${lineIdx}`} className="markdown-hr" />);
      continue;
    }

    // 表格：表头行后紧跟 |---|:---:| 分隔行才成立，流式输出中途不会误判
    const dividerLine = lines[lineIdx + 1]?.trim() ?? "";
    if (trimmed.includes("|") && dividerLine.includes("|") && TABLE_DIVIDER_PATTERN.test(dividerLine)) {
      const header = splitTableRow(trimmed);
      const aligns = splitTableRow(dividerLine).map(readCellAlign);
      const rows: string[][] = [];
      let rowIdx = lineIdx + 2;
      while (rowIdx < lines.length && lines[rowIdx].includes("|") && lines[rowIdx].trim()) {
        rows.push(splitTableRow(lines[rowIdx]));
        rowIdx += 1;
      }
      renderedNodes.push(
        <div key={`tb-${keyPrefix}-${lineIdx}`} className="markdown-table-wrap">
          <table className="markdown-table">
            <thead>
              <tr>
                {header.map((cell, cellIdx) => (
                  <th key={cellIdx} data-align={aligns[cellIdx]}>
                    {renderInlineFormatting(cell, isAssistant, emoteTitle)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row, idx) => (
                <tr key={idx}>
                  {header.map((_, cellIdx) => (
                    <td key={cellIdx} data-align={aligns[cellIdx]}>
                      {renderInlineFormatting(row[cellIdx] ?? "", isAssistant, emoteTitle)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>,
      );
      lineIdx = rowIdx - 1;
      continue;
    }

    // 引用块 (> text)，连续引用行合并为一块
    if (trimmed.startsWith(">")) {
      const quoteLines: string[] = [];
      let quoteIdx = lineIdx;
      while (quoteIdx < lines.length && lines[quoteIdx].trim().startsWith(">")) {
        quoteLines.push(lines[quoteIdx].trim().replace(/^>\s?/, ""));
        quoteIdx += 1;
      }
      renderedNodes.push(
        <blockquote key={`bq-${keyPrefix}-${lineIdx}`} className="markdown-blockquote">
          {quoteLines.map((quoteLine, idx) => (
            <p key={idx} className="markdown-p">
              {renderInlineFormatting(quoteLine, isAssistant, emoteTitle)}
            </p>
          ))}
        </blockquote>,
      );
      lineIdx = quoteIdx - 1;
      continue;
    }

    // 普通段落行；行内的视频链接在段落后接播放器，整行只有链接时不再重复显示路径
    const video = parseVideoLine(line);
    if (!video.sole) {
      renderedNodes.push(
        <p key={`p-${keyPrefix}-${lineIdx}`} className="markdown-p">
          {renderInlineFormatting(line, isAssistant, emoteTitle)}
        </p>,
      );
    }
    for (const link of video.links) {
      renderedNodes.push(<ChatVideo key={`v-${keyPrefix}-${lineIdx}-${link}`} link={link} />);
    }
  }

  flushList();
  return renderedNodes;
}

function renderMarkdownChunk(
  chunkText: string,
  chunkKey: string,
  isAssistant: boolean,
  emoteTitle: string,
): React.ReactNode[] {
  const codeBlockRegex = /```([a-zA-Z0-9_-]*)\n([\s\S]*?)```/gu;
  const elements: React.ReactNode[] = [];
  let lastIndex = 0;
  let match: RegExpExecArray | null;

  while ((match = codeBlockRegex.exec(chunkText)) !== null) {
    if (match.index > lastIndex) {
      const prevText = chunkText.slice(lastIndex, match.index);
      elements.push(...parseTextSection(prevText, `${chunkKey}-pre-${match.index}`, isAssistant, emoteTitle));
    }

    const lang = match[1] || "";
    const code = match[2];
    elements.push(
      <div key={`${chunkKey}-code-${match.index}`} className="markdown-code-block">
        <div className="markdown-code-header">
          <span className="markdown-code-lang">{lang || "code"}</span>
          <CopyCodeButton code={code} />
        </div>
        <pre className="markdown-code-pre">
          <code>{code}</code>
        </pre>
      </div>,
    );

    lastIndex = match.index + match[0].length;
  }

  if (lastIndex < chunkText.length) {
    const remainingText = chunkText.slice(lastIndex);
    elements.push(...parseTextSection(remainingText, `${chunkKey}-post-${lastIndex}`, isAssistant, emoteTitle));
  }

  return elements;
}

/**
 * 轻量 Markdown 内容渲染器：
 * - 支持代码块 (```lang ... ```) 及助手侧可预览 Artifact 折叠卡片
 * - 支持标题 (# ~ ######)、分隔线 (---) 与 GFM 表格
 * - 支持无序列表 (- item, * item) 与有序列表 (1. item)
 * - 支持引用块 (> text) 与行内格式
 */
export const MarkdownContent = memo(function MarkdownContent({
  text,
  isAssistant = false,
  messageId,
  isStreaming = false,
}: MarkdownContentProps) {
  const locale = useLocale();
  const ja = locale === "ja-JP";
  const emoteTitle = ja ? "八千代のしぐさ" : "八千代神态动作";
  const openArtifact = useContext(OpenArtifactContext);

  if (!text) return null;

  if (!isAssistant) {
    return (
      <div className="markdown-content">
        {renderMarkdownChunk(text, "user", false, emoteTitle)}
      </div>
    );
  }

  const parsed = parseMessageArtifacts(text, { messageId });
  const elements: React.ReactNode[] = [];

  parsed.parts.forEach((part, idx) => {
    if (part.kind === "markdown") {
      elements.push(...renderMarkdownChunk(part.text, `seg-${idx}`, true, emoteTitle));
      return;
    }

    const { artifact } = part;
    if (shouldCollapseArtifactInChat(artifact)) {
      elements.push(
        <ArtifactInlineCard
          key={`art-${idx}-${artifact.id}`}
          artifact={artifact}
          isStreaming={isStreaming}
        />,
      );
      return;
    }

    elements.push(
      <div key={`art-inline-${idx}-${artifact.id}`} className="markdown-code-block">
        <div className="markdown-code-header">
          <span className="markdown-code-lang">{artifact.language || "code"}</span>
          <div className="markdown-code-header__actions">
            {openArtifact ? (
              <button
                type="button"
                className="markdown-code-copy-btn"
                onClick={() => openArtifact({ artifactId: artifact.id })}
                title={ja ? "右側のキャンバスでプレビュー" : "在右侧画布预览"}
                aria-label={ja ? "右側のキャンバスでプレビュー" : "在右侧画布预览"}
              >
                <Eye size={12} />
                <span>{ja ? "プレビュー" : "预览"}</span>
              </button>
            ) : null}
            <CopyCodeButton code={artifact.code} />
          </div>
        </div>
        <pre className="markdown-code-pre">
          <code>{artifact.code}</code>
        </pre>
      </div>,
    );
  });

  if (parsed.hasPendingTag && isStreaming) {
    elements.push(
      <div key="art-pending" className="markdown-artifact-card markdown-artifact-card--pending" role="status">
        <div className="markdown-artifact-card__row">
          <div className="markdown-artifact-card__icon">
            <Loader2 size={15} className="markdown-artifact-card__spin" aria-hidden="true" />
          </div>
          <div className="markdown-artifact-card__meta">
            <span className="markdown-artifact-card__title">
              {ja ? "成果物を準備中…" : "正在准备实时产物…"}
            </span>
          </div>
        </div>
      </div>,
    );
  }

  return <div className="markdown-content">{elements}</div>;
});
