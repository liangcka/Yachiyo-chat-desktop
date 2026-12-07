import { describe, expect, it } from "vitest";
import {
  contextCharacters,
  countFileReferences,
  estimateContextBreakdown,
  shouldCompressContext,
} from "./context-budget";
import type { ChatMessage } from "./chat";

describe("context-budget", () => {
  it("按未压缩内容触发容量压缩，已摘要消息不重复计费", () => {
    const messages: ChatMessage[] = [1, 2, 3, 4].map((createdAt) => ({
      id: String(createdAt),
      conversationId: "c",
      role: "user",
      text: "文".repeat(5000),
      status: "complete",
      createdAt,
    }));
    expect(shouldCompressContext(messages)).toBe(true);
    expect(shouldCompressContext(messages, 3)).toBe(false);
    expect(contextCharacters(messages, 3, "摘要")).toBe(5002);
  });

  it("计入 toolSteps 参数与输出并按桌面端真实开销与实测 promptTokens 校准", () => {
    const messages: ChatMessage[] = [
      {
        id: "u1",
        conversationId: "c",
        role: "user",
        text: "请查看 @src/app/router.ts",
        createdAt: 1,
        status: "complete",
      },
      {
        id: "a1",
        conversationId: "c",
        role: "assistant",
        text: "已完成",
        thought: "思考过程".repeat(100),
        createdAt: 2,
        status: "complete",
        toolSteps: [
          {
            id: "s1",
            name: "read_file",
            argumentsJson: '{"path":"src/app/router.ts"}',
            result: { output: "x".repeat(4_000), isError: false, durationMs: 5 },
          },
        ],
        usage: { promptTokens: 18_500 },
      },
    ];
    expect(countFileReferences("请查看 @src/app/router.ts 与 foo@example.com")).toBe(1);
    expect(contextCharacters(messages)).toBeGreaterThan(4_000);

    const desktopBreakdown = estimateContextBreakdown({
      messages,
      isDesktop: true,
      contextLimit: 256_000,
      hasWorkspace: true,
      webSearch: true,
      activeSkills: [{ content: "skill ".repeat(200) }],
      userMemory: "彩叶的长期工程约束".repeat(20),
    });
    expect(desktopBreakdown.contextWindow).toBe(256_000);
    expect(desktopBreakdown.systemTokens).toBeGreaterThan(4_500);
    expect(desktopBreakdown.toolsTokens).toBeGreaterThan(3_800);
    expect(desktopBreakdown.usedTokens).toBeGreaterThanOrEqual(18_500);
  });
});
