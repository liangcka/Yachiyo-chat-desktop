import { Square, SquareCheck } from "lucide-react";
import { createElement, memo, useContext, useState, type MouseEvent, type ReactNode } from "react";
import { parseVideoLine } from "../../../features/file-reference/video-links";
import { useLocale } from "../../../i18n/locale-context";
import { openExternalUrl } from "../../../services/desktop-bridge";
import { ChatVideo } from "../ChatVideo";
import { OpenFileContext } from "../review-context";
import { createBlockParser, type Block, type ListItem } from "../../../domain/markdown-blocks";
import { CodeBlock } from "./CodeBlock";
import { parseFileTarget, type FileTarget } from "./file-target";
import { parseInline, type Inline } from "./inline";
import "./markdown.css";

function textOf(tokens: ReadonlyArray<Inline>): string {
  return tokens.map((token) => ("text" in token ? token.text : textOf(token.children))).join("");
}

function hostOf(value: string): string | undefined {
  try {
    return new URL(/^[a-z][a-z\d+.-]*:/iu.test(value) ? value : `https://${value}`).hostname;
  } catch {
    return undefined;
  }
}

function ExternalLink({ href, label, children }: { href: string; label: string; children: ReactNode }) {
  const ja = useLocale() === "ja-JP";
  // 文字看起来像网址、却指向别的域名时，在提示里点明实际去向
  const claimed = /^\S+\.\S+$/u.test(label) ? hostOf(label) : undefined;
  const disguised = claimed !== undefined && claimed !== hostOf(href);
  const open = (event: MouseEvent): void => {
    event.preventDefault();
    void openExternalUrl(href);
  };
  return (
    <a className="markdown-link" href={href} rel="noreferrer noopener" onClick={open} onAuxClick={open}
      title={disguised ? `${ja ? "実際のリンク先" : "实际地址"}：${href}` : href}>
      {children}
    </a>
  );
}

function FileLink({ target, children }: { target: FileTarget; children: ReactNode }) {
  const ja = useLocale() === "ja-JP";
  const openFile = useContext(OpenFileContext);
  if (openFile === undefined) return <>{children}</>;
  const position = target.line === undefined ? "" : ja ? `（${target.line} 行目）` : `（第 ${target.line} 行）`;
  return (
    <button type="button" className="markdown-file-link" onClick={() => openFile(target)}
      title={ja ? `エディターで開く：${target.path}${position}` : `在编辑器中打开：${target.path}${position}`}>
      {children}
    </button>
  );
}

/** linked：外层已经是链接，里面的文件名和网址不再单独变成链接，否则点一次会打开两处 */
function InlineTokens({ tokens, linked = false }: { tokens: ReadonlyArray<Inline>; linked?: boolean }): ReactNode {
  const ja = useLocale() === "ja-JP";
  return tokens.map((token, index) => {
    if (linked && (token.type === "link" || token.type === "file")) return <InlineTokens key={index} tokens={token.children} linked />;
    switch (token.type) {
      case "text":
        return token.text;
      case "code": {
        const target = linked ? undefined : parseFileTarget(token.text);
        const code = <code key={index} className="markdown-inline-code">{token.text}</code>;
        return target === undefined ? code : <FileLink key={index} target={target}>{code}</FileLink>;
      }
      case "strong":
        return <strong key={index} className="markdown-strong"><InlineTokens tokens={token.children} linked={linked} /></strong>;
      case "em":
        return <em key={index} className="markdown-em"><InlineTokens tokens={token.children} linked={linked} /></em>;
      case "del":
        return <del key={index} className="markdown-del"><InlineTokens tokens={token.children} linked={linked} /></del>;
      case "link":
        return <ExternalLink key={index} href={token.href} label={textOf(token.children)}><InlineTokens tokens={token.children} linked /></ExternalLink>;
      case "file":
        return <FileLink key={index} target={token.target}><InlineTokens tokens={token.children} linked /></FileLink>;
      case "emote":
        return <span key={index} className="yachiyo-emote-badge" title={ja ? "八千代のしぐさ" : "八千代神态动作"}>{token.text}</span>;
    }
  });
}

interface BlockProps {
  /** 助手消息才把括号里的动作描写显示成神态 */
  readonly emotes: boolean;
  /** 这一块仍在输出 */
  readonly live: boolean;
}

function InlineText({ text, emotes, live }: BlockProps & { text: string }) {
  return <InlineTokens tokens={parseInline(text, { emotes, unfinished: live })} />;
}

/** 行内的视频链接在这一行之后接播放器 */
function LineVideos({ links }: { links: ReadonlyArray<string> }) {
  return <>{links.map((link) => <ChatVideo key={link} link={link} />)}</>;
}

function TaskMark({ checked }: { checked: boolean }) {
  const ja = useLocale() === "ja-JP";
  const label = checked ? (ja ? "完了" : "已完成") : ja ? "未完了" : "未完成";
  return (
    <span className={`markdown-task${checked ? " markdown-task--done" : ""}`} role="img" aria-label={label}>
      {checked ? <SquareCheck size={15} aria-hidden="true" /> : <Square size={15} aria-hidden="true" />}
    </span>
  );
}

function ListItemView({ item, emotes, live }: BlockProps & { item: ListItem }) {
  const [first, ...rest] = item.blocks;
  // 首行与编号、圆点并排，不再套一层段落
  const lead = first?.type === "line" ? first.text : undefined;
  const others = lead === undefined ? item.blocks : rest;
  return (
    <li className={item.number === undefined ? "markdown-li" : "markdown-ol-li"}>
      {item.number !== undefined ? <span className="markdown-ol-li__num">{item.number}</span> : null}
      {item.checked !== undefined ? <TaskMark checked={item.checked} />
        : item.number === undefined ? <span className="markdown-li__bullet" aria-hidden="true" /> : null}
      <div className="markdown-li__content">
        {lead !== undefined ? <>
          <InlineText text={lead} emotes={emotes} live={live && others.length === 0} />
          <LineVideos links={parseVideoLine(lead).links} />
        </> : null}
        <BlockSequence blocks={others} emotes={emotes} live={live} />
      </div>
    </li>
  );
}

function BlockSequence({ blocks, emotes, live }: BlockProps & { blocks: ReadonlyArray<Block> }) {
  return <>{blocks.map((block, index) => (
    <BlockView key={index} block={block} emotes={emotes} live={live && index === blocks.length - 1} />
  ))}</>;
}

const BlockView = memo(function BlockView({ block, emotes, live }: BlockProps & { block: Block }) {
  switch (block.type) {
    case "code":
      return <CodeBlock info={block.info} code={block.code} live={live && !block.closed} />;
    case "heading":
      return createElement(
        `h${block.level}`,
        { className: `markdown-heading markdown-heading--${block.level}` },
        <InlineText text={block.text} emotes={emotes} live={live} />,
      );
    case "rule":
      return <hr className="markdown-hr" />;
    case "spacer":
      return <div className="markdown-spacer" />;
    case "table":
      return (
        <div className="markdown-table-wrap">
          <table className="markdown-table">
            <thead>
              <tr>
                {block.header.map((cell, index) => (
                  <th key={index} data-align={block.aligns[index]}><InlineText text={cell} emotes={emotes} live={false} /></th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((row, rowIndex) => (
                <tr key={rowIndex}>
                  {block.header.map((_, index) => (
                    <td key={index} data-align={block.aligns[index]}><InlineText text={row[index] ?? ""} emotes={emotes} live={false} /></td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "quote":
      return <blockquote className="markdown-blockquote"><BlockSequence blocks={block.blocks} emotes={emotes} live={live} /></blockquote>;
    case "list": {
      const items = block.items.map((item, index) => (
        <ListItemView key={index} item={item} emotes={emotes} live={live && index === block.items.length - 1} />
      ));
      return block.ordered ? <ol className="markdown-ol">{items}</ol> : <ul className="markdown-ul">{items}</ul>;
    }
    case "line": {
      // 整行只有一个视频链接时只显示播放器，不再重复显示路径
      const video = parseVideoLine(block.text);
      return <>
        {video.sole ? null : <p className="markdown-p"><InlineText text={block.text} emotes={emotes} live={live} /></p>}
        <LineVideos links={video.links} />
      </>;
    }
  }
});

/** 流式输出时只重新解析和渲染末尾的块，长回复不会越来越慢 */
export function MarkdownBlocks({ text, emotes, live }: BlockProps & { text: string }) {
  const [parse] = useState(createBlockParser);
  const blocks = parse(text);
  return <>{blocks.map((entry, index) => (
    <BlockView key={entry.start} block={entry.block} emotes={emotes} live={live && index === blocks.length - 1} />
  ))}</>;
}
