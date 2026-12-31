import type { ChatMessage, ToolStep } from "./chat";
import { commandStatus, projectToolStep, type CommandStatus } from "./tool-projection";

export { commandStatus };

/**
 * 验证证据只来自网关回报的命令执行记录：模型声称“测试通过”、计划清单全部完成，
 * 都不构成证据。没有结构化记录的旧消息一律视为结果未知。
 */
export type VerificationStatus = CommandStatus;

export interface VerificationRecord {
  readonly callId: string;
  readonly command: string;
  readonly status: VerificationStatus;
  readonly exitCode?: number;
  readonly durationMs?: number;
  /** 验证之后本次运行又成功修改了文件，结论不再对应当前代码 */
  readonly stale: boolean;
}

export type VerificationState = "not_run" | "passed" | "failed" | "stale" | "incomplete";

export interface VerificationSummary {
  readonly state: VerificationState;
  /** 每条不同命令的最后一次执行 */
  readonly latest: ReadonlyArray<VerificationRecord>;
  /** 验证之后修改过的文件（state 为 stale 时用于说明） */
  readonly modifiedAfter: ReadonlyArray<string>;
}

/** 构建、测试、类型检查与静态检查类命令；只读查询（git status、ls 等）不算验证 */
const VERIFICATION_PATTERN =
  /(?:^|[\s;&|(])(?:npm|pnpm|yarn|bun|npx)\s+(?:run\s+)?(?:test|lint|typecheck|check|build|verify|e2e)\b|(?:^|[\s;&|(])(?:vitest|jest|mocha|pytest|tox|tsc|eslint|ruff|mypy|flake8|playwright)\b|(?:^|[\s;&|(])cargo\s+(?:test|check|clippy|build|nextest)\b|(?:^|[\s;&|(])node\s+(?:-\S+\s+)*--test(?:\s|$)|(?:^|[\s;&|(])go\s+(?:test|vet|build)\b|(?:^|[\s;&|(])(?:mvn|gradle|gradlew|\.\/gradlew)\b.*\b(?:test|check|build|verify)\b|(?:^|[\s;&|(])(?:dotnet)\s+(?:test|build)\b|(?:^|[\s;&|(])make\s+(?:test|check|lint|build)\b|(?:^|[\s;&|(])python3?\s+-m\s+(?:pytest|unittest|mypy)\b|(?:^|[;&|(]\s*)(?:(?:sh|bash|zsh|pwsh|powershell(?:\.exe)?)\s+(?:-(?:ExecutionPolicy|ep|ex)\s+\w+\s+|-\S+\s+)*)?(?:\.{0,2}[\\/])?(?:[\w.-]+[\\/])*[\w.-]*(?:test|tests|check|lint|verify)[\w.-]*\.(?:sh|bash|ps1|bat|cmd)\b/iu;

export function isVerificationCommand(command: string): boolean {
  return VERIFICATION_PATTERN.test(command);
}

/** 与验证命令连在一起时没有影响的部分：切换目录、设置环境变量、打印，或者只筛选前一段的输出 */
const HARMLESS_SEGMENT = /^(?:(?:cd|chdir|pushd|popd|set-location|echo|write-host|head|tail|grep|findstr|select-object|select-string|out-string)\b|\$env:\w+\s*=|\w+=\S*$)/iu;
/** 合并或丢弃输出，不写进文件 */
const DISCARDED_OUTPUT = /[\d&*]?>{1,2}\s*(?:&\d|\$null\b|\/dev\/null\b|nul\b)/giu;

/** 检查工具顺手改文件的写法：eslint --fix、npm run lint:fix、ruff format、vitest -u */
const REWRITES_FILES = /(?:\s-{1,2}|[\s:])(?:fix|write|format|update)|\s-u\b/iu;

/** 整条命令只做检查，再执行一遍没有影响。会改文件、夹着别的操作、或把输出写进文件时都不算 */
export function onlyVerifies(command: string): boolean {
  const text = command.replace(DISCARDED_OUTPUT, " ");
  if (/[<>`]|\$\(/u.test(text) || REWRITES_FILES.test(text)) return false;
  const segments = text.split(/&&?|\|\|?|[;\n]/u).map((segment) => segment.trim()).filter(Boolean);
  // 验证命令必须在一段的开头，前面只允许环境变量和 npx 这类启动器：提交说明里提到 npm test 不算
  const verifies = (segment: string): boolean => {
    const own = segment.replace(/^(?:\w+=\S*\s+)+/u, "");
    return [own, own.replace(/^(?:npx|bunx|(?:npm|pnpm|yarn)\s+exec|(?:uv|poetry)\s+run)\s+/u, "")].some((command) => VERIFICATION_PATTERN.exec(command)?.index === 0);
  };
  return segments.some(verifies) && segments.every((segment) => verifies(segment) || HARMLESS_SEGMENT.test(segment));
}

/** 按执行顺序汇总验证命令：同一命令以最后一次为准，验证后又改了文件则标记需要重新验证 */
export function summarizeVerification(steps: ReadonlyArray<ToolStep>): VerificationSummary {
  const latest = new Map<string, VerificationRecord>();
  const modifiedAfter = new Set<string>();
  for (const step of steps) {
    const projection = projectToolStep(step);
    const path = projection.kind === "file_write" && projection.status === "succeeded" ? projection.path : undefined;
    if (path !== undefined) {
      modifiedAfter.add(path);
      for (const [key, record] of latest) latest.set(key, { ...record, stale: true });
      continue;
    }
    const command = projection.command;
    if (command === undefined || projection.status === "declined" || !isVerificationCommand(command)) continue;
    const record = step.result?.command;
    // 新的验证结论覆盖同一命令之前的结论，也清空它之前的修改记录
    latest.delete(command);
    latest.set(command, {
      callId: step.id,
      command,
      status: step.result === undefined ? "unknown" : commandStatus(record),
      ...(record?.exitCode !== undefined ? { exitCode: record.exitCode } : {}),
      ...(record !== undefined ? { durationMs: record.durationMs } : {}),
      stale: false,
    });
    if ([...latest.values()].every((item) => !item.stale)) modifiedAfter.clear();
  }
  const records = [...latest.values()];
  let state: VerificationState;
  if (records.length === 0) state = "not_run";
  else if (records.some((record) => record.status === "failed" || record.status === "timed_out")) state = "failed";
  else if (records.some((record) => record.stale)) state = "stale";
  else if (records.some((record) => record.status !== "passed")) state = "incomplete";
  else state = "passed";
  return { state, latest: records, modifiedAfter: state === "stale" ? [...modifiedAfter] : [] };
}

export function summarizeMessageVerification(message: ChatMessage): VerificationSummary {
  return summarizeVerification(message.toolSteps ?? []);
}
