import type { Locale } from "../../domain/chat";
import type { ArtifactVersion } from "./artifact-parser";
import type { SandboxArtifactError } from "./sandbox-types";

const MAX_CONTEXT_CODE_CHARS = 6000;

function phaseLabel(phase: SandboxArtifactError["phase"], ja: boolean): string {
  switch (phase) {
    case "compile":
      return ja ? "コンパイルエラー" : "编译报错";
    case "promise":
      return ja ? "未処理の Promise 拒否" : "异步未捕获异常";
    case "render":
      return ja ? "レンダリングエラー" : "渲染失败";
    case "csp":
      return ja ? "サンドボックス CSP 制限" : "沙箱安全策略拦截";
    case "runtime":
    default:
      return ja ? "実行時エラー" : "运行时报错";
  }
}

/**
 * 将当前 Artifact 标识、报错堆栈与上下文源码组装为结构化自修复指令，回填给聊天控制器触发修复轮次。
 */
export function buildArtifactFixPrompt(
  artifact: ArtifactVersion,
  error: SandboxArtifactError,
  locale: Locale,
): string {
  const ja = locale === "ja-JP";
  const location =
    error.line !== undefined
      ? ` (line ${error.line}${error.column !== undefined ? `:${error.column}` : ""})`
      : "";
  const trimmedCode =
    artifact.code.length > MAX_CONTEXT_CODE_CHARS
      ? `${artifact.code.slice(0, MAX_CONTEXT_CODE_CHARS)}\n/* ... truncated (${artifact.code.length - MAX_CONTEXT_CODE_CHARS} chars omitted) ... */`
      : artifact.code;
  const stackBlock = error.stack
    ? `\n\`\`\`\n${error.stack.slice(0, 2000)}\n\`\`\``
    : "";

  if (ja) {
    return [
      `以下の Artifact（id="${artifact.artifactId}"、title="${artifact.title}"、type="${artifact.mimeType}"、v${artifact.version}）で${phaseLabel(error.phase, true)}${location}が発生しました。`,
      "",
      `エラー詳細: ${error.message}${stackBlock}`,
      "",
      "現在のコード:",
      `\`\`\`${artifact.language}`,
      trimmedCode,
      "```",
      "",
      `原因を修正し、外部 CDN に依存しない完全なコードを再出力してください（可能であれば \`<antArtifact id="${artifact.artifactId}" type="${artifact.mimeType}" title="${artifact.title}">\` タグで囲んでください）。`,
    ].join("\n");
  }

  return [
    `请修复以下 Artifact（id="${artifact.artifactId}"，title="${artifact.title}"，type="${artifact.mimeType}"，v${artifact.version}）中的${phaseLabel(error.phase, false)}${location}：`,
    "",
    `报错信息：${error.message}${stackBlock}`,
    "",
    "当前出错源码：",
    `\`\`\`${artifact.language}`,
    trimmedCode,
    "```",
    "",
    `请直接给出修复后的完整可运行代码（不要依赖外网 CDN，建议使用 \`<antArtifact id="${artifact.artifactId}" type="${artifact.mimeType}" title="${artifact.title}">\` 标签包裹以便自动更新版本）。`,
  ].join("\n");
}
