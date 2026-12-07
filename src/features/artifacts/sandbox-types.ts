export type SandboxErrorPhase = "compile" | "runtime" | "promise" | "render" | "csp";

export interface SandboxArtifactError {
  readonly phase: SandboxErrorPhase;
  readonly message: string;
  readonly stack?: string;
  readonly line?: number;
  readonly column?: number;
}

export type SandboxOutboundMessage =
  | {
      readonly source: "yachiyo-artifact-sandbox";
      readonly channel: string;
      readonly kind: "ready";
    }
  | {
      readonly source: "yachiyo-artifact-sandbox";
      readonly channel: string;
      readonly kind: "error";
      readonly error: SandboxArtifactError;
    };

export interface SandboxInboundThemeMessage {
  readonly source: "yachiyo-artifact-host";
  readonly channel: string;
  readonly kind: "theme";
  readonly theme: "light" | "dark";
}

const VALID_ERROR_PHASES = new Set<SandboxErrorPhase>([
  "compile",
  "runtime",
  "promise",
  "render",
  "csp",
]);

function isOpaqueSandboxOrigin(event: MessageEvent): boolean {
  // 无 allow-same-origin 的 sandbox iframe 序列化 origin 必为 "null"
  if (event.origin === "null") return true;

  // 若浏览器已提供结构化 Origin API，辅助核验不透明源
  const globalWithOrigin = globalThis as unknown as {
    Origin?: { from?: (candidate: unknown) => { opaque?: boolean } };
  };
  if (typeof globalWithOrigin.Origin?.from === "function") {
    try {
      return globalWithOrigin.Origin.from(event).opaque === true;
    } catch {
      return false;
    }
  }
  return false;
}

/**
 * 严格校验来自沙箱 iframe 的 postMessage：
 * 1. 验证 event.source 精确匹配当前活跃沙箱 Window 引用；
 * 2. 验证来源为不透明 sandbox origin（"null"），防止同源或其他窗口伪造；
 * 3. 验证单次挂载实例随机 channel token 及字段契约。
 */
export function parseSandboxMessage(
  event: MessageEvent,
  expectedWindow: Window | null,
  expectedChannel: string,
): SandboxOutboundMessage | undefined {
  if (!expectedWindow || event.source !== expectedWindow) return undefined;
  if (!isOpaqueSandboxOrigin(event)) return undefined;

  const data: unknown = event.data;
  if (typeof data !== "object" || data === null || Array.isArray(data)) return undefined;

  const record = data as Record<string, unknown>;
  if (record.source !== "yachiyo-artifact-sandbox") return undefined;
  if (record.channel !== expectedChannel) return undefined;

  if (record.kind === "ready") {
    return {
      source: "yachiyo-artifact-sandbox",
      channel: expectedChannel,
      kind: "ready",
    };
  }

  if (record.kind === "error") {
    const rawError = record.error;
    if (typeof rawError !== "object" || rawError === null || Array.isArray(rawError)) {
      return undefined;
    }
    const errRec = rawError as Record<string, unknown>;
    const message = typeof errRec.message === "string" ? errRec.message.trim() : "";
    if (!message) return undefined;
    const phase =
      typeof errRec.phase === "string" && VALID_ERROR_PHASES.has(errRec.phase as SandboxErrorPhase)
        ? (errRec.phase as SandboxErrorPhase)
        : "runtime";

    return {
      source: "yachiyo-artifact-sandbox",
      channel: expectedChannel,
      kind: "error",
      error: {
        phase,
        message,
        ...(typeof errRec.stack === "string" && errRec.stack.trim() ? { stack: errRec.stack } : {}),
        ...(typeof errRec.line === "number" && Number.isFinite(errRec.line) ? { line: errRec.line } : {}),
        ...(typeof errRec.column === "number" && Number.isFinite(errRec.column) ? { column: errRec.column } : {}),
      },
    };
  }

  return undefined;
}
