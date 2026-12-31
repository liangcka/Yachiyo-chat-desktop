import { act, render, renderHook, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ConversationRepository } from "../data/conversation-repository";
import { YachiyoDatabase } from "../data/db";
import { MessageBubble } from "../components/MessageBubble";
import type { ChatMessage, Conversation, Locale, StoredImage } from "../domain/chat";
import { copyFor } from "../i18n/messages";
import {
  ChatClientError,
  type StreamChatOptions,
  type StreamChatRequest,
  type StreamChatResult,
} from "../services/chat-client";
import {
  resetLocalUserSettings,
  saveLocalUserSettings,
} from "../services/user-settings";
import { formatClientTimestamp } from "./request-history";
import {
  useChatController,
  type ChatRepository,
  type StreamChatFunction,
} from "./use-chat-controller";

const conversation: Conversation = {
  id: "conversation-1",
  title: "新的对话",
  locale: "zh-CN",
  createdAt: 10,
  updatedAt: 10,
};

const greeting: ChatMessage = {
  id: "greeting-1",
  conversationId: conversation.id,
  role: "assistant",
  text: copyFor("zh-CN").firstGreeting,
  status: "complete",
  createdAt: 11,
};

function repositoryWith(
  overrides: Partial<ChatRepository> = {},
): ChatRepository {
  let storedMessages: ChatMessage[] = [greeting];
  let storedConversation = { ...conversation };
  return {
    createConversation: vi.fn(async (locale: Locale, now?: number) => ({
      ...conversation,
      createdAt: now ?? conversation.createdAt,
      locale,
      updatedAt: now ?? conversation.updatedAt,
    })),
    getConversation: vi.fn(async (id: string) => (id === conversation.id ? storedConversation : undefined)),
    getImage: vi.fn(async () => undefined),
    getLocale: vi.fn(async () => "zh-CN" as const),
    listConversations: vi.fn(async () => [conversation]),
    listMessages: vi.fn(async () => [...storedMessages]),
    putImage: vi.fn(async () => undefined),
    putMessage: vi.fn(async (message: ChatMessage) => { storedMessages = [...storedMessages.filter((item) => item.id !== message.id), message].sort((a, b) => a.createdAt - b.createdAt); }),
    updateConversationSummary: vi.fn(async () => undefined),
    getUserMemory: vi.fn(async () => ""),
    updateUserMemory: vi.fn(async () => undefined),
    setConversationLocale: vi.fn(async () => undefined),
    setLocale: vi.fn(async () => undefined),
    replaceMessages: vi.fn(async () => undefined),
    deleteMessagesFrom: vi.fn(async () => undefined),
    saveBranchState: vi.fn(async (next: Conversation, messages: ChatMessage[]) => { storedConversation = next; storedMessages = [...messages]; }),
    renameConversation: vi.fn(async () => undefined),
    setConversationWorkspace: vi.fn(async (_id: string, workspace: string | null) => { storedConversation = { ...storedConversation, workspace }; }),
    ...overrides,
  };
}

function ids(...values: string[]): () => string {
  let index = 0;
  return () => values[index++] ?? `generated-${index}`;
}

function deferred<T = void>() {
  let resolve!: (value: T | PromiseLike<T>) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise;
    reject = rejectPromise;
  });
  return { promise, reject, resolve };
}

describe("useChatController", () => {
  it("空回复的失败原因脱敏后随消息保存，重载后仍显示且不发给模型", async ({ onTestFinished }) => {
    const db = new YachiyoDatabase(`yachiyo-test-${crypto.randomUUID()}`);
    onTestFinished(async () => { await db.delete(); });
    const repository = new ConversationRepository(db);
    const active = await repository.createConversation("zh-CN");
    const detail = "上游返回错误 401 Unauthorized：Incorrect API key provided sk-private-value";
    const streamChat = vi.fn<StreamChatFunction>()
      .mockRejectedValueOnce(new ChatClientError("PROVIDER_ERROR", undefined, detail))
      .mockImplementationOnce(async (_request, options) => {
        options.onDelta("已完成");
        return { truncated: false };
      });
    const mount = () => renderHook(() => useChatController({ repository, streamChat, autoAiTitle: false }));
    const first = mount();
    await waitFor(() => expect(first.result.current.phase).toBe("idle"));
    await act(async () => first.result.current.send("查看项目"));
    const failed = first.result.current.messages.at(-1);
    expect(failed).toMatchObject({
      status: "failed", text: "",
      failure: { code: "PROVIDER_ERROR", at: expect.any(Number), detail: expect.stringContaining("Incorrect API key") },
    });
    const stored = (await repository.listMessages(active.id)).at(-1);
    expect(stored?.failure).toEqual(failed?.failure);
    expect(JSON.stringify(stored)).not.toContain("sk-private-value");
    first.unmount();
    db.close();
    await db.open();

    const reloaded = mount();
    await waitFor(() => expect(reloaded.result.current.phase).toBe("idle"));
    const message = reloaded.result.current.messages.at(-1)!;
    expect(message.failure).toEqual(stored?.failure);
    render(<MessageBubble locale="zh-CN" message={message} />);
    expect(screen.getByText(/密钥/)).toBeInTheDocument();
    expect(screen.getByText(/Incorrect API key/)).toBeInTheDocument();
    await act(async () => reloaded.result.current.send("继续"));
    expect(streamChat).toHaveBeenCalledTimes(2);
    expect(JSON.stringify(streamChat.mock.calls[1]![0])).not.toMatch(/Incorrect API key|PROVIDER_ERROR|sk-private-value/);
  });

  it("分叉事务保留新版本锚点，后续存储失败仍可恢复旧版本", async () => {
    const user: ChatMessage = { ...greeting, id: "u", role: "user", text: "问题", createdAt: 12 };
    const old: ChatMessage = { ...greeting, id: "old", text: "旧回答", createdAt: 13 };
    const repository = repositoryWith({ listMessages: vi.fn(async () => [user, old]), putMessage: vi.fn(async () => { throw new Error("存储失败"); }) });
    const { result } = renderHook(() => useChatController({ repository, autoAiTitle: false }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    await act(async () => result.current.regenerate("old"));
    const committed = vi.mocked(repository.saveBranchState).mock.calls[0];
    expect(committed?.[0].branches?.[0]?.messages).toEqual([user, old]);
    expect(committed?.[1].at(-1)).toMatchObject({ role: "assistant", branchRootId: "old", branchVersion: 2, status: "stopped" });
    expect(result.current.messages.at(-1)).toMatchObject({ status: "failed", branchVersion: 2 });
  });

  it("自动压缩按最早前缀推进边界，多批处理不跳过中间历史", async () => {
    const history: ChatMessage[] = Array.from({ length: 20 }, (_, index) => ({ ...greeting, id: `h${index}`, role: index % 2 ? "assistant" : "user", text: `${index}:` + "界".repeat(3990), createdAt: 20 + index }));
    const stream = vi.fn<StreamChatFunction>(async (request, options) => { options.onDelta(request.mode === "summary" ? "压缩记忆" : "新回答"); return { truncated: false }; });
    const { result } = renderHook(() => useChatController({ repository: repositoryWith({ listMessages: vi.fn(async () => history) }), streamChat: stream, autoAiTitle: false }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    await act(async () => result.current.send("继续"));
    const summaries = stream.mock.calls.map(([request]) => request).filter((request) => request.mode === "summary");
    expect(summaries.length).toBeGreaterThan(1);
    expect(summaries[0]?.messages[0]?.text.startsWith("0:")).toBe(true);
    const included = summaries.flatMap((request) => request.messages.map((message) => message.text)).filter((text) => /^\d+:/.test(text));
    expect(included.map((text) => Number(text.split(":")[0]))).toEqual(Array.from({ length: included.length }, (_, index) => index));
    expect(stream.mock.calls.at(-1)?.[0].messages.at(-1)?.text).toBe("继续");
  });

  it("改写用户消息保留旧路径并从新问题生成", async () => {
    const user: ChatMessage = { ...greeting, id: "u", role: "user", text: "旧问题", createdAt: 12 };
    const old: ChatMessage = { ...greeting, id: "old", text: "旧回答", createdAt: 13 };
    const repository = repositoryWith({ listMessages: vi.fn(async () => [user, old]) });
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => { options.onDelta("新回答"); return { truncated: false }; });
    const { result } = renderHook(() => useChatController({ repository, streamChat: stream }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    await act(async () => result.current.editMessage("u", "新问题"));
    expect(result.current.messages[0]).toMatchObject({ text: "新问题", branchRootId: "u", branchVersion: 2 });
    expect(repository.saveBranchState).toHaveBeenCalledWith(expect.objectContaining({ branches: [expect.objectContaining({ messages: [user, old] })] }), expect.any(Array));
    expect(result.current.messages.at(-1)?.text).toBe("新回答");
  });

  it("生成中发送补充要求会停止旧回复并开始下一轮", async () => {
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("部分回复");
      if (stream.mock.calls.length === 1) await new Promise<void>((resolve) => options.signal?.addEventListener("abort", () => resolve(), { once: true }));
      return { truncated: false };
    });
    const { result } = renderHook(() => useChatController({ repository: repositoryWith(), streamChat: stream, autoAiTitle: false }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    let first: Promise<unknown>;
    act(() => { first = result.current.send("开始"); });
    await waitFor(() => expect(result.current.phase).toBe("streaming"));
    await act(async () => { await result.current.send("请更简洁"); await first; });
    expect(stream).toHaveBeenCalledTimes(2);
    expect(result.current.messages.filter((message) => message.role === "user").map((message) => message.text)).toEqual(["开始", "请更简洁"]);
    expect(result.current.messages.find((message) => message.interrupted)?.status).toBe("stopped");
  });
  it("对话之外的一次性请求只带给出的内容与发起时的模型，不写入会话", async () => {
    const repository = repositoryWith();
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => { options.onDelta("修正排序"); return { truncated: false }; });
    const { result, rerender } = renderHook(({ activeLlmConfig }) => useChatController({ repository, streamChat: stream, autoAiTitle: false, activeLlmConfig }), {
      initialProps: { activeLlmConfig: { apiKey: "sk-test-12345678901234567890", model: "claude-sonnet-5", provider: "claude" as "claude" | "deepseek" } },
    });
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    vi.mocked(repository.putMessage).mockClear();
    const onDelta = vi.fn();
    const { signal } = new AbortController();
    const send = result.current.askOnce("commit");
    // 准备差异期间切换到了另一家的模型
    rerender({ activeLlmConfig: { apiKey: "sk-other-1234567890123456789", model: "deepseek-v4", provider: "deepseek" } });
    await act(async () => send("差异", { onDelta, signal }));
    expect(stream).toHaveBeenCalledExactlyOnceWith(
      { locale: "zh-CN", messages: [{ role: "user", text: "差异" }], mode: "commit", provider: "claude", apiKey: "sk-test-12345678901234567890", model: "claude-sonnet-5" },
      { onDelta, signal },
    );
    expect(onDelta).toHaveBeenCalledWith("修正排序");
    expect(repository.putMessage).not.toHaveBeenCalled();
    expect(result.current.phase).toBe("idle");
  });

  it("按事件顺序保存正文、思考和工具，并在终态保留思考耗时", async () => {
    const repository = repositoryWith();
    let now = 100;
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("请批准执行。");
      now = 200;
      options.onThought?.("检查工作区");
      now = 6200;
      options.onToolCall?.({ id: "call-1", name: "run_command", arguments: { command: "pwd" } });
      options.onToolResult?.({ id: "call-1", name: "run_command", output: "workspace", isError: false, durationMs: 10 });
      options.onDelta("检查完成。");
      return { truncated: false };
    });
    const { result } = renderHook(() => useChatController({
      id: ids("user-1", "assistant-1"), now: () => now, repository, streamChat: stream,
    }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    await act(async () => result.current.send("查看项目"));
    const message = result.current.messages.at(-1);
    expect(message?.contentSegments).toEqual([
      { type: "text", start: 0, end: 6 },
      { type: "thought", start: 0, end: 5, startedAtMs: 100, endedAtMs: 6100 },
      { type: "tool", toolId: "call-1" },
      { type: "text", start: 6, end: 11 },
    ]);
    expect(vi.mocked(repository.putMessage).mock.calls.at(-1)?.[0].contentSegments)
      .toEqual(message?.contentSegments);
  });

  it.each(["complete", "stopped", "failed"] as const)("流式快照与 %s 终态保留同一事件顺序", async (status) => {
    const repository = repositoryWith();
    const finish = deferred<StreamChatResult>();
    let now = 100;
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("之前");
      now = 200;
      options.onThought?.("检查");
      now = 300;
      options.onDelta("之后");
      options.onToolCall?.({ id: "call-1", name: "read_file", arguments: { path: "a.ts" } });
      options.onThought?.("复核");
      return finish.promise;
    });
    const { result } = renderHook(() => useChatController({
      id: ids("user-1", "assistant-1"), now: () => now, repository, streamChat: stream,
    }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    let sending: Promise<unknown>;
    act(() => { sending = result.current.send("检查文件"); });
    await waitFor(() => expect(result.current.messages.at(-1)?.thought).toBe("检查复核"));
    const segments = result.current.messages.at(-1)?.contentSegments;
    expect(segments?.map((segment) => segment.type)).toEqual(["text", "thought", "text", "tool", "thought"]);
    await waitFor(() => expect(vi.mocked(repository.putMessage).mock.calls.at(-1)?.[0])
      .toMatchObject({ status: "streaming", text: "之前之后", contentSegments: segments }));
    now = 1300;
    await act(async () => {
      if (status === "stopped") await result.current.stop();
      if (status === "failed") finish.reject(new ChatClientError("PROVIDER_ERROR"));
      else finish.resolve({ truncated: false });
      await sending;
    });
    const message = result.current.messages.at(-1);
    expect(message?.status).toBe(status);
    expect(message?.contentSegments?.slice(0, -1)).toEqual(segments?.slice(0, -1));
    expect(message?.contentSegments?.at(-1)).toEqual({
      type: "thought", start: 2, end: 4, startedAtMs: 200, endedAtMs: 1200,
    });
    expect(vi.mocked(repository.putMessage).mock.calls.at(-1)?.[0].contentSegments).toEqual(message?.contentSegments);
  });

  it("creates a new conversation when history is empty", async () => {
    const created = { ...conversation, id: "new-conversation" };
    const repository = repositoryWith({
      createConversation: vi.fn(async () => created),
      listConversations: vi.fn(async () => []),
      listMessages: vi.fn(async () => []),
    });

    const { result } = renderHook(() =>
      useChatController({
        id: ids("first-greeting"),
        now: () => 20,
        repository,
        streamChat: vi.fn<StreamChatFunction>(),
      }),
    );

    await waitFor(() => expect(result.current.phase).toBe("idle"));
    expect(result.current.activeConversation).toEqual(created);
    expect(result.current.messages).toEqual([]);
  });

  it("persists the user before streaming and completes the assistant message", async () => {
    const repository = repositoryWith();
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("彩叶~");
      options.onDelta("辛苦啦！");
      return { truncated: false };
    });
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        now: (() => {
          let value = 20;
          return () => value++;
        })(),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("  今天有点累  "));

    expect(result.current.messages.at(-2)).toMatchObject({
      id: "user-1",
      status: "complete",
      text: "今天有点累",
    });
    expect(result.current.messages.at(-1)).toMatchObject({
      id: "assistant-1",
      status: "complete",
      text: "彩叶~辛苦啦！",
    });
    const persisted = vi.mocked(repository.putMessage).mock.calls.map(([message]) => message);
    expect(persisted.slice(0, 2)).toEqual([
      expect.objectContaining({ id: "user-1" }),
      expect.objectContaining({ id: "assistant-1", status: "streaming", text: "" }),
    ]);
    expect(persisted.at(-1)).toMatchObject({
      id: "assistant-1",
      status: "complete",
      text: "彩叶~辛苦啦！",
    });
    expect(stream).toHaveBeenCalledWith(
      expect.objectContaining({
        currentTime: expect.any(String),
        locale: "zh-CN",
        messages: [
          { role: "assistant", text: greeting.text },
          { role: "user", text: "今天有点累" },
        ],
      }),
      expect.objectContaining({ onDelta: expect.any(Function), signal: expect.any(AbortSignal) }),
    );
  });

  it("marks a completed stream without any delta as a retryable provider failure", async () => {
    const repository = repositoryWith();
    const stream = vi.fn<StreamChatFunction>(async () => ({ truncated: false }));
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        now: (() => {
          let value = 20;
          return () => value++;
        })(),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("今天有点累"));

    expect(result.current.phase).toBe("error");
    expect(result.current.errorCode).toBe("PROVIDER_ERROR");
    expect(result.current.messages.at(-1)).toMatchObject({
      id: "assistant-1",
      status: "failed",
      text: "",
    });
    const persisted = vi.mocked(repository.putMessage).mock.calls.map(([message]) => message);
    expect(persisted.at(-1)).toMatchObject({
      id: "assistant-1",
      status: "failed",
      text: "",
    });
  });

  it("aborts generation and preserves partial text when stopped", async () => {
    const repository = repositoryWith();
    let capturedSignal: AbortSignal | undefined;
    const stream = vi.fn<StreamChatFunction>(
      async (_request: StreamChatRequest, options: StreamChatOptions) => {
        capturedSignal = options.signal;
        options.onDelta("先休息");
        return new Promise((_resolve, reject) => {
          options.signal?.addEventListener(
            "abort",
            () => reject(new DOMException("Aborted", "AbortError")),
            { once: true },
          );
        });
      },
    );
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let sendPromise: Promise<unknown> = Promise.resolve();
    act(() => {
      sendPromise = result.current.send("累了");
    });
    await waitFor(() => expect(result.current.messages.at(-1)?.text).toBe("先休息"));
    await act(async () => {
      result.current.stop();
      await sendPromise;
    });

    expect(capturedSignal?.aborted).toBe(true);
    expect(result.current.messages.at(-1)).toMatchObject({
      status: "stopped",
      text: "先休息",
    });
    expect(vi.mocked(repository.putMessage).mock.calls.at(-1)?.[0]).toMatchObject({
      status: "stopped",
      text: "先休息",
    });
  });

  it("retries a failed response without duplicating its user message", async () => {
    const repository = repositoryWith();
    const stream = vi
      .fn<StreamChatFunction>()
      .mockImplementationOnce(async (_request, options) => {
        options.onDelta("等等");
        throw new ChatClientError("PROVIDER_ERROR");
      })
      .mockImplementationOnce(async (_request, options) => {
        options.onDelta("我在这里~");
        return { truncated: false };
      });
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-failed", "assistant-retry"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("八千代？"));
    expect(result.current).toMatchObject({ errorCode: "PROVIDER_ERROR", phase: "error" });
    expect(result.current.messages.at(-1)).toMatchObject({ status: "failed", text: "等等" });

    await act(async () => result.current.retry());

    expect(result.current.phase).toBe("idle");
    expect(result.current.messages.at(-1)).toMatchObject({
      id: "assistant-retry",
      status: "complete",
      text: "我在这里~",
    });
    const users = vi
      .mocked(repository.putMessage)
      .mock.calls.map(([message]) => message)
      .filter(({ role }) => role === "user");
    expect(users).toHaveLength(1);
    expect(stream.mock.calls[1]?.[0].messages.at(-1)).toEqual({
      role: "user",
      text: "八千代？",
    });
  });

  it("preserves agent toolSteps and partial text as history when retrying or continuing after failure", async () => {
    const repository = repositoryWith();
    const stream = vi
      .fn<StreamChatFunction>()
      .mockImplementationOnce(async (_request, options) => {
        options.onToolCall?.({ id: "call-1", name: "list_directory", arguments: { path: "." } });
        options.onToolResult?.({ id: "call-1", name: "list_directory", output: "README.md\nrun.ps1", isError: false, durationMs: 10 });
        options.onDelta("已帮您查看目录");
        throw new ChatClientError("PROVIDER_ERROR", undefined, "上游流读取失败: 诊断信息");
      })
      .mockImplementationOnce(async (request, options) => {
        // 关键断言：第二次请求必须包含前一次执行过的工具步骤和结果
        const roles = request.messages.map((m) => m.role);
        expect(roles).toContain("tool");
        expect(JSON.stringify(request)).not.toMatch(/诊断信息|PROVIDER_ERROR/);
        expect(request.messages.some((m) => m.role === "tool" && m.text.includes("run.ps1"))).toBe(true);
        options.onDelta("接续完成！");
        return { truncated: false };
      });

    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1", "assistant-2"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("启动项目"));
    expect(result.current.phase).toBe("error");

    // 点击重试，断言工具调用记录与上下文完整继承
    await act(async () => result.current.retry());
    expect(result.current.phase).toBe("idle");
    expect(result.current.messages.at(-1)?.text).toBe("接续完成！");
  });

  it("keeps a loop-stopped agent run with tool steps but no text as complete", async () => {
    const repository = repositoryWith();
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onToolCall?.({ id: "call-1", name: "read_file", arguments: { path: "a.txt" } });
      options.onToolResult?.({ id: "call-1", name: "read_file", output: "内容", isError: false, durationMs: 5 });
      return { truncated: false, stopReason: "loop_detected" };
    });
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("读 a.txt"));

    expect(result.current.phase).toBe("idle");
    const assistant = result.current.messages.at(-1);
    expect(assistant?.status).toBe("complete");
    expect(assistant?.loopStopped).toBe(true);
    const persisted = vi.mocked(repository.putMessage).mock.calls.map(([message]) => message).at(-1);
    expect(persisted?.loopStopped).toBe(true);
  });

  it("aborts the active request on unmount", async () => {
    let capturedSignal: AbortSignal | undefined;
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      capturedSignal = options.signal;
      return new Promise((_resolve, reject) => {
        options.signal?.addEventListener(
          "abort",
          () => reject(new DOMException("Aborted", "AbortError")),
          { once: true },
        );
      });
    });
    const { result, unmount } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        repository: repositoryWith(),
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    act(() => {
      void result.current.send("还在吗？");
    });
    await waitFor(() => expect(capturedSignal).toBeDefined());

    unmount();

    expect(capturedSignal?.aborted).toBe(true);
  });

  it("persists locale changes globally and on the active conversation", async () => {
    const repository = repositoryWith();
    const { result } = renderHook(() =>
      useChatController({ repository, streamChat: vi.fn<StreamChatFunction>() }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.setLocale("ja-JP"));

    expect(result.current.locale).toBe("ja-JP");
    expect(repository.setLocale).toHaveBeenCalledWith("ja-JP");
    expect(repository.setConversationLocale).toHaveBeenCalledWith(conversation.id, "ja-JP");
  });

  it("keeps a run going in the background when a new conversation is created", async () => {
    const firstWrite = deferred();
    let writeCount = 0;
    const nextConversation = { ...conversation, id: "conversation-2", title: "新的对话 2" };
    const repository = repositoryWith({
      createConversation: vi.fn(async () => nextConversation),
      putMessage: vi.fn(async () => {
        writeCount += 1;
        if (writeCount === 1) await firstWrite.promise;
      }),
    });
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("后台完成");
      return { truncated: false };
    });
    const onRunEvent = vi.fn();
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1", "new-greeting"),
        repository,
        streamChat: stream,
        onRunEvent,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let sendPromise: Promise<unknown> = Promise.resolve();
    act(() => {
      sendPromise = result.current.send("切走以后也要继续");
    });
    await waitFor(() => expect(result.current.phase).toBe("streaming"));
    expect(result.current.runningConversations.get(conversation.id)).toBe("streaming");

    await act(async () => {
      await result.current.newConversation();
    });
    // 新会话立即可用，原会话的运行没有被停止
    expect(result.current.activeConversation?.id).toBe(nextConversation.id);
    expect(result.current.phase).toBe("idle");
    expect(result.current.runningConversations.has(conversation.id)).toBe(true);

    firstWrite.resolve();
    await act(async () => {
      await sendPromise;
    });

    expect(stream.mock.calls.filter(([request]) => request.mode === undefined)).toHaveLength(1);
    expect(result.current.messages).toEqual([]);
    expect(result.current.runningConversations.size).toBe(0);
    expect(onRunEvent).toHaveBeenCalledExactlyOnceWith({ conversationId: conversation.id, kind: "complete", foreground: false });
    const writes = vi.mocked(repository.putMessage).mock.calls.map(([message]) => message);
    expect(writes.filter((message) => message.conversationId === nextConversation.id)).toHaveLength(0);
    expect(writes.at(-1)).toEqual(
      expect.objectContaining({ conversationId: conversation.id, id: "assistant-1", status: "complete", text: "后台完成" }),
    );
  });

  it("新对话还在创建时提交的内容发到新对话里，原会话不受影响", async () => {
    const created = deferred<Conversation>();
    const next = { ...conversation, id: "conversation-2", title: "新的对话 2" };
    const repository = repositoryWith({ createConversation: vi.fn(() => created.promise) });
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("好的");
      return { truncated: false };
    });
    const { result } = renderHook(() => useChatController({ id: ids("user-1", "assistant-1"), repository, streamChat: stream }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => {
      const creating = result.current.newConversation();
      const again = result.current.newConversation();
      const sending = result.current.send("给新对话的问题");
      created.resolve(next);
      await Promise.all([creating, again, sending]);
    });

    expect(repository.createConversation).toHaveBeenCalledOnce();
    expect(result.current.activeConversation?.id).toBe(next.id);
    expect(result.current.messages.map((message) => message.text)).toEqual(["给新对话的问题", "好的"]);
    const writes = vi.mocked(repository.putMessage).mock.calls.map(([message]) => message.conversationId);
    expect(new Set(writes)).toEqual(new Set([next.id]));
  });

  it("新对话没能建成时，等着发给它的内容不会落到原来的会话", async () => {
    const created = deferred<Conversation>();
    const repository = repositoryWith({ createConversation: vi.fn(() => created.promise) });
    const stream = vi.fn<StreamChatFunction>();
    const { result } = renderHook(() => useChatController({ id: ids("user-1", "assistant-1"), repository, streamChat: stream }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => {
      const creating = result.current.newConversation();
      const sending = result.current.send("给新对话的问题");
      const supplementing = result.current.supplement("给新对话的补充");
      created.reject(new Error("事务中止"));
      await creating;
      expect(await sending).toBe(false);
      expect(await supplementing).toBe("unavailable");
    });

    expect(result.current).toMatchObject({ errorCode: "STORAGE_ERROR", phase: "error" });
    expect(result.current.activeConversation?.id).toBe(conversation.id);
    expect(result.current.messages.map((message) => message.text)).not.toContain("给新对话的问题");
    expect(repository.putMessage).not.toHaveBeenCalled();
    expect(stream).not.toHaveBeenCalled();
  });

  it("新对话还在创建时添加的图片随消息发出，原会话的图片不带过去", async () => {
    const created = deferred<Conversation>();
    const repository = repositoryWith({ createConversation: vi.fn(() => created.promise) });
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("好的");
      return { truncated: false };
    });
    const image: StoredImage = { id: "image-1", conversationId: conversation.id, blob: new Blob(["图"], { type: "image/jpeg" }), height: 1, mimeType: "image/jpeg", width: 1 };
    const { result } = renderHook(() => useChatController({ id: ids("user-1", "assistant-1"), repository, streamChat: stream }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    act(() => result.current.setPendingImage({ ...image, id: "旧会话的图片" }));
    await act(async () => {
      const creating = result.current.newConversation();
      result.current.setPendingImage(image);
      const sending = result.current.send("看看这张图");
      created.resolve({ ...conversation, id: "conversation-2" });
      await creating;
      expect(await sending).toBe(true);
    });

    expect(repository.putImage).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ id: "image-1", conversationId: "conversation-2" }));
    expect(result.current.messages.map((message) => message.text)).toEqual(["看看这张图", "好的"]);
    expect(result.current.pendingImage).toBeUndefined();
  });

  it("reattaches live progress when switching back to a running conversation", async () => {
    const otherConversation = { ...conversation, id: "conversation-2", title: "另一段对话" };
    const finish = deferred<StreamChatResult>();
    let streamOptions: StreamChatOptions | undefined;
    const repository = repositoryWith({
      getConversation: vi.fn(async (id: string) => (id === otherConversation.id ? otherConversation : conversation)),
      listMessages: vi.fn(async () => []),
    });
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      streamOptions = options;
      options.onDelta("第一段");
      return finish.promise;
    });
    const { result } = renderHook(() =>
      useChatController({ id: ids("user-1", "assistant-1"), repository, streamChat: stream }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    act(() => {
      void result.current.send("跑个长任务");
    });
    await waitFor(() => expect(stream).toHaveBeenCalled());

    await act(async () => {
      await result.current.selectConversation(otherConversation.id);
    });
    expect(result.current.activeConversation?.id).toBe(otherConversation.id);
    // 后台增量与权限请求不会串进当前会话
    act(() => {
      streamOptions?.onDelta("第二段");
      streamOptions?.onPermissionRequest?.({ requestId: "req-1", toolName: "run_command", arguments: {} });
    });
    expect(result.current.messages).toEqual([]);
    expect(result.current.pendingPermission).toBeUndefined();
    expect(result.current.runningConversations.get(conversation.id)).toBe("approval");

    await act(async () => {
      await result.current.selectConversation(conversation.id);
    });
    expect(result.current.phase).toBe("streaming");
    expect(result.current.messages.at(-1)).toEqual(
      expect.objectContaining({ id: "assistant-1", status: "streaming", text: "第一段第二段" }),
    );
    expect(result.current.pendingPermission).toEqual(expect.objectContaining({ requestId: "req-1" }));

    await act(async () => {
      streamOptions?.onPermissionResolved?.({ requestId: "req-1", approved: true });
      streamOptions?.onDelta("第三段");
      finish.resolve({ truncated: false });
      await finish.promise;
    });
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    expect(result.current.messages.at(-1)).toEqual(
      expect.objectContaining({ id: "assistant-1", status: "complete", text: "第一段第二段第三段" }),
    );
  });

  it("keeps request history within both the 20-message and 24000-character limits", async () => {
    const longHistory: ChatMessage[] = Array.from({ length: 20 }, (_, index) => ({
      conversationId: conversation.id,
      createdAt: 20 + index,
      id: `history-${index}`,
      role: index % 2 === 0 ? "user" : "assistant",
      status: "complete",
      text: "界".repeat(4_000),
    }));
    const repository = repositoryWith({ listMessages: vi.fn(async () => longHistory) });
    const stream = vi.fn<StreamChatFunction>(async () => ({ truncated: false }));
    const { result } = renderHook(() =>
      useChatController({ id: ids("user-1", "assistant-1"), repository, streamChat: stream }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("次"));

    const compressionRequest = stream.mock.calls[0]?.[0];
    expect(compressionRequest?.mode).toBe("summary");
    expect(compressionRequest?.messages.length).toBeLessThanOrEqual(20);
    expect(
      compressionRequest?.messages.reduce((total, message) => total + [...message.text].length, 0),
    ).toBeLessThanOrEqual(24_000);
    expect(compressionRequest?.messages.at(-1)?.role).toBe("user");

    const chatRequest = stream.mock.calls[1]?.[0];
    expect(chatRequest?.messages.length).toBeLessThanOrEqual(20);
    expect(
      chatRequest?.messages.reduce((total, message) => total + [...message.text].length, 0),
    ).toBeLessThanOrEqual(24_000);
    expect(chatRequest?.messages.at(-1)).toEqual({ role: "user", text: "次" });
  });

  it("compresses context non-destructively and injects memory on subsequent turns", async () => {
    const messages: ChatMessage[] = [
      { conversationId: conversation.id, createdAt: 1, id: "u1", role: "user", text: "我喜欢草莓大福", status: "complete" },
      { conversationId: conversation.id, createdAt: 2, id: "a1", role: "assistant", text: "记住了~", status: "complete" },
      { conversationId: conversation.id, createdAt: 3, id: "u2", role: "user", text: "明天去涉谷逛街", status: "complete" },
      { conversationId: conversation.id, createdAt: 4, id: "a2", role: "assistant", text: "好呀！", status: "complete" },
    ];
    const repository = repositoryWith({ listMessages: vi.fn(async () => messages) });
    const stream = vi.fn<StreamChatFunction>()
      .mockImplementationOnce(async (_request, options) => {
        options.onDelta("用户喜欢草莓大福，两人约定明天去涉谷。");
        return { truncated: false };
      })
      .mockImplementationOnce(async (_request, options) => {
        options.onDelta("涉谷见~");
        return { truncated: false };
      });

    const { result } = renderHook(() =>
      useChatController({ id: ids("user-new", "assistant-new"), repository, streamChat: stream }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let compressSuccess = false;
    await act(async () => {
      compressSuccess = await result.current.compressConversation();
    });

    expect(compressSuccess).toBe(true);
    // Messages must NOT be destroyed!
    expect(result.current.messages).toHaveLength(4);
    expect(result.current.activeConversation?.summary).toBe("用户喜欢草莓大福，两人约定明天去涉谷。");
    // 增量压缩：边界推进到最后一条纳入摘要的消息
    expect(result.current.activeConversation?.compressedUpTo).toBe(4);
    expect(result.current.activeConversation?.compressedUpToId).toBe("a2");
    expect(repository.updateConversationSummary).toHaveBeenCalledWith(
      conversation.id,
      "用户喜欢草莓大福，两人约定明天去涉谷。",
      expect.any(Number),
      4,
      "a2",
    );
    // 模型未按区块格式输出时不写用户画像
    expect(repository.updateUserMemory).not.toHaveBeenCalled();

    // Now send another message, verify summary is injected in request turns
    await act(async () => result.current.send("天气怎么样？"));

    const chatRequest = stream.mock.calls[1]?.[0];
    expect(chatRequest?.messages[0]).toEqual({
      role: "user",
      text: expect.stringContaining("用户喜欢草莓大福，两人约定明天去涉谷。"),
    });
    expect(chatRequest?.messages[1]).toEqual({
      role: "assistant",
      text: "（已记住我们之前的对话与经历，继续交流~）",
    });
    expect(chatRequest?.messages.at(-1)).toEqual({
      role: "user",
      text: "天气怎么样？",
    });
  });

  it("compresses incrementally: only messages after the boundary are re-summarized", async () => {
    const compressedConversation: Conversation = {
      ...conversation,
      compressedUpTo: 4,
      summary: "旧记忆：用户喜欢草莓大福。",
    };
    const oldMessages: ChatMessage[] = [
      { conversationId: conversation.id, createdAt: 1, id: "u1", role: "user", text: "旧消息一", status: "complete" },
      { conversationId: conversation.id, createdAt: 2, id: "a1", role: "assistant", text: "旧回复一", status: "complete" },
      { conversationId: conversation.id, createdAt: 3, id: "u2", role: "user", text: "旧消息二", status: "complete" },
      { conversationId: conversation.id, createdAt: 4, id: "a2", role: "assistant", text: "旧回复二", status: "complete" },
    ];
    const newMessages: ChatMessage[] = [
      { conversationId: conversation.id, createdAt: 5, id: "u3", role: "user", text: "新消息一", status: "complete" },
      { conversationId: conversation.id, createdAt: 6, id: "a3", role: "assistant", text: "新回复一", status: "complete" },
    ];
    const repository = repositoryWith({
      getConversation: vi.fn(async () => compressedConversation),
      getUserMemory: vi.fn(async () => "彩叶喜欢草莓大福"),
      listConversations: vi.fn(async () => [compressedConversation]),
      listMessages: vi.fn(async () => [...oldMessages, ...newMessages]),
    });
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta(
        "<conversation_memory>合并后的完整记忆</conversation_memory>\n<user_profile>彩叶喜欢草莓大福，最近想去涉谷</user_profile>",
      );
      return { truncated: false };
    });

    const { result } = renderHook(() =>
      useChatController({ id: ids("user-new", "assistant-new"), repository, streamChat: stream }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let compressSuccess = false;
    await act(async () => {
      compressSuccess = await result.current.compressConversation();
    });

    expect(compressSuccess).toBe(true);
    const compressionRequest = stream.mock.calls[0]?.[0];
    expect(compressionRequest?.mode).toBe("summary");
    const compressionTexts = compressionRequest?.messages.map((message) => message.text) ?? [];
    // 旧摘要与现有用户画像作为前缀注入
    expect(compressionTexts.some((text) => text.includes("旧记忆：用户喜欢草莓大福。"))).toBe(true);
    expect(compressionTexts.some((text) => text.includes("彩叶喜欢草莓大福"))).toBe(true);
    // 已压缩区间不再重复发送
    expect(compressionTexts.some((text) => text.includes("旧消息一"))).toBe(false);
    expect(compressionTexts.some((text) => text.includes("旧回复二"))).toBe(false);
    // 压缩边界之后的新消息参与合并
    expect(compressionTexts.some((text) => text.includes("新消息一"))).toBe(true);
    expect(compressionTexts.some((text) => text.includes("新回复一"))).toBe(true);

    // 双区块解析：会话记忆与用户画像分别落库
    expect(repository.updateConversationSummary).toHaveBeenCalledWith(
      conversation.id,
      "合并后的完整记忆",
      expect.any(Number),
      6,
      "a3",
    );
    expect(repository.updateUserMemory).toHaveBeenCalledWith("彩叶喜欢草莓大福，最近想去涉谷");
    expect(result.current.activeConversation?.compressedUpTo).toBe(6);
    expect(result.current.activeConversation?.compressedUpToId).toBe("a3");
    expect(result.current.userMemory).toBe("彩叶喜欢草莓大福，最近想去涉谷");

    // 后续请求：长期记忆 + 摘要前缀，且已压缩消息不重复进入历史
    await act(async () => result.current.send("继续聊"));
    const chatRequest = stream.mock.calls[1]?.[0];
    const chatTexts = chatRequest?.messages.map((message) => message.text) ?? [];
    expect(chatTexts.some((text) => text.includes("【关于彩叶的长期记忆"))).toBe(true);
    expect(chatTexts.some((text) => text.includes("彩叶喜欢草莓大福，最近想去涉谷"))).toBe(true);
    expect(chatTexts.some((text) => text.includes("【前情提要"))).toBe(true);
    expect(chatTexts.some((text) => text.includes("旧消息一"))).toBe(false);
    expect(chatRequest?.messages.at(-1)).toEqual({ role: "user", text: "继续聊" });
  });

  it("preserves toolSteps execution records and engineering snapshot during compression", async () => {
    const conversation: Conversation = {
      id: "conv-tools-compress",
      title: "工程排查",
      locale: "zh-CN",
      createdAt: 1,
      updatedAt: 3,
      workspace: "D:/repo",
    };
    const storedMessages: ChatMessage[] = [
      {
        id: "u1",
        conversationId: conversation.id,
        role: "user",
        text: "请修复 router.ts 的类型报错并检查",
        createdAt: 1,
        status: "complete",
      },
      {
        id: "a1",
        conversationId: conversation.id,
        role: "assistant",
        text: "",
        createdAt: 2,
        status: "complete",
        toolSteps: [
          {
            id: "t1",
            name: "edit_file",
            argumentsJson: JSON.stringify({ path: "src/router.ts", old_string: "a", new_string: "b" }),
            result: { output: "updated", isError: false, durationMs: 10 },
          },
          {
            id: "t2",
            name: "run_command",
            argumentsJson: JSON.stringify({ command: "npm run typecheck" }),
            result: {
              output: "error TS2322",
              isError: true,
              durationMs: 40,
              command: {
                executionId: "c1",
                command: "npm run typecheck",
                cwd: "D:/repo",
                exitCode: 1,
                durationMs: 40,
                endReason: "exited",
                exitConfirmed: true,
                outputBytes: 12,
                truncated: false,
              },
            },
          },
        ],
      },
    ];
    const repository = repositoryWith({
      listConversations: vi.fn(async () => [conversation]),
      listMessages: vi.fn(async () => storedMessages),
    });
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("<conversation_memory>已修改 router.ts，typecheck 仍报错。</conversation_memory>");
      return { truncated: false };
    });

    const { result } = renderHook(() => useChatController({ repository, streamChat: stream }));
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let success = false;
    await act(async () => {
      success = await result.current.compressConversation();
    });

    expect(success).toBe(true);
    const summaryRequest = stream.mock.calls[0]?.[0];
    const serializedTexts = summaryRequest?.messages.map((m) => m.text).join("\n") ?? "";
    expect(serializedTexts).toContain("edit_file (src/router.ts) [完成]");
    expect(serializedTexts).toContain("run_command (npm run typecheck) [失败(exit=1)]");
    expect(result.current.activeConversation?.summary).toContain("已修改 router.ts，typecheck 仍报错。");
    expect(result.current.activeConversation?.summary).toContain("【工具与工程状态快照】");
    expect(result.current.activeConversation?.summary).toContain("src/router.ts [完成]");
  });

  it("loads persisted user memory and injects it into new conversations (cold start)", async () => {
    const repository = repositoryWith({
      getUserMemory: vi.fn(async () => "彩叶的名字是酒寄彩叶，喜欢草莓大福"),
      listConversations: vi.fn(async () => []),
      listMessages: vi.fn(async () => []),
    });
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("好呀~");
      return { truncated: false };
    });

    const { result } = renderHook(() =>
      useChatController({ id: ids("user-1", "assistant-1"), repository, streamChat: stream }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    expect(result.current.userMemory).toBe("彩叶的名字是酒寄彩叶，喜欢草莓大福");

    await act(async () => result.current.send("你好"));

    const chatRequest = stream.mock.calls[0]?.[0];
    expect(chatRequest?.messages[0]).toEqual({
      role: "user",
      text: expect.stringContaining("【关于彩叶的长期记忆"),
    });
    expect(chatRequest?.messages[0]?.text).toContain("彩叶的名字是酒寄彩叶，喜欢草莓大福");
    expect(chatRequest?.messages[1]).toEqual({
      role: "assistant",
      text: "（关于彩叶的事情，我一直都记得哦~）",
    });
  });

  it("keeps username local only and does not override nickname in chat request", async () => {
    saveLocalUserSettings({ username: "小彩叶" });
    try {
      const repository = repositoryWith({
        listConversations: vi.fn(async () => []),
        listMessages: vi.fn(async () => []),
      });
      const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
        options.onDelta("了解啦~");
        return { truncated: false };
      });

      const { result } = renderHook(() =>
        useChatController({ id: ids("user-1", "assistant-1"), repository, streamChat: stream }),
      );
      await waitFor(() => expect(result.current.phase).toBe("idle"));

      await act(async () => result.current.send("出击！"));

      const chatRequest = stream.mock.calls[0]?.[0];
      const identityUserMsg = chatRequest?.messages.find((m) => m.text.includes("【用户的名字】"));
      expect(identityUserMsg).toBeUndefined();
    } finally {
      resetLocalUserSettings();
    }
  });

  it("updates user memory through the controller and reflects the change", async () => {
    const repository = repositoryWith();
    const { result } = renderHook(() =>
      useChatController({ id: ids(), repository, streamChat: vi.fn<StreamChatFunction>() }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let saved = false;
    await act(async () => {
      saved = await result.current.updateUserMemory("  彩叶喜欢猫  ");
    });

    expect(saved).toBe(true);
    expect(repository.updateUserMemory).toHaveBeenCalledWith("彩叶喜欢猫");
    expect(result.current.userMemory).toBe("彩叶喜欢猫");
  });

  it("prepends active skill instructions as the leading request messages", async () => {
    const repository = repositoryWith();
    const stream = vi.fn<StreamChatFunction>(async () => ({ truncated: false }));

    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        repository,
        streamChat: stream,
        activeSkills: [
          {
            id: "humanizer",
            name: "Humanizer",
            description: "去除文本中的 AI 味",
            content: "# Humanizer\n四层自检体系：L1 硬性规则零容忍。",
          },
        ],
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("帮我改写这段话"));

    const chatRequest = stream.mock.calls[0]?.[0];
    expect(chatRequest?.messages[0]).toEqual({
      role: "user",
      text: expect.stringContaining("【技能指令 / Skill Instructions】"),
    });
    expect(chatRequest?.messages[0]?.text).toContain("L1 硬性规则零容忍。");
    expect(chatRequest?.messages[1]).toEqual({
      role: "assistant",
      text: "（已收到技能指令，将严格遵守执行）",
    });
    expect(chatRequest?.messages.at(-1)).toEqual({
      role: "user",
      text: "帮我改写这段话",
    });

    const lastMessage = result.current.messages.at(-1);
    expect(lastMessage?.role).toBe("assistant");
    expect(lastMessage?.skills).toEqual(["Humanizer"]);
  });

  it("sends webSearch flag when enabled and persists sources received before deltas", async () => {
    const repository = repositoryWith();
    const sources = [
      { title: "必应搜索结果一", url: "https://www.bing.com/" },
      { title: "必应搜索结果二", url: "https://cn.bing.com/" },
    ];
    const stream = vi.fn<StreamChatFunction>(async (request, options) => {
      expect(request.webSearch).toBe(true);
      options.onSources?.(sources);
      options.onDelta("基于搜索的回复");
      return { truncated: false };
    });
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        repository,
        streamChat: stream,
        webSearchEnabled: true,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("今天上海天气怎么样"));

    const chatRequest = stream.mock.calls[0]?.[0];
    expect(chatRequest?.webSearch).toBe(true);
    expect(result.current.messages.at(-1)).toMatchObject({
      status: "complete",
      sources,
      text: "基于搜索的回复",
    });
    // 最终持久化的消息包含 sources
    expect(vi.mocked(repository.putMessage).mock.calls.at(-1)?.[0]).toMatchObject({
      id: "assistant-1",
      sources,
    });
  });

  it("omits the webSearch flag on summary compression requests even when enabled", async () => {
    const messages: ChatMessage[] = Array.from({ length: 20 }, (_, index) => ({
      conversationId: conversation.id,
      createdAt: 20 + index,
      id: `history-${index}`,
      role: index % 2 === 0 ? "user" : "assistant",
      status: "complete",
      text: `消息 ${index}`,
    }));
    const repository = repositoryWith({ listMessages: vi.fn(async () => messages) });
    const stream = vi.fn<StreamChatFunction>(async () => ({ truncated: false }));
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        repository,
        streamChat: stream,
        webSearchEnabled: true,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    // 触发 20 条上限 → 先压缩（summary）再聊天
    await act(async () => result.current.send("次"));

    const summaryRequest = stream.mock.calls[0]?.[0];
    expect(summaryRequest?.mode).toBe("summary");
    expect(summaryRequest?.webSearch).toBeUndefined();

    const chatRequest = stream.mock.calls[1]?.[0];
    expect(chatRequest?.mode).toBeUndefined();
    expect(chatRequest?.webSearch).toBe(true);
  });

  it("recovers an interrupted persisted assistant as stopped on startup", async () => {
    const interrupted: ChatMessage = {
      ...greeting,
      createdAt: 12,
      id: "interrupted",
      status: "streaming",
      text: "还没说完",
    };
    const repository = repositoryWith({
      listMessages: vi.fn(async () => [greeting, interrupted]),
    });
    const { result } = renderHook(() =>
      useChatController({ repository, streamChat: vi.fn<StreamChatFunction>() }),
    );

    await waitFor(() => expect(result.current.phase).toBe("idle"));

    expect(result.current.messages.at(-1)).toMatchObject({ id: "interrupted", status: "stopped" });
    expect(repository.putMessage).toHaveBeenCalledWith({ ...interrupted, status: "stopped" });
  });

  it("uses and synchronizes the selected latest conversation locale on startup", async () => {
    const japaneseConversation = { ...conversation, locale: "ja-JP" as const };
    const repository = repositoryWith({
      getLocale: vi.fn(async () => "zh-CN" as const),
      listConversations: vi.fn(async () => [japaneseConversation]),
    });
    const { result } = renderHook(() =>
      useChatController({ repository, streamChat: vi.fn<StreamChatFunction>() }),
    );

    await waitFor(() => expect(result.current.phase).toBe("idle"));

    expect(result.current.locale).toBe("ja-JP");
    expect(repository.setLocale).toHaveBeenCalledWith("ja-JP");
  });

  it("does not retry non-retryable request errors", async () => {
    const stream = vi.fn<StreamChatFunction>(async () => {
      throw new ChatClientError("INVALID_REQUEST");
    });
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1", "assistant-2"),
        repository: repositoryWith(),
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    await act(async () => result.current.send("测试"));

    await act(async () => result.current.retry());

    expect(stream).toHaveBeenCalledTimes(1);
  });

  it("preserves the user text when local image storage fails", async () => {
    const image: StoredImage = {
      blob: new Blob(["image"], { type: "image/jpeg" }),
      conversationId: conversation.id,
      height: 10,
      id: "image-1",
      mimeType: "image/jpeg",
      width: 10,
    };
    const repository = repositoryWith({
      putImage: vi.fn(async () => {
        throw new Error("storage full");
      }),
    });
    const stream = vi.fn<StreamChatFunction>();
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    act(() => result.current.setPendingImage(image));
    await act(async () => result.current.send("至少保留文字"));

    expect(repository.putMessage).toHaveBeenCalledWith(
      expect.objectContaining({ id: "user-1", role: "user", text: "至少保留文字" }),
    );
    expect(result.current).toMatchObject({ errorCode: "STORAGE_ERROR", phase: "error" });
    expect(stream).not.toHaveBeenCalled();
  });

  it("recalls the latest user message and following assistant message, updating repository", async () => {
    const repository = repositoryWith();
    const stream = vi.fn<StreamChatFunction>(async (_req, options) => {
      options.onDelta("回复内容");
      return { truncated: false };
    });
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("想要撤回的消息"));
    expect(result.current.messages).toHaveLength(3); // greeting, user-1, assistant-1

    let recalledData: unknown;
    await act(async () => {
      recalledData = await result.current.recall();
    });

    expect(recalledData).toEqual({
      imageId: undefined,
      text: "想要撤回的消息",
    });
    expect(result.current.messages).toEqual([greeting]);
    // 撤回 = 水位线定点删除（从被撤回的用户消息起），不再重写保留区
    const recalledCreatedAt = vi
      .mocked(repository.putMessage)
      .mock.calls.map(([message]) => message)
      .find((message) => message.role === "user")?.createdAt;
    expect(recalledCreatedAt).toBeGreaterThan(greeting.createdAt);
    expect(repository.deleteMessagesFrom).toHaveBeenCalledWith(
      conversation.id,
      recalledCreatedAt,
    );
  });

  it("aborts active streaming when recall is called", async () => {
    const repository = repositoryWith();
    let aborted = false;
    const stream = vi.fn<StreamChatFunction>(async (_req, options) => {
      options.onDelta("正在生成中...");
      return new Promise((_resolve, reject) => {
        options.signal?.addEventListener("abort", () => {
          aborted = true;
          reject(new DOMException("Aborted", "AbortError"));
        });
      });
    });
    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-1", "assistant-1"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let sendPromise: Promise<unknown> = Promise.resolve();
    act(() => {
      sendPromise = result.current.send("流式测试");
    });
    await waitFor(() => expect(result.current.messages.at(-1)?.text).toBe("正在生成中..."));

    await act(async () => {
      await result.current.recall();
      await sendPromise.catch(() => undefined);
    });

    expect(aborted).toBe(true);
    expect(result.current.messages).toEqual([greeting]);
    expect(result.current.phase).toBe("idle");
  });

  it("returns undefined and does nothing when there are no user messages to recall", async () => {
    const repository = repositoryWith();
    const { result } = renderHook(() =>
      useChatController({
        repository,
        streamChat: vi.fn(),
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let recalled: unknown;
    await act(async () => {
      recalled = await result.current.recall();
    });

    expect(recalled).toBeUndefined();
    expect(repository.replaceMessages).not.toHaveBeenCalled();
  });

  it("regenerates the latest assistant response based on preceding history", async () => {
    const repository = repositoryWith();
    let callCount = 0;
    const stream = vi.fn<StreamChatFunction>(async (_req, options) => {
      callCount += 1;
      options.onDelta(callCount === 1 ? "第一遍回复" : "重新生成后的回复");
      return { truncated: false };
    });
    const { result } = renderHook(() =>
      useChatController({
        autoAiTitle: false,
        id: ids("user-1", "assistant-1", "assistant-2"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("你好"));
    expect(result.current.messages).toHaveLength(3); // greeting, user-1, assistant-1
    expect(result.current.messages[2]?.text).toBe("第一遍回复");

    await act(async () => result.current.regenerate());
    expect(result.current.messages).toHaveLength(3); // greeting, user-1, assistant-2
    expect(result.current.messages[2]?.text).toBe("重新生成后的回复");
    expect(result.current.messages[2]?.id).toBe("assistant-2");
    expect(stream).toHaveBeenCalledTimes(2);
  });

  it("includes image data url when regenerating assistant response for an image user message", async () => {
    const image: StoredImage = {
      blob: new Blob(["image-content"], { type: "image/jpeg" }),
      conversationId: conversation.id,
      height: 10,
      id: "image-1",
      mimeType: "image/jpeg",
      width: 10,
    };
    let storedImage: StoredImage | undefined;
    const repository = repositoryWith({
      getImage: vi.fn(async (id: string) => (id === "image-1" ? storedImage : undefined)),
      putImage: vi.fn(async (img: StoredImage) => {
        storedImage = img;
      }),
    });
    const stream = vi.fn<StreamChatFunction>(async (_req, options) => {
      options.onDelta("回复");
      return { truncated: false };
    });
    const { result } = renderHook(() =>
      useChatController({
        autoAiTitle: false,
        id: ids("user-1", "assistant-1", "assistant-2"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    act(() => result.current.setPendingImage(image));
    await act(async () => result.current.send("看图"));

    expect(stream).toHaveBeenCalledTimes(1);
    expect(stream.mock.calls[0]?.[0].messages.at(-1)?.imageDataUrl).toBeDefined();

    await act(async () => result.current.regenerate());

    expect(stream).toHaveBeenCalledTimes(2);
    expect(stream.mock.calls[1]?.[0].messages.at(-1)?.imageDataUrl).toBeDefined();
  });

  it("resends earlier images with later turns so the model can look back at them", async () => {
    const image: StoredImage = {
      blob: new Blob(["image-content"], { type: "image/jpeg" }),
      conversationId: conversation.id,
      height: 10,
      id: "image-1",
      mimeType: "image/jpeg",
      width: 10,
    };
    let storedImage: StoredImage | undefined;
    const repository = repositoryWith({
      getImage: vi.fn(async (id: string) => (id === "image-1" ? storedImage : undefined)),
      putImage: vi.fn(async (img: StoredImage) => {
        storedImage = img;
      }),
    });
    const stream = vi.fn<StreamChatFunction>(async (_req, options) => {
      options.onDelta("回复");
      return { truncated: false };
    });
    const { result } = renderHook(() =>
      useChatController({
        autoAiTitle: false,
        id: ids("user-1", "assistant-1", "user-2", "assistant-2"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    act(() => result.current.setPendingImage(image));
    await act(async () => result.current.send(""));
    await act(async () => result.current.send("刚才那张图里有什么"));

    const messages = stream.mock.calls[1]?.[0].messages ?? [];
    expect(messages.find((message) => message.imageDataUrl !== undefined)).toMatchObject({ role: "user", text: "" });
    expect(messages.at(-1)).toMatchObject({ role: "user", text: "刚才那张图里有什么" });
    expect(messages.at(-1)?.imageDataUrl).toBeUndefined();
  });


  it("regenerates a specific assistant message by messageId and trims following messages", async () => {
    const repository = repositoryWith();
    let callCount = 0;
    const stream = vi.fn<StreamChatFunction>(async (_req, options) => {
      callCount += 1;
      options.onDelta(`回复 #${callCount}`);
      return { truncated: false };
    });
    const { result } = renderHook(() =>
      useChatController({
        autoAiTitle: false,
        id: ids("user-1", "assistant-1", "user-2", "assistant-2", "assistant-3"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => result.current.send("问题一"));
    await act(async () => result.current.send("问题二"));
    expect(result.current.messages).toHaveLength(5); // greeting, user-1, assistant-1, user-2, assistant-2

    // Regenerate from assistant-1
    await act(async () => result.current.regenerate("assistant-1"));
    expect(result.current.messages).toHaveLength(3); // greeting, user-1, assistant-3
    expect(result.current.messages[2]?.id).toBe("assistant-3");
    expect(result.current.messages[2]?.text).toBe("回复 #3");
    const saved = vi.mocked(repository.saveBranchState).mock.calls.at(-1);
    expect(saved?.[0].branches?.[0]?.messages.map((message) => message.id)).toEqual(["greeting-1", "user-1", "assistant-1", "user-2", "assistant-2"]);
    expect(saved?.[1].map((message) => message.id)).toEqual(["greeting-1", "user-1", "assistant-3"]);
  });

  it("aborts active compression when stop is called and returns to idle", async () => {
    const messages: ChatMessage[] = Array.from({ length: 20 }, (_, index) => ({
      conversationId: conversation.id,
      createdAt: 20 + index,
      id: `history-${index}`,
      role: index % 2 === 0 ? "user" : "assistant",
      status: "complete",
      text: `消息 ${index}`,
    }));
    const repository = repositoryWith({ listMessages: vi.fn(async () => messages) });
    let compressionSignal: AbortSignal | undefined;
    const stream = vi.fn<StreamChatFunction>(async (request, options) => {
      if (request.mode === "summary") {
        compressionSignal = options.signal;
        options.onDelta("压缩中...");
        return new Promise((_resolve, reject) => {
          options.signal?.addEventListener("abort", () => {
            reject(new DOMException("Aborted", "AbortError"));
          });
        });
      }
      return { truncated: false };
    });

    const { result } = renderHook(() =>
      useChatController({
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let compressPromise: Promise<boolean> = Promise.resolve(false);
    act(() => {
      compressPromise = result.current.compressConversation();
    });
    await waitFor(() => expect(result.current.phase).toBe("compressing"));
    expect(compressionSignal).toBeDefined();

    await act(async () => {
      await result.current.stop();
      await compressPromise;
    });

    expect(compressionSignal?.aborted).toBe(true);
    expect(result.current.phase).toBe("idle");
    expect(repository.updateConversationSummary).not.toHaveBeenCalled();
  });

  it("finishes a send in the background when the conversation is switched during compression", async () => {
    const messages: ChatMessage[] = Array.from({ length: 20 }, (_, index) => ({
      conversationId: conversation.id,
      createdAt: 20 + index,
      id: `history-${index}`,
      role: index % 2 === 0 ? "user" : "assistant",
      status: "complete",
      text: `消息 ${index}`,
    }));
    const nextConversation = { ...conversation, id: "conversation-2", title: "新的对话 2" };
    const repository = repositoryWith({
      createConversation: vi.fn(async () => nextConversation),
      listMessages: vi.fn(async () => messages),
    });

    const compressionDeferred = deferred<StreamChatResult>();
    const stream = vi.fn<StreamChatFunction>(async (request, options) => {
      if (request.mode === "summary") {
        options.signal?.addEventListener("abort", () => {
          compressionDeferred.reject(new DOMException("Aborted", "AbortError"));
        });
        return compressionDeferred.promise;
      }
      return { truncated: false };
    });

    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-new", "assistant-new"),
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let sendPromise: Promise<unknown> = Promise.resolve();
    act(() => {
      sendPromise = result.current.send("新发送的消息");
    });
    await waitFor(() => expect(result.current.phase).toBe("compressing"));

    // 压缩进行中用户新建会话：压缩与发送转入后台完成，消息只写回原会话
    await act(async () => {
      await result.current.newConversation();
    });
    expect(result.current.activeConversation?.id).toBe(nextConversation.id);
    await act(async () => {
      compressionDeferred.resolve({ truncated: false });
      await sendPromise.catch(() => undefined);
    });

    expect(result.current.activeConversation?.id).toBe(nextConversation.id);
    expect(result.current.messages).toEqual([]);
    const putCalls = vi.mocked(repository.putMessage).mock.calls.map(([msg]) => msg);
    expect(putCalls.filter((m) => m.conversationId === nextConversation.id)).toHaveLength(0);
    expect(putCalls).toEqual(
      expect.arrayContaining([expect.objectContaining({ conversationId: conversation.id, id: "user-new", text: "新发送的消息" })]),
    );
  });

  it("accumulates thought deltas and records provider/model snapshot, usage and latencyMs", async () => {
    const repository = repositoryWith();
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onThought?.("思考中...");
      options.onThought?.("继续思考...");
      options.onDelta("这是最终回复");
      return {
        truncated: false,
        usage: { promptTokens: 50, completionTokens: 20, totalTokens: 70 },
      };
    });

    const { result } = renderHook(() =>
      useChatController({
        activeLlmConfig: { apiKey: "sk-test-12345678901234567890", model: "claude-sonnet-5", provider: "claude" },
        id: ids("user-1", "assistant-1"),
        now: () => 1000,
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => {
      await result.current.send("你好");
    });

    const assistantMsg = result.current.messages.find((m) => m.id === "assistant-1");
    expect(assistantMsg).toBeDefined();
    expect(assistantMsg?.text).toBe("这是最终回复");
    expect(assistantMsg?.thought).toBe("思考中...继续思考...");
    expect(assistantMsg?.provider).toBe("claude");
    expect(assistantMsg?.model).toBe("claude-sonnet-5");
    expect(assistantMsg?.usage).toEqual({ promptTokens: 50, completionTokens: 20, totalTokens: 70 });
    expect(typeof assistantMsg?.latencyMs).toBe("number");
  });

  it("sends the custom model protocol options with a custom endpoint", async () => {
    const repository = repositoryWith();
    const stream = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("好的");
      return { truncated: false };
    });

    const { result } = renderHook(() =>
      useChatController({
        activeLlmConfig: {
          apiKey: "sk-test-12345678901234567890",
          model: "relay-model",
          provider: "openai",
          baseUrl: "https://relay.example.com/v1",
          custom: { apiFormat: "anthropic_messages", displayName: "中转", maxToolRounds: 20, temperature: 0.3 },
        },
        id: ids("user-1", "assistant-1"),
        now: () => 1000,
        repository,
        streamChat: stream,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => {
      await result.current.send("你好");
    });

    // 展示名与轮数等界面专用设置不随请求下发
    expect(stream.mock.calls[0]?.[0]).toMatchObject({
      baseUrl: "https://relay.example.com/v1",
      customModel: { apiFormat: "anthropic_messages", temperature: 0.3 },
    });
    expect(stream.mock.calls[0]?.[0].customModel).not.toHaveProperty("displayName");
  });

  it("windows initial history and loads earlier pages on demand with an exclusive boundary", async () => {
    // 60 条历史（createdAt 10..69）：初始窗口应只保留最近 50 条，更早 10 条经上翻加载
    const pool: ChatMessage[] = Array.from({ length: 60 }, (_, index) => ({
      conversationId: conversation.id,
      createdAt: 10 + index,
      id: `history-${index}`,
      role: index % 2 === 0 ? "user" : "assistant",
      status: "complete",
      text: `历史 ${index}`,
    }));
    const repository = repositoryWith({
      listMessages: vi.fn(
        async (
          conversationId: string,
          options?: { beforeCreatedAt?: number; limit?: number },
        ) => {
          const all = pool
            .filter((message) => message.conversationId === conversationId)
            .sort((left, right) => left.createdAt - right.createdAt);
          // 先提取上界到局部常量：属性收窄不会跨闭包保留
          const before = options?.beforeCreatedAt;
          const bounded =
            before === undefined ? all : all.filter((message) => message.createdAt < before);
          if (options?.limit === undefined || bounded.length <= options.limit) {
            return bounded;
          }
          // 与真实仓库一致：带 limit 时返回区间内最靠近上界的 N 条（升序）
          return bounded.slice(bounded.length - options.limit);
        },
      ),
    });

    const { result } = renderHook(() =>
      useChatController({
        id: ids("unused-user", "unused-assistant"),
        repository,
        streamChat: vi.fn<StreamChatFunction>(),
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    // 初载：窗口 50 + 探测 1
    expect(vi.mocked(repository.listMessages).mock.calls[0]).toEqual([
      conversation.id,
      { limit: 51 },
    ]);
    expect(result.current.messages).toHaveLength(50);
    expect(result.current.messages[0]?.createdAt).toBe(20);
    expect(result.current.messages.at(-1)?.createdAt).toBe(69);
    expect(result.current.hasMoreHistory).toBe(true);

    // 上翻：排他上界 = 当前窗口最早一条（20），应取回 10..19 共 10 条
    await act(async () => {
      await result.current.loadEarlier();
    });
    expect(
      vi.mocked(repository.listMessages).mock.calls.at(-1),
    ).toEqual([conversation.id, { beforeCreatedAt: 20, limit: 30 }]);
    expect(result.current.messages).toHaveLength(60);
    expect(result.current.messages[0]?.createdAt).toBe(10);
    const loadedIds = result.current.messages.map((message) => message.id);
    expect(new Set(loadedIds).size).toBe(loadedIds.length);

    // 再上翻：区间为空时不触发重渲染，标志保持不变
    const before = result.current.messages;
    await act(async () => {
      await result.current.loadEarlier();
    });
    expect(result.current.messages).toBe(before);
    expect(result.current.hasMoreHistory).toBe(true);
  });

  it("clears hasMoreHistory when switching to a conversation without earlier history", async () => {
    const shortConversation = { ...conversation, id: "conversation-short" };
    const shortMessage: ChatMessage = {
      conversationId: shortConversation.id,
      createdAt: 100,
      id: "only-1",
      role: "user",
      status: "complete",
      text: "唯一一条",
    };
    const pool: ChatMessage[] = Array.from({ length: 60 }, (_, index) => ({
      conversationId: conversation.id,
      createdAt: 10 + index,
      id: `history-${index}`,
      role: index % 2 === 0 ? "user" : "assistant",
      status: "complete",
      text: `历史 ${index}`,
    }));
    const repository = repositoryWith({
      getConversation: vi.fn(async (id: string) =>
        id === conversation.id ? conversation : id === shortConversation.id ? shortConversation : undefined,
      ),
      listMessages: vi.fn(async (conversationId: string) =>
        conversationId === shortConversation.id
          ? [shortMessage]
          : pool.filter((message) => message.conversationId === conversationId),
      ),
    });

    const { result } = renderHook(() =>
      useChatController({
        id: ids("unused-user", "unused-assistant"),
        repository,
        streamChat: vi.fn<StreamChatFunction>(),
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    expect(result.current.hasMoreHistory).toBe(true);

    await act(async () => {
      await result.current.selectConversation(shortConversation.id);
    });
    expect(result.current.activeConversation?.id).toBe(shortConversation.id);
    expect(result.current.messages).toEqual([shortMessage]);
    // 标志以“字段缺席”方式清除（undefined），避免残留上一会话的 true
    expect(result.current.hasMoreHistory).toBeUndefined();
  });

  it("formats client timestamps localized to Chinese and Japanese", () => {
    // 2026-08-27 11:09:37 (Thursday / 木曜日)
    // Note: Date constructor with UTC or local
    const sampleDate = new Date(2026, 7, 27, 11, 9, 37);
    const zh = formatClientTimestamp(sampleDate.getTime(), "zh-CN");
    expect(zh).toBe("2026-08-27 11:09:37 星期四");

    const ja = formatClientTimestamp(sampleDate.getTime(), "ja-JP");
    expect(ja).toBe("2026-08-27 11:09:37 木曜日");
  });

  it("passes formatted currentTime when sending messages via streamChat", async () => {
    const streamChat = vi.fn<StreamChatFunction>(async (_req, options) => {
      options.onDelta("收到！");
      return { truncated: false };
    });
    const fixedNow = new Date(2026, 7, 27, 11, 9, 37).getTime();

    const { result } = renderHook(() =>
      useChatController({
        id: () => "msg-1",
        now: () => fixedNow,
        repository: repositoryWith(),
        streamChat,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => {
      await result.current.send("你好");
    });

    expect(streamChat).toHaveBeenCalledWith(
      expect.objectContaining({
        currentTime: "2026-08-27 11:09:37 星期四",
        locale: "zh-CN",
      }),
      expect.anything(),
    );
  });

  it("does not create a new conversation when the active conversation is already empty", async () => {
    const emptyConv: Conversation = {
      createdAt: 10,
      id: "empty-conv",
      locale: "zh-CN",
      title: "新的对话",
      updatedAt: 10,
    };
    const repository = repositoryWith({
      createConversation: vi.fn(),
      getConversation: vi.fn(async (id: string) => (id === "empty-conv" ? emptyConv : undefined)),
      listConversations: vi.fn(async () => [emptyConv]),
      listMessages: vi.fn(async () => []),
    });
    const { result } = renderHook(() =>
      useChatController({
        id: () => "msg-1",
        repository,
        streamChat: vi.fn(),
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    expect(result.current.activeConversation?.id).toBe("empty-conv");
    expect(result.current.messages).toHaveLength(0);

    await act(async () => {
      await result.current.newConversation();
    });

    expect(repository.createConversation).not.toHaveBeenCalled();
    expect(result.current.activeConversation?.id).toBe("empty-conv");
  });

  it("reuses existing blank conversation instead of creating another one", async () => {
    const blankConv: Conversation = {
      createdAt: 10,
      id: "blank-conv",
      locale: "zh-CN",
      title: "新的对话",
      updatedAt: 10,
    };
    const activeConv: Conversation = {
      createdAt: 20,
      id: "active-conv",
      locale: "zh-CN",
      title: "已有会话",
      updatedAt: 20,
    };
    const activeMessage: ChatMessage = {
      conversationId: "active-conv",
      createdAt: 21,
      id: "msg-active",
      role: "user",
      status: "complete",
      text: "已有内容",
    };

    const repository = repositoryWith({
      createConversation: vi.fn(),
      getConversation: vi.fn(async (id: string) => {
        if (id === "active-conv") return activeConv;
        if (id === "blank-conv") return blankConv;
        return undefined;
      }),
      listConversations: vi.fn(async () => [activeConv, blankConv]),
      listMessages: vi.fn(async (id: string) => {
        if (id === "active-conv") return [activeMessage];
        return [];
      }),
    });

    const { result } = renderHook(() =>
      useChatController({
        id: () => "msg-1",
        repository,
        streamChat: vi.fn(),
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    expect(result.current.activeConversation?.id).toBe("active-conv");

    await act(async () => {
      await result.current.newConversation();
    });

    expect(repository.createConversation).not.toHaveBeenCalled();
    expect(result.current.activeConversation?.id).toBe("blank-conv");
  });

  it("automatically renames conversation when completing the first turn if title is default", async () => {
    const repository = repositoryWith({
      listMessages: vi.fn(async () => []),
    });
    const onConversationUpdated = vi.fn();
    const streamChat = vi.fn(async (_req, opts) => {
      opts.onDelta?.("这是《Alice in Cradle》的社区专用启动器");
      return { model: "test-model", provider: "stepfun", truncated: false };
    });

    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-msg-1", "asst-msg-1"),
        now: () => 100,
        autoAiTitle: false,
        onConversationUpdated,
        repository,
        streamChat,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    expect(result.current.activeConversation?.title).toBe("新的对话");

    await act(async () => {
      await result.current.send("这是什么这个项目");
    });

    await waitFor(() => expect(result.current.phase).toBe("idle"));
    expect(repository.renameConversation).toHaveBeenCalledWith(conversation.id, "这是什么这个项目");
    expect(result.current.activeConversation?.title).toBe("这是什么这个项目");
    expect(onConversationUpdated).toHaveBeenCalled();
  });

  it("does not overwrite a custom conversation title upon completing a turn", async () => {
    const customConv: Conversation = {
      ...conversation,
      title: "我的专属探索",
    };
    const repository = repositoryWith({
      getConversation: vi.fn(async () => customConv),
      listConversations: vi.fn(async () => [customConv]),
      listMessages: vi.fn(async () => []),
    });
    const streamChat = vi.fn(async (_req, opts) => {
      opts.onDelta?.("收到！");
      return { model: "test-model", provider: "stepfun", truncated: false };
    });

    const { result } = renderHook(() =>
      useChatController({
        id: ids("user-msg-1", "asst-msg-1"),
        now: () => 100,
        repository,
        streamChat,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));
    expect(result.current.activeConversation?.title).toBe("我的专属探索");

    await act(async () => {
      await result.current.send("继续研究这个功能");
    });

    await waitFor(() => expect(result.current.phase).toBe("idle"));
    expect(repository.renameConversation).not.toHaveBeenCalled();
    expect(result.current.activeConversation?.title).toBe("我的专属探索");
  });

  it("supports manual renameConversation and notifies onConversationUpdated", async () => {
    const repository = repositoryWith();
    const onConversationUpdated = vi.fn();
    const { result } = renderHook(() =>
      useChatController({
        id: () => "msg-1",
        onConversationUpdated,
        repository,
        streamChat: vi.fn(),
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => {
      await result.current.renameConversation(conversation.id, "重命名的标题");
    });

    expect(repository.renameConversation).toHaveBeenCalledWith(conversation.id, "重命名的标题");
    expect(result.current.activeConversation?.title).toBe("重命名的标题");
    expect(onConversationUpdated).toHaveBeenCalled();
  });

  it("self-heals conversation title on startup if conversation already has messages and default title", async () => {
    const existingMessage: ChatMessage = {
      conversationId: conversation.id,
      createdAt: 12,
      id: "user-1",
      role: "user",
      status: "complete",
      text: "这是什么这个项目",
    };
    const repository = repositoryWith({
      listMessages: vi.fn(async () => [existingMessage]),
    });
    const { result } = renderHook(() =>
      useChatController({
        id: () => "msg-1",
        repository,
        streamChat: vi.fn(),
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    expect(result.current.activeConversation?.title).toBe("这是什么这个项目");
    expect(repository.renameConversation).toHaveBeenCalledWith(conversation.id, "这是什么这个项目");
  });

  it("automatically generates AI title after first turn and upgrades conversation title", async () => {
    const repository = repositoryWith();
    let titleStreamCalled = false;
    const streamChat = vi.fn(async (request, options) => {
      if (request.mode === "title") {
        titleStreamCalled = true;
        await new Promise((r) => setTimeout(r, 20));
        options.onDelta("《项目核心定位》");
        return { truncated: false };
      }
      options.onDelta("这是 Alice in Cradle 启动器。");
      return { truncated: false };
    });

    const { result } = renderHook(() =>
      useChatController({
        autoAiTitle: true,
        id: ids("user-1", "asst-1"),
        now: () => 100,
        repository,
        streamChat,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    await act(async () => {
      await result.current.send("这是什么这个项目？");
    });

    // 第一阶段：立刻变为启发式标题
    await waitFor(() => expect(result.current.activeConversation?.title).toBe("这是什么这个项目"));

    // 第二阶段：AI 标题异步返回并清洗后无缝升级
    await waitFor(() => expect(result.current.activeConversation?.title).toBe("项目核心定位"));
    expect(titleStreamCalled).toBe(true);
    expect(repository.renameConversation).toHaveBeenCalledWith(conversation.id, "项目核心定位");
  });

  it("supports manual generateAiTitle to fetch and clean title", async () => {
    const existingMessage: ChatMessage = {
      conversationId: conversation.id,
      createdAt: 10,
      id: "user-1",
      role: "user",
      status: "complete",
      text: "帮我用 React 编写一个星空画布组件",
    };
    const repository = repositoryWith({
      listMessages: vi.fn(async () => [existingMessage]),
    });
    const streamChat = vi.fn(async (request, options) => {
      if (request.mode === "title") {
        options.onDelta("标题：React 星空画布实现。");
        return { truncated: false };
      }
      return { truncated: false };
    });

    const { result } = renderHook(() =>
      useChatController({
        id: () => "msg-1",
        repository,
        streamChat,
      }),
    );
    await waitFor(() => expect(result.current.phase).toBe("idle"));

    let generated: string | undefined;
    await act(async () => {
      generated = await result.current.generateAiTitle(conversation.id);
    });

    expect(generated).toBe("React 星空画布实现");
  });
});
