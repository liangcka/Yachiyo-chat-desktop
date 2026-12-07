import { AlertTriangle, Loader2, Sparkles, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useLocale } from "../../i18n/locale-context";
import type { ArtifactType } from "./artifact-parser";
import { compileReactArtifact } from "./jsx-compiler";
import { buildSandboxDocument } from "./sandbox-document";
import { parseSandboxMessage, type SandboxArtifactError } from "./sandbox-types";

export interface ArtifactSandboxPreviewProps {
  readonly artifactId: string;
  readonly version: number;
  readonly type: ArtifactType;
  readonly title: string;
  readonly code: string;
  readonly theme: "light" | "dark";
  readonly refreshNonce?: number;
  readonly fixDisabled?: boolean;
  readonly onAutoFix?: (error: SandboxArtifactError) => void;
  readonly onErrorChange?: (error: SandboxArtifactError | undefined) => void;
}

interface CompiledState {
  readonly signature: string;
  readonly ok: boolean;
  readonly compiledCode?: string;
  readonly error?: SandboxArtifactError;
}

interface RuntimeErrorState {
  readonly channel: string;
  readonly error?: SandboxArtifactError;
}

function createChannelToken(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  return `ch-${Math.random().toString(36).slice(2)}-${Date.now()}`;
}

function phaseBadgeText(phase: SandboxArtifactError["phase"], ja: boolean): string {
  switch (phase) {
    case "compile":
      return ja ? "構文エラー" : "编译报错";
    case "promise":
      return ja ? "非同期エラー" : "异步异常";
    case "render":
      return ja ? "描画エラー" : "渲染失败";
    case "csp":
      return ja ? "セキュリティ制限" : "安全策略拦截";
    case "runtime":
    default:
      return ja ? "実行時エラー" : "运行时报错";
  }
}

/**
 * 强隔离本地沙箱预览器：
 * - 固定使用 `<iframe sandbox="allow-scripts">`（严格禁用 allow-same-origin）与严格 CSP；
 * - 支持 HTML / SVG / Mermaid / 单文件 React JSX/TSX 全离线渲染；
 * - 捕获编译期与运行期错误并支持一键触发自修复。
 */
export function ArtifactSandboxPreview({
  artifactId,
  version,
  type,
  title,
  code,
  theme,
  refreshNonce = 0,
  fixDisabled = false,
  onAutoFix,
  onErrorChange,
}: ArtifactSandboxPreviewProps) {
  const ja = useLocale() === "ja-JP";
  const iframeRef = useRef<HTMLIFrameElement>(null);

  const contentSignature = `${artifactId}::v${version}::${type}::${refreshNonce}::${code}`;
  const [channelState, setChannelState] = useState<{ readonly sig: string; readonly ch: string }>(() => ({
    sig: contentSignature,
    ch: createChannelToken(),
  }));
  if (channelState.sig !== contentSignature) {
    setChannelState({ sig: contentSignature, ch: createChannelToken() });
  }
  const channel = channelState.ch;
  const [channelTheme, setChannelTheme] = useState<{ readonly channel: string; readonly theme: "light" | "dark" }>(() => ({
    channel,
    theme,
  }));
  if (channelTheme.channel !== channel) {
    setChannelTheme({ channel, theme });
  }
  const initialTheme = channelTheme.channel === channel ? channelTheme.theme : theme;

  // 仅 React 需要异步编译（按需加载 sucrase）；将其状态绑定到当前签名以杜绝过期状态闪烁
  const [compiledState, setCompiledState] = useState<CompiledState | undefined>(undefined);
  const [runtimeState, setRuntimeState] = useState<RuntimeErrorState>({ channel });
  const [dismissedErrorKey, setDismissedErrorKey] = useState<string | undefined>(undefined);

  useEffect(() => {
    if (type !== "react") return;
    let cancelled = false;
    void compileReactArtifact(code).then((result) => {
      if (cancelled) return;
      if (result.ok) {
        setCompiledState({
          signature: contentSignature,
          ok: true,
          compiledCode: result.code,
        });
      } else {
        setCompiledState({
          signature: contentSignature,
          ok: false,
          error: result.error,
        });
      }
    });
    return () => {
      cancelled = true;
    };
  }, [code, contentSignature, type]);

  const activeCompileState =
    type === "react" && compiledState?.signature === contentSignature ? compiledState : undefined;
  const isCompiling = type === "react" && activeCompileState === undefined;
  const compileError = activeCompileState && !activeCompileState.ok ? activeCompileState.error : undefined;

  // 仅当通道、类型或编译产物变化时重建 srcdoc；运行时主题切换走 postMessage，避免刷新 iframe 丢失交互状态
  const srcdoc = useMemo(() => {
    if (type === "react") {
      if (!activeCompileState?.ok || activeCompileState.compiledCode === undefined) {
        return undefined;
      }
      return buildSandboxDocument({
        type: "react",
        code: activeCompileState.compiledCode,
        theme: initialTheme,
        channel,
      });
    }
    return buildSandboxDocument({
      type,
      code,
      theme: initialTheme,
      channel,
    });
  }, [activeCompileState, channel, code, initialTheme, type]);

  // 运行期主题变更通过 postMessage 同步进沙箱
  useEffect(() => {
    const win = iframeRef.current?.contentWindow;
    if (!win || !srcdoc) return;
    win.postMessage(
      {
        source: "yachiyo-artifact-host",
        channel,
        kind: "theme",
        theme,
      },
      "*",
    );
  }, [channel, srcdoc, theme]);

  // 监听来自沙箱 iframe 的报错 / 就绪通知
  useEffect(() => {
    const handleMessage = (event: MessageEvent) => {
      const parsed = parseSandboxMessage(event, iframeRef.current?.contentWindow ?? null, channel);
      if (!parsed) return;
      if (parsed.kind === "error") {
        setRuntimeState({ channel, error: parsed.error });
      }
    };
    window.addEventListener("message", handleMessage);
    return () => {
      window.removeEventListener("message", handleMessage);
    };
  }, [channel]);

  const runtimeError = runtimeState.channel === channel ? runtimeState.error : undefined;
  const activeError = compileError ?? runtimeError;
  const errorKey = activeError ? `${channel}:${activeError.phase}:${activeError.message}` : undefined;
  const visibleError = errorKey && errorKey !== dismissedErrorKey ? activeError : undefined;

  useEffect(() => {
    onErrorChange?.(activeError);
  }, [activeError, onErrorChange]);

  return (
    <div className="artifact-sandbox" data-artifact-type={type}>
      <div className="artifact-sandbox__viewport">
        {isCompiling ? (
          <div className="artifact-sandbox__loading" role="status">
            <Loader2 size={18} className="artifact-sandbox__spinner" aria-hidden="true" />
            <span>{ja ? "コンポーネントをコンパイル中…" : "正在编译沙箱组件…"}</span>
          </div>
        ) : compileError ? (
          <div className="artifact-sandbox__compile-failed">
            <AlertTriangle size={24} className="artifact-sandbox__compile-icon" aria-hidden="true" />
            <p className="artifact-sandbox__compile-title">
              {ja ? "JSX / TSX 構文エラーによりプレビューできません" : "JSX / TSX 编译未通过，暂无法预览"}
            </p>
            <p className="artifact-sandbox__compile-desc">
              {ja
                ? "下の「ワンクリック修復」から修正を依頼できます。"
                : "可直接点击下方「一键修复」，由 AI 自动定位并修正代码。"}
            </p>
          </div>
        ) : srcdoc ? (
          <iframe
            key={channel}
            ref={iframeRef}
            title={title}
            className="artifact-sandbox__iframe"
            sandbox="allow-scripts"
            srcDoc={srcdoc}
          />
        ) : null}
      </div>

      {visibleError ? (
        <div className="artifact-sandbox__error-bar" role="alert">
          <div className="artifact-sandbox__error-main">
            <div className="artifact-sandbox__error-header">
              <AlertTriangle size={14} className="artifact-sandbox__error-icon" aria-hidden="true" />
              <span className="artifact-sandbox__error-badge">
                {phaseBadgeText(visibleError.phase, ja)}
              </span>
              {visibleError.line !== undefined ? (
                <span className="artifact-sandbox__error-loc">
                  L{visibleError.line}
                  {visibleError.column !== undefined ? `:${visibleError.column}` : ""}
                </span>
              ) : null}
              <button
                type="button"
                className="artifact-sandbox__error-dismiss"
                onClick={() => setDismissedErrorKey(errorKey)}
                title={ja ? "エラー表示を閉じる" : "收起错误提示"}
                aria-label={ja ? "エラー表示を閉じる" : "收起错误提示"}
              >
                <X size={13} />
              </button>
            </div>
            <p className="artifact-sandbox__error-msg">{visibleError.message}</p>
            {visibleError.stack ? (
              <details className="artifact-sandbox__error-stack-wrap">
                <summary>{ja ? "スタックトレースを表示" : "查看报错堆栈"}</summary>
                <pre className="artifact-sandbox__error-stack">{visibleError.stack}</pre>
              </details>
            ) : null}
          </div>
          {onAutoFix ? (
            <button
              type="button"
              className="artifact-sandbox__fix-btn"
              disabled={fixDisabled}
              onClick={() => onAutoFix(visibleError)}
              title={
                fixDisabled
                  ? ja ? "生成中またはオフラインのため実行できません" : "当前离线或正在生成，暂无法触发修复"
                  : ja ? "エラー内容を会話に送って自動修復" : "将报错堆栈发送给模型并自动修复"
              }
            >
              <Sparkles size={13} aria-hidden="true" />
              <span>{ja ? "ワンクリック修復" : "一键修复"}</span>
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
