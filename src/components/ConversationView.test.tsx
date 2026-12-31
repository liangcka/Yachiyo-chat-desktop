import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ChatMessage } from "../domain/chat";
import { ConversationView } from "./ConversationView";

const reply = (id: string, text = ""): ChatMessage => ({ conversationId: "one", createdAt: 1, id, role: "assistant", status: "streaming", text });

/** jsdom 不做布局：高度由用例给出，内容变长时手动触发尺寸观察 */
class FakeResizeObserver {
  static notify: () => void = () => undefined;
  constructor(callback: () => void) { FakeResizeObserver.notify = callback; }
  observe() { /* 由 notify 触发 */ }
  unobserve() { /* 由 notify 触发 */ }
  disconnect() { /* 由 notify 触发 */ }
}

function show(messages = [reply("one")]) {
  const view = render(<ConversationView locale="zh-CN" messages={messages} />);
  const container = view.container.querySelector<HTMLElement>(".conversation-view")!;
  let height = 1_000;
  let top = 600;
  Object.defineProperties(container, {
    clientHeight: { value: 400 },
    scrollHeight: { get: () => height },
    // 与浏览器一致：不会超过能滚动到的最低处
    scrollTop: { get: () => top, set: (value: number) => { top = Math.min(value, height - 400); } },
  });
  const scroll = (value: number) => { container.scrollTop = value; fireEvent.scroll(container); };
  scroll(600);
  return { ...view, container, scroll, grow: (by: number) => { height += by; act(() => FakeResizeObserver.notify()); } };
}

const latest = () => screen.queryByRole("button", { name: "回到最新" });

describe("对话跟随最新内容", () => {
  beforeEach(() => {
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);
    vi.mocked(Element.prototype.scrollTo).mockClear();
  });

  it("内容变长就跟随，不要求文字有变化", () => {
    const { container, grow } = show();
    grow(300);
    expect(container.scrollTop).toBe(900);
    grow(40);
    expect(container.scrollTop).toBe(940);
  });

  it("向上翻阅后停止跟随并给出返回入口，回到底部后恢复", () => {
    const { container, grow, scroll } = show();
    scroll(300);
    expect(latest()).toBeInTheDocument();
    grow(300);
    expect(container.scrollTop).toBe(300);

    scroll(850);
    expect(latest()).toBeNull();
    grow(100);
    expect(container.scrollTop).toBe(1_000);
  });

  it("流式输出期间滚轮轻轻向上一点就停下，不会被拉回底部", () => {
    const { container, grow, scroll } = show();
    fireEvent.wheel(container, { deltaY: -30 });
    scroll(570);
    grow(20);
    expect(container.scrollTop).toBe(570);
    // 离底部还近，暂时不需要入口；内容继续变长后才出现
    expect(latest()).toBeNull();
    grow(200);
    expect(latest()).toBeInTheDocument();
  });

  it("发送后平滑滚动途中内容又变长，仍然到达最新处", () => {
    vi.useFakeTimers();
    try {
      const { container, grow, scroll, rerender } = show();
      rerender(<ConversationView locale="zh-CN" messages={[reply("one"), reply("two")]} />);
      expect(Element.prototype.scrollTo).toHaveBeenLastCalledWith({ behavior: "smooth", top: 1_000 });
      grow(500);
      // 动画的途中：离底部很远，但一直在向下
      scroll(650);
      scroll(700);
      act(() => vi.advanceTimersByTime(800));
      expect(container.scrollTop).toBe(1_100);
      expect(latest()).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("点开的内容留在原位，不会被滚走", () => {
    const { container, grow } = show([reply("one", "正文")]);
    fireEvent.click(screen.getByText("正文"));
    grow(500);
    expect(container.scrollTop).toBe(600);
    expect(latest()).toBeInTheDocument();
  });

  it("点击返回入口平滑回到最新处并恢复跟随", () => {
    const { grow, scroll, container } = show();
    scroll(100);
    fireEvent.click(latest()!);
    expect(Element.prototype.scrollTo).toHaveBeenLastCalledWith({ behavior: "smooth", top: 1_000 });
    scroll(600);
    expect(latest()).toBeNull();
    vi.spyOn(performance, "now").mockReturnValue(performance.now() + 2_000);
    grow(50);
    expect(container.scrollTop).toBe(650);
  });

  it("打开会话时直接停在最新处，不从头滚动", () => {
    show([reply("one"), reply("two")]);
    expect(Element.prototype.scrollTo).not.toHaveBeenCalledWith(expect.objectContaining({ behavior: "smooth" }));
  });
});
