import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ArtifactSandboxPreview } from "./ArtifactSandboxPreview";
import { compileReactArtifact } from "./jsx-compiler";
import { buildSandboxDocument, SANDBOX_CSP_POLICY } from "./sandbox-document";
import { parseSandboxMessage } from "./sandbox-types";

describe("ArtifactSandboxPreview 安全策略、离线编译与错误闭环", () => {
  it("严格配置 iframe sandbox=\"allow-scripts\"（禁止 allow-same-origin）并注入严格 CSP", () => {
    const { container } = render(
      <ArtifactSandboxPreview
        artifactId="html-1"
        version={1}
        type="html"
        title="安全测试"
        code={'<button onclick="hit()">点我</button><script>console.log("ok")</script>'}
        theme="dark"
      />,
    );

    const iframe = container.querySelector("iframe");
    expect(iframe).not.toBeNull();
    expect(iframe?.getAttribute("sandbox")).toBe("allow-scripts");
    expect(iframe?.getAttribute("sandbox")).not.toContain("allow-same-origin");

    const srcdoc = iframe?.getAttribute("srcdoc") ?? "";
    expect(srcdoc).toContain('<meta http-equiv="Content-Security-Policy"');
    expect(srcdoc).toContain("connect-src 'none'");
    expect(srcdoc).toContain("object-src 'none'");
    expect(srcdoc).toContain("base-uri 'none'");
    expect(srcdoc).toContain("form-action 'none'");
    // 原始内联 script/onclick 被剥离进 JSON payload 由沙箱受控执行
    expect(srcdoc).not.toContain('onclick="hit()"');
    expect(srcdoc).toContain("bootstrap.js");
  });

  it("沙箱文档构建器拦截外部脚本并剥离 SVG 中的危险脚本标签", () => {
    expect(SANDBOX_CSP_POLICY).toContain("connect-src 'none'");

    const htmlDoc = buildSandboxDocument({
      type: "html",
      code: '<script src="https://evil.cdn/x.js"></script><div>hi</div>',
      theme: "light",
      channel: "ch-1",
      origin: "http://127.0.0.1:5173",
    });
    expect(htmlDoc).toContain("externalBlocked");
    expect(htmlDoc).toContain("https://evil.cdn/x.js");
    expect(htmlDoc).not.toContain('<script src="https://evil.cdn/x.js">');

    const svgDoc = buildSandboxDocument({
      type: "svg",
      code: '<svg onload="alert(1)"><script>alert(2)</script><circle cx="10" cy="10" r="5" /></svg>',
      theme: "dark",
      channel: "ch-2",
      origin: "http://127.0.0.1:5173",
    });
    expect(svgDoc).not.toContain("<script>alert(2)</script>");
    expect(svgDoc).not.toContain("onload=");
    expect(svgDoc).toContain("<circle");
  });

  it("parseSandboxMessage 严格校验 source、不透明 origin 与随机 channel token", () => {
    const fakeWin = {} as Window;
    const otherWin = {} as Window;

    const validEvent = new MessageEvent("message", {
      origin: "null",
      source: fakeWin,
      data: {
        source: "yachiyo-artifact-sandbox",
        channel: "tok-1",
        kind: "error",
        error: { phase: "runtime", message: "Boom", line: 10 },
      },
    });
    expect(parseSandboxMessage(validEvent, fakeWin, "tok-1")).toEqual({
      source: "yachiyo-artifact-sandbox",
      channel: "tok-1",
      kind: "error",
      error: { phase: "runtime", message: "Boom", line: 10 },
    });

    // 拒绝非不透明 origin
    expect(
      parseSandboxMessage(
        new MessageEvent("message", {
          origin: "http://localhost:5173",
          source: fakeWin,
          data: validEvent.data,
        }),
        fakeWin,
        "tok-1",
      ),
    ).toBeUndefined();

    // 拒绝来源 Window 不匹配
    expect(parseSandboxMessage(validEvent, otherWin, "tok-1")).toBeUndefined();

    // 拒绝 channel 不匹配
    expect(parseSandboxMessage(validEvent, fakeWin, "tok-other")).toBeUndefined();
  });

  it("离线编译单文件 React JSX/TSX 并在语法报错时直接触发错误栏与一键修复", async () => {
    const okRes = await compileReactArtifact(
      `import { useState } from "react";
       function Counter() {
         const [count, setCount] = useState<number>(0);
         return <button onClick={() => setCount(count + 1)}>{count}</button>;
       }`,
    );
    expect(okRes.ok).toBe(true);
    if (okRes.ok) {
      expect(okRes.code).toContain("React.createElement");
      expect(okRes.code).toContain("exports.default = Counter");
    }

    const onAutoFix = vi.fn();
    const user = userEvent.setup();
    render(
      <ArtifactSandboxPreview
        artifactId="react-err"
        version={1}
        type="react"
        title="Broken"
        code={"export default function Broken() { return <div><span></div>; }"}
        theme="dark"
        onAutoFix={onAutoFix}
      />,
    );

    const alertBar = await screen.findByRole("alert");
    expect(alertBar).toHaveTextContent("编译报错");
    expect(screen.getByText("JSX / TSX 编译未通过，暂无法预览")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "一键修复" }));
    expect(onAutoFix).toHaveBeenCalledTimes(1);
    expect(onAutoFix.mock.calls[0]![0]).toMatchObject({ phase: "compile" });
  });

  it("接收沙箱 postMessage 运行时报错并支持一键修复与不重建 iframe 的主题同步", async () => {
    const onAutoFix = vi.fn();
    const user = userEvent.setup();
    const { container, rerender } = render(
      <ArtifactSandboxPreview
        artifactId="html-err"
        version={1}
        type="html"
        title="Runtime Err"
        code="<div>hello</div>"
        theme="dark"
        onAutoFix={onAutoFix}
      />,
    );

    const iframe = container.querySelector("iframe")!;
    const initialSrcdoc = iframe.getAttribute("srcdoc")!;
    const payloadMatch = /"channel":"([^"]+)"/u.exec(initialSrcdoc);
    expect(payloadMatch).not.toBeNull();
    const channel = payloadMatch![1]!;

    const mockContentWindow = { postMessage: vi.fn() } as unknown as Window;
    Object.defineProperty(iframe, "contentWindow", {
      configurable: true,
      value: mockContentWindow,
    });

    // 切换主题通过 postMessage 同步，不重新生成 srcdoc
    rerender(
      <ArtifactSandboxPreview
        artifactId="html-err"
        version={1}
        type="html"
        title="Runtime Err"
        code="<div>hello</div>"
        theme="light"
        onAutoFix={onAutoFix}
      />,
    );
    expect(iframe.getAttribute("srcdoc")).toBe(initialSrcdoc);
    await waitFor(() => {
      expect(mockContentWindow.postMessage).toHaveBeenCalledWith(
        { source: "yachiyo-artifact-host", channel, kind: "theme", theme: "light" },
        "*",
      );
    });

    // 模拟沙箱抛出运行时报错
    act(() => {
      fireEvent(
        window,
        new MessageEvent("message", {
          origin: "null",
          source: mockContentWindow,
          data: {
            source: "yachiyo-artifact-sandbox",
            channel,
            kind: "error",
            error: {
              phase: "runtime",
              message: "ReferenceError: missingFn is not defined",
              stack: "ReferenceError: missingFn is not defined\n    at HTMLButtonElement.onclick",
              line: 12,
              column: 4,
            },
          },
        }),
      );
    });

    const alertBar = await screen.findByRole("alert");
    expect(alertBar).toHaveTextContent("运行时报错");
    expect(alertBar).toHaveTextContent("ReferenceError: missingFn is not defined");
    expect(alertBar).toHaveTextContent("L12:4");

    await user.click(screen.getByRole("button", { name: "一键修复" }));
    expect(onAutoFix).toHaveBeenCalledWith({
      phase: "runtime",
      message: "ReferenceError: missingFn is not defined",
      stack: "ReferenceError: missingFn is not defined\n    at HTMLButtonElement.onclick",
      line: 12,
      column: 4,
    });
  });
});
