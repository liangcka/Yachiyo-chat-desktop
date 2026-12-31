import { Check, Copy } from "lucide-react";
import { useContext, useState, type ReactNode } from "react";
import { CodeText } from "../../../features/highlight/CodeText";
import { useHighlight } from "../../../features/highlight/use-highlight";
import { useLocale } from "../../../i18n/locale-context";
import { OpenFileContext } from "../review-context";
import { parseFileTarget } from "./file-target";

/** 复制代码块辅助按钮 */
export function CopyCodeButton({ code }: { code: string }) {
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

/** 着色后的代码正文；结果到达前显示同样排版的纯文本 */
export function HighlightedCode({ code, language, live }: { code: string; language: string; live?: boolean }) {
  const lines = useHighlight(code, language, live);
  return <pre className="markdown-code-pre"><code><CodeText code={code} lines={lines} /></code></pre>;
}

/** 围栏的附加信息：首个词是语言，其后可能带 `title=…`，也有模型直接写文件名 */
function readInfo(info: string): { language: string; title?: string } {
  const [language = "", ...rest] = info.split(/\s+/u);
  const extra = rest.join(" ");
  const title = /(?:title|file|filename)=(?:"([^"]+)"|'([^']+)'|(\S+))/iu.exec(extra);
  const named = title?.[1] ?? title?.[2] ?? title?.[3] ?? (parseFileTarget(extra) === undefined ? undefined : extra);
  // 少数模型把语言写成 `ts:src/a.ts`
  const joined = named === undefined ? /^([\w+#-]+):(.+)$/u.exec(language) : null;
  if (joined !== null && parseFileTarget(joined[2]) !== undefined) return { language: joined[1], title: joined[2] };
  return { language, ...(named !== undefined ? { title: named } : {}) };
}

export function CodeBlock({ info, code, live = false, actions }: {
  info: string;
  code: string;
  /** 代码仍在输出 */
  live?: boolean;
  actions?: ReactNode;
}) {
  const openFile = useContext(OpenFileContext);
  const { language, title } = readInfo(info);
  const target = title === undefined ? undefined : parseFileTarget(title);
  return (
    <div className="markdown-code-block">
      <div className="markdown-code-header">
        <span className="markdown-code-lang">{language || "code"}</span>
        {title === undefined ? null : target !== undefined && openFile !== undefined ? (
          <button type="button" className="markdown-code-file" onClick={() => openFile(target)}>{title}</button>
        ) : <span className="markdown-code-file">{title}</span>}
        <div className="markdown-code-header__actions">
          {actions}
          <CopyCodeButton code={code} />
        </div>
      </div>
      <HighlightedCode code={code} language={language} live={live} />
    </div>
  );
}
