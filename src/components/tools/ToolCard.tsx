import { useContext, useState } from "react";
import { BookOpen, Bot, Check, ChevronDown, ChevronRight, Copy, FileCode, FolderOpen, GitBranch, GitCompare, Globe, ListTodo, Play, Search, Server, Square, Terminal } from "lucide-react";
import type { CommandRecord, Locale } from "../../domain/chat";
import { commandStatusLabel } from "./command-status";
import { formatToolDescription } from "./tool-description";
import { projectManager } from "../../services/project-manager";
import { copyFor } from "../../i18n/messages";
import { EditFileDiff } from "./EditFileDiff";
import { BindProjectContext } from "../chat/review-context";

export interface ToolCardProps {
  toolName: string;
  args?: Record<string, unknown>;
  output?: string;
  isError?: boolean;
  /** 用户拒绝了这次操作 */
  declined?: boolean;
  isRunning?: boolean;
  isWaitingForApproval?: boolean;
  locale?: Locale;
  /** 命令的结构化执行记录（退出码、结束原因、是否确认退出） */
  command?: CommandRecord;
  /** 运行中命令输出的末尾片段 */
  liveOutput?: string;
  /** 运行中的命令可单独停止；缺省时不显示停止按钮 */
  onStop?: () => Promise<boolean>;
}

/** 折叠状态下展示的输出末尾行数 */
const LIVE_TAIL_LINES = 6;

/** 命令与搜索词按代码显示。标签里最外层的反引号只表示边界，内容自带的反引号照原样保留 */
function ToolLabel({ toolName, text }: { toolName: string; text: string }) {
  const match = toolName === "run_command" || toolName === "grep" ? /^([^`]*)`([\s\S]+)`([^`]*)$/u.exec(text) : null;
  if (match === null) return <>{text}</>;
  return <>{match[1]}<code className="tool-card__label-code">{match[2]}</code>{match[3]}</>;
}

export function ToolCard({ toolName, args, output, isError, declined, isRunning, isWaitingForApproval, locale = "zh-CN", command, liveOutput, onStop }: ToolCardProps) {
  const [expanded, setExpanded] = useState(false);
  const [copied, setCopied] = useState(false);
  const [stopping, setStopping] = useState(false);
  const bindProject = useContext(BindProjectContext);

  const getToolIcon = () => {
    if (toolName.startsWith("mcp__")) {
      return <Server size={14} className="tool-card__icon" aria-hidden="true" />;
    }
    switch (toolName) {
      case "run_command":
        return <Terminal size={14} className="tool-card__icon" aria-hidden="true" />;
      case "read_file":
      case "write_file":
      case "edit_file":
        return <FileCode size={14} className="tool-card__icon" aria-hidden="true" />;
      case "list_directory":
        return <FolderOpen size={14} className="tool-card__icon" aria-hidden="true" />;
      case "git_status":
        return <GitBranch size={14} className="tool-card__icon" aria-hidden="true" />;
      case "git_diff":
        return <GitCompare size={14} className="tool-card__icon" aria-hidden="true" />;
      case "todo_write":
        return <ListTodo size={14} className="tool-card__icon" aria-hidden="true" />;
      case "glob":
      case "grep":
        return <Search size={14} className="tool-card__icon" aria-hidden="true" />;
      case "web_fetch":
      case "web_search":
        return <Globe size={14} className="tool-card__icon" aria-hidden="true" />;
      case "task":
        return <Bot size={14} className="tool-card__icon" aria-hidden="true" />;
      case "read_guideline":
        return <BookOpen size={14} className="tool-card__icon" aria-hidden="true" />;
      default:
        return <Play size={14} className="tool-card__icon" aria-hidden="true" />;
    }
  };

  const description = formatToolDescription(toolName, args, locale);
  const hasArgs = Boolean(args && Object.keys(args).length > 0);
  const needsProject = isError && output !== undefined && /未(?:选择|绑定)(?:工作区)?项目|未打开项目工作区/u.test(output);
  const selectProject = copyFor(locale).selectProject;
  const status = command !== undefined ? commandStatusLabel(command, locale) : undefined;
  const liveTail = isRunning && liveOutput ? liveOutput.split("\n").filter((line, index, lines) => line.length > 0 || index < lines.length - 1).slice(-LIVE_TAIL_LINES).join("\n") : undefined;
  const ja = locale === "ja-JP";

  return (
    <div className={`tool-card ${isError ? "tool-card--error" : ""}`}>
      <button
        type="button"
        className="tool-card__header"
        onClick={() => setExpanded(!expanded)}
        aria-expanded={expanded}
      >
        <div className="tool-card__title-group">
          <span className="tool-card__chevron" aria-hidden="true">
            {expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
          </span>
          {getToolIcon()}
          <span className="tool-card__description"><ToolLabel toolName={toolName} text={description} /></span>
        </div>
        {isWaitingForApproval ? (
          <span className="tool-card__waiting" role="status">{locale === "ja-JP" ? "承認待ち" : "等待批准"}</span>
        ) : isRunning ? (
          <span className="tool-card__spinner" aria-hidden="true" />
        ) : status !== undefined ? (
          <span className={`tool-card__status tool-card__status--${status.tone}`}>{status.text}</span>
        ) : declined ? (
          <span className="tool-card__status">{ja ? "拒否しました" : "已拒绝"}</span>
        ) : null}
      </button>

      {isRunning && onStop !== undefined && !isWaitingForApproval ? (
        <button
          type="button"
          className="tool-card__stop"
          disabled={stopping}
          onClick={() => {
            setStopping(true);
            void onStop().then((stopped) => { if (!stopped) setStopping(false); });
          }}
          title={ja ? "このコマンドだけを停止（タスクは続行）" : "只停止这条命令，任务继续"}
        >
          <Square size={10} fill="currentColor" aria-hidden="true" />
          {stopping ? (ja ? "停止中…" : "正在停止…") : (ja ? "コマンドを停止" : "停止命令")}
        </button>
      ) : null}

      {liveTail !== undefined && !expanded ? (
        <pre className="tool-card__code tool-card__live" aria-live="polite">{liveTail}</pre>
      ) : null}

      {needsProject ? <button type="button" className="tool-card__select-project"
        onClick={() => { if (bindProject !== undefined) bindProject(); else void projectManager.pickAndOpenProject(selectProject); }}>
        {selectProject}
      </button> : null}

      {expanded ? (
        <div className="tool-card__content">
          {toolName === "edit_file" ? <EditFileDiff args={args} locale={locale} /> : null}
          {isRunning && liveOutput ? (
            <pre className="tool-card__code tool-card__output" aria-live="polite">{liveOutput}</pre>
          ) : null}
          {command?.logPath !== undefined ? (
            <p className="tool-card__log-path">{ja ? `完全なログ：${command.logPath}` : `完整日志：${command.logPath}`}</p>
          ) : null}
          {output ? (
            <div className="tool-card__section">
              <div className="tool-card__section-header">
                <span className="tool-card__section-label">
                  {locale === "ja-JP" ? "出力" : "输出"}
                </span>
                <button
                  type="button"
                  className="tool-card__copy-btn"
                  onClick={() => {
                    void navigator.clipboard.writeText(output);
                    setCopied(true);
                    setTimeout(() => setCopied(false), 2000);
                  }}
                  title={copied ? (locale === "ja-JP" ? "コピー完了" : "已复制") : (locale === "ja-JP" ? "出力をコピー" : "复制输出")}
                >
                  {copied ? <Check size={11} aria-hidden="true" /> : <Copy size={11} aria-hidden="true" />}
                  <span>{copied ? (locale === "ja-JP" ? "コピー完了" : "已复制") : (locale === "ja-JP" ? "コピー" : "复制")}</span>
                </button>
              </div>
              <pre className="tool-card__code tool-card__output">{output}</pre>
            </div>
          ) : null}

          {hasArgs ? (
            <details className="tool-card__details">
              <summary className="tool-card__details-summary">
                <ChevronRight size={12} className="tool-card__details-chevron" aria-hidden="true" />
                <span>{locale === "ja-JP" ? "詳細" : "详情"}</span>
              </summary>
              <pre className="tool-card__code tool-card__args">
                {JSON.stringify(args, null, 2)}
              </pre>
            </details>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
