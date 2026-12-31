import { useComputerControlSession } from "../../features/computer-control/use-computer-control-session";
import { lazy, Suspense, useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import DragHandle from "../../components/DragHandle";
import { useTheme } from "../../app/use-theme";
import { useEditorWorkspace, type EditorFileTab, type EditorLocation } from "../../app/use-editor-workspace";
import { ConfirmDialog } from "../../components/ConfirmDialog";
import type { SharedViewProps } from "../layout-types";
import { DesktopChatArea } from "./DesktopChatArea";
import { DesktopPalette } from "./DesktopPalette";
import { ExitGuard } from "./ExitGuard";
import {
  OpenArtifactContext,
  OpenFileContext,
  OpenReviewContext,
  type ArtifactTarget,
  type ReviewTarget,
} from "../../components/chat/review-context";
import type { ArtifactSelectionRequest } from "../../components/desktop/ArtifactsPaneView";
import { isDesktopApp } from "../../services/app-platform";
import { DesktopSidebar } from "./sidebar";
import { DesktopTopBar } from "./DesktopTopBar";
import { DesktopRightPane, type ReviewRequest } from "./DesktopRightPane";
import type { DesktopRightTab } from "./sidebar/types";
import type { SettingsTabKey } from "../../components/settings/SettingsModal";
import { WhaleWidget } from "../../features/whale-widget/WhaleWidget";
import { usePluginSettings } from "../../services/plugin-settings";
import { formatFileReference } from "../../features/file-reference/expand-file-references";
import { getProjectDisplayName, projectManager, sameWorkspace, useProjectState } from "../../services/project-manager";
import { onRunNoticeOpened } from "../../services/run-notices";
import { emitWorkspaceFilesChanged, refreshOnWindowFocus } from "../../services/workspace-events";
import { flushSync } from "react-dom";
import { focusedEditorSelection } from "../../components/editor/monaco-loader";
import { useGitState } from "../../components/git/use-git-state";
import { terminalShortcut } from "../../components/terminal/model";
import type { TerminalPanelHandle } from "../../components/terminal/TerminalPanel";

const TerminalPanel = lazy(() => import("../../components/terminal/TerminalPanel"));
const EditorView = lazy(() =>
  import("../../components/editor/EditorView").then((m) => ({ default: m.EditorView })),
);

// 设置中心连同 MCP / 模型管理等面板只在打开时加载，不计入首屏主包
const SettingsModal = lazy(() =>
  import("../../components/settings/SettingsModal").then((m) => ({ default: m.SettingsModal })),
);

/* ── 列宽约束与持久化 Key ─────────────────────────────── */

const SIDEBAR_MIN = 200;
const SIDEBAR_MAX = 400;
const SIDEBAR_DEFAULT = 260;
/** 视口窄于该宽度时侧栏在显示层默认折叠（不改写用户偏好与持久化宽度），可经标题栏按钮临时展开 */
const NARROW_VIEWPORT = 900;
/** 不超过该宽度时并排放不下，展开的侧栏盖在对话上。与 desktop.css 里 760px 的规则一致 */
const OVERLAY_VIEWPORT = 760;

const RIGHT_PANE_MIN = 320;
const RIGHT_PANE_MAX = 760;
const RIGHT_PANE_DEFAULT = 460;

const STORAGE_SIDEBAR_WIDTH = "yachiyo-sidebar-width";
const STORAGE_RIGHT_PANE_WIDTH = "yachiyo-right-pane-width";
const STORAGE_RIGHT_PANE_OPEN = "yachiyo-right-pane-open";
const STORAGE_RIGHT_PANE_TAB = "yachiyo-right-pane-tab";

/** 中栏视图偏好（chat / editor），与列宽同一套 localStorage 持久化模式 */
const STORAGE_CENTER_VIEW = "yachiyo-center-view";

type CenterView = "chat" | "editor";

function readStoredCenterView(): CenterView {
  try {
    return localStorage.getItem(STORAGE_CENTER_VIEW) === "editor" ? "editor" : "chat";
  } catch {
    return "chat";
  }
}

function writeStoredCenterView(view: CenterView): void {
  try {
    localStorage.setItem(STORAGE_CENTER_VIEW, view);
  } catch {
    /* 隐私模式下 localStorage 不可用 */
  }
}

function readStoredRightPaneOpen(): boolean {
  try {
    return localStorage.getItem(STORAGE_RIGHT_PANE_OPEN) === "true";
  } catch {
    return false;
  }
}

function readStoredRightTab(): DesktopRightTab {
  try {
    const raw = localStorage.getItem(STORAGE_RIGHT_PANE_TAB);
    if (raw === "review" || raw === "editor" || raw === "artifacts" || raw === "workspace") {
      return raw;
    }
  } catch {
    /* 隐私模式下 localStorage 不可用 */
  }
  return "artifacts";
}

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, value));
}

function readStoredWidth(key: string, fallback: number): number {
  try {
    const raw = localStorage.getItem(key);
    if (raw !== null) {
      const n = Number(raw);
      if (Number.isFinite(n)) return n;
    }
  } catch {
    /* 隐私模式下 localStorage 不可用 */
  }
  return fallback;
}

function writeStoredWidth(key: string, value: number): void {
  try {
    localStorage.setItem(key, String(Math.round(value)));
  } catch {
    /* 写入失败时静默降级 */
  }
}

/** 用于预填搜索框的选中文字；多行或过长的内容不适合逐行搜索 */
function selectedText(): string {
  const text = (focusedEditorSelection() ?? window.getSelection()?.toString() ?? "").trim();
  return text.includes("\n") || text.length > 200 ? "" : text;
}

/* ── 组件 ────────────────────────────────────────────── */

export function DesktopLayout(props: SharedViewProps) {
  /** 用户手动折叠偏好：窄视口的强制折叠只作用于显示层，不写入该状态 */
  const [userSidebarCollapsed, setUserSidebarCollapsed] = useState(false);
  /** 折叠后侧栏不留任何入口，窄视口下需要能临时展开 */
  const [narrowSidebarOpen, setNarrowSidebarOpen] = useState(false);
  const [palette, setPalette] = useState<{ query: string; nonce: number } | null>(null);
  const paletteNonce = useRef(0);
  const closePalette = useCallback(() => setPalette(null), []);
  /** query 开头的符号决定面板的模式 */
  const openPalette = useCallback((query: string) => {
    paletteNonce.current += 1;
    setPalette({ query, nonce: paletteNonce.current });
  }, []);
  /** 快捷键：再按一次同样的快捷键收起，换一个快捷键则切换模式 */
  const togglePalette = useCallback((query: string) => {
    if (palette !== null && palette.query.charAt(0) === query.charAt(0)) closePalette();
    else openPalette(query);
  }, [closePalette, openPalette, palette]);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTabKey>("general");
  const { theme, resolved, glass, setTheme, setGlass } = useTheme();

  // 中栏视图切换（对话 ↔ 编辑器）：editor 一旦挂载即常驻（隐藏不卸载），保留 Monaco 实例与 model
  const [centerView, setCenterView] = useState<CenterView>(readStoredCenterView);
  const [editorMounted, setEditorMounted] = useState(() => readStoredCenterView() === "editor");
  const { activeProject, recentProjects, switchError } = useProjectState();
  const editorWorkspace = useEditorWorkspace(activeProject);
  const git = useGitState(isDesktopApp() ? activeProject : null);
  useEffect(() => (activeProject === null ? undefined : refreshOnWindowFocus(activeProject)), [activeProject]);

  // 原生切换失败时前端项目保持不变，提示原因而不是静默停留在旧项目
  const { showToast, controller } = props;
  const switchErrorSequence = switchError?.sequence;
  useEffect(() => {
    if (switchError === null) return;
    const ja = controller.locale === "ja-JP";
    showToast(ja ? `プロジェクトを開けませんでした：${switchError.message}` : `无法打开项目：${switchError.message}`, "error");
    // 只在出现新的失败时提示一次
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [switchErrorSequence]);

  const switchCenterView = useCallback((view: CenterView) => {
    setCenterView(view);
    if (view === "editor") setEditorMounted(true);
    writeStoredCenterView(view);
  }, []);

  // 停在编辑器视图时，选择或新建对话也要让对话显示出来，否则看起来像没有反应
  const { selectConversation } = controller;
  const showConversation = useCallback((id: string) => {
    switchCenterView("chat");
    return selectConversation(id);
  }, [selectConversation, switchCenterView]);
  const composerInput = useCallback(() => layoutRef.current?.querySelector<HTMLTextAreaElement>(".dsh-composer-card__textarea"), []);
  const { onNewChat } = props;
  const startNewChat = useCallback(async () => {
    switchCenterView("chat");
    await onNewChat();
    composerInput()?.focus();
  }, [composerInput, onNewChat, switchCenterView]);

  // 点击系统通知：回到那个对话。通知发出之后对话可能已被删除
  const openNotifiedConversation = useEffectEvent((id: string) => {
    if (!props.conversations.some((conversation) => conversation.id === id)) return;
    if (controller.activeConversation?.id === id) switchCenterView("chat");
    else void showConversation(id);
  });
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onRunNoticeOpened((id) => openNotifiedConversation(id)).then((cleanup) => {
      if (disposed) cleanup();
      else unlisten = cleanup;
    }).catch(() => undefined);
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const { openFile } = editorWorkspace;
  const openProjectFile = useCallback(async (path: string, location?: EditorLocation) => {
    if (await openFile(path, { focus: true, ...(location !== undefined ? { location } : {}) })) switchCenterView("editor");
    else showToast(controller.locale === "ja-JP" ? `ファイルを開けませんでした：${path}` : `无法打开文件：${path}`, "error");
  }, [controller.locale, openFile, showToast, switchCenterView]);

  /** 重新加载会丢掉未保存的修改，等待用户确认的标签 */
  const [discarding, setDiscarding] = useState<EditorFileTab | null>(null);
  const reloadFile = async (tab: EditorFileTab) => {
    const error = await editorWorkspace.reloadTab(tab.key);
    if (error !== undefined) showToast(controller.locale === "ja-JP" ? `${tab.path} を再読み込みできませんでした：${error}` : `没能重新加载 ${tab.path}：${error}`, "error");
  };

  // 回复中提到的文件属于对话绑定的项目，与当前项目不同时先切换过去
  const mentionWorkspace = controller.activeConversation?.workspace ?? activeProject;
  const openMentionedFile = useCallback(async ({ path, line, column }: { path: string; line?: number; column?: number }) => {
    if (mentionWorkspace === null) return;
    // 切换失败时由项目状态给出提示
    if (!sameWorkspace(mentionWorkspace, activeProject) && !(await projectManager.switchProject(mentionWorkspace))) return;
    const location = line === undefined ? undefined : { line, ...(column !== undefined ? { column } : {}) };
    const opened = await openFile(path, { focus: true, workspace: projectManager.getState().activeProject ?? mentionWorkspace, ...(location !== undefined ? { location } : {}) });
    if (opened) switchCenterView("editor");
    // 回复里的路径常省略上级目录，打不开时按文件名再找一次
    else openPalette(`${path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1)}${line === undefined ? "" : `:${line}`}`);
  }, [activeProject, mentionWorkspace, openFile, openPalette, switchCenterView]);

  // 列宽状态：初始化从 localStorage 恢复
  const [sidebarWidth, setSidebarWidth] = useState(() =>
    clamp(readStoredWidth(STORAGE_SIDEBAR_WIDTH, SIDEBAR_DEFAULT), SIDEBAR_MIN, SIDEBAR_MAX),
  );

  // 右侧成果面板状态
  const [rightPaneOpen, setRightPaneOpen] = useState(readStoredRightPaneOpen);
  const [rightPaneWidth, setRightPaneWidth] = useState(() =>
    clamp(readStoredWidth(STORAGE_RIGHT_PANE_WIDTH, RIGHT_PANE_DEFAULT), RIGHT_PANE_MIN, RIGHT_PANE_MAX),
  );
  const [rightPaneTab, setRightPaneTab] = useState<DesktopRightTab>(readStoredRightTab);

  const toggleRightPane = useCallback(() => {
    setRightPaneOpen((current) => {
      const next = !current;
      try {
        localStorage.setItem(STORAGE_RIGHT_PANE_OPEN, String(next));
      } catch {
        /* 隐私模式下 localStorage 不可用 */
      }
      return next;
    });
  }, []);

  const handleSelectRightTab = useCallback((tab: DesktopRightTab) => {
    setRightPaneTab(tab);
    try {
      localStorage.setItem(STORAGE_RIGHT_PANE_TAB, tab);
    } catch {
      /* 隐私模式下 localStorage 不可用 */
    }
  }, []);

  const [reviewRequest, setReviewRequest] = useState<ReviewRequest>();
  const openRightReview = useCallback((request: Omit<ReviewRequest, "nonce">) => {
    setRightPaneOpen(true);
    try {
      localStorage.setItem(STORAGE_RIGHT_PANE_OPEN, "true");
    } catch {
      /* 隐私模式下 localStorage 不可用 */
    }
    handleSelectRightTab("review");
    setReviewRequest((current) => ({ nonce: (current?.nonce ?? 0) + 1, ...request }));
  }, [handleSelectRightTab]);
  const handleOpenRightReview = useCallback((target?: ReviewTarget) => openRightReview({ target }), [openRightReview]);
  const openGit = useCallback(() => openRightReview({ git: true }), [openRightReview]);

  const [artifactRequest, setArtifactRequest] = useState<ArtifactSelectionRequest>();
  const handleOpenArtifact = useCallback((target: ArtifactTarget) => {
    setRightPaneOpen(true);
    try {
      localStorage.setItem(STORAGE_RIGHT_PANE_OPEN, "true");
    } catch {
      /* 隐私模式下 localStorage 不可用 */
    }
    handleSelectRightTab("artifacts");
    setArtifactRequest((current) => ({
      nonce: (current?.nonce ?? 0) + 1,
      artifactId: target.artifactId,
      ...(target.version !== undefined ? { version: target.version } : {}),
    }));
  }, [handleSelectRightTab]);

  // 拖拽态标志：拖拽期间禁用 grid 过渡动画防止抖动
  const [dragging, setDragging] = useState(false);
  const layoutRef = useRef<HTMLDivElement>(null);

  // 窄视口自适应：视口 < 900px 时强制收起侧栏；恢复宽视口时还原用户折叠偏好
  const [viewportWidth, setViewportWidth] = useState(() => window.innerWidth);

  useEffect(() => {
    const handleResize = (): void => setViewportWidth(window.innerWidth);
    window.addEventListener("resize", handleResize);
    return () => {
      window.removeEventListener("resize", handleResize);
    };
  }, []);

  const narrowViewport = viewportWidth < NARROW_VIEWPORT;
  const sidebarCollapsed = narrowViewport ? !narrowSidebarOpen : userSidebarCollapsed;

  const toggleSidebar = useCallback(() => {
    if (narrowViewport) setNarrowSidebarOpen((open) => !open);
    else setUserSidebarCollapsed((current) => !current);
  }, [narrowViewport]);

  /** 侧栏盖在对话上时，从里面打开别的内容后要收起，否则正好把它挡住 */
  const leaveSidebar = () => {
    if (viewportWidth <= OVERLAY_VIEWPORT) setNarrowSidebarOpen(false);
  };

  const handleOpenSettings = useCallback((tab: SettingsTabKey = "general") => {
    setSettingsTab(tab);
    setSettingsOpen(true);
  }, []);

  const handleFixArtifact = useCallback(
    (prompt: string) => {
      if (
        isDesktopApp() &&
        props.llmEntries.find((entry) => entry.id === props.llmActiveEntryId) === undefined
      ) {
        props.showToast(props.copy.desktopKeyRequired, "error");
        handleOpenSettings("models");
        return;
      }
      switchCenterView("chat");
      void props.controller.send(prompt);
    },
    [handleOpenSettings, props, switchCenterView],
  );

  const [terminalMounted, setTerminalMounted] = useState(false);
  const [terminalOpen, setTerminalOpen] = useState(false);
  const [terminalFocus, setTerminalFocus] = useState(0);
  const returnFocus = useRef<HTMLElement | null>(null);
  const openTerminal = useCallback(() => {
    if (!isDesktopApp()) return;
    const focused = document.activeElement;
    if (focused instanceof HTMLElement && !focused.closest("[data-terminal]")) returnFocus.current = focused;
    setTerminalMounted(true);
    setTerminalOpen(true);
    setTerminalFocus((value) => value + 1);
  }, []);

  const hideTerminal = useCallback(() => {
    setTerminalOpen(false);
    returnFocus.current?.focus();
  }, []);

  const toggleTerminal = terminalOpen ? hideTerminal : openTerminal;
  const terminalPanel = useRef<TerminalPanelHandle>(null);

  // 编辑器和终端都会消费按键，面板开关需要在捕获阶段处理。
  useEffect(() => {
    if (!isDesktopApp()) return;
    const handleToggle = (event: KeyboardEvent) => {
      const inside = event.target instanceof Element && !!event.target.closest("[data-terminal]");
      const action = terminalShortcut(event, inside, terminalOpen);
      if (action !== "toggle" && action !== "focus") return;
      event.preventDefault();
      event.stopPropagation();
      if (event.repeat) return;
      if (action === "focus") openTerminal();
      else toggleTerminal();
    };
    window.addEventListener("keydown", handleToggle, true);
    return () => window.removeEventListener("keydown", handleToggle, true);
  }, [openTerminal, terminalOpen, toggleTerminal]);

  // 桌面端全局快捷键支持 (Ctrl/Cmd+N 新建, Ctrl/Cmd+1/2 切换视图, Ctrl/Cmd+B 切换成果面板, Ctrl/Cmd+[ 折叠侧边栏, Ctrl/Cmd+, 打开设置, Esc 关闭设置)
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.target instanceof Element && e.target.closest("[data-terminal]")) return;
      const isModifier = e.ctrlKey || e.metaKey;
      if (isModifier && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (!e.repeat) togglePalette(isDesktopApp() ? ">" : "");
        return;
      }

      // 浏览器版没有本地文件，Ctrl+P 留给浏览器打印
      if (isModifier && !e.altKey && isDesktopApp()) {
        const query = e.key.toLowerCase() === "p" ? (e.shiftKey ? ">" : "")
          : e.shiftKey && e.key.toLowerCase() === "f" ? `%${selectedText()}` : undefined;
        if (query !== undefined) {
          e.preventDefault();
          if (!e.repeat) togglePalette(query);
          return;
        }
      }

      if (isModifier && (e.key === "n" || e.key === "N")) {
        e.preventDefault();
        if (e.repeat) return;
        void startNewChat();
        return;
      }

      // 中栏视图切换：Ctrl+1 对话 / Ctrl+2 编辑器
      if (isModifier && (e.code === "Digit1" || e.key === "1")) {
        e.preventDefault();
        switchCenterView("chat");
        return;
      }

      if (isModifier && (e.code === "Digit2" || e.key === "2")) {
        e.preventDefault();
        switchCenterView("editor");
        return;
      }

      // 成果面板快捷切换：Ctrl+B
      if (isModifier && (e.key === "b" || e.key === "B")) {
        e.preventDefault();
        toggleRightPane();
        return;
      }

      if (
        isModifier &&
        (e.key === "[" || e.key === "BracketLeft" || e.code === "BracketLeft")
      ) {
        e.preventDefault();
        toggleSidebar();
        return;
      }

      if (isModifier && (e.key === "," || e.key === "，")) {
        e.preventDefault();
        handleOpenSettings("general");
        return;
      }

      if (e.key === "Escape") {
        if (settingsOpen) {
          e.preventDefault();
          setSettingsOpen(false);
          return;
        }
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => {
      window.removeEventListener("keydown", handleKeyDown);
    };
  }, [handleOpenSettings, props, settingsOpen, startNewChat, switchCenterView, togglePalette, toggleRightPane, toggleSidebar]);

  /* ── 拖拽回调 ─────────────────────────────────────── */

  const handleDragStart = useCallback(() => {
    setDragging(true);
  }, []);

  const handleSidebarDrag = useCallback((dx: number) => {
    setSidebarWidth((w) => clamp(w + dx, SIDEBAR_MIN, SIDEBAR_MAX));
  }, []);

  const handleSidebarDragEnd = useCallback(() => {
    setDragging(false);
    setSidebarWidth((w) => {
      writeStoredWidth(STORAGE_SIDEBAR_WIDTH, w);
      return w;
    });
  }, []);

  const handleRightPaneDrag = useCallback((dx: number) => {
    setRightPaneWidth((w) => clamp(w - dx, RIGHT_PANE_MIN, RIGHT_PANE_MAX));
  }, []);

  const handleRightPaneDragEnd = useCallback(() => {
    setDragging(false);
    setRightPaneWidth((w) => {
      writeStoredWidth(STORAGE_RIGHT_PANE_WIDTH, w);
      return w;
    });
  }, []);


  const handleToggleTheme = useCallback(() => {
    setTheme(resolved === "dark" ? "light" : "dark");
  }, [resolved, setTheme]);

  const handleToggleGlass = useCallback(() => {
    setGlass(!glass);
  }, [glass, setGlass]);

  const handleCompress = useCallback(async () => {
    if (props.controller.messages.length <= 1 && !props.controller.activeConversation?.summary) {
      props.showToast(props.copy.noNeedToCompress, "info");
      return;
    }
    const success = await props.controller.compressConversation(true);
    if (success) {
      props.showToast(props.copy.compressSuccess, "info");
      await props.refreshHistory();
    } else if (props.controller.errorCode) {
      props.showToast(props.copy.compressFailed, "error");
    }
  }, [props]);

  const paletteJa = props.controller.locale === "ja-JP";

  /** 把文字加到输入框末尾并转到对话，不发送 */
  const quoteToComposer = (text: string, separator: string) => {
    const draft = props.composerValue;
    flushSync(() => {
      switchCenterView("chat");
      props.setComposerValue(draft === "" || (separator === " " && /\s$/u.test(draft)) ? draft + text : draft + separator + text);
    });
    const input = composerInput();
    input?.focus();
    input?.setSelectionRange(input.value.length, input.value.length);
  };

  const referenceFile = (text: string) => {
    // 引用在对话所属的项目里读取，另一个项目的相对路径会读错或读不到
    if (mentionWorkspace !== null && !sameWorkspace(mentionWorkspace, activeProject)) {
      const name = getProjectDisplayName(mentionWorkspace, props.controller.locale);
      props.showToast(paletteJa ? `この会話は ${name} のものです。別のプロジェクトのファイルは引用できません` : `当前对话属于 ${name}，不能引用其他项目的文件`, "error");
      return;
    }
    quoteToComposer(text, " ");
  };

  // AI 控制电脑期间由系统级全屏遮罩提示，按 Esc 取消控制
  useComputerControlSession(props.controller);
  const pluginSettings = usePluginSettings();

  /* ── 渲染 ─────────────────────────────────────────── */

  const effectiveSidebarWidth = sidebarCollapsed ? 0 : sidebarWidth;
  // 编辑器视图里还有文件树，要多留一些宽度，代码才看得下
  const centerMinimum = centerView === "editor" ? 720 : 320;
  const effectiveRightPaneWidth = Math.min(rightPaneWidth, Math.max(280, viewportWidth - effectiveSidebarWidth - centerMinimum));
  const gridColumns = rightPaneOpen
    ? `${effectiveSidebarWidth}px minmax(0, 1fr) ${effectiveRightPaneWidth}px`
    : `${effectiveSidebarWidth}px minmax(0, 1fr)`;

  return (
    <div className="desktop-shell-root">
      {/* 统一沉浸式桌面顶栏：融合窗口控制、应用品牌与视图控制器 */}
      <DesktopTopBar
        activeConversationId={props.controller.activeConversation?.id}
        activeView={centerView}
        conversationTitle={props.controller.activeConversation?.title}
        copy={props.copy}
        gitSnapshot={git.snapshot}
        onOpenGit={openGit}
        onNewChat={startNewChat}
        onOpenSearch={() => openPalette(isDesktopApp() ? ">" : "")}
        onRenameConversation={props.onRename}
        onSwitchView={switchCenterView}
        onToggleTerminal={toggleTerminal}
        terminalOpen={terminalOpen}
        onToggleSidebar={toggleSidebar}
        onToggleRightPane={toggleRightPane}
        rightPaneOpen={rightPaneOpen}
        sidebarCollapsed={sidebarCollapsed}
      />

      <div
        ref={layoutRef}
        className="desktop-shell"
        style={{ gridTemplateColumns: gridColumns }}
        {...(sidebarCollapsed ? { "data-sidebar-collapsed": "" } : {})}
        {...(dragging ? { "data-dragging": "" } : {})}
      >
        {/* 左列：导航与历史侧栏，列容器同时充当右缘分隔条的定位基准；折叠时列宽为 0，不渲染任何内容 */}
        <div className="desktop-shell__sidebar">
          {sidebarCollapsed ? null : (
            <>
              <DesktopSidebar
                activeConversationId={props.controller.activeConversation?.id}
                conversations={props.conversations}
                copy={props.copy}
                locale={props.controller.locale}
                onClearData={props.onClearData}
                onCompress={handleCompress}
                onArchiveConversation={props.onArchive}
                onDeleteConversation={props.onDelete}
                onLocale={props.onLocale}
                onNewChat={() => { leaveSidebar(); return startNewChat(); }}
                onOpenSettings={(tab) => { leaveSidebar(); handleOpenSettings(tab); }}
                onRenameConversation={props.onRename}
                onSelectConversation={(id) => { leaveSidebar(); return showConversation(id); }}
                onSelectRightTab={(tab) => { leaveSidebar(); handleSelectRightTab(tab); setRightPaneOpen(tab !== "none"); }}
                onSignOut={props.onSignOut}
                onToggleTheme={handleToggleTheme}
                resolvedTheme={resolved}
                runningConversations={props.controller.runningConversations}
                showToast={props.showToast}
              />
              {/* 侧栏右缘分隔条 */}
              <DragHandle
                onDrag={handleSidebarDrag}
                onDragEnd={handleSidebarDragEnd}
                onDragStart={handleDragStart}
                position="left"
              />
            </>
          )}
        </div>

        {/* 中列：对话/编辑器双视图 */}
        <div className="desktop-shell__center" data-center-view={centerView}>
          <div className="desktop-shell__chat">
            <OpenReviewContext.Provider value={handleOpenRightReview}>
              <OpenArtifactContext.Provider value={handleOpenArtifact}>
                <OpenFileContext.Provider value={isDesktopApp() && mentionWorkspace !== null ? openMentionedFile : undefined}>
                  <DesktopChatArea
                    {...props}
                    onOpenSettings={handleOpenSettings}
                    onRenameConversation={props.onRename}
                    onToggleRightPane={toggleRightPane}
                    rightPaneOpen={rightPaneOpen}
                    resolvedTheme={resolved}
                  />
                </OpenFileContext.Provider>
              </OpenArtifactContext.Provider>
            </OpenReviewContext.Provider>
          </div>

          {editorMounted ? (
            <Suspense fallback={<div className="desktop-shell__center-loading" />}>
              <EditorView
                workspace={editorWorkspace}
                copy={props.copy}
                resolvedTheme={resolved}
                hidden={centerView !== "editor"}
                onOpenReview={handleOpenRightReview}
                {...(isDesktopApp() ? { onReference: referenceFile } : {})}
              />
            </Suspense>
          ) : null}
          {terminalMounted && isDesktopApp() ? (
            <Suspense fallback={null}>
              <TerminalPanel
                ref={terminalPanel}
                open={terminalOpen}
                focusRequest={terminalFocus}
                workspace={activeProject}
                theme={resolved}
                ja={paletteJa}
                onHide={hideTerminal}
                onEmpty={() => {
                  hideTerminal();
                  setTerminalMounted(false);
                }}
                onReference={(text) => quoteToComposer(text, "\n\n")}
              />
            </Suspense>
          ) : null}
        </div>

        {/* 右列：成果审阅与工件预览面板 */}
        {rightPaneOpen ? (
          <div className="desktop-shell__details">
            <DragHandle
              disabled={false}
              onDrag={handleRightPaneDrag}
              onDragEnd={handleRightPaneDragEnd}
              onDragStart={handleDragStart}
              position="right"
            />
            <DesktopRightPane
              activeTab={rightPaneTab}
              {...(reviewRequest !== undefined ? { reviewRequest } : {})}
              git={git}
              {...(artifactRequest !== undefined ? { artifactRequest } : {})}
              editorWorkspace={editorWorkspace}
              onClose={() => {
                setRightPaneOpen(false);
                try {
                  localStorage.setItem(STORAGE_RIGHT_PANE_OPEN, "false");
                } catch {
                  /* 隐私模式下 localStorage 不可用 */
                }
              }}
              onCheckpointRestored={() => {
                editorWorkspace.resetTabs();
                if (activeProject !== null) emitWorkspaceFilesChanged({ workspace: activeProject });
              }}
              onFixArtifact={handleFixArtifact}
              onOpenFile={(path) => void openProjectFile(path)}
              {...(isDesktopApp() ? { onReferenceFile: (path: string) => referenceFile(`${formatFileReference(path)} `) } : {})}
              onQuote={(text) => quoteToComposer(text, "\n\n")}
              onOpenTerminal={openTerminal}
              onOpenReview={() => handleSelectRightTab("review")}
              onOpenSettings={handleOpenSettings}
              onSelectTab={handleSelectRightTab}
              resolvedTheme={resolved}
              shared={props}
            />
          </div>
        ) : null}
      </div>

      {palette !== null ? (
        <DesktopPalette
          key={palette.nonce}
          state={{
            ja: paletteJa,
            desktop: isDesktopApp(),
            project: activeProject,
            recentProjects,
            running: controller.runningConversations.has(controller.activeConversation?.id ?? ""),
            executionMode: controller.agentMode,
            dark: resolved === "dark",
            ...(editorWorkspace.activeTab !== null ? { currentFile: editorWorkspace.activeTab.path } : {}),
            models: props.llmEntries.filter((entry) => entry.disabled !== true).map((entry) => ({ id: entry.id, label: entry.model || entry.provider })),
            ...(props.llmActiveEntryId !== undefined ? { activeModel: props.llmActiveEntryId } : {}),
            conversations: props.conversations,
            ...(controller.activeConversation !== undefined ? { activeConversation: controller.activeConversation.id } : {}),
          }}
          actions={{
            newChat: () => void startNewChat(),
            selectConversation: (id) => void showConversation(id),
            showView: switchCenterView,
            toggleSidebar,
            toggleRightPane,
            toggleTerminal,
            newTerminal: () => { terminalPanel.current?.create(); openTerminal(); },
            pickProject: () => void projectManager.pickAndOpenProject(),
            openProject: (path) => void projectManager.switchProject(path),
            openReview: () => handleOpenRightReview(),
            openGit,
            reloadFile: () => {
              const tab = editorWorkspace.activeTab;
              if (tab === null) return;
              if (editorWorkspace.isSaved(tab.key, tab.content)) void reloadFile(tab);
              else setDiscarding(tab);
            },
            setExecutionMode: controller.setExecutionMode,
            selectModel: (id) => void props.onLlmActivate(id),
            toggleTheme: handleToggleTheme,
            stop: () => void controller.stop(),
            openSettings: handleOpenSettings,
            openPalette,
          }}
          workspace={activeProject}
          initialQuery={palette.query}
          {...(editorWorkspace.activeTab !== null
            ? { currentFile: { path: editorWorkspace.activeTab.path, lines: editorWorkspace.activeTab.content.split("\n").length } }
            : {})}
          onOpenFile={openProjectFile}
          onPickProject={() => void projectManager.pickAndOpenProject()}
          onClose={closePalette}
        />
      ) : null}
      <ConfirmDialog
        open={discarding !== null}
        danger
        title={paletteJa ? `${discarding?.path ?? ""} の未保存の変更を破棄しますか？` : `放弃对 ${discarding?.path ?? ""} 的未保存修改？`}
        message={paletteJa ? "エディターの内容はディスク上のファイルに置き換えられます。" : "编辑器里的内容会换成磁盘上的版本。"}
        cancelLabel={paletteJa ? "キャンセル" : "取消"}
        confirmLabel={paletteJa ? "破棄して再読み込み" : "放弃并重新加载"}
        onConfirm={() => {
          if (discarding !== null) void reloadFile(discarding);
          setDiscarding(null);
        }}
        onCancel={() => setDiscarding(null)}
      />
      <ExitGuard
        ja={paletteJa}
        unsavedTabs={editorWorkspace.unsavedTabs}
        running={controller.runningConversations.size}
        onSave={editorWorkspace.saveTab}
        onSaveFailed={(names) => {
          switchCenterView("editor");
          props.showToast(paletteJa ? `${names} を保存できなかったため、終了を取り消しました` : `${names} 没有保存成功，已取消退出`, "error");
        }}
      />
      {/* 现代化双栏设置中心 Modal */}
      {settingsOpen ? (
        <Suspense fallback={null}>
          <SettingsModal
            open
            initialTab={settingsTab}
            onClose={() => setSettingsOpen(false)}
            onCompress={handleCompress}
            theme={theme}
            onThemeChange={setTheme}
            darkGlass={glass}
            onToggleDarkGlass={handleToggleGlass}
            resolvedTheme={resolved}
            shared={props}
          />
        </Suspense>
      ) : null}

      {pluginSettings.whaleWidget.enabled ? (
        <WhaleWidget
          entries={props.llmEntries}
          activeProvider={props.llmEntries.find((entry) => entry.id === props.llmActiveEntryId)?.provider}
          phase={props.controller.phase}
          messages={props.controller.messages}
          conversationTitle={props.controller.activeConversation?.title}
          pendingPermissionId={props.controller.pendingPermission?.requestId}
          bowl={pluginSettings.whaleWidget.bowl}
          onKeyIssue={(issue) => props.showToast(issue === "missing" ? props.copy.whaleKeyMissing : props.copy.whaleKeyRejected, "error")}
        />
      ) : null}

      {/* shell 级浮层层：全局弹层 / toast 的挂载槽位，默认不拦截交互 */}
      <div className="desktop-shell__overlay" />

    </div>
  );
}
