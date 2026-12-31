import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { ChatMessage, ToolStep } from "../../domain/chat";
import { ToolCard } from "../tools/ToolCard";
import { MessageContent } from "./MessageContent";

function step(id: string, name: string, state: "ok" | "error" | "running" = "ok"): ToolStep {
  return {
    id, name, argumentsJson: JSON.stringify({ path: id, pattern: id, command: id }),
    ...(state === "running" ? {} : { result: { isError: state === "error", output: id, durationMs: 1 } }),
  };
}

function message(toolSteps: ToolStep[], status: "streaming" | "complete" = "streaming"): ChatMessage {
  return { id: "m", conversationId: "c", createdAt: 1, role: "assistant", text: "回复", status, toolSteps };
}

describe("工具时间线", () => {
  it("成功的计划更新不占行也不计步，失败仍可查看", () => {
    const reply = message([
      ...Array.from({ length: 5 }, (_, i) => step(String(i), "todo_write")),
      step("a.ts", "read_file"), step("失败详情", "todo_write", "error"),
    ], "complete");
    render(<MessageContent message={reply} locale="zh-CN" hideCitations={false} />);
    expect(screen.getAllByText("更新任务清单")).toHaveLength(1);
    fireEvent.click(screen.getByText(/运行 2 步/u));
    fireEvent.click(screen.getByRole("button", { name: "更新任务清单" }));
    expect(screen.getByText("失败详情")).toBeVisible();
  });

  it("连续读取、搜索、查看目录与 Git 汇总为一行，能展开到每个步骤", () => {
    const reply = message([
      step("a.ts", "read_file"), step("b.ts", "read_file"), step("test", "grep"),
      step("*.ts", "glob"), step("src", "list_directory"), step("s", "git_status"), step("d", "git_diff"),
    ]);
    render(<MessageContent message={reply} locale="zh-CN" hideCitations={false} />);
    const collapsed = screen.queryByRole("button", { name: "读取 a.ts" });
    if (collapsed) expect(collapsed).not.toBeVisible();
    fireEvent.click(screen.getByText(/2\s*个文件.*搜索\s*2\s*次/u));
    for (const name of ["读取 a.ts", "读取 b.ts", "搜索 test", "查找文件 *.ts", "查看 src", "查看 Git 状态", "查看 Git 差异"]) {
      expect(screen.getByRole("button", { name })).toBeVisible();
    }
  });

  it("运行中、待批准、失败、写入与命令均隔开只读步骤", () => {
    const reply = message([
      step("a", "read_file"), step("b", "read_file"), step("正在读取", "read_file", "running"),
      step("待批", "read_file", "running"), step("失败", "read_file", "error"),
      step("c", "read_file"), step("d", "write_file"), step("e", "read_file"),
      step("check", "run_command"), step("f", "read_file"),
    ]);
    render(<MessageContent message={reply} locale="zh-CN" hideCitations={false}
      pendingPermission={{ toolName: "read_file", callId: "待批" }} />);
    expect(screen.getByText(/2\s*个文件/u)).toBeVisible();
    for (const name of ["读取 正在读取", "读取 待批 等待批准", "读取 失败", "读取 c", "编辑 d", "读取 e", "读取 f"]) {
      expect(screen.getByRole("button", { name })).toBeVisible();
    }
    expect(screen.getByText("已运行 1 步")).toBeVisible();
  });

  it("命令和搜索标签保留代码语义，读屏名称无反引号", () => {
    render(<>
      <ToolCard toolName="run_command" args={{ command: "npm test" }} />
      <ToolCard toolName="grep" args={{ pattern: "main" }} locale="ja-JP" />
    </>);
    expect(screen.getByRole("button", { name: "运行 npm test" }).querySelector("code")).toHaveTextContent("npm test");
    expect(screen.getByRole("button", { name: "main を検索" }).querySelector("code")).toHaveTextContent("main");
  });
});
