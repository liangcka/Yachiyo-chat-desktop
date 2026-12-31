import { useCallback, useState } from "react";
import { useLocale } from "../../i18n/locale-context";
import { ChevronRight, FolderGit2, GitCompareArrows, SquareTerminal, RefreshCw } from "lucide-react";
import type { UiCopy } from "../../i18n/messages";
import { executeDesktopAgentTool } from "../../services/desktop-bridge";
import { useProjectState } from "../../services/project-manager";
import { CheckpointPanel } from "./CheckpointPanel";
import { FileTree } from "./FileTree";
import { ProjectSelector } from "./ProjectSelector";

export interface WorkspacePanelProps {
  copy?: UiCopy;
  open?: boolean;
  onClose?: () => void;
  /** 点击文件树文件：交由上层在编辑器中打开（切到编辑器视图） */
  onOpenFile?: (path: string) => void;
  /** @ 引用文件到对话输入框 */
  onReferenceFile?: (path: string) => void;
  onOpenTerminal?: () => void;
  /** 打开 diff 审阅（编辑器视图的变更审阅 tab） */
  onOpenReview?: () => void;
  isAgentRunning?: boolean;
  onCheckpointRestored?: () => void;
}

export function WorkspacePanel({
  copy,
  onOpenFile,
  onReferenceFile,
  onOpenTerminal,
  onOpenReview,
  isAgentRunning = false,
  onCheckpointRestored,
}: WorkspacePanelProps) {
  const ja = useLocale() === "ja-JP";
  const { activeProject } = useProjectState();
  const [gitOutput, setGitOutput] = useState<string>("");
  const [isLoading, setIsLoading] = useState(false);
  /** 递增以强制 FileTree 全树重载 */
  const [treeRefreshKey, setTreeRefreshKey] = useState(0);
  const [checkpointRefreshKey, setCheckpointRefreshKey] = useState(0);

  const [isTreeOpen, setIsTreeOpen] = useState(true);
  const [isCheckpointsOpen, setIsCheckpointsOpen] = useState(true);

  const refreshWorkspace = useCallback(() => {
    setTreeRefreshKey((key) => key + 1);
  }, []);

  const handleGitStatus = async () => {
    setIsLoading(true);
    const res = await executeDesktopAgentTool("git_status", {}, activeProject);
    setGitOutput(res.output || (ja ? "変更なし" : "没有变更"));
    setIsLoading(false);
  };

  const handleOpenFile = useCallback(
    (path: string) => {
      onOpenFile?.(path);
    },
    [onOpenFile],
  );

  const handleReferenceFile = useCallback(
    (path: string) => {
      onReferenceFile?.(path);
    },
    [onReferenceFile],
  );

  return (
    <div className="workspace-panel">
      {/* 1. 项目路径展示与更换栏 */}
      <div className="workspace-panel__project-container">
        <ProjectSelector
          variant="workspace"
          onSelectProject={() => refreshWorkspace()}
          changeLabel={copy?.changeProject}
          selectLabel={copy?.selectProject}
          noProjectLabel={copy?.noProjectSelected}
        />
      </div>

      {/* 2. 可折叠分区：文件树 */}
      <div className="workspace-panel__collapsible">
        <div className="workspace-panel__section-header">
          <button
            type="button"
            className="workspace-panel__section-toggle"
            aria-expanded={isTreeOpen}
            onClick={() => setIsTreeOpen((prev) => !prev)}
          >
            <ChevronRight
              size={12}
              className={`workspace-panel__section-chevron ${
                isTreeOpen ? "workspace-panel__section-chevron--open" : ""
              }`}
            />
            <span className="workspace-panel__section-title">
              {copy?.fileTreeTitle ?? "文件树"}
            </span>
          </button>
          <div className="workspace-panel__section-actions">
            <button
              type="button"
              className="workspace-panel__btn workspace-panel__btn--icon"
              onClick={refreshWorkspace}
              title={copy?.refreshFileTree ?? "刷新文件树"}
              disabled={isLoading}
              aria-label={copy?.refreshFileTree ?? "刷新文件树"}
            >
              <RefreshCw
                size={12}
                className={isLoading ? "workspace-panel__spin" : ""}
              />
            </button>
          </div>
        </div>

        {isTreeOpen ? (
          <div className="workspace-panel__section workspace-panel__section--tree">
            {/* key 递增 = 全树重挂载：缓存、展开态与加载进度一并重置 */}
            {activeProject !== null ? (
              <FileTree
                key={`${activeProject}:${treeRefreshKey}`}
                workspace={activeProject}
                copy={copy}
                onOpenFile={handleOpenFile}
                onReferenceFile={onReferenceFile ? handleReferenceFile : undefined}
              />
            ) : (
              <p className="file-tree__empty">{copy?.noProjectSelected ?? (ja ? "プロジェクト未選択" : "未选择项目")}</p>
            )}
          </div>
        ) : null}
      </div>

      {/* 3. 可折叠分区：检查点 */}
      <div className="workspace-panel__collapsible">
        <div className="workspace-panel__section-header">
          <button
            type="button"
            className="workspace-panel__section-toggle"
            aria-expanded={isCheckpointsOpen}
            onClick={() => setIsCheckpointsOpen((prev) => !prev)}
          >
            <ChevronRight
              size={12}
              className={`workspace-panel__section-chevron ${
                isCheckpointsOpen ? "workspace-panel__section-chevron--open" : ""
              }`}
            />
            <span className="workspace-panel__section-title">
              {copy?.checkpointsTitle ?? "检查点"}
            </span>
          </button>
          <div className="workspace-panel__section-actions">
            <button
              type="button"
              className="workspace-panel__btn workspace-panel__btn--icon"
              aria-label={ja ? "チェックポイントを更新" : "刷新检查点"}
              title={ja ? "チェックポイントを更新" : "刷新检查点"}
              onClick={() => setCheckpointRefreshKey((k) => k + 1)}
            >
              <RefreshCw size={12} />
            </button>
          </div>
        </div>

        {isCheckpointsOpen ? (
          <CheckpointPanel
            hideHeader={true}
            externalRefreshKey={checkpointRefreshKey}
            isRunning={isAgentRunning || isLoading}
            onRestored={() => {
              refreshWorkspace();
              onCheckpointRestored?.();
            }}
          />
        ) : null}
      </div>

      <div className="workspace-panel__collapsible">
        <div className="workspace-panel__section-header">
          {onOpenTerminal ? (
            <button type="button" className="workspace-panel__btn workspace-panel__btn--xs" onClick={onOpenTerminal}>
              <SquareTerminal size={13} /> {ja ? "ターミナルを開く" : "打开终端"}
            </button>
          ) : null}
          <div className="workspace-panel__section-actions">
            <button
              type="button"
              className="workspace-panel__btn workspace-panel__btn--xs"
              disabled={isLoading}
              onClick={() => void handleGitStatus()}
            >
              <FolderGit2 size={12} /> Status
            </button>
            {onOpenReview ? (
              <button
                type="button"
                className="workspace-panel__btn workspace-panel__btn--xs"
                onClick={onOpenReview}
                title={copy?.reviewTitle ?? "打开 diff 审阅"}
              >
                <GitCompareArrows size={12} /> {copy?.reviewEntryButton ?? "审阅"}
              </button>
            ) : null}
          </div>
        </div>

        {gitOutput ? <pre className="workspace-panel__terminal-output">{gitOutput}</pre> : null}
      </div>
    </div>
  );
}
