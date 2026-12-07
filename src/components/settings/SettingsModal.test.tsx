import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { useChatController } from "../../app/use-chat-controller";
import type { Conversation } from "../../domain/chat";
import { copyFor } from "../../i18n/messages";
import type {
  McpActionResult,
  McpServerConfig,
  McpServerStatus,
  PersistedApprovalRule,
} from "../../services/desktop-bridge";
import { defaultWebSearchSettings } from "../../services/web-search-settings";
import type { SharedViewProps } from "../../views/layout-types";
import { SettingsModal } from "./SettingsModal";

const desktopBridgeMock = vi.hoisted(() => ({
  desktop: false,
  listPersistedApprovals: vi.fn<() => Promise<PersistedApprovalRule[] | { error: string }>>(async () => []),
  revokePersistedApproval: vi.fn<(id: string) => Promise<boolean>>(async () => true),
  clearPersistedApprovals: vi.fn<() => Promise<boolean>>(async () => true),
  listMcpServerStatuses: vi.fn<() => Promise<McpServerStatus[]>>(async () => []),
  reconnectMcpServer: vi.fn<(id: string) => Promise<McpActionResult>>(async () => ({ success: false })),
  refreshMcpServerTools: vi.fn<(id: string) => Promise<McpActionResult>>(async () => ({ success: false })),
  saveMcpServer: vi.fn<(cfg: McpServerConfig) => Promise<boolean>>(async () => true),
}));

vi.mock("../../services/app-platform", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../services/app-platform")>();
  return {
    ...original,
    isDesktopApp: () => desktopBridgeMock.desktop,
  };
});

vi.mock("../../services/desktop-bridge", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../services/desktop-bridge")>();
  return {
    ...original,
    listPersistedApprovals: () => desktopBridgeMock.listPersistedApprovals(),
    revokePersistedApproval: (id: string) => desktopBridgeMock.revokePersistedApproval(id),
    clearPersistedApprovals: () => desktopBridgeMock.clearPersistedApprovals(),
    listMcpServerStatuses: () => desktopBridgeMock.listMcpServerStatuses(),
    reconnectMcpServer: (id: string) => desktopBridgeMock.reconnectMcpServer(id),
    refreshMcpServerTools: (id: string) => desktopBridgeMock.refreshMcpServerTools(id),
    saveMcpServer: (cfg: McpServerConfig) => desktopBridgeMock.saveMcpServer(cfg),
  };
});

describe("SettingsModal", () => {
  const copy = copyFor("zh-CN");
  const now = Date.now();

  const mockConversations: Conversation[] = [
    {
      id: "c-1",
      title: "关于算法重构",
      locale: "zh-CN",
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "c-2",
      title: "关于星空画布",
      locale: "zh-CN",
      createdAt: now - 3600000,
      updatedAt: now - 3600000,
    },
  ];

  const createMockSharedProps = (overrides?: Partial<SharedViewProps>): SharedViewProps => ({
    activeProviderSupportsImage: true,
    activeSkillIds: ["skill-search"],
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
      userMemory: "八千代是一名温柔可靠的少女助手",
    } as unknown as ReturnType<typeof useChatController>,
    conversations: mockConversations,
    copy,
    imageUrls: new Map(),
    isOnline: true,
    llmActiveEntryId: "deepseek",
    llmEntries: [
      {
        id: "deepseek",
        provider: "deepseek",
        apiKey: "sk-test",
        model: "deepseek-chat",
      },
    ],
    onClearData: vi.fn().mockResolvedValue(undefined),
    onDelete: vi.fn().mockResolvedValue(undefined),
    onImage: vi.fn(),
    onLlmActivate: vi.fn().mockResolvedValue(undefined),
    onLlmSetEnabled: vi.fn().mockResolvedValue(undefined),
    onLlmTestConnection: vi.fn().mockResolvedValue(undefined),
    onLlmClear: vi.fn().mockResolvedValue(undefined),
    onLlmSave: vi.fn().mockResolvedValue(undefined),
    onLocale: vi.fn().mockResolvedValue(undefined),
    onNewChat: vi.fn().mockResolvedValue(undefined),
    onRecall: vi.fn().mockResolvedValue(undefined),
    onRegenerate: vi.fn().mockResolvedValue(undefined),
    onRename: vi.fn().mockResolvedValue(undefined),
    onSend: vi.fn(),
    onSignOut: vi.fn().mockResolvedValue(undefined),
    onSkillToggle: vi.fn().mockResolvedValue(undefined),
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
    refreshHistory: vi.fn().mockResolvedValue(undefined),
    refreshLlm: vi.fn().mockResolvedValue(undefined),
    setComposerValue: vi.fn(),
    setPendingImageDataUrl: vi.fn(),
    showToast: vi.fn(),
    webSearchSettings: defaultWebSearchSettings,
    ...overrides,
  });

  beforeEach(() => {
    localStorage.clear();
    desktopBridgeMock.desktop = false;
    desktopBridgeMock.listPersistedApprovals.mockReset().mockResolvedValue([]);
    desktopBridgeMock.revokePersistedApproval.mockReset().mockResolvedValue(true);
    desktopBridgeMock.clearPersistedApprovals.mockReset().mockResolvedValue(true);
    desktopBridgeMock.listMcpServerStatuses.mockReset().mockResolvedValue([]);
    desktopBridgeMock.reconnectMcpServer.mockReset().mockResolvedValue({ success: false });
    desktopBridgeMock.refreshMcpServerTools.mockReset().mockResolvedValue({ success: false });
    desktopBridgeMock.saveMcpServer.mockReset().mockResolvedValue(true);
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("默认渲染常规（General）面板并展示真实的系统状态与隐私模式", () => {
    const shared = createMockSharedProps();
    const onClose = vi.fn();

    render(
      <SettingsModal
        open={true}
        onClose={onClose}
        shared={shared}
        initialTab="general"
      />
    );

    // 标题与描述
    expect(screen.getByRole("heading", { name: "常规" })).toBeInTheDocument();
    expect(screen.getByText(/速览客户端运行环境、隐私保护策略与各项服务连接状态/)).toBeInTheDocument();

    // 隐私模式开关
    const privacySwitch = screen.getByRole("switch", { name: "切换隐私模式" });
    expect(privacySwitch).toBeInTheDocument();
    expect(privacySwitch).toHaveAttribute("aria-checked", "true");

    // 点击切换隐私模式
    fireEvent.click(privacySwitch);
    expect(privacySwitch).toHaveAttribute("aria-checked", "false");

    // 活跃大模型与会话数量
    expect(screen.getByText(/DeepSeek/)).toBeInTheDocument();
    expect(
      screen.getByText((content) => content.includes("当前共保存") && content.includes("组历史会话"))
    ).toBeInTheDocument();

    // 确保不再包含假账号信息与假手机号
    expect(screen.queryByText("安魂曲")).not.toBeInTheDocument();
    expect(screen.queryByText("152*******49")).not.toBeInTheDocument();
    expect(screen.queryByText("会员 Lite")).not.toBeInTheDocument();
    expect(screen.queryByText("xychunliang@gmail.com")).not.toBeInTheDocument();
  });

  it("设置不再包含工作区管理和返回会话入口，联网搜索名称一致", async () => {
    const user = userEvent.setup();
    render(<SettingsModal open onClose={vi.fn()} shared={createMockSharedProps()} />);
    expect(screen.queryByRole("button", { name: "返回当前会话" })).not.toBeInTheDocument();
    expect(screen.queryByText("工作区与项目环境")).not.toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "联网搜索" }));
    expect(screen.getByRole("heading", { name: "联网搜索" })).toBeInTheDocument();
    expect(screen.queryByText(/管道|级联容灾/)).not.toBeInTheDocument();
  });

  it("点击各导航 Tab 能在面板之间流畅切换", async () => {
    const user = userEvent.setup();
    const shared = createMockSharedProps();
    const onClose = vi.fn();

    render(
      <SettingsModal
        open={true}
        onClose={onClose}
        shared={shared}
        initialTab="general"
      />
    );

    // 切到应用面板
    await user.click(screen.getByRole("tab", { name: "存储与维护" }));
    expect(screen.getByRole("heading", { name: "数据管理与系统维护" })).toBeInTheDocument();

    // 切到快捷键面板
    await user.click(screen.getByRole("tab", { name: "快捷键速查" }));
    expect(screen.getByRole("heading", { name: "键盘快捷键速查" })).toBeInTheDocument();
    expect(screen.getByText("Ctrl + N")).toBeInTheDocument();
  });

  it("按 Esc 键或点击关闭按钮会触发 onClose", async () => {
    const user = userEvent.setup();
    const shared = createMockSharedProps();
    const onClose = vi.fn();

    render(
      <SettingsModal
        open={true}
        onClose={onClose}
        shared={shared}
        initialTab="general"
      />
    );

    // 点击右上角关闭按钮
    await user.click(screen.getByRole("button", { name: "关闭设置" }));
    expect(onClose).toHaveBeenCalledTimes(1);

    // 按 Esc 键
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(2);
  });

  it("点击左下角用户设置能够进入用户设置面板并配置与保存用户名", async () => {
    const user = userEvent.setup();
    const shared = createMockSharedProps();
    const onClose = vi.fn();

    render(
      <SettingsModal
        open={true}
        onClose={onClose}
        shared={shared}
        initialTab="general"
      />
    );

    // 左下角展示用户设置 Tab（默认用户名：酒寄彩叶）
    const userTab = screen.getByRole("tab", { name: "用户设置" });
    expect(userTab).toBeInTheDocument();
    expect(userTab).toHaveTextContent("酒寄彩叶");
    expect(userTab).toHaveTextContent("本地专属 · 个人资料");

    // 点击切换到用户设置
    await user.click(userTab);
    expect(screen.getByRole("heading", { name: "用户设置" })).toBeInTheDocument();
    expect(screen.getByText(/管理您的本地个人资料、头像与用户名/)).toBeInTheDocument();

    // 自定义用户名测试
    const usernameInput = screen.getByRole("textbox", { name: "用户名" });
    expect(usernameInput).toHaveValue("酒寄彩叶");
    await user.clear(usernameInput);
    await user.type(usernameInput, "小彩叶");
    const saveUsernameBtn = screen.getByRole("button", { name: "保存名称" });
    await user.click(saveUsernameBtn);
    expect(shared.showToast).toHaveBeenCalledWith("用户名已更新为「小彩叶」（本地保存）", "info");
    expect(userTab).toHaveTextContent("小彩叶");

    // 不再展示称呼相关输入框与语气预览
    expect(screen.queryByRole("textbox", { name: "八千代对您的称呼" })).not.toBeInTheDocument();
    expect(screen.queryByText(/八千代语气预览/)).not.toBeInTheDocument();
  });

  it("外观面板的夜间毛玻璃开关反映当前状态并回调切换", () => {
    const onToggleDarkGlass = vi.fn();
    render(
      <SettingsModal
        open
        onClose={vi.fn()}
        shared={createMockSharedProps()}
        initialTab="appearance"
        darkGlass={false}
        onToggleDarkGlass={onToggleDarkGlass}
      />
    );

    const glassSwitch = screen.getByRole("switch", { name: "切换夜间毛玻璃效果" });
    expect(glassSwitch).toHaveAttribute("aria-checked", "false");
    fireEvent.click(glassSwitch);
    expect(onToggleDarkGlass).toHaveBeenCalledTimes(1);
  });

  it("外观面板主题提供浅色、深色、跟随系统三选一", () => {
    const onThemeChange = vi.fn();
    render(
      <SettingsModal
        open
        onClose={vi.fn()}
        shared={createMockSharedProps()}
        initialTab="appearance"
        theme="dark"
        resolvedTheme="dark"
        onThemeChange={onThemeChange}
      />
    );

    expect(screen.getByRole("radio", { name: "深色" })).toHaveAttribute("aria-checked", "true");
    fireEvent.click(screen.getByRole("radio", { name: "跟随系统" }));
    expect(onThemeChange).toHaveBeenCalledWith("system");
  });

  it("桌面端应用标签页展示已授权持久化规则并支持单条与全部撤销", async () => {
    desktopBridgeMock.desktop = true;
    desktopBridgeMock.listPersistedApprovals.mockResolvedValue([
      {
        id: "a".repeat(64),
        toolName: "run_command",
        workspace: "D:/demo",
        summary: "npm test",
        createdAt: 1700000000000,
      },
      {
        id: "b".repeat(64),
        toolName: "write_file",
        workspace: "D:/demo",
        summary: "src/app.ts",
        createdAt: 1700000001000,
      },
    ]);

    const user = userEvent.setup();
    const shared = createMockSharedProps();
    render(
      <SettingsModal
        open={true}
        onClose={vi.fn()}
        shared={shared}
        initialTab="app"
      />
    );

    expect(await screen.findByText("npm test")).toBeInTheDocument();
    expect(screen.getByText("src/app.ts")).toBeInTheDocument();

    const revokeButtons = screen.getAllByRole("button", { name: "撤销" });
    await user.click(revokeButtons[0]!);
    await waitFor(() => expect(desktopBridgeMock.revokePersistedApproval).toHaveBeenCalledWith("a".repeat(64)));
    expect(screen.queryByText("npm test")).not.toBeInTheDocument();
    expect(screen.getByText("src/app.ts")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "全部撤销" }));
    await user.click(screen.getByRole("button", { name: "确认全部撤销" }));
    await waitFor(() => expect(desktopBridgeMock.clearPersistedApprovals).toHaveBeenCalledTimes(1));
    expect(await screen.findByText("暂无永久授权规则。")).toBeInTheDocument();
  });

  it("常规标签页在桌面端展示 MCP 扩展服务概览并可一键跳转 MCP 页", async () => {
    desktopBridgeMock.desktop = true;
    desktopBridgeMock.listMcpServerStatuses.mockResolvedValue([
      {
        config: {
          id: "sqlite_db",
          name: "SQLite 服务",
          enabled: true,
          transport: { type: "stdio", command: "uvx", args: ["mcp-server-sqlite"], env: {} },
        },
        state: "connected",
        is_online: true,
        tool_count: 1,
        tools: [{ name: "query", inputSchema: {} }],
        last_error: null,
        stderr_logs: [],
        reconnect_attempts: 0,
        last_connected_at: 1700000000000,
      },
    ]);

    const user = userEvent.setup();
    render(<SettingsModal open={true} onClose={vi.fn()} shared={createMockSharedProps()} initialTab="general" />);

    expect(await screen.findByText("已配置 1 个外部服务 · 已连接 1 个")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "管理 MCP 服务" }));
    expect(await screen.findByText("SQLite 服务")).toBeInTheDocument();
  });

  it("MCP 标签页展示连接状态、stderr 诊断日志并支持手动重连与刷新工具", async () => {
    desktopBridgeMock.desktop = true;
    const stdioErrorStatus: McpServerStatus = {
      config: {
        id: "sqlite_db",
        name: "SQLite 服务",
        enabled: true,
        transport: { type: "stdio", command: "uvx", args: ["mcp-server-sqlite"], env: {} },
      },
      state: "error",
      is_online: false,
      tool_count: 0,
      tools: [],
      last_error: "MCP 子进程意外退出 (code=1)",
      stderr_logs: ["Error: database file missing", "traceback line 2"],
      reconnect_attempts: 2,
      last_connected_at: null,
    };
    const stdioConnectedStatus: McpServerStatus = {
      ...stdioErrorStatus,
      state: "connected",
      is_online: true,
      tool_count: 1,
      tools: [{ name: "query", description: "执行 SQL 查询", inputSchema: { type: "object" } }],
      last_error: null,
      reconnect_attempts: 0,
    };
    const refreshedStatus: McpServerStatus = {
      ...stdioConnectedStatus,
      tool_count: 2,
      tools: [
        { name: "query", description: "执行 SQL 查询", inputSchema: { type: "object" } },
        { name: "list_tables", description: "列出表", inputSchema: { type: "object" } },
      ],
    };

    desktopBridgeMock.listMcpServerStatuses.mockResolvedValue([stdioErrorStatus]);
    desktopBridgeMock.reconnectMcpServer.mockResolvedValue({
      success: true,
      status: stdioConnectedStatus,
    });
    desktopBridgeMock.refreshMcpServerTools.mockResolvedValue({
      success: true,
      status: refreshedStatus,
    });

    const user = userEvent.setup();
    const shared = createMockSharedProps();
    render(<SettingsModal open={true} onClose={vi.fn()} shared={shared} initialTab="mcp" />);

    expect(await screen.findByText("SQLite 服务")).toBeInTheDocument();
    expect(screen.getByText("异常")).toBeInTheDocument();
    expect(screen.getByText("MCP 子进程意外退出 (code=1)")).toBeInTheDocument();

    // 展开 stderr 诊断日志
    await user.click(screen.getByRole("button", { name: "查看 SQLite 服务 stderr 诊断日志" }));
    expect(await screen.findByText(/Error: database file missing/)).toBeInTheDocument();
    expect(screen.getByText(/traceback line 2/)).toBeInTheDocument();

    // 手动重连后更新为已连接状态与工具数量
    await user.click(screen.getByRole("button", { name: "重连 SQLite 服务" }));
    await waitFor(() => expect(desktopBridgeMock.reconnectMcpServer).toHaveBeenCalledWith("sqlite_db"));
    expect(await screen.findByText("已连接")).toBeInTheDocument();
    expect(screen.getByText("mcp__sqlite_db__query")).toBeInTheDocument();

    // 手动刷新工具列表
    await user.click(screen.getByRole("button", { name: "刷新 SQLite 服务 工具列表" }));
    await waitFor(() => expect(desktopBridgeMock.refreshMcpServerTools).toHaveBeenCalledWith("sqlite_db"));
    expect(await screen.findByText("mcp__sqlite_db__list_tables")).toBeInTheDocument();
  });

  it("MCP 标签页支持新增 Streamable HTTP 服务并解析自定义请求头", async () => {
    desktopBridgeMock.desktop = true;
    desktopBridgeMock.listMcpServerStatuses.mockResolvedValue([]);

    const user = userEvent.setup();
    render(<SettingsModal open={true} onClose={vi.fn()} shared={createMockSharedProps()} initialTab="mcp" />);

    await user.click(await screen.findByRole("button", { name: "添加 MCP 服务" }));
    await user.click(screen.getByRole("button", { name: "Streamable HTTP" }));
    fireEvent.change(screen.getByLabelText(/服务 ID/), { target: { value: "cloud_tools" } });
    fireEvent.change(screen.getByLabelText("显示名称"), { target: { value: "云端工具网关" } });
    fireEvent.change(screen.getByLabelText(/服务 URL/), { target: { value: "https://mcp.example.com/mcp" } });
    fireEvent.change(screen.getByLabelText(/自定义请求头/), {
      target: { value: "Authorization: Bearer secret123" },
    });
    await user.click(screen.getByRole("button", { name: "保存服务" }));

    await waitFor(() =>
      expect(desktopBridgeMock.saveMcpServer).toHaveBeenCalledWith({
        id: "cloud_tools",
        name: "云端工具网关",
        description: undefined,
        enabled: true,
        transport: {
          type: "streamable_http",
          url: "https://mcp.example.com/mcp",
          headers: { Authorization: "Bearer secret123" },
        },
      }),
    );
  });
});
