import type { SandboxArtifactError } from "./sandbox-types";

export type JsxCompileResult =
  | { readonly ok: true; readonly code: string }
  | { readonly ok: false; readonly error: SandboxArtifactError };

interface SucraseErrorShape {
  readonly message?: unknown;
  readonly stack?: unknown;
  readonly loc?: {
    readonly line?: unknown;
    readonly column?: unknown;
  };
}

function extractComponentCandidates(sourceCode: string): string[] {
  const candidates: string[] = [];
  const declRegex = /(?:^|\n)\s*(?:export\s+)?(?:async\s+)?(?:function|class|const|let|var)\s+([A-Z][A-Za-z0-9_]*)\b/gu;
  let match: RegExpExecArray | null;
  while ((match = declRegex.exec(sourceCode)) !== null) {
    if (match[1]) candidates.push(match[1]);
  }
  return candidates;
}

function appendFallbackDefaultExport(compiledCode: string, sourceCode: string): string {
  const hasExplicitDefault =
    /\bexports\.default\s*=/u.test(compiledCode) ||
    /Object\.defineProperty\(\s*exports\s*,\s*["']default["']/u.test(compiledCode);
  if (hasExplicitDefault) {
    return compiledCode;
  }

  const preferred = ["App", "Main", "Component", "Demo", "Example", "Page"];
  const discovered = extractComponentCandidates(sourceCode).reverse();
  const orderedNames = [...new Set([...preferred, ...discovered])];
  const guards = orderedNames
    .map(
      (name) =>
        `else if (typeof ${name} !== "undefined" && typeof exports.default === "undefined") { exports.default = ${name}; }`,
    )
    .join("\n");

  if (!guards) return compiledCode;
  return `${compiledCode}\nif (false) {}\n${guards}`;
}

/**
 * 使用本地 sucrase 将单文件 JSX / TSX / ES 模块编译为沙箱可执行的 CommonJS 代码。
 * 全程不依赖网络 CDN 或 eval。
 */
export async function compileReactArtifact(sourceCode: string): Promise<JsxCompileResult> {
  const trimmed = sourceCode.trim();
  if (!trimmed) {
    return {
      ok: false,
      error: {
        phase: "compile",
        message: "React 组件源码为空，无法渲染。",
      },
    };
  }

  try {
    const { transform } = await import("sucrase");
    const result = transform(sourceCode, {
      transforms: ["jsx", "typescript", "imports"],
      jsxRuntime: "classic",
      jsxPragma: "React.createElement",
      jsxFragmentPragma: "React.Fragment",
      production: true,
      filePath: "Artifact.tsx",
    });

    return {
      ok: true,
      code: appendFallbackDefaultExport(result.code, sourceCode),
    };
  } catch (err) {
    const shape = (typeof err === "object" && err !== null ? err : {}) as SucraseErrorShape;
    const message =
      err instanceof Error
        ? err.message
        : typeof shape.message === "string"
          ? shape.message
          : String(err);
    const line =
      typeof shape.loc?.line === "number" && Number.isFinite(shape.loc.line)
        ? shape.loc.line
        : undefined;
    const column =
      typeof shape.loc?.column === "number" && Number.isFinite(shape.loc.column)
        ? shape.loc.column
        : undefined;
    const stack = err instanceof Error && err.stack ? err.stack : undefined;

    return {
      ok: false,
      error: {
        phase: "compile",
        message,
        ...(stack !== undefined ? { stack } : {}),
        ...(line !== undefined ? { line } : {}),
        ...(column !== undefined ? { column } : {}),
      },
    };
  }
}
