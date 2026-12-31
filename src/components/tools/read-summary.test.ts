import { describe, expect, it } from "vitest";
import type { ToolStep } from "../../domain/chat";
import { formatReadSummary } from "./tool-description";

const step = (id: string, name: string, args: Record<string, unknown> = {}): ToolStep =>
  ({ id, name, argumentsJson: JSON.stringify(args), result: { isError: false, output: "", durationMs: 1 } });

describe("只读步骤摘要", () => {
  it("同一个文件分段读取多次只算一个，路径写法不同也算同一个", () => {
    const steps = [
      step("1", "read_file", { path: "src/a.ts" }), step("2", "read_file", { path: "./src/a.ts", offset: 200 }),
      step("3", "read_file", { path: "src\\a.ts", offset: 400 }), step("4", "read_file", { path: "src/b.ts" }),
    ];
    expect(formatReadSummary(steps, "zh-CN")).toBe("查看了 2 个文件");
    expect(formatReadSummary(steps, "ja-JP")).toBe("2 個のファイルを確認");
  });

  it("目录、搜索与 Git 分别计数，没有的不提", () => {
    const steps = [
      step("1", "list_directory", { path: "src" }), step("2", "grep", { pattern: "x" }),
      step("3", "git_status"), step("4", "git_diff"), step("5", "read_file", { path: "a.ts" }),
    ];
    expect(formatReadSummary(steps, "zh-CN")).toBe("查看了 1 个文件和 1 个目录，搜索 1 次，查看 Git 2 次");
    expect(formatReadSummary(steps, "ja-JP")).toBe("1 個のファイルと 1 個のフォルダーを確認、1 回検索、Git を 2 回確認");
    expect(formatReadSummary(steps.slice(1, 2), "zh-CN")).toBe("搜索 1 次");
  });
});
