import { useCallback, useEffect, useRef, useState } from "react";
import {
  Code2,
  FileCode,
  Folder,
  FolderPlus,
  GitCompareArrows,
  PanelLeft,
  PanelLeftClose,
  RefreshCw,
  Save,
  X,
} from "lucide-react";
import type { EditorFileTab, EditorWorkspaceController } from "../../app/use-editor-workspace";
import { fencedCode } from "../../domain/markdown-code";
import { formatFileReference } from "../../features/file-reference/expand-file-references";
import { useLocale } from "../../i18n/locale-context";
import type { UiCopy } from "../../i18n/messages";
import { languageForPath } from "./editor-language";
import { editorThemeFor, loadMonaco } from "./monaco-loader";
import { ConfirmDialog } from "../ConfirmDialog";
import { FileTree } from "../desktop/FileTree";
import { projectManager, useProjectState } from "../../services/project-manager";

type CodeEditor = import("monaco-editor").editor.IStandaloneCodeEditor;
type TextModel = import("monaco-editor").editor.ITextModel;
type CodeEditorViewState = import("monaco-editor").editor.ICodeEditorViewState;
type MonacoNamespace = typeof import("monaco-editor");

const STORAGE_EDITOR_SIDEBAR_COLLAPSED = "yachiyo-editor-sidebar-collapsed";
/** 编辑器至少这么宽才显示缩略图，否则它会挤掉代码 */
const MINIMAP_MIN_WIDTH = 640;

function readStoredSidebarCollapsed(): boolean {
  try {
    return localStorage.getItem(STORAGE_EDITOR_SIDEBAR_COLLAPSED) === "true";
  } catch {
    return false;
  }
}

function writeStoredSidebarCollapsed(collapsed: boolean): void {
  try {
    localStorage.setItem(STORAGE_EDITOR_SIDEBAR_COLLAPSED, String(collapsed));
  } catch {
    /* 隐私模式静默降级 */
  }
}

function getWorkspaceName(root: string): string {
  if (!root) return "工作区";
  const normalized = root.replace(/\\/g, "/").replace(/\/+$/, "");
  const lastSlash = normalized.lastIndexOf("/");
  return lastSlash >= 0 ? normalized.slice(lastSlash + 1) : normalized;
}

export interface EditorViewProps {
  workspace: EditorWorkspaceController;
  copy?: UiCopy;
  resolvedTheme: "light" | "dark";
  /** 隐藏但保持 Monaco 实例与 model 缓存（中栏视图切换不卸载编辑器） */
  hidden?: boolean;
  /** 点击顶部变更审阅标签：直接打开右侧面板的代码审阅标签 */
  onOpenReview?: () => void;
  /** 把文件或选中的代码引用到对话；不提供时隐藏相关入口 */
  onReference?: (text: string) => void;
}

/** 文件名 basename 显示 */
function baseName(path: string): string {
  const idx = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  return idx >= 0 ? path.slice(idx + 1) : path;
}

export function EditorView({
  workspace,
  copy,
  resolvedTheme,
  hidden = false,
  onOpenReview,
  onReference,
}: EditorViewProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const editorRef = useRef<CodeEditor | null>(null);
  const monacoRef = useRef<MonacoNamespace | null>(null);
  const modelsRef = useRef(new Map<string, TextModel>());
  /** 各标签离开时的光标与滚动位置，切回或从磁盘重新加载后恢复 */
  const viewStatesRef = useRef(new Map<string, CodeEditorViewState>());
  const shownTabRef = useRef<{ tabKey: string; modelKey: string } | null>(null);
  const revealedRef = useRef(0);

  // 保存/激活的最新引用：Monaco addCommand 闭包经 ref 取最新值，避免闭包过期（同步收敛在 effect，渲染期不触碰 ref）
  const workspaceRef = useRef(workspace);
  const activeKeyRef = useRef(workspace.activeTab?.key ?? null);

  useEffect(() => {
    workspaceRef.current = workspace;
  }, [workspace]);

  useEffect(() => {
    activeKeyRef.current = workspace.activeTab?.key ?? null;
  }, [workspace.activeTab?.key]);

  const [ready, setReady] = useState(false);
  const [cursor, setCursor] = useState({ line: 1, column: 1 });
  /** 有未保存的修改、等待确认的关闭请求 */
  const [closing, setClosing] = useState<EditorFileTab | null>(null);
  const tabStripRef = useRef<HTMLDivElement>(null);

  const [sidebarCollapsed, setSidebarCollapsed] = useState(readStoredSidebarCollapsed);
  const { activeProject } = useProjectState();
  const [treeRefreshKey, setTreeRefreshKey] = useState(0);

  const isJa = useLocale() === "ja-JP";

  const toggleSidebar = useCallback((collapsed: boolean) => {
    setSidebarCollapsed(collapsed);
    writeStoredSidebarCollapsed(collapsed);
  }, []);

  const refreshTree = useCallback(() => {
    setTreeRefreshKey((k) => k + 1);
  }, []);

  const handlePickFolder = useCallback(async () => {
    const picked = await projectManager.pickAndOpenProject("Open workspace");
    if (picked) {
      refreshTree();
    }
  }, [refreshTree]);

  /* ── editor 实例生命周期：懒加载 Monaco、Ctrl+S、光标追踪 ── */
  useEffect(() => {
    let disposed = false;
    void loadMonaco().then((monaco) => {
      if (disposed || !containerRef.current) return;
      monacoRef.current = monaco;

      const editor = monaco.editor.create(containerRef.current, {
        theme: editorThemeFor(resolvedTheme),
        automaticLayout: true,
        fontSize: 13,
        lineHeight: 22,
        scrollBeyondLastLine: false,
        minimap: { enabled: containerRef.current.clientWidth >= MINIMAP_MIN_WIDTH },
        smoothScrolling: true,
        cursorBlinking: "smooth",
        padding: { top: 10, bottom: 12 },
      });
      editorRef.current = editor;
      setReady(true);

      editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyS, () => {
        const key = activeKeyRef.current;
        if (key !== null) void workspaceRef.current.saveTab(key);
      });

      editor.onDidLayoutChange(({ width }) => {
        editor.updateOptions({ minimap: { enabled: width >= MINIMAP_MIN_WIDTH } });
      });

      editor.onDidChangeCursorPosition((e) => {
        setCursor({ line: e.position.lineNumber, column: e.position.column });
      });
    });

    const models = modelsRef.current;

    return () => {
      disposed = true;
      shownTabRef.current = null;
      for (const model of models.values()) model.dispose();
      models.clear();
      editorRef.current?.dispose();
      editorRef.current = null;
    };
    // 主题初始化仅一次；后续切换由独立 effect 处理
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /* ── 主题切换 ── */
  useEffect(() => {
    void loadMonaco().then((monaco) => {
      monaco.editor.setTheme(editorThemeFor(resolvedTheme));
    });
  }, [resolvedTheme]);

  /* ── 引用到对话：快捷键与右键菜单；没有选区时引用整个文件 ── */
  const canReference = onReference !== undefined;
  const onReferenceRef = useRef(onReference);
  useEffect(() => {
    onReferenceRef.current = onReference;
  }, [onReference]);
  useEffect(() => {
    const monaco = monacoRef.current;
    if (!monaco || !ready || !canReference) return;
    const action = editorRef.current?.addAction({
      id: "yachiyo.reference",
      label: isJa ? "会話に引用" : "引用到对话",
      keybindings: [monaco.KeyMod.CtrlCmd | monaco.KeyCode.KeyL],
      contextMenuGroupId: "navigation",
      run: (editor) => {
        const tab = workspaceRef.current.activeTab;
        if (tab === null) return;
        const selection = editor.getSelection();
        const range = selection === null || selection.isEmpty() ? undefined : {
          start: selection.startLineNumber,
          // 选区停在下一行行首时，那一行并没有被选中
          end: selection.endColumn === 1 && selection.endLineNumber > selection.startLineNumber ? selection.endLineNumber - 1 : selection.endLineNumber,
        };
        if (selection === null || range === undefined || tab.content === tab.savedContent) {
          onReferenceRef.current?.(`${formatFileReference(tab.path, range)} `);
          return;
        }
        // 引用在发送时按磁盘内容展开；还没保存的修改只能把文字直接带过去
        const lines = range.start === range.end ? `${range.start}` : `${range.start}-${range.end}`;
        const code = fencedCode(editor.getModel()?.getValueInRange(selection) ?? "", languageForPath(tab.path));
        onReferenceRef.current?.(`${tab.path} ${isJa ? `${lines} 行目（未保存）` : `第 ${lines} 行（未保存）`}\n${code}\n`);
      },
    });
    return () => action?.dispose();
  }, [canReference, isJa, ready]);

  /* ── model 同步：为新增 tab 建 model、为已关 tab 释放 model ── */
  useEffect(() => {
    const monaco = monacoRef.current;
    if (!monaco || !ready) return;

    // model 按标签键（工作区 + 路径）与重新加载次数缓存：不同项目的同名文件不能共用 model，
    // 从磁盘重新加载后以新内容重建 model
    for (const tab of workspace.tabs) {
      const modelKey = `${tab.key}#${tab.revision}`;
      if (modelsRef.current.has(modelKey)) continue;
      const model = monaco.editor.createModel(tab.content, languageForPath(tab.path));
      // model → state 单向同步：仅用户编辑触发，state 侧不回写 model
      model.onDidChangeContent(() => {
        workspaceRef.current.updateContent(tab.key, model.getValue());
      });
      modelsRef.current.set(modelKey, model);
    }

    const liveKeys = new Set(workspace.tabs.map((t) => `${t.key}#${t.revision}`));
    // model 释放后编辑器会清空，视图状态要在释放之前取出
    const shown = shownTabRef.current;
    if (shown !== null && !liveKeys.has(shown.modelKey)) {
      const viewState = editorRef.current?.saveViewState();
      if (viewState) viewStatesRef.current.set(shown.tabKey, viewState);
      shownTabRef.current = null;
    }
    for (const tabKey of [...viewStatesRef.current.keys()]) {
      if (!workspace.tabs.some((tab) => tab.key === tabKey)) viewStatesRef.current.delete(tabKey);
    }
    for (const [key, model] of modelsRef.current) {
      if (!liveKeys.has(key)) {
        model.dispose();
        modelsRef.current.delete(key);
      }
    }
  }, [workspace.tabs, ready]);

  /* ── 激活 tab：切换 model 与只读态 ── */
  useEffect(() => {
    const editor = editorRef.current;
    if (!editor || !ready) return;
    const active = workspace.activeTab;
    const modelKey = active !== null ? `${active.key}#${active.revision}` : null;
    const model = modelKey !== null ? modelsRef.current.get(modelKey) : undefined;
    const shown = shownTabRef.current;
    if (shown?.modelKey !== modelKey) {
      const leaving = shown !== null ? editor.saveViewState() : null;
      if (shown !== null && leaving !== null) viewStatesRef.current.set(shown.tabKey, leaving);
      editor.setModel(model ?? null);
      const restored = active !== null ? viewStatesRef.current.get(active.key) : undefined;
      if (model !== undefined && restored !== undefined) editor.restoreViewState(restored);
      shownTabRef.current = active !== null && modelKey !== null && model !== undefined ? { tabKey: active.key, modelKey } : null;
    }
    editor.updateOptions({ readOnly: active?.readOnly ?? false });
  }, [workspace.activeTab, workspace.tabs, ready]);

  /* ── 定位：标签显示后跳到要求的位置；编辑器隐藏时没有尺寸，等它显示出来再跳 ── */
  useEffect(() => {
    const editor = editorRef.current;
    const reveal = workspace.reveal;
    if (!editor || !ready || hidden || reveal === null || reveal.sequence === revealedRef.current) return;
    if (shownTabRef.current?.tabKey !== reveal.key) return;
    revealedRef.current = reveal.sequence;
    if (reveal.location !== undefined) {
      const { line, column = 1, endLine = line, endColumn = column } = reveal.location;
      const range = { startLineNumber: line, startColumn: column, endLineNumber: endLine, endColumn };
      editor.layout();
      editor.setSelection(range);
      editor.revealRangeInCenter(range);
    }
    editor.focus();
  }, [workspace.reveal, workspace.activeTab, workspace.tabs, ready, hidden]);

  const activeTab = workspace.activeTab;

  // 标签栏没有滚动条，切换文件后要让当前标签自己露出来
  useEffect(() => {
    if (hidden) return;
    tabStripRef.current?.querySelector('[aria-selected="true"]')?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [activeTab?.key, hidden]);

  const { closeTab } = workspace;
  const requestClose = useCallback((tab: EditorFileTab) => {
    if (tab.content === tab.savedContent) closeTab(tab.key);
    else setClosing(tab);
  }, [closeTab]);

  useEffect(() => {
    if (hidden || activeTab === null) return;
    const handleKeyDown = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey || event.key.toLowerCase() !== "w") return;
      // 终端里是删除前一个词；弹窗打开时不动后面的标签
      if (event.target instanceof Element && event.target.closest('[data-terminal], [aria-modal="true"]')) return;
      event.preventDefault();
      requestClose(activeTab);
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [activeTab, hidden, requestClose]);

  const saveAndClose = async (tab: EditorFileTab) => {
    setClosing(null);
    // 保存失败时标签保留，原因显示在编辑区上方；磁盘较慢时用户可能又继续输入，同意关闭的只是确认时的内容
    if (await workspace.saveTab(tab.key) && workspace.isSaved(tab.key, tab.content)) closeTab(tab.key);
  };

  return (
    <section className={`editor-view ${hidden ? "editor-view--hidden" : ""}`} aria-label={isJa ? "コードエディター" : "代码编辑器"}>
      <div className="editor-view__container">
        {/* 左侧轻量工作区文件树侧栏 */}
        {!sidebarCollapsed ? (
          <aside className="editor-view__sidebar" aria-label={isJa ? "ワークスペースのファイル" : "工作区文件浏览"}>
            <div className="editor-sidebar__header">
              <div className="editor-sidebar__title" title={activeProject || (isJa ? "ワークスペース" : "工作区")}>
                <Folder size={14} className="editor-sidebar__folder-icon" />
                <span className="editor-sidebar__name">{activeProject ? getWorkspaceName(activeProject) : (isJa ? "ワークスペース" : "工作区")}</span>
              </div>
              <div className="editor-sidebar__actions">
                {activeProject ? (
                  <button
                    type="button"
                    className="editor-sidebar__btn"
                    onClick={refreshTree}
                    title={copy?.refreshFileTree ?? "刷新文件树"}
                  >
                    <RefreshCw size={13} />
                  </button>
                ) : null}
                <button
                  type="button"
                  className="editor-sidebar__btn"
                  onClick={() => void handlePickFolder()}
                  title={isJa ? "プロジェクトを開く" : "打开工作区文件夹"}
                >
                  <FolderPlus size={13} />
                </button>
                <button
                  type="button"
                  className="editor-sidebar__btn"
                  onClick={() => toggleSidebar(true)}
                  title={isJa ? "ファイルツリーを折りたたむ" : "折叠文件树侧栏"}
                >
                  <PanelLeftClose size={13} />
                </button>
              </div>
            </div>
            <div className="editor-sidebar__tree">
              {activeProject ? (
                <FileTree
                  key={`${activeProject}-${treeRefreshKey}`}
                  workspace={activeProject}
                  copy={copy}
                  activePath={workspace.activePath}
                  onOpenFile={(path) => {
                    void workspace.openFile(path);
                  }}
                  {...(onReference !== undefined ? { onReferenceFile: (path: string) => onReference(`${formatFileReference(path)} `) } : {})}
                />
              ) : (
                <div className="editor-sidebar__empty">
                  <p className="editor-sidebar__empty-text">{isJa ? "プロジェクト未選択" : "未选择项目"}</p>
                  <button
                    type="button"
                    className="editor-sidebar__empty-btn"
                    onClick={() => void handlePickFolder()}
                  >
                    <FolderPlus size={13} />
                    <span>{isJa ? "プロジェクトを選択" : "选择项目"}</span>
                  </button>
                </div>
              )}
            </div>
          </aside>
        ) : null}

        {/* 右侧主编辑区 */}
        <div className="editor-view__main">
          <div
            ref={tabStripRef}
            className="editor-view__tabs"
            role="tablist"
            onWheel={(event) => { if (event.deltaX === 0) event.currentTarget.scrollLeft += event.deltaY; }}
          >
            {sidebarCollapsed ? (
              <button
                type="button"
                className="editor-tab editor-tab--sidebar-toggle"
                onClick={() => toggleSidebar(false)}
                title={isJa ? "ファイルツリーを展開" : "展开工作区文件树"}
                aria-label={isJa ? "ファイルツリーを展開" : "展开工作区文件树"}
              >
                <PanelLeft size={13} />
              </button>
            ) : null}

            {workspace.tabs.map((tab) => {
              const dirty = tab.content !== tab.savedContent;
              return (
                <button
                  key={tab.key}
                  type="button"
                  role="tab"
                  aria-selected={tab.key === workspace.activeTab?.key}
                  className={`editor-tab ${tab.key === workspace.activeTab?.key ? "editor-tab--active" : ""}`}
                  onClick={() => {
                    workspace.setActive(tab.key);
                  }}
                  // 中键在可滚动区域按下会进入自动滚动，要在按下时拦住
                  onMouseDown={(event) => { if (event.button === 1) event.preventDefault(); }}
                  onAuxClick={(event) => { if (event.button === 1) requestClose(tab); }}
                  title={tab.path}
                >
                  {dirty ? <span className="editor-tab__dirty-dot" aria-label={copy?.editorModified ?? "未保存"} /> : null}
                  <FileCode size={13} className="editor-tab__icon" />
                  <span className="editor-tab__name">{baseName(tab.path)}</span>
                  <span
                    className="editor-tab__close"
                    role="button"
                    tabIndex={0}
                    aria-label={copy?.editorCloseTab ?? "关闭标签页"}
                    onClick={(e) => {
                      e.stopPropagation();
                      requestClose(tab);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        e.stopPropagation();
                        requestClose(tab);
                      }
                    }}
                  >
                    <X size={11} />
                  </span>
                </button>
              );
            })}

            <button
              type="button"
              role="tab"
              aria-selected={false}
              className="editor-tab editor-tab--review"
              onClick={() => onOpenReview?.()}
              title={copy?.reviewTitle ?? "变更审阅"}
            >
              <GitCompareArrows size={13} className="editor-tab__icon" />
              <span className="editor-tab__name">{copy?.reviewTitle ?? "变更审阅"}</span>
            </button>
          </div>

          <div className="editor-view__body">
            {activeTab?.conflict !== undefined ? (
              <div className="editor-view__conflict" role="alert">
                <span>{isJa ? "ディスク上のファイルが別の場所で変更されたため、上書きしていません。" : "磁盘上的文件已在别处被修改，未覆盖。"}{activeTab.conflict}</span>
                <button type="button" onClick={() => void workspace.reloadTab(activeTab.key)}>
                  {isJa ? "再読み込み（ローカルの変更を破棄）" : "重新加载（放弃本地修改）"}
                </button>
              </div>
            ) : activeTab?.saveError !== undefined ? (
              <div className="editor-view__conflict" role="alert">
                <span>{isJa ? "保存できませんでした。変更はこのタブに残っています。" : "没有保存成功，修改仍保留在这个标签里。"}{activeTab.saveError}</span>
                <button type="button" onClick={() => void workspace.saveTab(activeTab.key)}>
                  {isJa ? "再試行" : "重试"}
                </button>
              </div>
            ) : null}
            <div
              ref={containerRef}
              className="editor-view__monaco"
              style={{ display: workspace.tabs.length === 0 ? "none" : "block" }}
            />
            {workspace.tabs.length === 0 ? (
              <div className="editor-view__empty-state">
                <Code2 size={40} className="editor-view__empty-icon" />
                <h3 className="editor-view__empty-title">{isJa ? "ワークスペースのコードエディター" : "工作区代码编辑器"}</h3>
                <p className="editor-view__empty-desc">
                  {activeProject
                    ? (isJa ? "左側のファイルツリーからファイルを選択して開く" : "从左侧选择文件打开")
                    : (isJa ? "プロジェクトフォルダを開いて開発を開始してください。" : "从左侧文件树直接选择并打开代码文件，或点击下方打开本地文件夹开启工程开发。")}
                </p>
                {!activeProject ? (
                  <button
                    type="button"
                    className="editor-view__empty-btn"
                    onClick={() => void handlePickFolder()}
                  >
                    <FolderPlus size={14} />
                    <span>{isJa ? "プロジェクトを開く" : "打开工作区文件夹"}</span>
                  </button>
                ) : null}
                <div className="editor-view__empty-hints">
                  <span>{isJa ? "Ctrl+P ファイルを開く" : "Ctrl+P 打开文件"}</span>
                  <span>•</span>
                  <span>{isJa ? "Ctrl+Shift+F 内容を検索" : "Ctrl+Shift+F 搜索内容"}</span>
                  <span>•</span>
                  <span>{isJa ? "Ctrl+1 会話" : "Ctrl+1 对话"}</span>
                </div>
              </div>
            ) : null}
          </div>

          <footer className="editor-view__statusbar">
            <span className="editor-status__item editor-status__item--path" title={activeTab?.path ?? ""}>
              {activeTab?.path ?? "—"}
            </span>
            <span className="editor-status__item">
              {activeTab ? languageForPath(activeTab.path) : "—"}
            </span>
            <span className="editor-status__item">
              Ln {cursor.line}, Col {cursor.column}
            </span>
            {activeTab?.readOnly ? (
              <span className="editor-status__item editor-status__item--warn">
                {activeTab.readOnlyReason === "encoding"
                  ? (isJa ? "読み取り専用（UTF-8 以外の文字コード）" : "只读（非 UTF-8 编码，保存会改变编码）")
                  : copy?.editorReadOnly ?? "只读（大文件）"}
              </span>
            ) : (
              <span className={`editor-status__item ${activeTab && activeTab.content !== activeTab.savedContent ? "editor-status__item--warn" : ""}`}>
                {workspace.saving
                  ? copy?.editorSaving ?? "保存中…"
                  : activeTab && activeTab.content !== activeTab.savedContent
                    ? copy?.editorModified ?? "● 已修改"
                    : copy?.editorSaved ?? "已保存"}
              </span>
            )}
            <span className="editor-status__item editor-status__item--hint">
              <Save size={11} />
              {copy?.editorSaveHint ?? "Ctrl+S 保存（核对版本，覆盖前备份）"}
            </span>
          </footer>
        </div>
      </div>
      <ConfirmDialog
        open={closing !== null}
        title={closing === null ? "" : isJa ? `${baseName(closing.path)} の変更を保存しますか？` : `保存对 ${baseName(closing.path)} 的修改？`}
        message={isJa ? "保存しないと、変更は失われます。" : "不保存的话，这些修改会丢失。"}
        cancelLabel={isJa ? "キャンセル" : "取消"}
        confirmLabel={isJa ? "保存して閉じる" : "保存并关闭"}
        alternative={{
          label: isJa ? "保存しない" : "不保存",
          onSelect: () => {
            if (closing !== null) closeTab(closing.key);
            setClosing(null);
          },
        }}
        onConfirm={() => { if (closing !== null) void saveAndClose(closing); }}
        onCancel={() => setClosing(null)}
      />
    </section>
  );
}
