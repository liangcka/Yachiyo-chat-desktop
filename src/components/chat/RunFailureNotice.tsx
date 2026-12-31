import { CircleAlert } from "lucide-react";
import { useContext, useState } from "react";
import type { ChatMessage, Locale } from "../../domain/chat";
import { describeRunFailure } from "../../domain/run-failure";
import { copyFor } from "../../i18n/messages";
import { BindProjectContext, OpenModelSettingsContext } from "./review-context";
import { RunRecoveryActions } from "./RunRecoveryNotice";
import "./RunFailureNotice.css";

function FailureDetail({ detail, locale, latest }: { detail: string; locale: Locale; latest: boolean }) {
  const [expanded, setExpanded] = useState(false);
  const [result, setResult] = useState<"copied" | "failed">();
  const ja = locale === "ja-JP";
  if (!latest) {
    return (
      <details className="run-failure__detail">
        <summary>{detail}</summary>
      </details>
    );
  }
  const copy = async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(detail);
      setResult("copied");
    } catch {
      setResult("failed");
    }
  };
  return (
    <div className="run-failure__detail">
      <div className={expanded ? undefined : "run-failure__preview"}>{detail}</div>
      <div className="run-recovery__actions">
        <button type="button" aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
          {expanded ? (ja ? "折りたたむ" : "收起") : (ja ? "詳細を表示" : "展开详情")}
        </button>
        <button type="button" onClick={() => void copy()}>{ja ? "詳細をコピー" : "复制详情"}</button>
        {result === "copied" ? copyFor(locale).copied : result === "failed" ? (ja ? "コピーできませんでした" : "复制失败") : null}
      </div>
    </div>
  );
}

export function RunFailureNotice({ message, locale, latest, onRegenerate, emptyVersion }: {
  message: ChatMessage;
  locale: Locale;
  latest: boolean;
  onRegenerate?: () => void;
  emptyVersion: boolean;
}) {
  const openSettings = useContext(OpenModelSettingsContext);
  const bindProject = useContext(BindProjectContext);
  const ja = locale === "ja-JP";
  const copy = copyFor(locale);
  const { failure, loopStopped } = message;
  const { title, action } = describeRunFailure(failure, locale);
  const reason = loopStopped ? copy.loopStopped : emptyVersion && !failure
    ? (ja ? "返信を生成できませんでした。" : "本次回复未生成。") : title;
  const canResume = latest && action !== "context" && action !== "none";
  const hasProgress = loopStopped || Boolean(message.toolSteps?.length);
  return (
    <div className="message-bubble__run-note run-recovery run-failure" role="status">
      <span className="run-failure__reason"><CircleAlert size={15} aria-hidden="true" />{reason}</span>
      {typeof failure?.detail === "string" && failure.detail ? <FailureDetail detail={failure.detail} locale={locale} latest={latest} /> : null}
      {latest && action === "settings" && openSettings && (
        <button type="button" onClick={openSettings}>{ja ? "モデル設定を開く" : "打开模型设置"}</button>
      )}
      {latest && action === "project" && bindProject && (
        <button type="button" onClick={bindProject}>{ja ? "プロジェクトを選択" : "选择项目"}</button>
      )}
      {hasProgress ? (
        <RunRecoveryActions message={message} locale={locale} latest={canResume} onRegenerate={onRegenerate} />
      ) : latest && action === "retry" && onRegenerate ? (
        <button type="button" onClick={onRegenerate}>{copy.retry}</button>
      ) : null}
    </div>
  );
}
