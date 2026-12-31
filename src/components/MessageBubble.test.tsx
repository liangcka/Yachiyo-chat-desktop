import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ChatMessage } from "../domain/chat";
import { MessageBubble } from "./MessageBubble";
import { BindProjectContext, FollowUpContext, OpenModelSettingsContext } from "./chat/review-context";
import { copyFor } from "../i18n/messages";

const imageMessage: ChatMessage = {
  conversationId: "conversation-1",
  createdAt: 1,
  id: "user-1",
  imageId: "image-1",
  role: "user",
  status: "complete",
  text: "看看这张",
};

describe("MessageBubble", () => {
  const failed: ChatMessage = {
    id: "a", conversationId: "c", role: "assistant", status: "failed", text: "", createdAt: 1,
  };

  it("旧的空失败回复显示通用说明，主动停止仍留空", () => {
    const { rerender } = render(<MessageBubble locale="zh-CN" message={failed} />);
    expect(screen.getByText(copyFor("zh-CN").runFailed)).toBeVisible();
    rerender(<MessageBubble locale="zh-CN" message={{ ...failed, status: "stopped" }} />);
    expect(screen.queryByRole("article")).toBeNull();
  });

  it("没有工具时重试当前回复，变为历史消息后只保留说明", () => {
    const regenerate = vi.fn();
    const message = { ...failed, failure: { at: 2, code: "WORKSPACE_BUSY" } };
    const { rerender } = render(<MessageBubble locale="zh-CN" message={message} onContinue={vi.fn()} onRegenerate={regenerate} />);
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(regenerate).toHaveBeenCalledWith("a");
    rerender(<MessageBubble locale="zh-CN" message={message} onRegenerate={regenerate} />);
    expect(screen.getByText(/其他任务/)).toBeVisible();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("模型鉴权失败时打开设置，详情能展开并复制，历史回复不提供操作按钮", async () => {
    const user = userEvent.setup();
    const open = vi.fn();
    const detail = "上游返回错误 401 Unauthorized：Incorrect API key provided";
    const message = { ...failed, failure: { code: "PROVIDER_ERROR", detail, at: 4 } };
    const { rerender } = render(<OpenModelSettingsContext.Provider value={open}>
      <MessageBubble locale="zh-CN" message={message} onContinue={vi.fn()} onRegenerate={vi.fn()} />
    </OpenModelSettingsContext.Provider>);
    await user.click(screen.getByRole("button", { name: "打开模型设置" }));
    expect(open).toHaveBeenCalledOnce();
    await user.click(screen.getByRole("button", { name: "展开详情" }));
    expect(screen.getByRole("button", { name: "收起" })).toHaveAttribute("aria-expanded", "true");
    await user.click(screen.getByRole("button", { name: "复制详情" }));
    expect(await navigator.clipboard.readText()).toBe(detail);
    vi.spyOn(navigator.clipboard, "writeText").mockRejectedValueOnce(new Error("拒绝访问"));
    await user.click(screen.getByRole("button", { name: "复制详情" }));
    expect(screen.getByText("复制失败")).toBeVisible();
    rerender(<MessageBubble locale="zh-CN" message={message} onRegenerate={vi.fn()} />);
    expect(screen.getByText(detail)).toBeVisible();
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("有工具时继续并先核实未确认的写入，从头重试需确认", () => {
    const followUp = vi.fn();
    const regenerate = vi.fn();
    const message = { ...failed, toolSteps: [{ id: "w", name: "write_file", argumentsJson: '{"path":"a.ts"}' }] };
    render(<FollowUpContext.Provider value={followUp}>
      <MessageBubble locale="zh-CN" message={message} onContinue={vi.fn()} onRegenerate={regenerate} />
    </FollowUpContext.Provider>);
    fireEvent.click(screen.getByRole("button", { name: "继续任务" }));
    expect(followUp).toHaveBeenCalledWith(expect.stringMatching(/write_file a.ts[\s\S]*先检查当前文件和状态/));
    fireEvent.click(screen.getByRole("button", { name: "重新尝试" }));
    expect(screen.getByRole("alertdialog")).toHaveTextContent("重复写入");
    expect(regenerate).not.toHaveBeenCalled();
  });

  it("工具已返回结果时也保留进展，不向模型转发诊断信息", () => {
    const followUp = vi.fn();
    const message: ChatMessage = {
      ...failed, failure: { code: "PROVIDER_ERROR", at: 3, detail: "诊断信息" },
      toolSteps: [{ id: "r", name: "read_file", argumentsJson: '{"path":"a.ts"}', result: { output: "ok", isError: false, durationMs: 1 } }],
    };
    render(<FollowUpContext.Provider value={followUp}>
      <MessageBubble locale="zh-CN" message={message} isLastAssistant onRegenerate={vi.fn()} />
    </FollowUpContext.Provider>);
    fireEvent.click(screen.getByRole("button", { name: "继续任务" }));
    expect(followUp).toHaveBeenCalledWith(expect.stringContaining("先检查当前文件和状态"));
    expect(followUp.mock.calls[0]?.[0]).not.toContain("诊断信息");
  });

  it("循环停止后换方法继续，恢复记录优先且不重复", () => {
    const followUp = vi.fn();
    const message: ChatMessage = { ...failed, status: "complete", loopStopped: true };
    const { rerender } = render(<FollowUpContext.Provider value={followUp}>
      <MessageBubble locale="zh-CN" message={message} onContinue={vi.fn()} />
    </FollowUpContext.Provider>);
    fireEvent.click(screen.getByRole("button", { name: "换个思路继续" }));
    expect(followUp).toHaveBeenCalledWith(expect.stringMatching(/重复操作.*换一种方法/));
    rerender(<MessageBubble locale="zh-CN" message={{ ...failed, recovery: { status: "failed" } }} />);
    expect(screen.getByRole("status")).toHaveTextContent("后台失败");
    expect(screen.queryByText(copyFor("zh-CN").runFailed)).toBeNull();
  });

  it("网关因上下文超限而停止时，空回复也给出压缩建议，不提供原样重试", () => {
    const message: ChatMessage = { ...failed, status: "complete", runNotes: [{ kind: "context_overflow", tokens: 5, budgetTokens: 3 }] };
    render(<MessageBubble locale="zh-CN" message={message} onRegenerate={vi.fn()} onContinue={vi.fn()} />);
    expect(screen.getByText(/压缩上下文/)).toBeVisible();
    expect(screen.queryByRole("button", { name: /重试|重新生成/ })).toBeNull();
  });

  it("项目不可用时可选择项目，上下文超限时只给压缩建议", () => {
    const bind = vi.fn();
    const props = { locale: "zh-CN", onContinue: vi.fn(), onRegenerate: vi.fn() } as const;
    const { rerender } = render(<BindProjectContext.Provider value={bind}>
      <MessageBubble {...props} message={{ ...failed, failure: { code: "WORKSPACE_REQUIRED", at: 2 } }} />
    </BindProjectContext.Provider>);
    fireEvent.click(screen.getByRole("button", { name: "选择项目" }));
    expect(bind).toHaveBeenCalledOnce();
    rerender(<MessageBubble {...props} message={{ ...failed, failure: { code: "PROVIDER_ERROR", at: 3, detail: "maximum context length" } }} />);
    expect(screen.getByText(/压缩上下文/)).toBeVisible();
    expect(screen.queryByRole("button", { name: /重试|重新生成/ })).toBeNull();
  });

  it("随发的文件与视频像图片一样独立成卡片，文字气泡只留正文", async () => {
    const user = userEvent.setup();
    const message: ChatMessage = {
      ...imageMessage,
      imageId: undefined,
      text: "看看这些\n\n【附件 说明.md】\n```\n第一行\n第二行\n```\n\n【视频 片段.mp4】\nhttps://cdn.test/v.mp4",
    };
    const { container } = render(<MessageBubble locale="zh-CN" message={message} />);

    const bubble = container.querySelector(".message-bubble__user-bubble");
    expect(bubble?.textContent).toBe("看看这些");
    const card = screen.getByText("说明.md").closest("details");
    expect(card).not.toBeNull();
    expect(bubble?.contains(card ?? null)).toBe(false);
    expect(screen.getByText("2 行")).toBeInTheDocument();
    await user.click(screen.getByText("说明.md"));
    expect(card).toHaveAttribute("open");

    const video = screen.getByLabelText("视频");
    expect(video).toHaveAttribute("src", "https://cdn.test/v.mp4");
    expect(bubble?.contains(video)).toBe(false);
  });

  it("只有附件没有正文时不渲染空的文字气泡", () => {
    const message: ChatMessage = { ...imageMessage, imageId: undefined, text: "【视频 片段.mp4】\nhttps://cdn.test/v.mp4" };
    const { container } = render(<MessageBubble locale="zh-CN" message={message} />);
    expect(container.querySelector(".message-bubble__user-bubble")).toBeNull();
    expect(screen.getByLabelText("视频")).toBeInTheDocument();
  });

  it("opens the sent image in a full-screen preview and closes it with Esc", async () => {
    const user = userEvent.setup();
    render(<MessageBubble locale="zh-CN" message={imageMessage} imageUrl="blob:image-1" />);

    await user.click(screen.getByRole("button", { name: "放大图片" }));
    const dialog = screen.getByRole("dialog", { name: "图像全屏预览" });
    expect(dialog.querySelector("img")).toHaveAttribute("src", "blob:image-1");

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "图像全屏预览" })).not.toBeInTheDocument();
  });

  it("edits in place: focuses the textarea, Esc cancels and Ctrl+Enter saves", async () => {
    const user = userEvent.setup();
    const onEdit = vi.fn();
    render(<MessageBubble locale="zh-CN" message={imageMessage} imageUrl="blob:image-1" onEdit={onEdit} />);

    await user.click(screen.getByRole("button", { name: "编辑消息" }));
    expect(screen.getByRole("textbox", { name: "编辑消息" })).toHaveFocus();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("textbox", { name: "编辑消息" })).not.toBeInTheDocument());

    await user.click(screen.getByRole("button", { name: "编辑消息" }));
    await user.keyboard("吗{Control>}{Enter}{/Control}");
    expect(onEdit).toHaveBeenCalledOnce();
    expect(onEdit).toHaveBeenCalledWith("user-1", "看看这张吗");
    await waitFor(() => expect(screen.queryByRole("textbox", { name: "编辑消息" })).not.toBeInTheDocument());
  });
});
