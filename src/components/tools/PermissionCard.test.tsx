import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi, beforeEach } from "vitest";
import { PermissionCard } from "./PermissionCard";

describe("PermissionCard", () => {
  const defaultProps = {
    toolName: "run_command",
    argumentsJson: JSON.stringify({ command: "Get-Content run.ps1", timeout_secs: 20 }),
    onApprove: vi.fn(),
    onDeny: vi.fn(),
  };

  beforeEach(() => {
    vi.clearAllMocks();
    Object.assign(navigator, {
      clipboard: {
        writeText: vi.fn().mockResolvedValue(undefined),
      },
    });
  });

  it("正确识别终端命令并渲染微型终端代码舱与元信息", () => {
    render(<PermissionCard {...defaultProps} />);

    expect(screen.getByText("允许运行此命令？")).toBeInTheDocument();
    expect(screen.getByText("终端命令")).toBeInTheDocument();
    expect(screen.getByText("超时 20s")).toBeInTheDocument();
    expect(screen.getByText("Get-Content run.ps1")).toBeInTheDocument();
  });

  it("正确识别文件修改工具并渲染目标路径、说明与详情收纳", () => {
    const fileProps = {
      toolName: "write_file",
      argumentsJson: JSON.stringify({
        path: "src/index.ts",
        Description: "创建核心入口模块",
        content: "console.log('test')",
      }),
      onApprove: vi.fn(),
      onDeny: vi.fn(),
    };

    render(<PermissionCard {...fileProps} />);

    expect(screen.getByText("允许修改此文件？")).toBeInTheDocument();
    expect(screen.getByText("文件写入")).toBeInTheDocument();
    expect(screen.getByText("src/index.ts")).toBeInTheDocument();
    expect(screen.getByText("创建核心入口模块")).toBeInTheDocument();
    expect(screen.getByText("详情")).toBeInTheDocument();
  });

  it("通用工具参数与 MCP 规范展示中性文案", () => {
    const genericProps = {
      toolName: "custom_unsafe_tool",
      argumentsJson: JSON.stringify({ foo: "bar" }),
      onApprove: vi.fn(),
      onDeny: vi.fn(),
    };

    const { unmount } = render(<PermissionCard {...genericProps} />);
    expect(screen.getByText("允许调用 custom_unsafe_tool 工具？")).toBeInTheDocument();
    expect(screen.getByText("写操作授权")).toBeInTheDocument();
    expect(screen.getByText("custom_unsafe_tool")).toBeInTheDocument();
    unmount();

    const mcpProps = {
      toolName: "mcp__filesystem__write_file",
      argumentsJson: JSON.stringify({ path: "/tmp/test" }),
      onApprove: vi.fn(),
      onDeny: vi.fn(),
    };
    render(<PermissionCard {...mcpProps} />);
    expect(screen.getByText("允许调用 filesystem 工具？")).toBeInTheDocument();
    expect(screen.getByText("MCP: filesystem")).toBeInTheDocument();
  });

  it("点击拒绝按钮触发 onDeny", () => {
    const onDeny = vi.fn();
    render(<PermissionCard {...defaultProps} onDeny={onDeny} />);

    fireEvent.click(screen.getByRole("button", { name: /拒绝/ }));
    expect(onDeny).toHaveBeenCalledTimes(1);
  });

  it("点击允许一次触发 onApprove(false)", () => {
    const onApprove = vi.fn();
    render(<PermissionCard {...defaultProps} onApprove={onApprove} />);

    fireEvent.click(screen.getByRole("button", { name: /允许一次/ }));
    expect(onApprove).toHaveBeenCalledWith(false);
  });

  it("点击本会话允许触发 onApprove(true)", () => {
    const onApprove = vi.fn();
    render(<PermissionCard {...defaultProps} onApprove={onApprove} />);

    fireEvent.click(screen.getByRole("button", { name: /本会话允许/ }));
    expect(onApprove).toHaveBeenCalledWith(true);
  });

  it("点击永久记住触发 onApprove(false, 'always')", () => {
    const onApprove = vi.fn();
    render(<PermissionCard {...defaultProps} onApprove={onApprove} />);

    fireEvent.click(screen.getByRole("button", { name: /永久记住/ }));
    expect(onApprove).toHaveBeenCalledWith(false, "always");
  });

  it("焦点在卡片内部时按下 Esc 键触发 onDeny", () => {
    const onDeny = vi.fn();
    render(<PermissionCard {...defaultProps} onDeny={onDeny} />);

    const denyBtn = screen.getByRole("button", { name: /拒绝/ });
    denyBtn.focus();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onDeny).toHaveBeenCalledTimes(1);
  });

  it("焦点在卡片内部（非特殊控件）时按下 Enter 键直接单次允许本次操作", () => {
    const onApprove = vi.fn();
    render(<PermissionCard {...defaultProps} onApprove={onApprove} />);

    // 聚焦卡片内的复制按钮并在 window 上按 Enter
    const copyBtn = screen.getByRole("button", { name: "复制命令" });
    copyBtn.focus();
    fireEvent.keyDown(window, { key: "Enter" });
    expect(onApprove).toHaveBeenCalledWith(false);
  });

  it("焦点在输入框时按 Enter 不批准；打开命令面板后按 Esc 不拒绝", () => {
    const onApprove = vi.fn();
    const onDeny = vi.fn();
    render(
      <div>
        <input data-testid="outside-input" type="text" />
        <button data-testid="outside-palette" type="button" />
        <PermissionCard {...defaultProps} onApprove={onApprove} onDeny={onDeny} />
      </div>,
    );

    const outsideInput = screen.getByTestId("outside-input");
    outsideInput.focus();
    fireEvent.keyDown(window, { key: "Enter" });
    expect(onApprove).not.toHaveBeenCalled();

    const outsidePalette = screen.getByTestId("outside-palette");
    outsidePalette.focus();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onDeny).not.toHaveBeenCalled();

    // 已经 defaultPrevented 的事件不处理
    const denyBtn = screen.getByRole("button", { name: /拒绝/ });
    denyBtn.focus();
    const escEvent = new KeyboardEvent("keydown", { key: "Escape", cancelable: true });
    escEvent.preventDefault();
    window.dispatchEvent(escEvent);
    expect(onDeny).not.toHaveBeenCalled();
  });

  it("点击或按键之后立即禁用三个按钮，防止重复提交", () => {
    const onApprove = vi.fn();
    render(<PermissionCard {...defaultProps} onApprove={onApprove} />);

    const onceBtn = screen.getByRole("button", { name: /允许一次/ });
    const sessionBtn = screen.getByRole("button", { name: /本会话允许/ });
    const denyBtn = screen.getByRole("button", { name: /拒绝/ });

    expect(onceBtn).not.toBeDisabled();
    expect(sessionBtn).not.toBeDisabled();
    expect(denyBtn).not.toBeDisabled();

    fireEvent.click(onceBtn);
    expect(onApprove).toHaveBeenCalledTimes(1);

    expect(onceBtn).toBeDisabled();
    expect(sessionBtn).toBeDisabled();
    expect(denyBtn).toBeDisabled();

    // 再次点击无效
    fireEvent.click(onceBtn);
    expect(onApprove).toHaveBeenCalledTimes(1);
  });

  it("支持日文本地化呈现", () => {
    const onApprove = vi.fn();
    const onDeny = vi.fn();
    render(
      <PermissionCard
        {...defaultProps}
        locale="ja-JP"
        onApprove={onApprove}
        onDeny={onDeny}
      />,
    );

    expect(screen.getByText("このコマンドの実行を許可しますか？")).toBeInTheDocument();
    expect(screen.getByText("ターミナル")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /1回のみ許可/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /このセッション中許可/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /常に許可/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /拒否/ })).toBeInTheDocument();
  });

  it("点击复制按钮调用剪贴板 API", async () => {
    render(<PermissionCard {...defaultProps} />);

    const copyBtn = screen.getByRole("button", { name: "复制命令" });
    fireEvent.click(copyBtn);

    expect(navigator.clipboard.writeText).toHaveBeenCalledWith("Get-Content run.ps1");
  });

  it("同参数的两个请求先后出现时，第二张卡的按钮可用", () => {
    const onApprove = vi.fn();
    const { unmount } = render(
      <PermissionCard
        key="req-1"
        {...defaultProps}
        onApprove={onApprove}
      />,
    );

    const firstOnceBtn = screen.getByRole("button", { name: /允许一次/ });
    fireEvent.click(firstOnceBtn);
    expect(firstOnceBtn).toBeDisabled();
    unmount();

    // 相同参数的新请求（对应新实例）
    render(
      <PermissionCard
        key="req-2"
        {...defaultProps}
        onApprove={onApprove}
      />,
    );

    const secondOnceBtn = screen.getByRole("button", { name: /允许一次/ });
    const secondDenyBtn = screen.getByRole("button", { name: /拒绝/ });
    expect(secondOnceBtn).not.toBeDisabled();
    expect(secondDenyBtn).not.toBeDisabled();
  });

  it("提交失败后按钮恢复可用并显示错误提示", async () => {
    const onApprove = vi.fn().mockResolvedValue(false);
    render(<PermissionCard {...defaultProps} onApprove={onApprove} />);

    const onceBtn = screen.getByRole("button", { name: /允许一次/ });
    const denyBtn = screen.getByRole("button", { name: /拒绝/ });
    const sessionBtn = screen.getByRole("button", { name: /本会话允许/ });

    fireEvent.click(onceBtn);

    expect(await screen.findByText("提交失败，请重试")).toBeInTheDocument();
    expect(onceBtn).not.toBeDisabled();
    expect(denyBtn).not.toBeDisabled();
    expect(sessionBtn).not.toBeDisabled();
  });
});

