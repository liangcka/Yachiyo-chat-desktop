import { describe, expect, it } from "vitest";
import type { CommandRecord, ToolStep } from "./chat";
import { isVerificationCommand, onlyVerifies, summarizeVerification } from "./verification";

function record(overrides: Partial<CommandRecord> = {}): CommandRecord {
  return {
    executionId: "exec-1",
    command: "npm test",
    cwd: "D:/demo",
    exitCode: 0,
    durationMs: 1200,
    endReason: "exited",
    exitConfirmed: true,
    outputBytes: 10,
    truncated: false,
    ...overrides,
  };
}

function command(id: string, text: string, result?: CommandRecord | "legacy"): ToolStep {
  return {
    id,
    name: "run_command",
    argumentsJson: JSON.stringify({ command: text }),
    ...(result === undefined
      ? {}
      : { result: { output: "", isError: result !== "legacy" && result.exitCode !== 0, durationMs: 1, ...(result === "legacy" ? {} : { command: result }) } }),
  };
}

function edit(id: string, path: string, isError = false): ToolStep {
  return { id, name: "edit_file", argumentsJson: JSON.stringify({ path, old_string: "a", new_string: "b" }), result: { output: "ok", isError, durationMs: 1 } };
}

describe("验证证据", () => {
  it("只有整条命令都是检查时，重跑才没有影响", () => {
    for (const text of [
      "npm test", "cd app && npm run lint; npm test 2>&1 | tail -20", "CI=1 npx vitest run src/a.test.ts", "$env:CI=1; npm test | Select-Object -Last 20",
      "cargo test --locked > /dev/null",
    ]) expect(onlyVerifies(text), text).toBe(true);
    for (const text of [
      "npm test && echo ok >> history.txt", "npm test && npm publish", "npm test > report.txt", "npm test | tee log.txt",
      "git commit -m \"fix: npm test 通过\"", "npm test\nrm -rf dist", "npm test -- $(rm a.txt)", "",
      // 检查工具顺手改文件：再执行一遍会覆盖其间的手工修改
      "npx eslint --fix src/a.ts", "npm run lint:fix", "npm run lint -- --fix", "ruff format .", "npx vitest run -u",
    ]) expect(onlyVerifies(text), text).toBe(false);
  });
  it("识别构建、测试与检查命令，只读查询不算验证", () => {
    expect(isVerificationCommand("npm run test:unit")).toBe(true);
    expect(isVerificationCommand("cargo test --manifest-path src-tauri/Cargo.toml")).toBe(true);
    expect(isVerificationCommand("cd app && npx vitest run")).toBe(true);
    expect(isVerificationCommand("pytest -q")).toBe(true);
    expect(isVerificationCommand("node --test")).toBe(true);
    expect(isVerificationCommand("cd app && node --experimental-strip-types --test test/")).toBe(true);
    expect(isVerificationCommand("node server.js --test")).toBe(false);
    expect(isVerificationCommand("node --test-reporter=spec app.js")).toBe(false);
    expect(isVerificationCommand("git status")).toBe(false);
    expect(isVerificationCommand("ls tests")).toBe(false);
    expect(isVerificationCommand("cat test.log")).toBe(false);
  });

  it("识别在命令开头执行的项目测试与检查脚本，读取或编辑脚本不算", () => {
    expect(isVerificationCommand("sh test.sh")).toBe(true);
    expect(isVerificationCommand("./scripts/run-tests.sh --fast")).toBe(true);
    expect(isVerificationCommand("cd app && bash scripts/check.sh")).toBe(true);
    expect(isVerificationCommand("pwsh -NoProfile -File .\\scripts\\lint.ps1")).toBe(true);
    expect(isVerificationCommand("powershell -NoProfile -ExecutionPolicy Bypass -File test.ps1")).toBe(true);
    expect(isVerificationCommand("powershell -ExecutionPolicy Bypass -File build.ps1")).toBe(false);
    expect(isVerificationCommand("cat test.sh")).toBe(false);
    expect(isVerificationCommand("vim scripts/lint.sh")).toBe(false);
  });

  it("没有验证命令时为未运行", () => {
    expect(summarizeVerification([edit("e1", "a.ts")]).state).toBe("not_run");
    // 用户没有批准这条测试命令，等于没有运行
    const declined = { ...command("t1", "npm test"), result: { output: "用户拒绝了本次操作。", isError: true, durationMs: 1, declined: true } };
    expect(summarizeVerification([edit("e1", "a.ts"), declined]).state).toBe("not_run");
  });

  it("以退出码判断通过与失败，同一命令以最后一次为准", () => {
    const failed = summarizeVerification([command("t1", "npm test", record({ exitCode: 1 }))]);
    expect(failed.state).toBe("failed");
    expect(failed.latest[0]).toMatchObject({ status: "failed", exitCode: 1 });

    const fixed = summarizeVerification([
      command("t1", "npm test", record({ exitCode: 1 })),
      edit("e1", "src/a.ts"),
      command("t2", "npm test", record()),
    ]);
    expect(fixed.state).toBe("passed");
    expect(fixed.latest).toHaveLength(1);
    expect(fixed.latest[0]?.callId).toBe("t2");
  });

  it("验证后又修改文件则需要重新验证", () => {
    const summary = summarizeVerification([command("t1", "npm test", record()), edit("e1", "src/a.ts"), edit("e2", "src/b.ts", true)]);
    expect(summary.state).toBe("stale");
    expect(summary.latest[0]?.stale).toBe(true);
    expect(summary.modifiedAfter).toEqual(["src/a.ts"]);
  });

  it("超时、取消、未确认退出与缺少结构化记录都不算通过", () => {
    expect(summarizeVerification([command("t1", "npm test", record({ endReason: "timed_out", exitCode: undefined }))]).state).toBe("failed");
    expect(summarizeVerification([command("t1", "npm test", record({ endReason: "cancelled" }))]).state).toBe("incomplete");
    expect(summarizeVerification([command("t1", "npm test", record({ exitConfirmed: false }))]).latest[0]?.status).toBe("unknown");
    expect(summarizeVerification([command("t1", "npm test", "legacy")]).latest[0]?.status).toBe("unknown");
    expect(summarizeVerification([command("t1", "npm test")]).state).toBe("incomplete");
  });
});
