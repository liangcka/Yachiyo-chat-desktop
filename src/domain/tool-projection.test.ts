import { describe, expect, it } from "vitest";
import type { CommandRecord, ToolStep } from "./chat";
import { isFailedStep, projectToolStep, toolKind, touchedFiles } from "./tool-projection";

const record = (extra: Partial<CommandRecord>): CommandRecord => ({
  executionId: "e", command: "npm test", cwd: "D:/demo", durationMs: 10, endReason: "exited", exitCode: 0,
  exitConfirmed: true, outputBytes: 1, truncated: false, ...extra,
});

function step(name: string, args: unknown, result?: ToolStep["result"]): ToolStep {
  return { id: `${name}-1`, name, argumentsJson: JSON.stringify(args), ...(result !== undefined ? { result } : {}) };
}

describe("工具步骤统一投影", () => {
  it("只认网关实际提供的工具名，edit_file 与 write_file 同属文件写入", () => {
    expect(toolKind("edit_file")).toBe("file_write");
    expect(toolKind("write_file")).toBe("file_write");
    expect(toolKind("run_command")).toBe("command");
    expect(toolKind("mcp__github__list")).toBe("mcp");
    expect(toolKind("replace_file_content")).toBe("other");
    expect(toolKind("terminal")).toBe("other");
  });

  it("路径统一分隔符，命令结论以结构化记录为准", () => {
    const ok = { output: "ok", isError: false, durationMs: 1 };
    expect(projectToolStep(step("edit_file", { path: "./src\\a.ts" }, ok))).toMatchObject({ kind: "file_write", path: "src/a.ts", status: "succeeded" });
    expect(projectToolStep(step("run_command", { command: " npm test " }, { ...ok, command: record({ exitCode: 1 }) }))).toMatchObject({ command: "npm test", status: "failed" });
    expect(projectToolStep(step("run_command", { command: "npm test" }, { ...ok, command: record({ endReason: "cancelled" }) })).status).toBe("cancelled");
    expect(projectToolStep(step("run_command", { command: "npm test" }, { ...ok, command: record({ exitConfirmed: false }) })).status).toBe("unknown");
  });

  it("写入只影响目标路径，命令与外部工具可能改动任何文件，只读工具没有影响", () => {
    const ok = { output: "ok", isError: false, durationMs: 1 };
    expect(touchedFiles(step("write_file", { path: ".\\src\\a.ts" }, ok))).toEqual(["src/a.ts"]);
    expect(touchedFiles(step("edit_file", { path: "src/a.ts" }, { ...ok, isError: true }))).toEqual([]);
    // 绝对路径与上级目录不能直接当作工作区内的相对路径
    expect(touchedFiles(step("write_file", { path: "D:/demo/src/a.ts" }, ok))).toBe("any");
    expect(touchedFiles(step("write_file", { path: "src/../a.ts" }, ok))).toBe("any");
    expect(touchedFiles(step("run_command", { command: "npm run build" }, { ...ok, command: record({ exitCode: 1 }) }))).toBe("any");
    expect(touchedFiles(step("mcp__files__move", {}, ok))).toBe("any");
    // 中断时没有等到结果，文件可能已经写入
    expect(touchedFiles(step("write_file", { path: "src/a.ts" }))).toBe("any");
    for (const name of ["read_file", "grep", "git_diff", "web_fetch", "todo_write"]) expect(touchedFiles(step(name, { path: "src/a.ts" }))).toEqual([]);
  });

  it("用户拒绝或停止的步骤不算失败；拒绝的操作没有执行，不会改动文件", () => {
    const failed = { output: "", isError: true, durationMs: 1 };
    const declined = step("run_command", { command: "npm publish" }, { ...failed, declined: true });
    expect(projectToolStep(declined).status).toBe("declined");
    expect(touchedFiles(declined)).toEqual([]);
    expect(isFailedStep(declined)).toBe(false);
    expect(isFailedStep(step("run_command", { command: "npm test" }, { ...failed, command: record({ endReason: "cancelled" }) }))).toBe(false);
    expect(isFailedStep(step("run_command", { command: "npm test" }, { ...failed, command: record({ exitCode: 1 }) }))).toBe(true);
    expect(isFailedStep(step("edit_file", { path: "a.ts" }, failed))).toBe(true);
  });

  it("没有结果的步骤：运行中为 running，消息结束后为结果未知", () => {
    expect(projectToolStep(step("run_command", { command: "npm run dev" }), false).status).toBe("running");
    expect(projectToolStep(step("run_command", { command: "npm run dev" }), true).status).toBe("unknown");
  });
});
