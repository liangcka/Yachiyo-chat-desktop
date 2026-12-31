import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ChatMessage } from "../../domain/chat";
import { ArtifactsPaneView } from "./ArtifactsPaneView";

describe("ArtifactsPaneView", () => {
  it("renders empty state when there are no artifacts or steps", () => {
    render(<ArtifactsPaneView messages={[]} imageUrls={new Map()} />);

    expect(screen.getByText("暂无生成产物")).toBeInTheDocument();
    expect(screen.getByText(/当 AI 在对话中生成图片、修改代码文件或执行终端命令时/i)).toBeInTheDocument();
  });

  it("extracts and renders images, file operations, and command executions", async () => {
    const user = userEvent.setup();
    const onOpenFile = vi.fn();
    const onOpenReview = vi.fn();

    const imageUrls = new Map<string, string>([
      ["img-1", "data:image/png;base64,mockimagedata"],
    ]);

    const messages: ChatMessage[] = [
      {
        id: "msg-1",
        conversationId: "conv-1",
        role: "assistant",
        text: "这是生成的图片成果",
        imageId: "img-1",
        createdAt: 1000,
        status: "complete",
      },
      {
        id: "msg-2",
        conversationId: "conv-1",
        role: "assistant",
        text: "正在为您更新组件文件与执行测试",
        createdAt: 2000,
        status: "complete",
        toolSteps: [
          {
            id: "step-write",
            name: "write_file",
            argumentsJson: JSON.stringify({
              path: "src/components/NewFeature.tsx",
              content: "export const NewFeature = () => <div>Hello</div>;",
            }),
            result: {
              output: "File written successfully",
              isError: false,
              durationMs: 120,
            },
          },
          {
            id: "step-edit",
            name: "edit_file",
            argumentsJson: JSON.stringify({
              path: "src/styles/app.css",
              old_string: ".box { color: blue; }",
              new_string: ".box { color: red; }",
            }),
            result: {
              output: "File updated",
              isError: false,
              durationMs: 80,
            },
          },
          {
            id: "step-cmd",
            name: "run_command",
            argumentsJson: JSON.stringify({
              command: "npm run test:unit",
            }),
            result: {
              output: "Tests passed: 10/10",
              isError: false,
              durationMs: 450,
            },
          },
        ],
      },
    ];

    render(
      <ArtifactsPaneView
        messages={messages}
        imageUrls={imageUrls}
        onOpenFile={onOpenFile}
        onOpenReview={onOpenReview}
      />,
    );

    // 统计栏信息
    expect(screen.getByText("产出工件与活动步骤")).toBeInTheDocument();
    expect(screen.getByText("（4）")).toBeInTheDocument();

    // 检查图片卡片
    expect(screen.getByText("多模态视觉图像")).toBeInTheDocument();
    const imageEl = screen.getByAltText("多模态视觉图像");
    expect(imageEl).toBeInTheDocument();

    // 检查代码文件操作卡片
    expect(screen.getByText("新建/重写文件")).toBeInTheDocument();
    expect(screen.getByText("src/components/NewFeature.tsx")).toBeInTheDocument();
    expect(screen.getByText("编辑文件")).toBeInTheDocument();
    expect(screen.getByText("src/styles/app.css")).toBeInTheDocument();

    // 检查终端命令卡片
    expect(screen.getByText("终端指令执行")).toBeInTheDocument();
    expect(screen.getByText("$ npm run test:unit")).toBeInTheDocument();

    // 测试点击打开文件与差异审阅
    const openFileBtns = screen.getAllByRole("button", { name: /在编辑器打开/i });
    expect(openFileBtns.length).toBeGreaterThanOrEqual(1);
    await user.click(openFileBtns[0]);
    expect(onOpenFile).toHaveBeenCalledWith("src/components/NewFeature.tsx");

    const reviewDiffBtns = screen.getAllByRole("button", { name: /查看改动/i });
    expect(reviewDiffBtns.length).toBeGreaterThanOrEqual(1);
    await user.click(reviewDiffBtns[0]);
    expect(onOpenReview).toHaveBeenCalled();

    // 测试点击图片开启灯箱并在灯箱中关闭
    const imgWrapBtn = screen.getByRole("button", { name: "查看图片全图" });
    await user.click(imgWrapBtn);
    expect(screen.getByRole("dialog", { name: "图像全屏预览" })).toBeInTheDocument();

    const closeLightboxBtn = screen.getByTitle("关闭预览 (Esc)");
    await user.click(closeLightboxBtn);
    expect(screen.queryByRole("dialog", { name: "图像全屏预览" })).not.toBeInTheDocument();
  });

  it("命令结论以网关记录为准，文件改动带上所属运行打开审阅", async () => {
    const user = userEvent.setup();
    const onOpenReview = vi.fn();
    const messages: ChatMessage[] = [{
      id: "msg-run",
      conversationId: "conv-1",
      role: "assistant",
      text: "",
      createdAt: 1,
      status: "complete",
      run: { id: "run-1", workspace: "D:/alpha", executionMode: "confirm", startedAt: 1 },
      toolSteps: [
        { id: "e1", name: "edit_file", argumentsJson: JSON.stringify({ path: "./src\\a.ts" }), result: { output: "ok", isError: false, durationMs: 1 } },
        {
          id: "c1",
          name: "run_command",
          argumentsJson: JSON.stringify({ command: "npm test" }),
          result: {
            output: "[结果] 失败：退出码 1",
            isError: true,
            durationMs: 1200,
            command: { executionId: "x", command: "npm test", cwd: "D:/alpha", exitCode: 1, durationMs: 1200, endReason: "exited", exitConfirmed: true, outputBytes: 10, truncated: false },
          },
        },
        { id: "c2", name: "run_command", argumentsJson: JSON.stringify({ command: "npm run dev" }) },
        { id: "r1", name: "replace_file_content", argumentsJson: JSON.stringify({ TargetFile: "x.css" }), result: { output: "ok", isError: false, durationMs: 1 } },
      ],
    }];
    render(<ArtifactsPaneView messages={messages} imageUrls={new Map()} onOpenReview={onOpenReview} />);

    expect(screen.getByText("（3）")).toBeInTheDocument();
    expect(screen.queryByText("x.css")).toBeNull();
    expect(screen.getByText("src/a.ts")).toBeInTheDocument();
    expect(screen.getByText("退出码 1 · 1.2 秒")).toBeInTheDocument();
    expect(screen.getByLabelText("失败")).toBeInTheDocument();
    expect(screen.getByLabelText("结果未知")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /查看改动/ }));
    expect(onOpenReview).toHaveBeenCalledWith({ runId: "run-1", workspace: "D:/alpha", path: "src/a.ts" });
  });

  it("流式生成期间默认显示源码视图以防闪烁，闭合后自动无缝切入实时预览", () => {
    const streamingMessages: ChatMessage[] = [
      {
        id: "msg-stream",
        conversationId: "conv-1",
        role: "assistant",
        text: '<antArtifact id="card-app" type="text/html" title="实时卡片"><div>生成中...',
        createdAt: 10,
        status: "streaming",
      },
    ];

    const { container, rerender } = render(
      <ArtifactsPaneView messages={streamingMessages} imageUrls={new Map()} />,
    );

    // 流式期间展示源码态，且不挂载 iframe
    expect(screen.getByRole("status")).toHaveTextContent("正在流式生成");
    expect(screen.getByRole("tab", { name: "源码" })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("tab", { name: "预览" })).toBeDisabled();
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector(".artifact-canvas__source")).toHaveTextContent("<div>生成中...");

    // 代码块闭合后自动无缝切入实时预览
    const closedMessages: ChatMessage[] = [
      {
        id: "msg-stream",
        conversationId: "conv-1",
        role: "assistant",
        text: '<antArtifact id="card-app" type="text/html" title="实时卡片"><div>完成</div></antArtifact>',
        createdAt: 10,
        status: "complete",
      },
    ];
    rerender(<ArtifactsPaneView messages={closedMessages} imageUrls={new Map()} />);

    expect(screen.getByRole("tab", { name: "预览" })).toHaveAttribute("aria-selected", "true");
    const iframe = container.querySelector("iframe");
    expect(iframe).not.toBeNull();
    expect(iframe?.getAttribute("sandbox")).toBe("allow-scripts");
  });

  it("支持同 ID 多版本切换、源码/预览切换、复制、下载、刷新与双标签页共存", async () => {
    const user = userEvent.setup();
    const onToast = vi.fn();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });

    const createUrlSpy = vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:mock-download");
    const revokeUrlSpy = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => undefined);
    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => undefined);

    try {
      const messages: ChatMessage[] = [
        {
          id: "a1",
          conversationId: "conv-1",
          role: "assistant",
          text: '<antArtifact id="proto" type="text/html" title="原型"><h1>v1</h1></antArtifact>',
          createdAt: 10,
          status: "complete",
        },
        {
          id: "a2",
          conversationId: "conv-1",
          role: "assistant",
          text: '<antArtifact id="proto" type="text/html" title="原型"><h1>v2</h1></antArtifact>',
          createdAt: 20,
          status: "complete",
          toolSteps: [
            {
              id: "step-1",
              name: "write_file",
              argumentsJson: JSON.stringify({ path: "index.html", content: "<h1>v2</h1>" }),
              result: { output: "ok", isError: false, durationMs: 10 },
            },
          ],
        },
      ];

      const { container } = render(
        <ArtifactsPaneView
          messages={messages}
          imageUrls={new Map()}
          onToast={onToast}
          resolvedTheme="light"
        />,
      );

      // 双标签页：默认「实时产物」，可切换「执行记录」
      expect(screen.getByRole("tab", { name: /实时产物/ })).toHaveAttribute("aria-selected", "true");
      const versionSelect = screen.getByRole("combobox", { name: "切换产物版本" });
      expect(versionSelect).toHaveValue("latest");

      // 切回 v1 并切换到源码查看
      await user.selectOptions(versionSelect, "1");
      await user.click(screen.getByRole("tab", { name: "源码" }));
      expect(container.querySelector(".artifact-canvas__source")).toHaveTextContent("<h1>v1</h1>");

      // 切回最新版并复制、下载、刷新
      await user.selectOptions(versionSelect, "latest");
      expect(container.querySelector(".artifact-canvas__source")).toHaveTextContent("<h1>v2</h1>");

      await user.click(screen.getByRole("button", { name: "复制源码" }));
      expect(writeText).toHaveBeenCalledWith("<h1>v2</h1>");
      expect(onToast).toHaveBeenCalledWith("已复制源码", "info");

      await user.click(screen.getByRole("button", { name: "下载文件" }));
      expect(createUrlSpy).toHaveBeenCalledTimes(1);
      expect(clickSpy).toHaveBeenCalledTimes(1);
      expect(revokeUrlSpy).toHaveBeenCalledWith("blob:mock-download");

      await user.click(screen.getByRole("tab", { name: "预览" }));
      const firstSrcdoc = container.querySelector("iframe")!.getAttribute("srcdoc")!;
      await user.click(screen.getByRole("button", { name: "刷新预览" }));
      const refreshedSrcdoc = container.querySelector("iframe")!.getAttribute("srcdoc")!;
      expect(refreshedSrcdoc).not.toBe(firstSrcdoc);

      // 切换到执行记录标签
      await user.click(screen.getByRole("tab", { name: /执行记录/ }));
      expect(screen.getByText("index.html")).toBeInTheDocument();
    } finally {
      createUrlSpy.mockRestore();
      revokeUrlSpy.mockRestore();
      clickSpy.mockRestore();
    }
  });

  it("沙箱报错后点击一键修复可将 Artifact 上下文与错误堆栈回传聊天控制器", async () => {
    const user = userEvent.setup();
    const onFixArtifact = vi.fn();
    const messages: ChatMessage[] = [
      {
        id: "m1",
        conversationId: "conv-1",
        role: "assistant",
        text: '<antArtifact id="viz" type="application/vnd.ant.mermaid" title="架构图">graph TD\nA --> B</antArtifact>',
        createdAt: 100,
        status: "complete",
      },
    ];

    const { container } = render(
      <ArtifactsPaneView
        messages={messages}
        imageUrls={new Map()}
        onFixArtifact={onFixArtifact}
      />,
    );

    const iframe = container.querySelector("iframe")!;
    const channel = /"channel":"([^"]+)"/u.exec(iframe.getAttribute("srcdoc") ?? "")![1]!;
    const mockWin = { postMessage: vi.fn() } as unknown as Window;
    Object.defineProperty(iframe, "contentWindow", { configurable: true, value: mockWin });

    act(() => {
      fireEvent(
        window,
        new MessageEvent("message", {
          origin: "null",
          source: mockWin,
          data: {
            source: "yachiyo-artifact-sandbox",
            channel,
            kind: "error",
            error: {
              phase: "render",
              message: "Syntax error in graph",
              stack: "Error: Syntax error in graph\n    at parse",
            },
          },
        }),
      );
    });

    await screen.findByRole("alert");
    await user.click(screen.getByRole("button", { name: "一键修复" }));
    expect(onFixArtifact).toHaveBeenCalledTimes(1);
    const fixPrompt = onFixArtifact.mock.calls[0]![0] as string;
    expect(fixPrompt).toContain('id="viz"');
    expect(fixPrompt).toContain('title="架构图"');
    expect(fixPrompt).toContain("Syntax error in graph");
    expect(fixPrompt).toContain("graph TD\nA --> B");
  });
});
