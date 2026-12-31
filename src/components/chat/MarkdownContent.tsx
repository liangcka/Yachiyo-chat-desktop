import { ChevronDown, ChevronUp, Code2, Eye, FileCode, FileText, GitFork, Globe, Image as ImageIcon, Loader2 } from "lucide-react";
import { memo, useContext, useState, type ReactNode } from "react";
import {
  parseMessageArtifacts,
  shouldCollapseArtifactInChat,
  type ArtifactType,
  type ParsedArtifactBlock,
} from "../../features/artifacts/artifact-parser";
import { useLocale } from "../../i18n/locale-context";
import { CodeBlock, CopyCodeButton, HighlightedCode } from "./markdown/CodeBlock";
import { MarkdownBlocks } from "./markdown/MarkdownBlocks";
import { OpenArtifactContext } from "./review-context";

export interface MarkdownContentProps {
  text: string;
  isAssistant?: boolean;
  messageId?: string;
  isStreaming?: boolean;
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
          <HighlightedCode code={artifact.code} language={artifact.language} live={generating} />
        </div>
      ) : null}
    </div>
  );
}

/**
 * 轻量 Markdown 内容渲染器：助手消息先拆出可预览的 Artifact，其余文字交给块级解析。
 * 块级与行内语法见 markdown/ 目录。
 */
export const MarkdownContent = memo(function MarkdownContent({
  text,
  isAssistant = false,
  messageId,
  isStreaming = false,
}: MarkdownContentProps) {
  const ja = useLocale() === "ja-JP";
  const openArtifact = useContext(OpenArtifactContext);

  if (!text) return null;

  if (!isAssistant) {
    return <div className="markdown-content"><MarkdownBlocks text={text} emotes={false} live={isStreaming} /></div>;
  }

  const parsed = parseMessageArtifacts(text, { messageId });
  const elements: ReactNode[] = parsed.parts.map((part, index) => {
    const live = isStreaming && index === parsed.parts.length - 1;
    if (part.kind === "markdown") return <MarkdownBlocks key={`seg-${index}`} text={part.text} emotes live={live} />;

    const { artifact } = part;
    if (shouldCollapseArtifactInChat(artifact)) {
      return <ArtifactInlineCard key={`art-${index}-${artifact.id}`} artifact={artifact} isStreaming={isStreaming} />;
    }
    return <CodeBlock key={`art-inline-${index}-${artifact.id}`} info={artifact.language} code={artifact.code} live={live && !artifact.closed}
      actions={openArtifact ? (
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
      ) : null} />;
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
