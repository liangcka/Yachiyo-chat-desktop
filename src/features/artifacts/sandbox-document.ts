import type { ArtifactType } from "./artifact-parser";
import type {
  SandboxInlineHandlerItem,
  SandboxPayload,
  SandboxScriptItem,
} from "./sandbox-bootstrap";

export const SANDBOX_CSP_POLICY = [
  "default-src 'none'",
  "script-src 'self' blob:",
  "style-src 'unsafe-inline'",
  "img-src data: blob:",
  "font-src data:",
  "connect-src 'none'",
  "object-src 'none'",
  "base-uri 'none'",
  "form-action 'none'",
].join("; ");

export interface BuildSandboxDocumentInput {
  readonly type: ArtifactType;
  /** 对于 react 类型，此处应传入 sucrase 编译后的 JS 代码；其余类型传入原始源码 */
  readonly code: string;
  readonly theme: "light" | "dark";
  readonly channel: string;
  readonly origin?: string;
}

function resolveHostOrigin(explicitOrigin?: string): string {
  const candidate =
    explicitOrigin ??
    (typeof window !== "undefined" &&
    window.location?.origin &&
    window.location.origin !== "null"
      ? window.location.origin
      : "");
  return candidate.replace(/\/+$/u, "");
}

function escapeJsonForScriptTag(value: unknown): string {
  return JSON.stringify(value)
    .replace(/</gu, "\\u003c")
    .replace(/>/gu, "\\u003e")
    .replace(/&/gu, "\\u0026");
}

function escapeHtmlText(text: string): string {
  return text
    .replace(/&/gu, "&amp;")
    .replace(/</gu, "&lt;")
    .replace(/>/gu, "&gt;")
    .replace(/"/gu, "&quot;")
    .replace(/'/gu, "&#39;");
}

function renderBasicMarkdownHtml(markdown: string): string {
  const lines = markdown.replace(/\r\n?/gu, "\n").split("\n");
  const htmlParts: string[] = [];
  let inCode = false;
  let codeLines: string[] = [];

  for (const line of lines) {
    if (/^\s*```/u.test(line)) {
      if (!inCode) {
        inCode = true;
        codeLines = [];
      } else {
        inCode = false;
        htmlParts.push(`<pre><code>${escapeHtmlText(codeLines.join("\n"))}</code></pre>`);
      }
      continue;
    }
    if (inCode) {
      codeLines.push(line);
      continue;
    }
    const heading = /^(#{1,6})\s+(.*)$/u.exec(line);
    if (heading) {
      const lvl = heading[1].length;
      htmlParts.push(`<h${lvl}>${escapeHtmlText(heading[2])}</h${lvl}>`);
    } else if (/^(?:-{3,}|\*{3,})$/u.test(line.trim())) {
      htmlParts.push("<hr />");
    } else if (!line.trim()) {
      htmlParts.push('<div class="md-gap"></div>');
    } else {
      htmlParts.push(`<p>${escapeHtmlText(line)}</p>`);
    }
  }
  if (inCode) {
    htmlParts.push(`<pre><code>${escapeHtmlText(codeLines.join("\n"))}</code></pre>`);
  }
  return htmlParts.join("\n");
}

function sanitizeAndSplitHtml(rawHtml: string): {
  readonly headHtml: string;
  readonly bodyHtml: string;
  readonly bodyClass: string;
  readonly bodyStyle: string;
  readonly scripts: SandboxScriptItem[];
  readonly inlineHandlers: SandboxInlineHandlerItem[];
  readonly externalBlocked: string[];
} {
  const scripts: SandboxScriptItem[] = [];
  const inlineHandlers: SandboxInlineHandlerItem[] = [];
  const externalBlocked: string[] = [];

  if (typeof DOMParser === "undefined") {
    return {
      headHtml: "",
      bodyHtml: rawHtml.replace(/<script\b[^>]*>[\s\S]*?<\/script>/giu, ""),
      bodyClass: "",
      bodyStyle: "",
      scripts,
      inlineHandlers,
      externalBlocked,
    };
  }

  const doc = new DOMParser().parseFromString(rawHtml, "text/html");

  // 剔除潜在污染基址或覆盖 CSP 的标签
  for (const el of doc.querySelectorAll("base, meta[http-equiv='Content-Security-Policy' i]")) {
    el.remove();
  }

  // 收集并剥离所有 <script>，由沙箱内部 blob: URL 受控执行
  for (const script of doc.querySelectorAll("script")) {
    const src = script.getAttribute("src")?.trim();
    const type = script.getAttribute("type")?.trim() || "text/javascript";
    if (src) {
      externalBlocked.push(src);
      scripts.push({ kind: "external", type, src });
    } else {
      const code = script.textContent ?? "";
      if (code.trim()) {
        scripts.push({ kind: "inline", type, code });
      }
    }
    script.remove();
  }

  // 将静态内联 on* 事件属性转为内部 blob 监听器，避免要求父页面放开 'unsafe-inline'
  let evtCounter = 0;
  for (const el of doc.querySelectorAll("*")) {
    const toRemove: string[] = [];
    for (const attr of Array.from(el.attributes)) {
      const lower = attr.name.toLowerCase();
      if (lower.startsWith("on") && lower.length > 2) {
        const eventName = lower.slice(2);
        let selectorId = el.getAttribute("data-yachiyo-evt");
        if (!selectorId) {
          evtCounter += 1;
          selectorId = `evt-${evtCounter}`;
          el.setAttribute("data-yachiyo-evt", selectorId);
        }
        inlineHandlers.push({
          selectorId,
          eventName,
          code: attr.value,
        });
        toRemove.push(attr.name);
      }
    }
    for (const attrName of toRemove) {
      el.removeAttribute(attrName);
    }
  }

  // 拦截外链 stylesheet（离线沙箱无网络请求）
  for (const link of doc.querySelectorAll("link[rel='stylesheet' i]")) {
    const href = link.getAttribute("href")?.trim();
    if (href && /^https?:\/\//iu.test(href)) {
      externalBlocked.push(href);
      link.remove();
    }
  }

  return {
    headHtml: doc.head.innerHTML,
    bodyHtml: doc.body.innerHTML,
    bodyClass: doc.body.getAttribute("class") ?? "",
    bodyStyle: doc.body.getAttribute("style") ?? "",
    scripts,
    inlineHandlers,
    externalBlocked,
  };
}

function buildBaseThemeCss(): string {
  return [
    "*, *::before, *::after { box-sizing: border-box; }",
    "html, body { margin: 0; padding: 0; min-height: 100%; font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', 'PingFang SC', 'Microsoft YaHei', sans-serif; line-height: 1.5; }",
    "html[data-theme='dark'] { background: #15161e; color: #e8e9f3; }",
    "html[data-theme='light'] { background: #ffffff; color: #1f1f1f; }",
    ".yachiyo-sandbox-stage { width: 100%; min-height: 100vh; padding: 16px; display: flex; align-items: center; justify-content: center; overflow: auto; }",
    ".yachiyo-sandbox-stage svg { max-width: 100%; height: auto; display: block; }",
    ".yachiyo-sandbox-markdown { max-width: 780px; margin: 0 auto; padding: 20px 24px; font-size: 14px; }",
    ".yachiyo-sandbox-markdown pre { padding: 12px; border-radius: 8px; overflow-x: auto; background: rgba(127,127,127,0.12); }",
    ".yachiyo-sandbox-markdown .md-gap { height: 10px; }",
    ".yachiyo-sandbox-fallback-error { margin: 16px; padding: 12px 14px; border-radius: 8px; border: 1px solid rgba(239, 68, 68, 0.35); background: rgba(239, 68, 68, 0.08); color: #ef4444; font-family: monospace; font-size: 12.5px; white-space: pre-wrap; }",
  ].join("\n");
}

/**
 * 构建具备严格 CSP meta 的沙箱 srcdoc HTML 字符串。
 * 宿主与沙箱仅通过 postMessage + 随机 channel token 通信，绝不使用 allow-same-origin。
 */
export function buildSandboxDocument(input: BuildSandboxDocumentInput): string {
  const origin = resolveHostOrigin(input.origin);
  const assetBase = origin ? `${origin}/assets/sandbox` : "/assets/sandbox";
  const bootstrapUrl = `${assetBase}/bootstrap.js`;
  const reactRuntimeUrl = `${assetBase}/react-runtime.js`;
  const mermaidUrl = `${assetBase}/mermaid.min.js`;

  let extraHead = "";
  let bodyAttrs = "";
  let bodyContent = "";
  let payload: SandboxPayload;

  if (input.type === "html") {
    const split = sanitizeAndSplitHtml(input.code);
    extraHead = split.headHtml;
    const classAttr = split.bodyClass ? ` class="${escapeHtmlText(split.bodyClass)}"` : "";
    const styleAttr = split.bodyStyle ? ` style="${escapeHtmlText(split.bodyStyle)}"` : "";
    bodyAttrs = `${classAttr}${styleAttr}`;
    bodyContent = split.bodyHtml;
    payload = {
      channel: input.channel,
      mode: "html",
      theme: input.theme,
      code: "",
      scripts: split.scripts,
      inlineHandlers: split.inlineHandlers,
      ...(split.externalBlocked.length > 0 ? { externalBlocked: split.externalBlocked } : {}),
    };
  } else if (input.type === "svg") {
    // 剥离 SVG 中的 script/on*，确保纯矢量安全预览
    const cleanSvg = input.code
      .replace(/<script\b[^>]*>[\s\S]*?<\/script>/giu, "")
      .replace(/\son[a-z]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)/giu, "");
    bodyContent = `<div class="yachiyo-sandbox-stage">${cleanSvg}</div>`;
    payload = {
      channel: input.channel,
      mode: "svg",
      theme: input.theme,
      code: "",
    };
  } else if (input.type === "mermaid") {
    bodyContent = `<div class="yachiyo-sandbox-stage"><div id="mermaid-root"></div></div>`;
    payload = {
      channel: input.channel,
      mode: "mermaid",
      theme: input.theme,
      code: input.code,
      mermaidUrl,
    };
  } else if (input.type === "react") {
    bodyContent = `<div id="root"></div>`;
    payload = {
      channel: input.channel,
      mode: "react",
      theme: input.theme,
      code: input.code,
      reactRuntimeUrl,
    };
  } else {
    bodyContent = `<article class="yachiyo-sandbox-markdown">${renderBasicMarkdownHtml(input.code)}</article>`;
    payload = {
      channel: input.channel,
      mode: "markdown",
      theme: input.theme,
      code: "",
    };
  }

  return [
    "<!doctype html>",
    `<html data-theme="${input.theme}" style="color-scheme: ${input.theme};">`,
    "<head>",
    '<meta charset="UTF-8" />',
    `<meta http-equiv="Content-Security-Policy" content="${SANDBOX_CSP_POLICY}" />`,
    `<style>${buildBaseThemeCss()}</style>`,
    extraHead,
    "</head>",
    `<body${bodyAttrs}>`,
    bodyContent,
    `<script type="application/json" id="__yachiyo_sandbox_payload__">${escapeJsonForScriptTag(payload)}</script>`,
    `<script src="${escapeHtmlText(bootstrapUrl)}"></script>`,
    "</body>",
    "</html>",
  ].join("\n");
}
