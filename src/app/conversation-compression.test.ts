import { describe, expect, it } from "vitest";
import type { ChatMessage } from "../domain/chat";
import {
  appendPreservedToolState,
  compressionInstruction,
  formatMessageForCompression,
  parseCompressionOutput,
} from "./conversation-compression";

function assistantWithTools(): ChatMessage {
  return {
    id: "a-tools",
    conversationId: "conv-1",
    role: "assistant",
    text: "",
    createdAt: 2,
    status: "complete",
    toolSteps: [
      {
        id: "step-1",
        name: "edit_file",
        argumentsJson: JSON.stringify({ path: "src/app/router.ts", old_string: "a", new_string: "b" }),
        result: {
          output: "Updated src/app/router.ts",
          isError: false,
          durationMs: 12,
        },
      },
      {
        id: "step-2",
        name: "run_command",
        argumentsJson: JSON.stringify({ command: "npm run typecheck" }),
        result: {
          output: "TS2322: Type error in router.ts",
          isError: true,
          durationMs: 240,
          command: {
            executionId: "cmd-1",
            command: "npm run typecheck",
            cwd: "/repo",
            exitCode: 1,
            durationMs: 240,
            endReason: "exited",
            exitConfirmed: true,
            outputBytes: 33,
            truncated: false,
          },
        },
      },
      {
        id: "step-3",
        name: "todo_write",
        argumentsJson: JSON.stringify({
          todos: [
            { content: "修改路由定义", status: "completed" },
            { content: "修复 typecheck 报错", status: "in_progress" },
          ],
        }),
        result: {
          output: "Updated todo list",
          isError: false,
          durationMs: 3,
        },
      },
    ],
  };
}

describe("conversation-compression", () => {
  it("instructs models to preserve engineering and tool execution sections", () => {
    expect(compressionInstruction["zh-CN"]).toContain("【任务目标与核心事实】");
    expect(compressionInstruction["zh-CN"]).toContain("【已完成操作与文件变更】");
    expect(compressionInstruction["zh-CN"]).toContain("【验证与未决事项】");
    expect(compressionInstruction["ja-JP"]).toContain("【実施済み操作とファイル変更】");
  });

  it("serializes toolSteps even when assistant message text is empty", () => {
    const formatted = formatMessageForCompression(assistantWithTools(), "", "zh-CN");
    expect(formatted).toContain("[工具执行记录]");
    expect(formatted).toContain("edit_file (src/app/router.ts) [完成]");
    expect(formatted).toContain("run_command (npm run typecheck) [失败(exit=1)]");
    expect(formatted).toContain("TS2322: Type error in router.ts");
  });

  it("appends deterministic tool snapshot when compressed history contains toolSteps", () => {
    const memory = "【任务目标与核心事实】重构路由系统";
    const merged = appendPreservedToolState(memory, [assistantWithTools()], "zh-CN");
    expect(merged).toContain("【工具与工程状态快照】");
    expect(merged).toContain("src/app/router.ts [完成]");
    expect(merged).toContain("npm run typecheck -> 失败(exit=1)");
    expect(merged).toContain("[in_progress] 修复 typecheck 报错");

    // 用户拒绝的操作没有执行：单独列出，不算失败，也不算改动过文件
    const message = assistantWithTools();
    const declined = appendPreservedToolState(memory, [{
      ...message,
      toolSteps: [message.toolSteps![0]!, { id: "step-4", name: "write_file", argumentsJson: JSON.stringify({ path: "src/app/router.ts" }), result: { output: "用户拒绝了本次操作。", isError: true, declined: true, durationMs: 0 } }],
    }], "zh-CN");
    expect(declined).toContain("共 2 步（完成 1，失败/未完成 0，用户拒绝 1）");
    expect(declined).toContain("用户拒绝、没有执行的操作：write_file (src/app/router.ts)");
    expect(declined).toContain("src/app/router.ts [完成]");
    expect(declined).not.toContain("失败/未完成步骤");

    // 纯文本对话不追加工具快照，保持既有摘要原文不变
    const plainMessage: ChatMessage = {
      id: "a-plain",
      conversationId: "conv-1",
      role: "assistant",
      text: "好的~",
      createdAt: 1,
      status: "complete",
    };
    expect(appendPreservedToolState(memory, [plainMessage], "zh-CN")).toBe(memory);
  });

  it("parses structured XML blocks cleanly", () => {
    const parsed = parseCompressionOutput(
      "<conversation_memory>核心记录</conversation_memory>\n<user_profile>彩叶偏好简洁回复</user_profile>",
    );
    expect(parsed).toEqual({
      conversationMemory: "核心记录",
      userProfile: "彩叶偏好简洁回复",
    });
  });
});
