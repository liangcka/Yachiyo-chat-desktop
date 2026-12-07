import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AlertTriangle, Check, Copy, FileCode2, Monitor, ShieldAlert, Terminal, X } from "lucide-react";
import type { Locale } from "../../domain/chat";
import {
  parseComputerPermissionMeta,
  type ComputerPermissionMeta,
  type ComputerRiskReason,
} from "../../features/computer-control/control-tools";
import { EditFileDiff } from "./EditFileDiff";

export type PermissionApprovalScope = "once" | "session" | "always";

export interface PermissionCardProps {
  toolName: string;
  argumentsJson: string;
  onApprove: (sessionScope: boolean, scope?: PermissionApprovalScope) => void | boolean | Promise<boolean | void>;
  onDeny: () => void | boolean | Promise<boolean | void>;
  locale?: Locale;
  /** 网关下发的结构化风控元数据（用于桌面操控三级风控与熔断协助卡片） */
  meta?: unknown;
}

interface ParsedPermissionInfo {
  toolType: "command" | "file" | "generic";
  title: string;
  badgeLabel: string;
  commandText?: string;
  filePath?: string;
  fileDescription?: string;
  extraMeta?: string;
  formattedJson?: string;
  editArguments?: Record<string, unknown>;
}

/** 智能解析写操作工具参数，提取关键命令或文件路径以供语义化展示 */
function parsePermissionArguments(
  toolName: string,
  rawJson: string,
  locale: Locale = "zh-CN",
): ParsedPermissionInfo {
  let parsed: Record<string, unknown> | null = null;
  try {
    parsed = JSON.parse(rawJson) as Record<string, unknown>;
  } catch {
    // rawJson 不是合法 JSON 时直接降级为普通纯文本
  }

  const isJa = locale === "ja-JP";

  if (toolName === "run_command" && parsed && typeof parsed.command === "string") {
    const timeout =
      typeof parsed.timeout_secs === "number"
        ? isJa
          ? `タイムアウト ${parsed.timeout_secs}秒`
          : `超时 ${parsed.timeout_secs}s`
        : undefined;
    return {
      toolType: "command",
      title: isJa ? "このコマンドの実行を許可しますか？" : "允许运行此命令？",
      badgeLabel: isJa ? "ターミナル" : "终端命令",
      commandText: parsed.command,
      extraMeta: timeout,
    };
  }

  if ((toolName === "write_file" || toolName === "edit_file") && parsed) {
    const filePath = typeof parsed.path === "string" ? parsed.path : undefined;
    const desc =
      typeof parsed.Description === "string" && parsed.Description.trim()
        ? parsed.Description.trim()
        : typeof parsed.Instruction === "string" && parsed.Instruction.trim()
        ? parsed.Instruction.trim()
        : isJa
        ? "ワークスペース内のファイルを編集"
        : "修改工作区文件";
    return {
      toolType: "file",
      title: isJa ? "このファイルの変更を許可しますか？" : "允许修改此文件？",
      badgeLabel: isJa ? "ファイル" : "文件写入",
      filePath,
      fileDescription: desc,
      formattedJson: JSON.stringify(parsed, null, 2),
      editArguments: toolName === "edit_file" ? parsed : undefined,
    };
  }

  if (toolName.startsWith("mcp__")) {
    const parts = toolName.split("__");
    const serverId = parts[1] || "mcp";
    const opName = parts.slice(2).join("__") || toolName;
    return {
      toolType: "generic",
      title: isJa ? `${serverId} ツールの呼び出しを許可しますか？` : `允许调用 ${serverId} 工具？`,
      badgeLabel: `MCP: ${serverId}`,
      extraMeta: opName,
      formattedJson: parsed ? JSON.stringify(parsed, null, 2) : rawJson,
    };
  }

  return {
    toolType: "generic",
    title: isJa ? `${toolName} ツールの呼び出しを許可しますか？` : `允许调用 ${toolName} 工具？`,
    badgeLabel: isJa ? "ツール" : "写操作授权",
    formattedJson: parsed ? JSON.stringify(parsed, null, 2) : rawJson,
  };
}

function formatRiskReasons(reasons: readonly ComputerRiskReason[], ja: boolean): string[] {
  return reasons.map((reason) => {
    switch (reason) {
      case "first_takeover":
        return ja
          ? "初回デスクトップ制御の確認です。承認後のみ画面確認と操作を開始します。"
          : "首次开启桌面接管：确认后才允许观察屏幕并执行键鼠交互。";
      case "password_field":
        return ja
          ? "パスワード入力欄を検出しました。機密保護のため毎回承認が必要です。"
          : "检测到目标为密码输入框 (is_password)，为防止敏感凭据泄露已强制逐次确认。";
      case "high_risk_shortcut":
        return ja
          ? "システム境界または取り消せないショートカット（Alt+F4 / Win+R / Ctrl+W / Delete）を含みます。"
          : "包含高危或不可逆快捷键（如 Alt+F4 / Win+R / Ctrl+W / Delete），禁止自动放行。";
      case "elevated_window":
        return ja
          ? "対象ウィンドウは管理者権限で動作しており、手動確認が必要です。"
          : "目标窗口处于更高权限级别（提权/管理员进程），禁止静默自动执行。";
      case "system_boundary":
        return ja
          ? "システム設定や端末などの高権限境界ウィンドウを検出しました。"
          : "检测到系统设置、终端或安全边界窗口，必须人工逐次确认。";
      case "app_close":
        return ja
          ? "アプリ終了操作は未保存データ損失のおそれがあるため確認が必要です。"
          : "关闭外部应用可能导致未保存工作丢失，强制人工确认。";
      case "uipi_blocked":
        return ja
          ? "UIPI 権限境界により操作が拒否されました。対象ウィンドウを手動確認してから続行してください。"
          : "高权限窗口拦截 (UIPI) 导致输入被系统拒绝，请手动操作后决定继续或中止。";
      case "visual_stall":
        return ja
          ? "連続操作後も画面変化がほぼ検出されず、無限ループ防止のため自動一時停止しました。"
          : "连续执行动作后画面几乎无变化，已触发防死循环熔断并自动暂停。";
    }
  });
}

function buildComputerTitle(meta: ComputerPermissionMeta, ja: boolean): string {
  if (meta.riskTier === "assist") {
    if (meta.riskReasons.includes("uipi_blocked")) {
      return ja ? "高権限ウィンドウ (UIPI) の手動介入が必要です" : "高权限窗口拦截 (UIPI)，需要人工协助";
    }
    if (meta.riskReasons.includes("visual_stall")) {
      return ja ? "画面停滞を検知したため自動一時停止しました" : "画面连续无变化，已自动暂停防死循环";
    }
    return ja ? "手動確認のうえ操作を続行しますか？" : "需要人工介入处理后继续？";
  }
  if (meta.riskTier === "high") {
    if (meta.riskReasons.length === 1 && meta.riskReasons[0] === "first_takeover") {
      return ja ? "デスクトップ制御の開始を許可しますか？" : "允许开启桌面屏幕接管？";
    }
    return ja ? "高リスクなデスクトップ操作を実行しますか？" : "确认执行高风险桌面操作？";
  }
  return ja ? "デスクトップ操作の実行を許可しますか？" : "允许执行此桌面操控动作？";
}

function renderComputerBadges(meta: ComputerPermissionMeta, ja: boolean): { category: string; risk: string; toneClass: string } {
  if (meta.riskTier === "assist") {
    return {
      category: ja ? "安全ブレーカー" : "安全协助",
      risk: ja ? "要対応" : "需要人工协助",
      toneClass: "assist",
    };
  }
  if (meta.riskTier === "high") {
    return {
      category: ja ? "デスクトップ制御" : "桌面操控",
      risk: ja ? "高リスク · 毎回確認" : "高风险 · 强制确认",
      toneClass: "high",
    };
  }
  return {
    category: ja ? "デスクトップ制御" : "桌面操控",
    risk: ja ? "中リスク" : "中风险 · 常规交互",
    toneClass: "medium",
  };
}

/** 写类工具权限确认卡片：从输入框上方一体化拉起的安全审查子容器 */
export function PermissionCard({
  toolName,
  argumentsJson,
  onApprove,
  onDeny,
  locale = "zh-CN",
  meta,
}: PermissionCardProps) {
  const cardRef = useRef<HTMLDivElement>(null);
  const [copied, setCopied] = useState(false);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const computerMeta = useMemo(() => parseComputerPermissionMeta(meta), [meta]);
  const info = useMemo(() => parsePermissionArguments(toolName, argumentsJson, locale), [toolName, argumentsJson, locale]);
  const isJa = locale === "ja-JP";

  const copyContent =
    computerMeta?.actionSummary ?? info.commandText ?? info.filePath ?? argumentsJson;

  const handleCopy = useCallback(async () => {
    try {
      await navigator.clipboard.writeText(copyContent);
      setCopied(true);
      setTimeout(() => setCopied(false), 2000);
    } catch {
      // 剪贴板异常静默回退
    }
  }, [copyContent]);

  const handleDeny = useCallback(async () => {
    if (isSubmitting) return;
    setIsSubmitting(true);
    setErrorMessage(null);
    try {
      const res = await onDeny();
      if (res === false) {
        setIsSubmitting(false);
        setErrorMessage(isJa ? "送信に失敗しました。もう一度お試しください" : "提交失败，请重试");
      }
    } catch {
      setIsSubmitting(false);
      setErrorMessage(isJa ? "送信に失敗しました。もう一度お試しください" : "提交失败，请重试");
    }
  }, [isJa, isSubmitting, onDeny]);

  const handleApprove = useCallback(async (sessionScope: boolean, scope?: PermissionApprovalScope) => {
    if (isSubmitting) return;
    setIsSubmitting(true);
    setErrorMessage(null);
    try {
      const res = scope === undefined ? await onApprove(sessionScope) : await onApprove(sessionScope, scope);
      if (res === false) {
        setIsSubmitting(false);
        setErrorMessage(isJa ? "送信に失敗しました。もう一度お試しください" : "提交失败，请重试");
      }
    } catch {
      setIsSubmitting(false);
      setErrorMessage(isJa ? "送信に失敗しました。もう一度お試しください" : "提交失败，请重试");
    }
  }, [isJa, isSubmitting, onApprove]);

  // 快捷键仅在焦点位于权限卡内部且未被 defaultPrevented 时响应，避免全局拦截
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing) return;
      const card = cardRef.current;
      if (!card || !card.contains(document.activeElement)) return;
      if (isSubmitting) return;

      if (e.key === "Escape") {
        e.preventDefault();
        handleDeny();
        return;
      }
      if (e.key === "Enter" && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey) {
        const target = e.target as HTMLElement | null;
        if (
          target &&
          (target.tagName === "BUTTON" ||
            target.tagName === "SUMMARY" ||
            target.tagName === "INPUT" ||
            target.tagName === "TEXTAREA")
        ) {
          return;
        }
        e.preventDefault();
        handleApprove(false);
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [handleApprove, handleDeny, isSubmitting]);

  const cardModifier =
    computerMeta?.riskTier === "high"
      ? " permission-card--high-risk"
      : computerMeta?.riskTier === "assist"
        ? " permission-card--assist"
        : computerMeta !== null
          ? " permission-card--computer"
          : "";

  const computerBadges = computerMeta ? renderComputerBadges(computerMeta, isJa) : null;
  const computerWarnings = computerMeta ? formatRiskReasons(computerMeta.riskReasons, isJa) : [];
  const headerTitle = computerMeta ? buildComputerTitle(computerMeta, isJa) : info.title;
  const isFirstTakeoverOnly =
    computerMeta !== null &&
    computerMeta.riskTier === "high" &&
    computerMeta.riskReasons.length === 1 &&
    computerMeta.riskReasons[0] === "first_takeover";

  return (
    <div
      ref={cardRef}
      aria-label={isJa ? "ツールの実行許可" : "工具执行授权"}
      className={`permission-card permission-card--sub-container${cardModifier}`}
      role="alertdialog"
    >
      {/* 头部：图标、状态指示、操作类型胶囊与风险分级徽标 */}
      <div className="permission-card__header">
        <div className="permission-card__header-main">
          <div className={`permission-card__icon-badge${computerBadges ? ` permission-card__icon-badge--${computerBadges.toneClass}` : ""}`}>
            {computerMeta?.riskTier === "high" || computerMeta?.riskTier === "assist" ? (
              <AlertTriangle size={14} />
            ) : computerMeta !== null ? (
              <Monitor size={14} />
            ) : info.toolType === "command" ? (
              <Terminal size={14} />
            ) : info.toolType === "file" ? (
              <FileCode2 size={14} />
            ) : (
              <ShieldAlert size={14} />
            )}
          </div>
          <span className="permission-card__title">{headerTitle}</span>
          <span className="permission-card__category-badge">
            {computerBadges ? computerBadges.category : info.badgeLabel}
          </span>
          {computerBadges ? (
            <span className={`permission-card__risk-badge permission-card__risk-badge--${computerBadges.toneClass}`}>
              {computerBadges.risk}
            </span>
          ) : null}
        </div>

        {!computerMeta && info.extraMeta ? (
          <span className="permission-card__meta-badge" title={info.extraMeta}>
            {info.extraMeta}
          </span>
        ) : null}
      </div>

      {/* 主体：桌面操控风险结构化摘要，或命令/文件/通用参数视图 */}
      <div className="permission-card__body">
        {computerMeta ? (
          <div className="permission-card__computer">
            {computerWarnings.length > 0 ? (
              <div
                className={`permission-card__warning permission-card__warning--${computerBadges?.toneClass ?? "high"}`}
                role="status"
              >
                {computerWarnings.map((text, idx) => (
                  <p key={idx} className="permission-card__warning-line">
                    {text}
                  </p>
                ))}
              </div>
            ) : null}

            <div className="permission-card__computer-grid">
              <div className="permission-card__computer-row">
                <span className="permission-card__computer-label">{isJa ? "操作内容" : "动作摘要"}</span>
                <span className="permission-card__computer-value">{computerMeta.actionSummary}</span>
              </div>
              <div className="permission-card__computer-row">
                <span className="permission-card__computer-label">{isJa ? "実行意図" : "动作意图"}</span>
                <span className="permission-card__computer-value">{computerMeta.intent}</span>
              </div>
              {computerMeta.targetLabel ? (
                <div className="permission-card__computer-row">
                  <span className="permission-card__computer-label">{isJa ? "対象要素" : "目标元素"}</span>
                  <span className="permission-card__computer-value">{computerMeta.targetLabel}</span>
                </div>
              ) : null}
              {computerMeta.coordinates ? (
                <div className="permission-card__computer-row">
                  <span className="permission-card__computer-label">{isJa ? "物理座標" : "目标坐标"}</span>
                  <code className="permission-card__computer-code">
                    ({computerMeta.coordinates.x}, {computerMeta.coordinates.y})
                  </code>
                </div>
              ) : null}
              {computerMeta.windowTitle ? (
                <div className="permission-card__computer-row">
                  <span className="permission-card__computer-label">{isJa ? "ウィンドウ" : "所属窗口"}</span>
                  <span className="permission-card__computer-value">{computerMeta.windowTitle}</span>
                </div>
              ) : null}
              {computerMeta.detail ? (
                <div className="permission-card__computer-row">
                  <span className="permission-card__computer-label">{isJa ? "状況詳細" : "原因详情"}</span>
                  <span className="permission-card__computer-value">{computerMeta.detail}</span>
                </div>
              ) : null}
            </div>

            {info.formattedJson && !computerMeta.isPassword ? (
              <details className="permission-card__details">
                <summary className="permission-card__details-summary">
                  <span>{isJa ? "詳細" : "详情"}</span>
                </summary>
                <pre className="permission-card__args-pre">{info.formattedJson}</pre>
              </details>
            ) : null}
          </div>
        ) : info.toolType === "command" && info.commandText ? (
          <div className="permission-card__terminal">
            <div className="permission-card__terminal-header">
              <span className="permission-card__terminal-dot" />
              <span className="permission-card__terminal-label">PowerShell / Shell</span>
              <button
                type="button"
                className="permission-card__copy-btn"
                onClick={handleCopy}
                title={isJa ? "コマンドをコピー" : "复制命令"}
                aria-label={isJa ? "コマンドをコピー" : "复制命令"}
              >
                {copied ? <Check size={12} className="permission-card__copy-check" /> : <Copy size={12} />}
                <span>{copied ? (isJa ? "コピー済み" : "已复制") : (isJa ? "コピー" : "复制")}</span>
              </button>
            </div>
            <div className="permission-card__terminal-content">
              <span className="permission-card__terminal-prompt">$</span>
              <code className="permission-card__code-text">{info.commandText}</code>
            </div>
          </div>
        ) : info.toolType === "file" && info.filePath ? (
          <div className="permission-card__file-target">
            <div className="permission-card__file-header">
              <span className="permission-card__file-path-label">
                {isJa ? "対象パス：" : "目标路径："}
              </span>
              <code className="permission-card__file-path">{info.filePath}</code>
              <button
                type="button"
                className="permission-card__copy-btn"
                onClick={handleCopy}
                title={isJa ? "パスをコピー" : "复制路径"}
                aria-label={isJa ? "パスをコピー" : "复制路径"}
              >
                {copied ? <Check size={12} className="permission-card__copy-check" /> : <Copy size={12} />}
                <span>{copied ? (isJa ? "コピー済み" : "已复制") : (isJa ? "コピー" : "复制")}</span>
              </button>
            </div>
            {info.fileDescription ? (
              <p className="permission-card__file-desc" title={info.fileDescription}>
                {info.fileDescription}
              </p>
            ) : null}
            {info.editArguments ? <EditFileDiff args={info.editArguments} locale={locale} /> : null}
            {info.formattedJson ? (
              <details className="permission-card__details">
                <summary className="permission-card__details-summary">
                  <span>{isJa ? "詳細" : "详情"}</span>
                </summary>
                <pre className="permission-card__args-pre">{info.formattedJson}</pre>
              </details>
            ) : null}
          </div>
        ) : (
          <div className="permission-card__generic">
            <p className="permission-card__tool-name">{toolName}</p>
            {info.formattedJson ? (
              <details className="permission-card__details">
                <summary className="permission-card__details-summary">
                  <span>{isJa ? "詳細" : "详情"}</span>
                </summary>
                <pre className="permission-card__args-pre">{info.formattedJson}</pre>
              </details>
            ) : (
              <pre className="permission-card__args-pre">{argumentsJson}</pre>
            )}
          </div>
        )}
      </div>

      {errorMessage ? (
        <div className="permission-card__error" role="alert">
          {errorMessage}
        </div>
      ) : null}

      {/* 底部操作行：桌面操控卡严格按风险层渲染按钮，高风险/协助禁止自动放行或永久记忆 */}
      {computerMeta ? (
        <div className="permission-card__actions">
          <button
            className="permission-card__btn permission-card__btn--deny"
            onClick={handleDeny}
            disabled={isSubmitting}
            type="button"
            title={
              computerMeta.riskTier === "assist"
                ? isJa
                  ? "タスクを中止 (Esc)"
                  : "中止控制任务 (Esc)"
                : isJa
                  ? "拒否 (Esc)"
                  : "拒绝 (Esc)"
            }
          >
            <X size={13} />
            <span>
              {computerMeta.riskTier === "assist"
                ? isJa
                  ? "中止"
                  : "中止任务"
                : isJa
                  ? "拒否"
                  : "拒绝"}
            </span>
            <kbd className="permission-card__kbd">Esc</kbd>
          </button>

          {computerMeta.riskTier === "medium" && computerMeta.allowSessionToggle ? (
            <button
              className="permission-card__btn permission-card__btn--secondary"
              onClick={() => handleApprove(true, "session")}
              disabled={isSubmitting}
              type="button"
              title={
                isJa
                  ? "今回の制御セッション中、通常操作を自動承認（高リスク操作は常に確認）"
                  : "本次控制会话内自动放行常规中风险交互（高风险操作仍强制逐次确认）"
              }
            >
              <span>{isJa ? "この制御セッション自動承認" : "本次控制会话自动放行"}</span>
            </button>
          ) : null}

          <button
            className="permission-card__btn permission-card__btn--primary"
            onClick={() => handleApprove(false, "once")}
            disabled={isSubmitting}
            type="button"
            title={isJa ? "1回のみ承認して続行 (Enter)" : "单次确认继续 (Enter)"}
          >
            <Check size={13} />
            <span>
              {computerMeta.riskTier === "assist"
                ? isJa
                  ? "対応済み・続行"
                  : "已处理并继续"
                : isFirstTakeoverOnly
                  ? isJa
                    ? "制御を開始"
                    : "确认开启操控"
                  : computerMeta.riskTier === "high"
                    ? isJa
                      ? "確認して実行"
                      : "确认并执行"
                    : isJa
                      ? "今回のみ許可"
                      : "允许本次"}
            </span>
            <kbd className="permission-card__kbd">Enter</kbd>
          </button>
        </div>
      ) : (
        <div className="permission-card__actions">
          <button
            className="permission-card__btn permission-card__btn--deny"
            onClick={handleDeny}
            disabled={isSubmitting}
            type="button"
            title={isJa ? "拒否 (Esc)" : "拒绝 (Esc)"}
          >
            <X size={13} />
            <span>{isJa ? "拒否" : "拒绝"}</span>
            <kbd className="permission-card__kbd">Esc</kbd>
          </button>
          <button
            className="permission-card__btn permission-card__btn--secondary"
            onClick={() => handleApprove(false, "always")}
            disabled={isSubmitting}
            type="button"
            title={isJa ? "このルールを恒久的に記憶（設定で取り消し可能）" : "永久记住此规则（跨重启生效，可在设置中撤销）"}
          >
            <span>{isJa ? "常に許可" : "永久记住"}</span>
          </button>
          <button
            className="permission-card__btn permission-card__btn--secondary"
            onClick={() => handleApprove(true)}
            disabled={isSubmitting}
            type="button"
            title={isJa ? "このセッション中のみ許可（メモリ保持・再起動で無効）" : "仅本会话允许（纯内存，重启后失效）"}
          >
            <span>{isJa ? "このセッション中許可" : "本会话允许"}</span>
          </button>
          <button
            className="permission-card__btn permission-card__btn--primary"
            onClick={() => handleApprove(false)}
            disabled={isSubmitting}
            type="button"
            title={isJa ? "1回のみ許可 (Enter)" : "允许一次 (Enter)"}
          >
            <Check size={13} />
            <span>{isJa ? "1回のみ許可" : "允许一次"}</span>
            <kbd className="permission-card__kbd">Enter</kbd>
          </button>
        </div>
      )}
    </div>
  );
}

