import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useLocale } from "../../i18n/locale-context";
import {
  AlertTriangle,
  Ban,
  Check,
  CheckCircle2,
  Code2,
  Copy,
  Download,
  Eye,
  FileCode,
  FileText,
  GitCompareArrows,
  GitFork,
  Globe,
  Image as ImageIcon,
  Layers,
  Loader2,
  RefreshCw,
  Terminal,
  XCircle,
} from "lucide-react";
import type { ChatMessage, ToolStep } from "../../domain/chat";
import { projectToolStep, type ToolProjection } from "../../domain/tool-projection";
import {
  artifactFileExtension,
  extractConversationArtifacts,
  type ArtifactRecord,
  type ArtifactType,
  type ArtifactVersion,
} from "../../features/artifacts/artifact-parser";
import { buildArtifactFixPrompt } from "../../features/artifacts/artifact-fix-prompt";
import { ArtifactSandboxPreview } from "../../features/artifacts/ArtifactSandboxPreview";
import { ImageLightbox } from "../chat/ImageLightbox";
import type { ReviewTarget } from "../chat/review-context";
import { commandStatusLabel } from "../tools/command-status";

export interface ArtifactSelectionRequest {
  readonly nonce: number;
  readonly artifactId: string;
  readonly version?: number;
}

export interface ArtifactsPaneViewProps {
  messages: ReadonlyArray<ChatMessage>;
  imageUrls: ReadonlyMap<string, string>;
  /** 打开审阅；文件改动来自绑定项目的运行时带上该运行，直接审阅它的改动 */
  onOpenReview?: (target?: ReviewTarget) => void;
  onOpenFile?: (path: string) => void;
  /** 从对话流卡片跳转到指定产物及版本 */
  artifactRequest?: ArtifactSelectionRequest;
  /** 解析后的明暗主题 */
  resolvedTheme?: "light" | "dark";
  /** 操作提示 */
  onToast?: (message: string, tone?: "info" | "error") => void;
  /** 沙箱一键修复回调 */
  onFixArtifact?: (prompt: string) => void;
  /** 是否禁止触发自动修复（如离线或正在生成） */
  fixDisabled?: boolean;
}

function StatusIcon({ projection, ja }: { projection: ToolProjection; ja: boolean }) {
  switch (projection.status) {
    case "succeeded":
      return <CheckCircle2 size={12} className="artifact-card__status-icon artifact-card__status-icon--success" aria-label={ja ? "成功" : "成功"} />;
    case "failed":
      return <XCircle size={12} className="artifact-card__status-icon artifact-card__status-icon--error" aria-label={ja ? "失敗" : "失败"} />;
    case "running":
      return <Loader2 size={12} className="artifact-card__status-icon artifact-card__status-icon--running" aria-label={ja ? "実行中" : "运行中"} />;
    case "declined":
      return <Ban size={12} className="artifact-card__status-icon" aria-label={ja ? "拒否しました" : "已拒绝"} />;
    case "cancelled":
    case "unknown":
      return (
        <AlertTriangle
          size={12}
          className="artifact-card__status-icon artifact-card__status-icon--warning"
          aria-label={projection.status === "cancelled" ? (ja ? "停止済み" : "已停止") : ja ? "結果不明" : "结果未知"}
        />
      );
  }
}

function ArtifactTypeIcon({ type }: { type: ArtifactType }) {
  switch (type) {
    case "html":
      return <Globe size={13} className="artifact-canvas__type-icon" aria-hidden="true" />;
    case "svg":
      return <ImageIcon size={13} className="artifact-canvas__type-icon" aria-hidden="true" />;
    case "mermaid":
      return <GitFork size={13} className="artifact-canvas__type-icon" aria-hidden="true" />;
    case "react":
      return <FileCode size={13} className="artifact-canvas__type-icon" aria-hidden="true" />;
    case "markdown":
      return <FileText size={13} className="artifact-canvas__type-icon" aria-hidden="true" />;
  }
}

function artifactTypeLabel(type: ArtifactType): string {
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

function sanitizeDownloadFilename(title: string, ext: string): string {
  const cleaned = title
    .replace(/[\\/:*?"<>|]/gu, "-")
    .replace(/\s+/gu, "-")
    .replace(/^-+|-+$/gu, "");
  return `${cleaned || "artifact"}.${ext}`;
}

interface ExtractedActivityArtifact {
  id: string;
  type: "image" | "code_step" | "command_step";
  title: string;
  subtitle?: string;
  timestamp?: number;
  imageUrl?: string;
  filePath?: string;
  step?: ToolStep;
  projection?: ToolProjection;
  reviewTarget?: ReviewTarget;
}

function extractActivityArtifacts(
  messages: ReadonlyArray<ChatMessage>,
  imageUrls: ReadonlyMap<string, string>,
  ja: boolean,
): ExtractedActivityArtifact[] {
  const items: ExtractedActivityArtifact[] = [];

  messages.forEach((msg) => {
    if (msg.imageId && imageUrls.has(msg.imageId)) {
      items.push({
        id: `img-${msg.id}`,
        type: "image",
        title: ja ? "画像" : "多模态视觉图像",
        subtitle:
          msg.role === "user"
            ? ja ? "ユーザーの添付画像" : "用户输入附件"
            : ja ? "AI の生成・認識結果" : "AI 生成/识别结果",
        timestamp: msg.createdAt,
        imageUrl: imageUrls.get(msg.imageId),
      });
    }

    const settled = msg.status !== "streaming";
    const reviewTarget =
      msg.run !== undefined && msg.run.workspace !== null
        ? { runId: msg.run.id, workspace: msg.run.workspace }
        : undefined;
    for (const step of msg.toolSteps ?? []) {
      const projection = projectToolStep(step, settled);
      if (projection.kind === "file_write") {
        items.push({
          id: `step-${step.id}`,
          type: "code_step",
          title: step.name === "write_file" ? (ja ? "ファイルの作成／書き換え" : "新建/重写文件") : ja ? "ファイルを編集" : "编辑文件",
          ...(projection.path !== undefined ? { subtitle: projection.path, filePath: projection.path } : {}),
          step,
          projection,
          ...(reviewTarget !== undefined ? { reviewTarget: { ...reviewTarget, path: projection.path } } : {}),
        });
      } else if (projection.kind === "command") {
        items.push({
          id: `step-${step.id}`,
          type: "command_step",
          title: ja ? "ターミナルコマンドの実行" : "终端指令执行",
          subtitle: `$ ${projection.command ?? ""}`,
          step,
          projection,
        });
      }
    }
  });

  return items;
}

export function ArtifactsPaneView({
  messages,
  imageUrls,
  onOpenReview,
  onOpenFile,
  artifactRequest,
  resolvedTheme = "dark",
  onToast,
  onFixArtifact,
  fixDisabled = false,
}: ArtifactsPaneViewProps) {
  const locale = useLocale();
  const ja = locale === "ja-JP";
  const [previewImage, setPreviewImage] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(copyTimerRef.current), []);

  const artifactRecords = useMemo(() => extractConversationArtifacts(messages), [messages]);
  const activityItems = useMemo(
    () => extractActivityArtifacts(messages, imageUrls, ja),
    [imageUrls, ja, messages],
  );

  // 选中态与子视图模式
  const [manualSubTab, setManualSubTab] = useState<"preview" | "steps">();
  const [selectedArtifactId, setSelectedArtifactId] = useState<string | undefined>(undefined);
  const [selectedVersionChoice, setSelectedVersionChoice] = useState<number | "latest">("latest");
  const [manualViewModeMap, setManualViewModeMap] = useState<ReadonlyMap<string, "preview" | "source">>(
    () => new Map(),
  );
  const [streamingKeys, setStreamingKeys] = useState<ReadonlySet<string>>(() => new Set());
  const [refreshNonce, setRefreshNonce] = useState(0);

  // 响应聊天消息卡片点击定位
  const [handledRequestNonce, setHandledRequestNonce] = useState<number | undefined>(
    artifactRequest?.nonce,
  );
  if (artifactRequest !== undefined && artifactRequest.nonce !== handledRequestNonce) {
    setHandledRequestNonce(artifactRequest.nonce);
    setManualSubTab("preview");
    setSelectedArtifactId(artifactRequest.artifactId);
    setSelectedVersionChoice(artifactRequest.version ?? "latest");
  }

  // 当存在可预览产物时优先激活「实时产物」，仅有执行记录时默认展示「执行记录」以兼容纯工具流会话
  const activeSubTab: "preview" | "steps" =
    manualSubTab !== undefined
      ? manualSubTab
      : artifactRecords.length > 0
        ? "preview"
        : "steps";

  const selectedRecord: ArtifactRecord | undefined = useMemo(() => {
    if (artifactRecords.length === 0) return undefined;
    if (selectedArtifactId !== undefined) {
      const found = artifactRecords.find((item) => item.id === selectedArtifactId);
      if (found) return found;
    }
    return artifactRecords[artifactRecords.length - 1];
  }, [artifactRecords, selectedArtifactId]);

  const activeVersion: ArtifactVersion | undefined = useMemo(() => {
    if (!selectedRecord) return undefined;
    if (selectedVersionChoice === "latest") return selectedRecord.latestVersion;
    return (
      selectedRecord.versions.find((v) => v.version === selectedVersionChoice) ??
      selectedRecord.latestVersion
    );
  }, [selectedRecord, selectedVersionChoice]);

  // 流式防闪烁：未闭合且仍在流式传输时强制源码态；刚闭合的新版本自动切入实时预览，已闭合版本间手动切换保留当前视图偏好
  const versionStreamKey = activeVersion ? `${activeVersion.artifactId}::v${activeVersion.version}` : "";
  if (activeVersion?.isStreaming && !streamingKeys.has(versionStreamKey)) {
    setStreamingKeys((prev) => new Set(prev).add(versionStreamKey));
  } else if (activeVersion && !activeVersion.isStreaming && streamingKeys.has(versionStreamKey)) {
    setStreamingKeys((prev) => {
      const next = new Set(prev);
      next.delete(versionStreamKey);
      return next;
    });
    if (manualViewModeMap.has(activeVersion.artifactId)) {
      setManualViewModeMap((prev) => {
        const next = new Map(prev);
        next.delete(activeVersion.artifactId);
        return next;
      });
    }
  }

  const effectiveViewMode: "preview" | "source" = activeVersion
    ? activeVersion.isStreaming
      ? "source"
      : manualViewModeMap.get(activeVersion.artifactId) ?? "preview"
    : "preview";

  const handleSelectViewMode = useCallback(
    (mode: "preview" | "source") => {
      if (!activeVersion || activeVersion.isStreaming) return;
      setManualViewModeMap((prev) => {
        const next = new Map(prev);
        next.set(activeVersion.artifactId, mode);
        return next;
      });
    },
    [activeVersion],
  );

  const handleCopySource = useCallback(async () => {
    if (!activeVersion) return;
    try {
      await navigator.clipboard.writeText(activeVersion.code);
      setCopied(true);
      clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => setCopied(false), 2000);
      onToast?.(ja ? "ソースコードをコピーしました" : "已复制源码", "info");
    } catch {
      onToast?.(ja ? "コピーに失敗しました" : "复制失败，请手动选中复制", "error");
    }
  }, [activeVersion, ja, onToast]);

  const handleDownloadFile = useCallback(() => {
    if (!activeVersion || typeof URL.createObjectURL !== "function") return;
    const ext = artifactFileExtension(activeVersion.type, activeVersion.language);
    const filename = sanitizeDownloadFilename(activeVersion.title, ext);
    const blob = new Blob([activeVersion.code], { type: "text/plain;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    try {
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = filename;
      anchor.style.display = "none";
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove();
    } finally {
      URL.revokeObjectURL(url);
    }
  }, [activeVersion]);

  const handleRefresh = useCallback(() => {
    setRefreshNonce((n) => n + 1);
  }, []);

  if (artifactRecords.length === 0 && activityItems.length === 0) {
    return (
      <div className="artifacts-pane" aria-label={ja ? "成果物の一覧" : "成果与工件展示区"}>
        <div className="artifacts-pane__meta-bar">
          <div className="artifacts-pane__meta-left">
            <Layers size={14} className="artifacts-pane__meta-icon" />
            <span className="artifacts-pane__meta-title">{ja ? "成果物と実行ステップ" : "产出工件与活动步骤"}</span>
            <span className="artifacts-pane__count-text">（0）</span>
          </div>
          {onOpenReview ? (
            <button
              type="button"
              className="artifacts-pane__quick-diff-btn"
              onClick={() => onOpenReview()}
              title={ja ? "現在のワークスペースのコード差分をレビュー" : "查看当前工作区代码差异审阅"}
            >
              <GitCompareArrows size={13} />
              <span>{ja ? "差分レビュー" : "差异审阅"}</span>
            </button>
          ) : null}
        </div>
        <div className="artifacts-pane__empty">
          <div className="artifacts-pane__empty-icon-halo">
            <Layers size={28} />
          </div>
          <h4 className="artifacts-pane__empty-title">{ja ? "成果物はまだありません" : "暂无生成产物"}</h4>
          <p className="artifacts-pane__empty-desc">
            {ja
              ? "会話の中で画像の生成、コードファイルの変更、ターミナルコマンドの実行が行われると、結果カードがここに表示されます。"
              : "当 AI 在对话中生成图片、修改代码文件或执行终端命令时，对应的实时产物与结果卡片将呈现在这里。"}
          </p>
        </div>
      </div>
    );
  }

  return (
    <div className="artifacts-pane" aria-label={ja ? "成果物の一覧" : "成果与工件展示区"}>
      {/* 顶部双模式子标签（仅当存在可预览产物时展现双标签；纯工具流保持原统计顶栏） */}
      {artifactRecords.length > 0 ? (
        <div className="artifacts-pane__subtabs" role="tablist" aria-label={ja ? "成果物ビュー切り替え" : "产物视图切换"}>
          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === "preview"}
            className={`artifacts-pane__subtab ${activeSubTab === "preview" ? "artifacts-pane__subtab--active" : ""}`}
            onClick={() => setManualSubTab("preview")}
          >
            <Eye size={13} aria-hidden="true" />
            <span>{ja ? "ライブ成果物" : "实时产物"}</span>
            <span className="artifacts-pane__subtab-badge">{artifactRecords.length}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeSubTab === "steps"}
            className={`artifacts-pane__subtab ${activeSubTab === "steps" ? "artifacts-pane__subtab--active" : ""}`}
            onClick={() => setManualSubTab("steps")}
          >
            <Layers size={13} aria-hidden="true" />
            <span>{ja ? "実行履歴" : "执行记录"}</span>
            {activityItems.length > 0 ? (
              <span className="artifacts-pane__subtab-badge">{activityItems.length}</span>
            ) : null}
          </button>
        </div>
      ) : (
        <div className="artifacts-pane__meta-bar">
          <div className="artifacts-pane__meta-left">
            <Layers size={14} className="artifacts-pane__meta-icon" />
            <span className="artifacts-pane__meta-title">{ja ? "成果物と実行ステップ" : "产出工件与活动步骤"}</span>
            <span className="artifacts-pane__count-text">（{activityItems.length}）</span>
          </div>
          {onOpenReview ? (
            <button
              type="button"
              className="artifacts-pane__quick-diff-btn"
              onClick={() => onOpenReview()}
              title={ja ? "現在のワークスペースのコード差分をレビュー" : "查看当前工作区代码差异审阅"}
            >
              <GitCompareArrows size={13} />
              <span>{ja ? "差分レビュー" : "差异审阅"}</span>
            </button>
          ) : null}
        </div>
      )}

      {/* 1. 实时产物画布视图 */}
      {activeSubTab === "preview" && selectedRecord && activeVersion ? (
        <div className="artifact-canvas" role="tabpanel" aria-label={ja ? "ライブ成果物キャンバス" : "实时产物画布"}>
          <div className="artifact-canvas__toolbar">
            <div className="artifact-canvas__identity">
              <ArtifactTypeIcon type={activeVersion.type} />
              {artifactRecords.length > 1 ? (
                <select
                  className="artifact-canvas__select"
                  aria-label={ja ? "成果物を選択" : "选择产物"}
                  value={selectedRecord.id}
                  onChange={(e) => {
                    setSelectedArtifactId(e.target.value);
                    setSelectedVersionChoice("latest");
                  }}
                >
                  {artifactRecords.map((rec) => (
                    <option key={rec.id} value={rec.id}>
                      {rec.title} ({artifactTypeLabel(rec.type)})
                    </option>
                  ))}
                </select>
              ) : (
                <span className="artifact-canvas__title" title={activeVersion.title}>
                  {activeVersion.title}
                </span>
              )}
              <span className="artifact-canvas__type-pill">
                {artifactTypeLabel(activeVersion.type)}
              </span>

              {selectedRecord.versions.length > 1 ? (
                <select
                  className="artifact-canvas__version-select"
                  aria-label={ja ? "バージョンを選択" : "切换产物版本"}
                  value={selectedVersionChoice === "latest" ? "latest" : String(activeVersion.version)}
                  onChange={(e) => {
                    const val = e.target.value;
                    setSelectedVersionChoice(val === "latest" ? "latest" : Number(val));
                  }}
                >
                  {selectedRecord.versions.map((ver) => (
                    <option key={ver.version} value={ver.isLatest ? "latest" : String(ver.version)}>
                      {ver.isLatest
                        ? ja ? `v${ver.version} (最新)` : `v${ver.version} (最新)`
                        : `v${ver.version}`}
                    </option>
                  ))}
                </select>
              ) : (
                <span className="artifact-canvas__version-pill">v{activeVersion.version}</span>
              )}
            </div>

            <div className="artifact-canvas__controls">
              <div className="artifact-canvas__mode-group" role="tablist" aria-label={ja ? "表示モード" : "视图切换"}>
                <button
                  type="button"
                  role="tab"
                  aria-selected={effectiveViewMode === "preview"}
                  disabled={activeVersion.isStreaming}
                  className={`artifact-canvas__mode-btn ${effectiveViewMode === "preview" ? "artifact-canvas__mode-btn--active" : ""}`}
                  onClick={() => handleSelectViewMode("preview")}
                  title={
                    activeVersion.isStreaming
                      ? ja ? "生成完了後に自動でプレビューへ切り替わります" : "生成完成后自动切换预览"
                      : ja ? "ライブプレビュー" : "实时预览"
                  }
                >
                  <Eye size={13} aria-hidden="true" />
                  <span>{ja ? "プレビュー" : "预览"}</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={effectiveViewMode === "source"}
                  className={`artifact-canvas__mode-btn ${effectiveViewMode === "source" ? "artifact-canvas__mode-btn--active" : ""}`}
                  onClick={() => handleSelectViewMode("source")}
                  title={ja ? "ソースコードを表示" : "查看源码"}
                >
                  <Code2 size={13} aria-hidden="true" />
                  <span>{ja ? "ソース" : "源码"}</span>
                </button>
              </div>

              <button
                type="button"
                className="artifact-canvas__icon-btn"
                onClick={() => void handleCopySource()}
                title={copied ? (ja ? "コピーしました" : "已复制") : ja ? "ソースをコピー" : "复制源码"}
                aria-label={ja ? "ソースをコピー" : "复制源码"}
              >
                {copied ? <Check size={13} className="artifact-canvas__icon--success" /> : <Copy size={13} />}
              </button>

              <button
                type="button"
                className="artifact-canvas__icon-btn"
                onClick={handleDownloadFile}
                title={ja ? "単一ファイルとしてダウンロード" : "下载单文件"}
                aria-label={ja ? "単一ファイルとしてダウンロード" : "下载文件"}
              >
                <Download size={13} />
              </button>

              <button
                type="button"
                className="artifact-canvas__icon-btn"
                disabled={activeVersion.isStreaming}
                onClick={handleRefresh}
                title={ja ? "プレビューを再読み込み" : "刷新预览"}
                aria-label={ja ? "プレビューを再読み込み" : "刷新预览"}
              >
                <RefreshCw size={13} />
              </button>
            </div>
          </div>

          {activeVersion.isStreaming ? (
            <div className="artifact-canvas__streaming-banner" role="status">
              <Loader2 size={13} className="artifact-canvas__streaming-spin" aria-hidden="true" />
              <span>
                {ja
                  ? `生成中 (${activeVersion.lineCount} 行)… 完了後に自動プレビューへ切り替わります`
                  : `正在流式生成（已接收 ${activeVersion.lineCount} 行）· 代码块闭合后自动切入预览`}
              </span>
            </div>
          ) : null}

          <div className="artifact-canvas__body">
            {effectiveViewMode === "source" ? (
              <div className="artifact-canvas__source-wrap">
                <pre className="artifact-canvas__source">
                  <code>{activeVersion.code}</code>
                </pre>
              </div>
            ) : (
              <ArtifactSandboxPreview
                artifactId={activeVersion.artifactId}
                version={activeVersion.version}
                type={activeVersion.type}
                title={activeVersion.title}
                code={activeVersion.code}
                theme={resolvedTheme}
                refreshNonce={refreshNonce}
                fixDisabled={fixDisabled}
                {...(onFixArtifact !== undefined
                  ? {
                      onAutoFix: (error) => {
                        onFixArtifact(buildArtifactFixPrompt(activeVersion, error, locale));
                      },
                    }
                  : {})}
              />
            )}
          </div>
        </div>
      ) : null}

      {/* 2. 执行记录视图 */}
      {activeSubTab === "steps" ? (
        <div className="artifacts-pane__steps-panel" role="tabpanel" aria-label={ja ? "実行履歴" : "执行记录"}>
          {artifactRecords.length > 0 && onOpenReview ? (
            <div className="artifacts-pane__meta-bar">
              <div className="artifacts-pane__meta-left">
                <Layers size={14} className="artifacts-pane__meta-icon" />
                <span className="artifacts-pane__meta-title">{ja ? "成果物と実行ステップ" : "产出工件与活动步骤"}</span>
                <span className="artifacts-pane__count-text">（{activityItems.length}）</span>
              </div>
              <button
                type="button"
                className="artifacts-pane__quick-diff-btn"
                onClick={() => onOpenReview()}
                title={ja ? "現在のワークスペースのコード差分をレビュー" : "查看当前工作区代码差异审阅"}
              >
                <GitCompareArrows size={13} />
                <span>{ja ? "差分レビュー" : "差异审阅"}</span>
              </button>
            </div>
          ) : null}
          {activityItems.length === 0 ? (
            <div className="artifacts-pane__empty">
              <p className="artifacts-pane__empty-desc">
                {ja ? "ファイル操作やコマンド実行の記録はありません。" : "当前会话暂无文件修改、图片或终端执行记录。"}
              </p>
            </div>
          ) : (
            <div className="artifacts-pane__list">
              {activityItems.map((art) => {
                if (art.type === "image" && art.imageUrl) {
                  return (
                    <div key={art.id} className="artifact-card artifact-card--image">
                      <button
                        type="button"
                        className="artifact-card__image-wrap"
                        onClick={() => setPreviewImage(art.imageUrl!)}
                        aria-label={ja ? "画像を全体表示" : "查看图片全图"}
                      >
                        <img src={art.imageUrl} alt={art.title} className="artifact-card__img" />
                        <div className="artifact-card__image-overlay">
                          <Eye size={16} />
                          <span>{ja ? "全体を表示" : "查看全图"}</span>
                        </div>
                      </button>
                      <div className="artifact-card__body">
                        <div className="artifact-card__header">
                          <ImageIcon size={13} className="artifact-card__type-icon" />
                          <span className="artifact-card__title">{art.title}</span>
                        </div>
                        {art.subtitle ? (
                          <span className="artifact-card__subtitle">{art.subtitle}</span>
                        ) : null}
                      </div>
                    </div>
                  );
                }

                if (art.type === "code_step") {
                  return (
                    <div key={art.id} className="artifact-card artifact-card--code">
                      <div className="artifact-card__body">
                        <div className="artifact-card__header">
                          <FileCode size={13} className="artifact-card__type-icon artifact-card__type-icon--code" />
                          <span className="artifact-card__title">{art.title}</span>
                          {art.projection !== undefined ? <StatusIcon projection={art.projection} ja={ja} /> : null}
                        </div>
                        <code className="artifact-card__filepath" title={art.filePath}>
                          {art.subtitle}
                        </code>
                        {art.step?.result?.output ? (
                          <pre className="artifact-card__log">{art.step.result.output.slice(0, 300)}</pre>
                        ) : null}
                      </div>
                      <div className="artifact-card__actions">
                        {art.filePath && onOpenFile ? (
                          <button
                            type="button"
                            className="artifact-card__action-btn"
                            onClick={() => onOpenFile(art.filePath!)}
                          >
                            <Code2 size={12} />
                            <span>{ja ? "エディターで開く" : "在编辑器打开"}</span>
                          </button>
                        ) : null}
                        {onOpenReview ? (
                          <button
                            type="button"
                            className="artifact-card__action-btn"
                            onClick={() => onOpenReview(art.reviewTarget)}
                          >
                            <GitCompareArrows size={12} />
                            <span>{ja ? "変更を見る" : "查看改动"}</span>
                          </button>
                        ) : null}
                      </div>
                    </div>
                  );
                }

                if (art.type === "command_step") {
                  const status =
                    art.projection?.record !== undefined
                      ? commandStatusLabel(art.projection.record, ja ? "ja-JP" : "zh-CN")
                      : undefined;
                  return (
                    <div key={art.id} className="artifact-card artifact-card--command">
                      <div className="artifact-card__body">
                        <div className="artifact-card__header">
                          <Terminal size={13} className="artifact-card__type-icon artifact-card__type-icon--terminal" />
                          <span className="artifact-card__title">{art.title}</span>
                          {art.projection !== undefined ? <StatusIcon projection={art.projection} ja={ja} /> : null}
                        </div>
                        <code className="artifact-card__cmd-line">{art.subtitle}</code>
                        {status !== undefined ? (
                          <span className={`artifact-card__status-text artifact-card__status-text--${status.tone}`}>
                            {status.text}
                          </span>
                        ) : null}
                        {art.step?.result?.output ? (
                          <pre className="artifact-card__log">{art.step.result.output.slice(0, 300)}</pre>
                        ) : null}
                      </div>
                    </div>
                  );
                }

                return null;
              })}
            </div>
          )}
        </div>
      ) : null}

      {previewImage ? <ImageLightbox src={previewImage} onClose={() => setPreviewImage(null)} /> : null}
    </div>
  );
}
