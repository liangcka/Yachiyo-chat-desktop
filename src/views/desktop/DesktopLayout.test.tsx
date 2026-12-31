import { act, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { useChatController } from "../../app/use-chat-controller";
import type { EditorWorkspaceController } from "../../app/use-editor-workspace";
import { chatReducer, initialChatState } from "../../app/chat-reducer";
import type { ChatMessage, Conversation } from "../../domain/chat";
import { copyFor } from "../../i18n/messages";
import { defaultWebSearchSettings } from "../../services/web-search-settings";
import type { WorkspaceFileView } from "../../services/desktop-bridge";
import type { GitState } from "../../services/git-client";
import { projectManager } from "../../services/project-manager";
import { subscribeWorkspaceFilesChanged } from "../../services/workspace-events";
import type { SharedViewProps } from "../layout-types";
import { DesktopLayout } from "./DesktopLayout";

const overlayBridge = vi.hoisted(() => ({
  show: vi.fn<(paused: boolean) => Promise<boolean>>(async () => true),
  hide: vi.fn(async () => true),
}));

/** 是否按桌面版渲染：项目、执行模式与审阅只在桌面版提供 */
const platform = vi.hoisted(() => ({ desktop: false }));

vi.mock("../../services/app-platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/app-platform")>()),
  isDesktopApp: () => platform.desktop,
}));

const runChangesBridge = vi.hoisted(() => ({
  list: vi.fn(async (_workspace: string, runId: string) => [{
    path: runId === "run-1" ? "src/login.ts" : "README.md",
    kind: "modified" as const,
    state: "agent" as const,
    source: "file_tool" as const,
    calls: ["call"],
    baseline: { present: true, digest: "a" },
    current: { present: true, digest: "b" },
  }]),
  /** 项目里只有 src/login.ts 能读到 */
  read: vi.fn(async (_workspace: string, path: string): Promise<WorkspaceFileView | { error: string }> => path === "src/login.ts"
    ? { present: true, content: "一\n二\n三\n", digest: "a", lossless: true, bom: false }
    : { present: false, content: "", lossless: true, bom: false }),
}));

/** 布局正在使用的编辑器状态，用来模拟在编辑器里输入 */
const editorState = vi.hoisted(() => ({ current: undefined as EditorWorkspaceController | undefined }));

vi.mock("../../app/use-editor-workspace", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../app/use-editor-workspace")>();
  return {
    ...actual,
    useEditorWorkspace: (workspace: string | null) => (editorState.current = actual.useEditorWorkspace(workspace)),
  };
});

vi.mock("../../services/desktop-bridge", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/desktop-bridge")>();
  return {
    ...actual,
    showControlOverlay: overlayBridge.show,
    hideControlOverlay: overlayBridge.hide,
    listRunChanges: runChangesBridge.list,
    readWorkspaceFile: runChangesBridge.read,
    readRunChange: vi.fn(async (_workspace: string, runId: string, path: string) => ({
      change: (await runChangesBridge.list("", runId))[0]!,
      baseline: { present: true, content: `${path} 改动前\n`, digest: "a", lossless: true, bom: false },
      current: { present: true, content: `${path} 改动后\n`, digest: "b", lossless: true, bom: false },
    })),
  };
});

const repositoryBridge = vi.hoisted(() => ({ state: vi.fn<(workspace: string) => Promise<GitState>>() }));

vi.mock("../../services/git-client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/git-client")>()),
  readGitState: repositoryBridge.state,
  readGitLineCounts: vi.fn(async () => []),
  listGitCommits: vi.fn(async () => []),
}));

const runNotices = vi.hoisted(() => ({
  opened: undefined as ((conversationId: string) => void) | undefined,
}));

vi.mock("../../services/run-notices", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../services/run-notices")>()),
  onRunNoticeOpened: vi.fn(async (handler: (conversationId: string) => void) => {
    runNotices.opened = handler;
    return () => undefined;
  }),
}));

vi.mock("../../components/terminal/TerminalPanel", () => ({
  default: ({ open, onReference }: { open: boolean; onReference: (text: string) => void }) =>
    <section hidden={!open} data-terminal=""><button onClick={() => onReference("终端输出")}>引用到对话</button></section>,
}));

describe("DesktopLayout", () => {
  const copy = copyFor("zh-CN");

  beforeEach(() => {
    platform.desktop = false;
    repositoryBridge.state.mockReset().mockResolvedValue({ kind: "notRepository" });
    // 右侧面板的展开状态与标签持久化在 localStorage，用例之间不得互相影响
    localStorage.clear();
  });

  const now = Date.now();
  const mockConversations: Conversation[] = [
    {
      id: "conv-1",
      title: "第一次对话",
      locale: "zh-CN",
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "conv-2",
      title: "第二次探索",
      locale: "zh-CN",
      createdAt: now - 86400000 * 10,
      updatedAt: now - 86400000 * 10,
    },
  ];

  const createMockProps = (): SharedViewProps => ({
    activeProviderSupportsImage: true,
    activeSkillIds: [],
    composerValue: "",
    controller: {
      activeConversation: mockConversations[0],
      compressConversation: vi.fn().mockResolvedValue(true),
      errorCode: undefined,
      hasMoreHistory: false,
      loadEarlier: vi.fn(),
      locale: "zh-CN",
      messages: [],
      newConversation: vi.fn(),
      phase: "idle",
      recall: vi.fn(),
      regenerate: vi.fn(),
      selectConversation: vi.fn(),
      send: vi.fn(),
      setLocale: vi.fn(),
      setOnline: vi.fn(),
      setPendingImage: vi.fn(),
      stop: vi.fn(),
      updateUserMemory: vi.fn().mockResolvedValue(true),
      userMemory: "",
      runningConversations: new Map(),
    } as unknown as ReturnType<typeof useChatController>,
    conversations: mockConversations,
    copy,
    imageUrls: new Map(),
    isOnline: true,
    llmActiveEntryId: undefined,
    llmEntries: [],
    onClearData: vi.fn(),
    onDelete: vi.fn(),
    onImage: vi.fn(),
    onLlmActivate: vi.fn(),
    onLlmSetEnabled: vi.fn(),
    onLlmTestConnection: vi.fn(),
    onLlmClear: vi.fn(),
    onLlmSave: vi.fn(),
    onLocale: vi.fn(),
    onNewChat: vi.fn(),
    onRecall: vi.fn(),
    onRegenerate: vi.fn(),
    onRename: vi.fn(),
    onSend: vi.fn(),
    onSignOut: vi.fn(),
    onSkillToggle: vi.fn(),
    onWebSearchSettingsChange: vi.fn(),
    pendingImageDataUrl: undefined,
    processImage: vi.fn(),
    pwa: {
      needRefresh: false,
      offlineReady: false,
      setNeedRefresh: vi.fn(),
      setOfflineReady: vi.fn(),
      updateServiceWorker: vi.fn(),
    },
    refreshHistory: vi.fn(),
    refreshLlm: vi.fn(),
    setComposerValue: vi.fn(),
    setPendingImageDataUrl: vi.fn(),
    showToast: vi.fn(),
    webSearchSettings: defaultWebSearchSettings,
  });

  it("消息已有运行错误时不重复显示横幅，随后独立的存储错误仍显示", () => {
    const props = createMockProps();
    const assistant: ChatMessage = {
      id: "a", conversationId: "conv-1", role: "assistant", status: "streaming", text: "", createdAt: now,
    };
    const state = chatReducer({ ...initialChatState, messages: [assistant] }, {
      type: "failed", messageId: "a", failure: { code: "PROVIDER_ERROR", detail: "上游网络错误: 连接断开", at: now },
    });
    const { rerender } = render(<DesktopLayout {...props} controller={{ ...props.controller, ...state }} />);
    expect(screen.queryByText(copy.genericFailure)).toBeNull();
    expect(screen.getByText("上游网络错误: 连接断开")).toBeVisible();
    const storage = chatReducer(state, { type: "load-failed", errorCode: "STORAGE_ERROR" });
    rerender(<DesktopLayout {...props} controller={{ ...props.controller, ...storage }} />);
    expect(screen.getByText(copy.storageFull)).toBeVisible();
  });

  it("renders desktop sidebar with conversations and main chat workspace", () => {
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    expect(screen.getByRole("complementary", { name: "桌面导航与历史会话" })).toBeInTheDocument();
    expect(screen.getByRole("main", { name: "核心对话工作台" })).toBeInTheDocument();
    expect(screen.getAllByText("第一次对话").length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText("第二次探索")).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "项目" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "对话" })).toBeInTheDocument();
  });

  it("calls onNewChat when clicking new chat button", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    const newBtn = screen.getByRole("button", { name: /新建对话/i });
    await user.click(newBtn);

    expect(props.onNewChat).toHaveBeenCalledTimes(1);
  });

  it("停在编辑器视图时，新建或选择对话会切回对话；新建后可以直接输入", async () => {
    const props = createMockProps();
    render(<DesktopLayout {...props} />);
    const fromEditor = (act: () => void) => {
      fireEvent.keyDown(window, { ctrlKey: true, key: "2" });
      expect(screen.getByTitle(`${copy.editorViewTab} (Ctrl+1)`)).toBeInTheDocument();
      act();
      expect(screen.getByTitle(`${copy.editorTab} (Ctrl+2)`)).toBeInTheDocument();
    };

    fromEditor(() => fireEvent.click(screen.getByRole("button", { name: /新建对话/u })));
    fromEditor(() => fireEvent.keyDown(window, { ctrlKey: true, key: "n" }));
    expect(props.onNewChat).toHaveBeenCalledTimes(2);
    await act(async () => {});
    expect(screen.getByRole("textbox", { name: copy.inputHint })).toHaveFocus();
    fromEditor(() => fireEvent.click(screen.getByRole("button", { name: /第二次探索/u })));
    expect(props.controller.selectConversation).toHaveBeenCalledExactlyOnceWith("conv-2");
  });

  it("通过侧栏的独立设置入口打开设置并切换分类", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    expect(screen.queryByRole("dialog", { name: "设置中心" })).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "打开设置" }));

    expect(await screen.findByRole("dialog", { name: "设置中心" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "常规" })).toBeInTheDocument();
    expect(screen.getByText("本地隐私保护模式")).toBeInTheDocument();
    expect(screen.getByText("大语言模型服务 (LLM)")).toBeInTheDocument();

    // 切换到模型配置标签
    const modelsTabBtn = screen.getByRole("tab", { name: /模型配置/i });
    await user.click(modelsTabBtn);
    expect(screen.getByText(/配置各 LLM Provider 厂商 API Key/i)).toBeInTheDocument();

    // 关闭设置
    const closeBtn = screen.getByRole("button", { name: "关闭设置" });
    await user.click(closeBtn);
    expect(screen.queryByRole("dialog", { name: "设置中心" })).not.toBeInTheDocument();
  });

  it("supports inline rename from top header", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    const editBtn = screen.getByTitle(/点击重命名/);
    await user.click(editBtn);

    const input = screen.getByLabelText("重命名当前会话");
    expect(input).toBeInTheDocument();

    await user.clear(input);
    await user.type(input, "重命名后的标题{Enter}");

    expect(props.onRename).toHaveBeenCalledWith("conv-1", "重命名后的标题");
  });

  it("按 Escape 取消标题编辑时不保存", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    await user.click(screen.getByTitle(/点击重命名/));
    const input = screen.getByLabelText("重命名当前会话");
    await user.clear(input);
    await user.type(input, "尚未保存的标题");
    await user.keyboard("{Escape}");

    expect(props.onRename).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("重命名当前会话")).not.toBeInTheDocument();
  });

  it("标题保存完成前回车后再失焦只提交一次", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    props.onRename = vi.fn(() => new Promise<void>(() => undefined));
    render(<DesktopLayout {...props} />);

    await user.click(screen.getByTitle(/点击重命名/));
    const input = screen.getByLabelText("重命名当前会话");
    await user.clear(input);
    await user.type(input, "新标题{Enter}");
    await user.click(document.body);

    expect(props.onRename).toHaveBeenCalledExactlyOnceWith("conv-1", "新标题");
  });

  it.each(["Enter", "Tab"])("在输入框中用 %s 选择筛选后的快捷指令而不发送消息", async (key) => {
    const user = userEvent.setup();
    const props = createMockProps();
    props.composerValue = "/web";
    render(<DesktopLayout {...props} />);
    const input = screen.getByPlaceholderText(copy.inputHint);
    await user.click(input);
    await user.keyboard(`{${key}}`);

    expect(props.onWebSearchSettingsChange).toHaveBeenCalledExactlyOnceWith({
      enabled: !props.webSearchSettings.enabled,
    });
    expect(props.onSend).not.toHaveBeenCalled();
    expect(props.setComposerValue).toHaveBeenCalledWith("");
    expect(screen.queryByRole("listbox", { name: "快捷指令与技能选择" })).not.toBeInTheDocument();
  });

  it("筛选只有一条指令时方向键不会丢失选中项，输入法确认不执行指令", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    props.composerValue = "/web";
    render(<DesktopLayout {...props} />);
    const input = screen.getByPlaceholderText(copy.inputHint);
    await user.click(input);
    await user.keyboard("{ArrowDown}{ArrowDown}{ArrowUp}");
    expect(screen.getByRole("option", { name: "切换联网搜索" })).toHaveAttribute("aria-selected", "true");

    fireEvent.keyDown(input, { key: "Enter", isComposing: true });
    fireEvent.keyDown(input, { key: "Enter", keyCode: 229 });
    expect(props.onWebSearchSettingsChange).not.toHaveBeenCalled();
    expect(props.onSend).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(props.onWebSearchSettingsChange).toHaveBeenCalledTimes(1);
  });

  it("加载会话时显示加载状态并禁用发送入口", () => {
    const props = createMockProps();
    props.controller.phase = "loading";
    props.composerValue = "待发送草稿";
    render(<DesktopLayout {...props} />);

    expect(screen.getByPlaceholderText("正在加载对话…")).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: copy.inputHint })).toBeDisabled();
    expect(screen.getByRole("button", { name: copy.send })).toBeDisabled();
  });

  it("为桌面输入框提供日语标签，默认不显示快捷键提示", () => {
    const props = createMockProps();
    props.controller.locale = "ja-JP";
    props.copy = copyFor("ja-JP");
    render(<DesktopLayout {...props} />);

    expect(screen.getByRole("textbox", { name: props.copy.inputHint })).not.toHaveAttribute("aria-describedby");
    expect(screen.queryByText("Enter で送信 · Shift+Enter で改行")).not.toBeInTheDocument();
  });

  it("handles desktop keyboard shortcuts Ctrl+N, Ctrl+1, Ctrl+2, Ctrl+,, and Ctrl+[", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    await user.keyboard("{Control>}n{/Control}");
    expect(props.onNewChat).toHaveBeenCalled();

    // 快捷键中栏视图切换 Ctrl+2 (编辑器) / Ctrl+1 (对话)
    await user.keyboard("{Control>}2{/Control}");
    expect(screen.getByRole("button", { name: copy.editorViewTab })).toBeInTheDocument();

    await user.keyboard("{Control>}1{/Control}");
    expect(screen.getByRole("button", { name: copy.editorTab })).toBeInTheDocument();

    // 快捷键打开设置中心 Ctrl+,
    await user.keyboard("{Control>},{/Control}");
    expect(screen.getByRole("dialog", { name: "设置中心" })).toBeInTheDocument();

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "设置中心" })).not.toBeInTheDocument();

    // 折叠侧边栏：不保留任何内容
    fireEvent.keyDown(window, { ctrlKey: true, key: "[" });
    expect(screen.queryByRole("complementary", { name: "桌面导航与历史会话" })).not.toBeInTheDocument();

    // 再次按快捷键展开侧边栏
    fireEvent.keyDown(window, { ctrlKey: true, key: "[" });
    expect(screen.getByRole("complementary", { name: "桌面导航与历史会话" })).toBeInTheDocument();
  });

  it("折叠侧边栏后不显示任何内容，可从标题栏展开", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    const { container } = render(<DesktopLayout {...props} />);

    const collapseBtn = screen.getByTitle("折叠侧边栏 (Ctrl+[)");
    await user.click(collapseBtn);

    const sidebarColumn = container.querySelector(".desktop-shell__sidebar");
    expect(sidebarColumn).toBeEmptyDOMElement();
    expect(container.querySelector<HTMLElement>(".desktop-shell")?.style.gridTemplateColumns).toMatch(/^0px /u);

    const expandBtns = screen.getAllByTitle("展开侧边栏 (Ctrl+[)");
    expect(expandBtns).toHaveLength(1);
    await user.click(expandBtns[0]);

    expect(screen.getByRole("complementary", { name: "桌面导航与历史会话" })).toBeInTheDocument();
  });

  it("窄视口默认折叠，可从标题栏临时展开", async () => {
    const originalWidth = window.innerWidth;
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 800 });
    try {
      const user = userEvent.setup();
      render(<DesktopLayout {...createMockProps()} />);
      expect(screen.queryByRole("complementary", { name: "桌面导航与历史会话" })).not.toBeInTheDocument();
      await user.click(screen.getByTitle("展开侧边栏 (Ctrl+[)"));
      expect(screen.getByRole("complementary", { name: "桌面导航与历史会话" })).toBeInTheDocument();
    } finally {
      Object.defineProperty(window, "innerWidth", { configurable: true, value: originalWidth });
    }
  });

  it.each([
    { name: "侧栏盖在对话上时，选择对话后自动收起", width: 700, sidebars: 0 },
    { name: "侧栏与对话并排时，选择对话后仍然展开", width: 800, sidebars: 1 },
  ])("$name", async ({ width, sidebars }) => {
    const originalWidth = window.innerWidth;
    Object.defineProperty(window, "innerWidth", { configurable: true, value: width });
    try {
      const user = userEvent.setup();
      const props = createMockProps();
      render(<DesktopLayout {...props} />);
      await user.click(screen.getByTitle("展开侧边栏 (Ctrl+[)"));
      await user.click(within(screen.getByRole("complementary", { name: "桌面导航与历史会话" })).getByText("第二次探索"));
      expect(props.controller.selectConversation).toHaveBeenCalledWith("conv-2");
      expect(screen.queryAllByRole("complementary", { name: "桌面导航与历史会话" })).toHaveLength(sidebars);
    } finally {
      Object.defineProperty(window, "innerWidth", { configurable: true, value: originalWidth });
    }
  });

  it("空白对话只显示输入框与上方的项目选择", () => {
    platform.desktop = true;
    const props = createMockProps();
    props.llmEntries = [{ id: "e1", provider: "openai", apiKey: "k", model: "m" }];
    props.llmActiveEntryId = "e1";
    render(<DesktopLayout {...props} />);

    expect(screen.queryByRole("region", { name: "欢迎体验" })).not.toBeInTheDocument();
    const main = screen.getByRole("main", { name: "核心对话工作台" });
    expect(within(main).getByTitle(/当前项目：无项目/)).toBeInTheDocument();
    expect(within(main).getByRole("button", { name: "执行模式" })).toBeInTheDocument();
  });

  it("网页版说明本地执行能力边界，不提供无法生效的项目与执行模式入口", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    const main = screen.getByRole("main", { name: "核心对话工作台" });
    expect(within(main).getByRole("note")).toHaveTextContent(copy.webCapabilityNote);
    expect(within(main).queryByTitle(/当前项目/)).toBeNull();
    expect(within(main).queryByRole("button", { name: "执行模式" })).toBeNull();
    // 对话入口照常可用
    expect(screen.getByRole("textbox", { name: copy.inputHint })).toBeEnabled();

    await user.click(screen.getByRole("button", { name: "展开成果面板" }));
    await user.click(screen.getByRole("tab", { name: "代码审阅" }));
    const pane = screen.getByRole("complementary", { name: "成果与多功能审阅面板" });
    expect(within(pane).getByRole("note")).toHaveTextContent(copy.webCapabilityNote);
  });

  it("桌面终端保留快捷键，引用追加到草稿且不发送", async () => {
    platform.desktop = true;
    const props = { ...createMockProps(), composerValue: "分析错误" };
    render(<DesktopLayout {...props} />);
    const input = screen.getByRole("textbox", { name: copy.inputHint });
    input.focus();
    fireEvent.keyDown(input, { ctrlKey: true, key: "j" });
    const quote = await screen.findByRole("button", { name: "引用到对话" });
    quote.focus();
    fireEvent.keyDown(quote, { ctrlKey: true, key: "n" });
    expect(props.onNewChat).not.toHaveBeenCalled();
    input.focus();
    fireEvent.keyDown(input, { ctrlKey: true, code: "Backquote" });
    expect(quote).toBeVisible();
    quote.focus();
    fireEvent.keyDown(quote, { ctrlKey: true, code: "Backquote" });
    expect(quote).not.toBeVisible();
    expect(input).toHaveFocus();
    fireEvent.click(screen.getByRole("button", { name: "切换终端" }));
    fireEvent.click(quote);
    expect(props.setComposerValue).toHaveBeenCalledWith("分析错误\n\n终端输出");
    expect(props.controller.send).not.toHaveBeenCalled();
    expect(input).toHaveFocus();
  });

  it("快捷键打开命令面板的各个模式，同一个再按一次收起，终端内的按键不受影响", async () => {
    platform.desktop = true;
    render(<DesktopLayout {...createMockProps()} />);
    const input = screen.getByRole("textbox", { name: copy.inputHint });
    input.focus();
    const press = (key: string, shiftKey: boolean) => fireEvent.keyDown(document.activeElement!, { ctrlKey: true, key, shiftKey });
    expect(press("p", false)).toBe(false);
    expect(screen.getByRole("combobox")).toHaveAccessibleName("按名字打开文件");
    press("P", true);
    expect(screen.getByRole("combobox")).toHaveAccessibleName("搜索命令、对话、模型或设置");
    press("F", true);
    expect(screen.getByRole("combobox")).toHaveAccessibleName("搜索项目内容");
    press("F", true);
    expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
    expect(input).toHaveFocus();

    fireEvent.keyDown(input, { ctrlKey: true, key: "j" });
    const terminal = await screen.findByRole("button", { name: "引用到对话" });
    terminal.focus();
    press("p", false);
    expect(screen.queryByRole("combobox")).not.toBeInTheDocument();
  });

  it("浏览器版的 Ctrl+P 仍是打印，Ctrl+K 只搜索命令", () => {
    render(<DesktopLayout {...createMockProps()} />);
    expect(fireEvent.keyDown(window, { ctrlKey: true, key: "p" })).toBe(true);
    fireEvent.keyDown(window, { ctrlKey: true, key: "k" });
    expect(screen.getByRole("option", { name: /新建对话/u })).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: /终端/u })).not.toBeInTheDocument();
  });

  it("点击回复里的文件路径在编辑器中打开，路径不完整时改为按文件名查找", async () => {
    await projectManager.switchProject("D:/demo");
    platform.desktop = true;
    const props = createMockProps();
    props.controller.activeConversation = { ...mockConversations[0], workspace: "D:/demo" };
    props.controller.messages = [
      { id: "u1", conversationId: "conv-1", role: "user", text: "登录报错", status: "complete", createdAt: now },
      { id: "a1", conversationId: "conv-1", role: "assistant", text: "见 `src/login.ts:2` 与 `missing/session.ts:7`。", status: "complete", createdAt: now },
    ] as ChatMessage[];
    render(<DesktopLayout {...props} />);

    fireEvent.click(await screen.findByRole("button", { name: /src\/login\.ts/u }));
    expect(await screen.findByRole("tab", { name: /login\.ts/u })).toHaveAttribute("aria-selected", "true");
    expect(runChangesBridge.read).toHaveBeenLastCalledWith("D:/demo", "src/login.ts");

    fireEvent.click(screen.getByRole("button", { name: /missing\/session\.ts/u, hidden: true }));
    expect(await screen.findByRole("combobox")).toHaveValue("session.ts:7");
  });

  it("从命令面板重新加载有未保存修改的文件时先询问，读取失败时内容保留并说明原因", async () => {
    await projectManager.switchProject("D:/demo");
    platform.desktop = true;
    const props = createMockProps();
    render(<DesktopLayout {...props} />);
    await act(async () => { await editorState.current!.openFile("src/login.ts"); });
    const content = () => editorState.current!.activeTab!.content;
    const reload = () => {
      fireEvent.keyDown(window, { ctrlKey: true, shiftKey: true, key: "P" });
      // 用过一次之后还会列在“最近使用”里
      fireEvent.click(screen.getAllByRole("option", { name: /从磁盘重新加载文件/u })[0]!);
    };
    act(() => editorState.current!.updateContent(editorState.current!.activeTab!.key, "我的修改"));

    reload();
    const dialog = screen.getByRole("alertdialog", { name: "放弃对 src/login.ts 的未保存修改？" });
    const cancel = within(dialog).getByRole("button", { name: "取消" });
    expect(cancel).toHaveFocus();
    fireEvent.click(cancel);
    expect(content()).toBe("我的修改");

    runChangesBridge.read.mockResolvedValueOnce({ error: "网络路径不可用" });
    reload();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "放弃并重新加载" })); });
    expect(props.showToast).toHaveBeenCalledExactlyOnceWith("没能重新加载 src/login.ts：网络路径不可用", "error");
    expect(content()).toBe("我的修改");

    reload();
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "放弃并重新加载" })); });
    expect(content()).toBe("一\n二\n三\n");
    // 没有未保存的修改时直接重新加载
    reload();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    await act(async () => {});
  });

  it("切回窗口时刷新当前项目，其他程序的改动随之显示", async () => {
    await projectManager.switchProject("D:/demo");
    platform.desktop = true;
    render(<DesktopLayout {...createMockProps()} />);
    const changed = vi.fn();
    const unsubscribe = subscribeWorkspaceFilesChanged(changed);
    const later = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 5000);
    act(() => { window.dispatchEvent(new Event("focus")); });
    later.mockRestore();
    unsubscribe();
    expect(changed).toHaveBeenCalledExactlyOnceWith({ workspace: "D:/demo" });
  });

  it("点击系统通知回到那个对话，已删除的对话不处理", () => {
    platform.desktop = true;
    const props = createMockProps();
    render(<DesktopLayout {...props} />);
    fireEvent.keyDown(window, { ctrlKey: true, key: "2" });
    act(() => runNotices.opened!("conv-deleted"));
    expect(screen.getByTitle(`${copy.editorViewTab} (Ctrl+1)`)).toBeInTheDocument();

    act(() => runNotices.opened!("conv-1"));
    expect(screen.getByTitle(`${copy.editorTab} (Ctrl+2)`)).toBeInTheDocument();
    // 已经是当前对话时不重新加载
    expect(props.controller.selectConversation).not.toHaveBeenCalled();
    act(() => runNotices.opened!("conv-2"));
    expect(props.controller.selectConversation).toHaveBeenCalledExactlyOnceWith("conv-2");
  });

  it("顶栏显示当前分支，点击直接打开工作区 Git，不停在本次任务", async () => {
    await projectManager.switchProject("D:/demo");
    platform.desktop = true;
    repositoryBridge.state.mockResolvedValue({
      kind: "ready", branch: "feature/moon", head: "1234567890".repeat(4), upstream: null, ahead: null, behind: null, operation: null,
      files: [{ path: "src/moon.ts", unstaged: "modified", conflict: false, nested: false }], omitted: 0, stagedElsewhere: 0,
    });
    const props = createMockProps();
    props.controller.messages = [
      { id: "u1", conversationId: "conv-1", role: "user", status: "complete", text: "调整月相", createdAt: 1 },
      {
        id: "a1", conversationId: "conv-1", role: "assistant", status: "complete", text: "已调整。", createdAt: 2,
        toolSteps: [{ id: "c1", name: "write_file", argumentsJson: '{"path":"src/moon.ts"}', result: { output: "ok", isError: false, durationMs: 1 } }],
        run: { id: "run-1", workspace: "D:/demo", executionMode: "confirm", startedAt: 2 },
      },
    ] as ChatMessage[];
    render(<DesktopLayout {...props} />);

    fireEvent.click(await screen.findByRole("button", { name: /^分支 feature\/moon，1 个文件还没有提交/u }));
    expect(await screen.findByRole("tab", { name: copy.reviewGitTab })).toHaveAttribute("aria-selected", "true");
    expect(await screen.findByRole("checkbox", { name: "提交 src/moon.ts" })).toBeChecked();

    // 面板已经打开并切到了本次任务时，再次点击同样切回来；与面板共用同一次读取
    fireEvent.click(screen.getByRole("tab", { name: copy.reviewTaskTab }));
    fireEvent.click(screen.getByRole("button", { name: /^分支 feature\/moon/u }));
    expect(screen.getByRole("tab", { name: copy.reviewGitTab })).toHaveAttribute("aria-selected", "true");
    expect(repositoryBridge.state).toHaveBeenCalledExactlyOnceWith("D:/demo");
  });

  it("浏览器隐藏终端入口", () => {
    render(<DesktopLayout {...createMockProps()} />);
    expect(screen.queryByRole("button", { name: "切换终端" })).toBeNull();
  });

  it("从侧栏项目菜单打开工作区，不进入设置", async () => {
    const user = userEvent.setup();
    await projectManager.switchProject("D:\\projects\\Yachiyo-chat-desktop");
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    const projects = screen.getByRole("region", { name: "项目" });
    expect(within(projects).getByText("Yachiyo-chat-desktop").closest("button")).toHaveAttribute("aria-current", "true");

    const gearBtn = within(projects).getByRole("button", { name: "打开文件与终端" });
    await user.click(gearBtn);
    expect(screen.queryByRole("dialog", { name: "设置中心" })).not.toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "工作区" })).toHaveAttribute("aria-selected", "true");
  });



  it("首次发送后保留输入节点与焦点，并切换到底部布局", () => {
    const blankProps = createMockProps();
    const { container, rerender } = render(<DesktopLayout {...blankProps} />);

    const input = screen.getByRole("textbox", { name: copy.inputHint });
    input.focus();
    expect(container.querySelector(".desktop-chat-body--welcome")).toBeInTheDocument();
    expect(container.querySelectorAll(".desktop-composer-dock")).toHaveLength(1);

    const activeProps = { ...blankProps, controller: { ...blankProps.controller } };
    activeProps.controller.messages = [
      {
        id: "msg-1",
        conversationId: "conv-1",
        role: "user",
        text: "你好八千代",
        status: "complete",
        createdAt: Date.now(),
      },
    ];
    rerender(<DesktopLayout {...activeProps} />);

    expect(container.querySelector(".desktop-chat-body--welcome")).not.toBeInTheDocument();
    expect(container.querySelectorAll(".desktop-composer-dock")).toHaveLength(1);
    expect(screen.getByRole("textbox", { name: copy.inputHint })).toBe(input);
    expect(input).toHaveFocus();
  });

  it("opens SettingsModal on custom tab when clicking manage all skills in skill popover", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    await user.click(screen.getByRole("button", { name: "添加文件、项目或技能" }));
    await user.click(screen.getByRole("button", { name: "加载技能" }));

    // 点击管理全部技能
    const manageSkillsBtn = screen.getByRole("button", { name: /管理全部技能/i });
    await user.click(manageSkillsBtn);

    // 应唤起设置中心，且直达“自定义”标签页（技能与个性化记忆）
    expect(await screen.findByRole("dialog", { name: "设置中心" })).toBeInTheDocument();
    expect(screen.getByText("技能与个性化记忆")).toBeInTheDocument();
    expect(screen.getByText("技能扩展")).toBeInTheDocument();
  });

  it("does not render capture or settings buttons in top bar and removes desktop-chat-header", () => {
    const props = createMockProps();
    const { container } = render(<DesktopLayout {...props} />);

    // 验证纯双栏架构：右侧多功能工具面板不存在
    expect(screen.queryByRole("complementary", { name: "桌面多功能工具面板" })).not.toBeInTheDocument();

    // 验证中栏已移除旧的 desktop-chat-header
    expect(container.querySelector(".desktop-chat-header")).not.toBeInTheDocument();

    // 验证顶栏不再渲染设置与拍摄按钮
    const topbar = screen.getByRole("banner", { name: "应用顶栏" });
    expect(topbar).toBeInTheDocument();
    expect(within(topbar).queryByRole("button", { name: "设置与偏好" })).not.toBeInTheDocument();
    expect(within(topbar).queryByRole("button", { name: "拍摄" })).not.toBeInTheDocument();
  });

  it("从消息的改动汇总打开该任务的审阅，可切换任务或查看只读的工作区差异", async () => {
    platform.desktop = true;
    const user = userEvent.setup();
    const props = createMockProps();
    const edit = (id: string, path: string) => ({ id, name: "write_file", argumentsJson: JSON.stringify({ path }), result: { output: "ok", isError: false, durationMs: 1 } });
    const messages: ChatMessage[] = [
      { id: "u1", conversationId: "conv-1", role: "user", status: "complete", text: "修复登录", createdAt: 1 },
      { id: "a1", conversationId: "conv-1", role: "assistant", status: "complete", text: "已修复。", createdAt: 2, toolSteps: [edit("c1", "src/login.ts")], run: { id: "run-1", workspace: "D:/alpha", executionMode: "confirm", startedAt: 2 } },
      { id: "u2", conversationId: "conv-1", role: "user", status: "complete", text: "更新文档", createdAt: 3 },
      { id: "a2", conversationId: "conv-1", role: "assistant", status: "complete", text: "已更新。", createdAt: 4, toolSteps: [edit("c2", "README.md")], run: { id: "run-2", workspace: "D:/beta", executionMode: "confirm", startedAt: 4 } },
    ];
    props.controller = { ...props.controller, messages } as typeof props.controller;
    render(<DesktopLayout {...props} />);

    const reviewButtons = await screen.findAllByRole("button", { name: "查看改动" });
    await user.click(reviewButtons[0]!);

    expect(await screen.findByText("该任务所属项目：D:/alpha")).toBeInTheDocument();
    const pane = screen.getByRole("complementary", { name: "成果与多功能审阅面板" });
    expect(await within(pane).findByRole("button", { name: /src\/login\.ts/ })).toBeInTheDocument();
    expect(runChangesBridge.list).toHaveBeenCalledWith("D:/alpha", "run-1");
    const runSelect = screen.getByRole("combobox", { name: "要审阅的任务" });
    expect(within(runSelect).getAllByRole("option").map((option) => option.textContent)).toEqual([
      expect.stringContaining("更新文档"),
      expect.stringContaining("修复登录"),
    ]);

    await user.selectOptions(runSelect, "run-2");
    expect(await screen.findByText("该任务所属项目：D:/beta")).toBeInTheDocument();
    expect(await within(pane).findByRole("button", { name: /README\.md/ })).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: "工作区 Git" }));
    expect(screen.getByRole("tab", { name: "工作区 Git" })).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByRole("combobox", { name: "要审阅的任务" })).toBeNull();
  });

  it("Agent 运行中按回车把输入作为补充要求排队，不中断任务，停止按钮仍可用", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    const supplement = vi.fn<typeof props.controller.supplement>(async () => "queued");
    const stop = vi.fn();
    props.composerValue = "顺便把日志级别改成 debug";
    props.controller = {
      ...props.controller,
      phase: "streaming",
      stop,
      supplement,
      messages: [
        { id: "u1", conversationId: "conv-1", role: "user", status: "complete", text: "修复测试", createdAt: 1 },
        { id: "a1", conversationId: "conv-1", role: "assistant", status: "streaming", text: "", createdAt: 2, run: { id: "run-1", workspace: "D:/alpha", executionMode: "confirm", startedAt: 2 } },
      ],
    } as typeof props.controller;
    render(<DesktopLayout {...props} />);

    const input = screen.getByRole("textbox", { name: copy.inputHint });
    expect(input).toHaveAttribute("placeholder", copy.supplementHint);
    expect(screen.getByRole("button", { name: copy.stop })).toBeEnabled();
    await user.type(input, "{Enter}");
    expect(supplement).toHaveBeenCalledWith("顺便把日志级别改成 debug");
    expect(stop).not.toHaveBeenCalled();
    expect(props.onSend).not.toHaveBeenCalled();
    expect(props.setComposerValue).toHaveBeenCalledWith("");

    // 没有排上时放回输入框，不覆盖其间又输入的内容
    supplement.mockResolvedValueOnce("unavailable");
    await user.type(input, "{Enter}");
    await vi.waitFor(() => expect(props.setComposerValue).toHaveBeenLastCalledWith(expect.any(Function)));
    const restore = vi.mocked(props.setComposerValue).mock.lastCall![0] as (current: string) => string;
    expect(restore("")).toBe("顺便把日志级别改成 debug");
    expect(restore("后来的草稿")).toBe("顺便把日志级别改成 debug\n后来的草稿");
  });

  it("toggles right artifacts and review pane via Ctrl+B and header button", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    render(<DesktopLayout {...props} />);

    // 初始状态：右侧面板关闭
    expect(screen.queryByRole("complementary", { name: "成果与多功能审阅面板" })).not.toBeInTheDocument();

    // 1. 点击顶栏成果审阅按钮展开
    const toggleBtn = screen.getByRole("button", { name: "展开成果面板" });
    await user.click(toggleBtn);

    expect(screen.getByRole("complementary", { name: "成果与多功能审阅面板" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "代码审阅" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "成果工件" })).toBeInTheDocument();

    // 2. 使用快捷键 Ctrl+B 关闭
    await user.keyboard("{Control>}b{/Control}");
    expect(screen.queryByRole("complementary", { name: "成果与多功能审阅面板" })).not.toBeInTheDocument();

    // 3. 再次使用快捷键 Ctrl+B 重新展开
    await user.keyboard("{Control>}b{/Control}");
    expect(screen.getByRole("complementary", { name: "成果与多功能审阅面板" })).toBeInTheDocument();

    // 4. 点击面板右上角关闭按钮收起
    const closeBtn = screen.getByRole("button", { name: "关闭成果面板" });
    await user.click(closeBtn);
    expect(screen.queryByRole("complementary", { name: "成果与多功能审阅面板" })).not.toBeInTheDocument();
  });

  it("keeps the control status bar but pauses control while a permission card is pending", () => {
    overlayBridge.show.mockClear();
    const props = createMockProps();
    props.controller.phase = "streaming";
    props.controller.pendingPermission = {
      toolName: "mcp__windows_mcp__click",
      toolArgs: { x: 100, y: 100 },
      reason: "模拟点击屏幕",
    } as never;
    props.controller.messages = [
      {
        id: "msg-1",
        conversationId: "conv-1",
        role: "assistant",
        text: "正在执行点击...",
        status: "streaming",
        createdAt: Date.now(),
        toolSteps: [
          {
            id: "step-1",
            name: "mcp__windows_mcp__click",
            argumentsJson: JSON.stringify({ x: 100, y: 100 }),
          },
        ],
      },
    ];

    render(<DesktopLayout {...props} />);
    expect(overlayBridge.show).toHaveBeenCalledWith(true);
  });

  it("shows the system control overlay and lets Esc cancel while a control tool runs", () => {
    overlayBridge.show.mockClear();
    const props = createMockProps();
    props.controller.phase = "streaming";
    props.controller.pendingPermission = undefined;
    props.controller.messages = [
      {
        id: "msg-1",
        conversationId: "conv-1",
        role: "assistant",
        text: "正在执行点击...",
        status: "streaming",
        createdAt: Date.now(),
        toolSteps: [
          {
            id: "step-1",
            name: "mcp__windows_mcp__click",
            argumentsJson: JSON.stringify({ x: 100, y: 100 }),
          },
        ],
      },
    ];

    render(<DesktopLayout {...props} />);
    expect(overlayBridge.show).toHaveBeenCalledWith(false);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(props.controller.stop).toHaveBeenCalled();
  });

  it("does not show the control overlay for run_command during streaming", () => {
    overlayBridge.show.mockClear();
    const props = createMockProps();
    props.controller.phase = "streaming";
    props.controller.pendingPermission = undefined;
    props.controller.messages = [
      {
        id: "msg-1",
        conversationId: "conv-1",
        role: "assistant",
        text: "正在执行终端命令...",
        status: "streaming",
        createdAt: Date.now(),
        toolSteps: [
          {
            id: "step-1",
            name: "run_command",
            argumentsJson: JSON.stringify({ command: "dir" }),
          },
        ],
      },
    ];

    render(<DesktopLayout {...props} />);
    expect(overlayBridge.show).not.toHaveBeenCalled();
  });

  it("点击对话中的 Artifact 卡片打开右侧实时画布，报错一键修复可回填给聊天控制器", async () => {
    const user = userEvent.setup();
    const props = createMockProps();
    props.controller.messages = [
      {
        id: "msg-art",
        conversationId: "conv-1",
        role: "assistant",
        text: '请看结果：\n<antArtifact id="broken-ui" type="application/vnd.ant.react" title="坏掉组件">export default function X(){ return <div><span></div>; }</antArtifact>',
        status: "complete",
        createdAt: 100,
      },
    ];

    render(<DesktopLayout {...props} />);
    await user.click(screen.getByRole("button", { name: "在画布预览" }));

    const pane = screen.getByRole("complementary", { name: "成果与多功能审阅面板" });
    expect(within(pane).getByRole("tab", { name: /实时产物/ })).toHaveAttribute("aria-selected", "true");

    const fixBtn = await within(pane).findByRole("button", { name: "一键修复" });
    await user.click(fixBtn);
    expect(props.controller.send).toHaveBeenCalledTimes(1);
    const sentPrompt = (props.controller.send as ReturnType<typeof vi.fn>).mock.calls[0]![0] as string;
    expect(sentPrompt).toContain('id="broken-ui"');
    expect(sentPrompt).toContain("编译报错");
  });
});
