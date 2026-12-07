import type { YachiyoSandboxLibs } from "./sandbox-react-entry";
import type { SandboxArtifactError, SandboxErrorPhase } from "./sandbox-types";

export interface SandboxScriptItem {
  readonly kind: "inline" | "external";
  readonly type: string;
  readonly code?: string;
  readonly src?: string;
}

export interface SandboxInlineHandlerItem {
  readonly selectorId: string;
  readonly eventName: string;
  readonly code: string;
}

export interface SandboxPayload {
  readonly channel: string;
  readonly mode: "html" | "svg" | "mermaid" | "react" | "markdown";
  readonly theme: "light" | "dark";
  readonly code: string;
  readonly scripts?: ReadonlyArray<SandboxScriptItem>;
  readonly inlineHandlers?: ReadonlyArray<SandboxInlineHandlerItem>;
  readonly externalBlocked?: ReadonlyArray<string>;
  readonly reactRuntimeUrl?: string;
  readonly mermaidUrl?: string;
}

interface MermaidApi {
  initialize: (config: {
    startOnLoad?: boolean;
    theme?: string;
    securityLevel?: "strict" | "loose" | "antiscript" | "sandbox";
  }) => void;
  render: (
    id: string,
    text: string,
  ) => Promise<{ svg: string; bindFunctions?: (element: Element) => void }>;
}

interface ReactExecBridge {
  run: (
    moduleFactory: (
      require: (id: string) => unknown,
      module: { exports: Record<string, unknown> },
      exports: Record<string, unknown>,
      React: YachiyoSandboxLibs["React"],
    ) => void,
  ) => void;
  onError: (err: unknown) => void;
}

function readPayload(): SandboxPayload | undefined {
  const el = document.getElementById("__yachiyo_sandbox_payload__");
  if (!el?.textContent) return undefined;
  try {
    return JSON.parse(el.textContent) as SandboxPayload;
  } catch {
    return undefined;
  }
}

function postToHost(channel: string, body: Record<string, unknown>): void {
  try {
    window.parent.postMessage(
      {
        source: "yachiyo-artifact-sandbox",
        channel,
        ...body,
      },
      "*",
    );
  } catch {
    // 宿主窗口已卸载时静默忽略
  }
}

function reportError(channel: string, phase: SandboxErrorPhase, err: unknown, extra?: Partial<SandboxArtifactError>): void {
  const message =
    err instanceof Error
      ? err.message || err.name
      : typeof err === "string"
        ? err
        : "未知运行时错误";
  const stack = err instanceof Error ? err.stack : extra?.stack;
  postToHost(channel, {
    kind: "error",
    error: {
      phase,
      message,
      ...(stack ? { stack } : {}),
      ...(extra?.line !== undefined ? { line: extra.line } : {}),
      ...(extra?.column !== undefined ? { column: extra.column } : {}),
    },
  });
}

function loadClassicScript(src: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = src;
    script.onload = () => resolve();
    script.onerror = () => reject(new Error(`无法加载沙箱本地脚本: ${src}`));
    document.head.appendChild(script);
  });
}

function runBlobScript(code: string, scriptType = "text/javascript"): Promise<void> {
  return new Promise((resolve, reject) => {
    const isModule = scriptType.trim().toLowerCase() === "module";
    const blob = new Blob([code], { type: "text/javascript" });
    const blobUrl = URL.createObjectURL(blob);
    const script = document.createElement("script");
    if (isModule) {
      script.type = "module";
    }
    script.src = blobUrl;
    script.onload = () => {
      URL.revokeObjectURL(blobUrl);
      resolve();
    };
    script.onerror = () => {
      URL.revokeObjectURL(blobUrl);
      reject(new Error("沙箱脚本执行失败"));
    };
    document.body.appendChild(script);
  });
}

function applyTheme(theme: "light" | "dark"): void {
  document.documentElement.dataset.theme = theme;
  document.documentElement.style.colorScheme = theme;
}

function createSandboxRequire(libs: YachiyoSandboxLibs): (id: string) => unknown {
  const reactModule = { ...libs.React, __esModule: true, default: libs.React };
  const reactDomModule = { ...libs.ReactDOM, __esModule: true, default: libs.ReactDOM };
  const reactDomClientModule = { ...libs.ReactDOMClient, __esModule: true, default: libs.ReactDOMClient };
  const lucideModule = { ...libs.LucideReact, __esModule: true, default: libs.LucideReact };

  return (id: string): unknown => {
    if (id === "react") return reactModule;
    if (id === "react-dom") return reactDomModule;
    if (id === "react-dom/client") return reactDomClientModule;
    if (id === "lucide-react") return lucideModule;
    throw new Error(
      `离线沙箱不支持外部依赖 "${id}"，当前仅内置 react、react-dom/client 与 lucide-react。`,
    );
  };
}

function resolveExportedComponent(
  libs: YachiyoSandboxLibs,
  exportsObj: Record<string, unknown>,
): unknown {
  if (exportsObj.default !== undefined) return exportsObj.default;
  for (const preferred of ["App", "Main", "Component", "Demo", "Example", "Page"]) {
    if (exportsObj[preferred] !== undefined) return exportsObj[preferred];
  }
  for (const val of Object.values(exportsObj)) {
    if (typeof val === "function" || libs.React.isValidElement(val)) {
      return val;
    }
  }
  return undefined;
}

async function boot(): Promise<void> {
  const payload = readPayload();
  if (!payload) return;

  const { channel } = payload;
  let currentTheme: "light" | "dark" = payload.theme;
  applyTheme(currentTheme);

  // 1. 优先安装全局错误与 CSP 违规捕获
  window.addEventListener("error", (event: ErrorEvent) => {
    reportError(channel, "runtime", event.error ?? event.message, {
      ...(event.lineno > 0 ? { line: event.lineno } : {}),
      ...(event.colno > 0 ? { column: event.colno } : {}),
    });
  });

  window.addEventListener("unhandledrejection", (event: PromiseRejectionEvent) => {
    reportError(channel, "promise", event.reason);
  });

  document.addEventListener("securitypolicyviolation", (event: SecurityPolicyViolationEvent) => {
    const blocked = event.blockedURI || "inline";
    reportError(
      channel,
      "csp",
      `沙箱安全策略拦截 (${event.violatedDirective}): ${blocked}`,
    );
  });

  let mermaidRenderIndex = 0;
  const renderMermaid = async (theme: "light" | "dark"): Promise<void> => {
    const container = document.getElementById("mermaid-root");
    const mermaid = (globalThis as unknown as { mermaid?: MermaidApi }).mermaid;
    if (!container || !mermaid) {
      throw new Error("本地 Mermaid 运行时未就绪");
    }
    mermaid.initialize({
      startOnLoad: false,
      theme: theme === "dark" ? "dark" : "default",
      securityLevel: "strict",
    });
    mermaidRenderIndex += 1;
    const renderId = `yachiyo-mermaid-${mermaidRenderIndex}`;
    try {
      const result = await mermaid.render(renderId, payload.code);
      container.innerHTML = result.svg;
      result.bindFunctions?.(container);
    } catch (err) {
      // Mermaid 语法失败时可能向 body 追加残余错误节点，这里主动清理
      document.getElementById(`d${renderId}`)?.remove();
      throw err;
    }
  };

  window.addEventListener("message", (event: MessageEvent) => {
    if (event.source !== window.parent) return;
    const data = event.data as Record<string, unknown> | null;
    if (
      typeof data !== "object" ||
      data === null ||
      data.source !== "yachiyo-artifact-host" ||
      data.channel !== channel
    ) {
      return;
    }
    if (data.kind === "theme" && (data.theme === "light" || data.theme === "dark")) {
      currentTheme = data.theme;
      applyTheme(currentTheme);
      if (payload.mode === "mermaid") {
        void renderMermaid(currentTheme).catch((err) => {
          reportError(channel, "render", err);
        });
      }
    }
  });

  try {
    if (payload.externalBlocked && payload.externalBlocked.length > 0) {
      reportError(
        channel,
        "csp",
        `沙箱出于离线与安全策略拦截了外部脚本加载: ${payload.externalBlocked.join(", ")}`,
      );
    }

    if (payload.mode === "svg") {
      const parserError = document.querySelector("parsererror");
      if (parserError) {
        reportError(channel, "render", parserError.textContent?.trim() || "SVG 解析错误");
        return;
      }
      postToHost(channel, { kind: "ready" });
      return;
    }

    if (payload.mode === "markdown") {
      postToHost(channel, { kind: "ready" });
      return;
    }

    if (payload.mode === "html") {
      if (payload.inlineHandlers && payload.inlineHandlers.length > 0) {
        const bindings = payload.inlineHandlers
          .map((item) => {
            const idJson = JSON.stringify(item.selectorId);
            const evtJson = JSON.stringify(item.eventName);
            return `var _el = document.querySelector('[data-yachiyo-evt=' + ${idJson} + ']'); if (_el) { _el.addEventListener(${evtJson}, function(event) { ${item.code}\n}); }`;
          })
          .join("\n");
        await runBlobScript(`(function(){\n${bindings}\n})();`);
      }
      for (const item of payload.scripts ?? []) {
        if (item.kind === "inline" && item.code) {
          await runBlobScript(item.code, item.type);
        }
      }
      postToHost(channel, { kind: "ready" });
      return;
    }

    if (payload.mode === "mermaid") {
      if (!payload.mermaidUrl) {
        throw new Error("缺少本地 Mermaid 运行时地址");
      }
      await loadClassicScript(payload.mermaidUrl);
      await renderMermaid(currentTheme);
      postToHost(channel, { kind: "ready" });
      return;
    }

    if (payload.mode === "react") {
      if (!payload.reactRuntimeUrl) {
        throw new Error("缺少本地 React 运行时地址");
      }
      await loadClassicScript(payload.reactRuntimeUrl);
      const libs = (globalThis as unknown as { __YACHIYO_SANDBOX_LIBS__?: YachiyoSandboxLibs })
        .__YACHIYO_SANDBOX_LIBS__;
      if (!libs) {
        throw new Error("本地 React 运行时初始化失败");
      }

      const { React, ReactDOMClient } = libs;
      const sandboxRequire = createSandboxRequire(libs);
      const rootEl = document.getElementById("root");
      if (!rootEl) {
        throw new Error("缺少 React 挂载节点 #root");
      }

      class SandboxErrorBoundary extends React.Component<
        { children?: React.ReactNode },
        { error?: Error }
      > {
        constructor(props: { children?: React.ReactNode }) {
          super(props);
          this.state = {};
        }

        static getDerivedStateFromError(error: Error): { error: Error } {
          return { error };
        }

        override componentDidCatch(error: Error, info: React.ErrorInfo): void {
          const combinedStack = [error.stack, info.componentStack].filter(Boolean).join("\n");
          reportError(channel, "render", error, combinedStack ? { stack: combinedStack } : undefined);
        }

        override render(): React.ReactNode {
          if (this.state.error) {
            return React.createElement(
              "div",
              { className: "yachiyo-sandbox-fallback-error", role: "alert" },
              this.state.error.message,
            );
          }
          return this.props.children;
        }
      }

      const bridge: ReactExecBridge = {
        run(moduleFactory) {
          const moduleObj: { exports: Record<string, unknown> } = { exports: {} };
          moduleFactory(sandboxRequire, moduleObj, moduleObj.exports, React);
          const exported = resolveExportedComponent(libs, moduleObj.exports);
          if (exported === undefined) {
            if (rootEl.childNodes.length === 0) {
              throw new Error("未检测到默认导出组件（请使用 export default function App()）");
            }
            return;
          }
          const element = React.isValidElement(exported)
            ? exported
            : typeof exported === "function"
              ? React.createElement(exported as React.ComponentType)
              : null;
          if (!element) {
            throw new Error("默认导出不是有效的 React 组件或元素");
          }
          const root = ReactDOMClient.createRoot(rootEl);
          root.render(React.createElement(SandboxErrorBoundary, null, element));
        },
        onError(err) {
          reportError(channel, "runtime", err);
        },
      };

      (globalThis as unknown as { __YACHIYO_REACT_EXEC__?: ReactExecBridge }).__YACHIYO_REACT_EXEC__ = bridge;

      const wrappedCode = [
        "(function(){",
        "  var bridge = globalThis.__YACHIYO_REACT_EXEC__;",
        "  if (!bridge) return;",
        "  try {",
        "    bridge.run(function(require, module, exports, React) {",
        payload.code,
        "    });",
        "  } catch (err) {",
        "    bridge.onError(err);",
        "  }",
        "})();",
      ].join("\n");

      await runBlobScript(wrappedCode);
      postToHost(channel, { kind: "ready" });
    }
  } catch (err) {
    reportError(channel, "render", err);
  }
}

void boot();
