import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { App, type AppServices } from "./App";
import type { StreamChatFunction } from "./app/use-chat-controller";
import { ConversationRepository } from "./data/conversation-repository";
import { YachiyoDatabase } from "./data/db";
import { copyFor } from "./i18n/messages";
import { notifyRun } from "./services/run-notices";

vi.mock("./services/run-notices", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./services/run-notices")>()),
  notifyRun: vi.fn(async () => undefined),
}));

describe("App", () => {
  beforeEach(() => {
    vi.mocked(notifyRun).mockClear();
  });

  it("renders the Yachiyo application landmark", () => {
    render(<App />);
    expect(screen.getByRole("main", { name: "Yachiyo Chat" })).toBeInTheDocument();
  });

  it("第一次任务还没有标题时，通知用提问内容称呼它；用户停止的任务不通知", async () => {
    const copy = copyFor("zh-CN");
    const streamChat = vi.fn<StreamChatFunction>(async (_request, options) => {
      options.onDelta("好的");
      return { truncated: false };
    });
    const services: AppServices = {
      repository: new ConversationRepository(new YachiyoDatabase()),
      session: { check: async () => true, authenticate: async () => undefined, signOut: async () => undefined },
      processImage: vi.fn(),
      streamChat,
    };
    render(<App services={services} />);
    const input = await screen.findByRole("textbox", { name: copy.inputHint });
    await waitFor(() => expect(input).toBeEnabled());
    const send = (text: string) => {
      fireEvent.change(input, { target: { value: text } });
      fireEvent.keyDown(input, { key: "Enter" });
    };

    send("修复登录按钮");
    await waitFor(() => expect(notifyRun).toHaveBeenCalledExactlyOnceWith({
      conversationId: expect.any(String), title: "修复登录按钮", kind: "complete", locale: "zh-CN",
    }));

    streamChat.mockImplementation((_request, { signal }) => new Promise((_resolve, reject) => {
      signal!.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
    }));
    send("再检查一遍");
    fireEvent.click(await screen.findByRole("button", { name: copy.stop }));
    await waitFor(() => expect(screen.queryByRole("button", { name: copy.stop })).toBeNull());
    expect(notifyRun).toHaveBeenCalledTimes(1);
  });

  it("新对话还在创建时输入的内容不会被清掉；待发送的图片撤下后，预览也一起收起", async () => {
    const copy = copyFor("zh-CN");
    const repository = new ConversationRepository(new YachiyoDatabase());
    const services: AppServices = {
      repository,
      session: { check: async () => true, authenticate: async () => undefined, signOut: async () => undefined },
      processImage: vi.fn(async () => ({
        blob: new Blob(["图"], { type: "image/png" }), dataUrl: "data:image/png;base64,AA==", width: 1, height: 1, mimeType: "image/png" as const,
      })),
      streamChat: vi.fn<StreamChatFunction>(async (_request, options) => {
        options.onDelta("好的");
        return { truncated: false };
      }),
    };
    const { container } = render(<App services={services} />);
    const composer = () => screen.getByRole("textbox", { name: copy.inputHint });
    await waitFor(() => expect(composer()).toBeEnabled());
    fireEvent.change(composer(), { target: { value: "第一个问题" } });
    fireEvent.keyDown(composer(), { key: "Enter" });
    await screen.findByText("好的");
    await waitFor(() => expect(composer()).toBeEnabled());

    fireEvent.change(container.querySelector('input[type="file"]')!, { target: { files: [new File(["图"], "a.png", { type: "image/png" })] } });
    expect(await screen.findByRole("img", { name: "待发送图片" })).toBeInTheDocument();
    fireEvent.change(composer(), { target: { value: "旧对话的草稿" } });

    const create = repository.createConversation.bind(repository);
    let release!: () => void;
    const gate = new Promise<void>((resolve) => { release = resolve; });
    const createConversation = vi.spyOn(repository, "createConversation").mockImplementation(async (...args) => {
      await gate;
      return create(...args);
    });
    fireEvent.click(screen.getAllByRole("button", { name: copy.newChat })[0]!);
    expect(composer()).toHaveValue("");
    expect(screen.queryByRole("img", { name: "待发送图片" })).toBeNull();
    await waitFor(() => expect(createConversation).toHaveBeenCalled());
    fireEvent.change(composer(), { target: { value: "新对话的草稿" } });
    release();
    await waitFor(() => expect(screen.queryByText("第一个问题", { selector: ".message-bubble *" })).toBeNull());
    expect(composer()).toHaveValue("新对话的草稿");
  });

  it("没有发出去的文字放回输入框，排在之后又输入的内容前面", async () => {
    const copy = copyFor("zh-CN");
    const repository = new ConversationRepository(new YachiyoDatabase());
    const services: AppServices = {
      repository,
      session: { check: async () => true, authenticate: async () => undefined, signOut: async () => undefined },
      processImage: vi.fn(),
      streamChat: vi.fn<StreamChatFunction>(async (_request, options) => {
        options.onDelta("好的");
        return { truncated: false };
      }),
    };
    render(<App services={services} />);
    const composer = () => screen.getByRole("textbox", { name: copy.inputHint });
    await waitFor(() => expect(composer()).toBeEnabled());
    fireEvent.change(composer(), { target: { value: "第一个问题" } });
    fireEvent.keyDown(composer(), { key: "Enter" });
    await screen.findByText("好的");
    await waitFor(() => expect(composer()).toBeEnabled());

    let fail!: () => void;
    vi.spyOn(repository, "createConversation").mockImplementation(() => new Promise((_resolve, reject) => { fail = () => reject(new Error("事务中止")); }));
    fireEvent.click(screen.getAllByRole("button", { name: copy.newChat })[0]!);
    await waitFor(() => expect(repository.createConversation).toHaveBeenCalled());
    fireEvent.change(composer(), { target: { value: "给新对话的问题" } });
    fireEvent.keyDown(composer(), { key: "Enter" });
    expect(composer()).toHaveValue("");
    fireEvent.change(composer(), { target: { value: "接着写的草稿" } });
    fail();
    await waitFor(() => expect(composer()).toHaveValue("给新对话的问题\n接着写的草稿"));
    expect(services.streamChat).toHaveBeenCalledOnce();
  });
});
