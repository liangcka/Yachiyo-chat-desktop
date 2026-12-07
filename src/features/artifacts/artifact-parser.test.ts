import { describe, expect, it } from "vitest";
import type { ChatMessage } from "../../domain/chat";
import {
  artifactFileExtension,
  extractConversationArtifacts,
  parseMessageArtifacts,
  shouldCollapseArtifactInChat,
} from "./artifact-parser";

describe("artifact-parser 流式解析与版本追踪", () => {
  it("解析标准 <antArtifact> 标签与属性并剥离内部冗余围栏", () => {
    const input = [
      "为您生成计数器：",
      '<antArtifact id="counter-app" type="application/vnd.ant.react" title="计数器">',
      "```tsx",
      "export default function Counter() { return <button>0</button>; }",
      "```",
      "</antArtifact>",
      "请查看右侧画布。",
    ].join("\n");

    const result = parseMessageArtifacts(input, { messageId: "m1" });
    expect(result.hasPendingTag).toBe(false);
    expect(result.artifacts).toHaveLength(1);
    expect(result.artifacts[0]).toMatchObject({
      id: "counter-app",
      type: "react",
      mimeType: "application/vnd.ant.react",
      title: "计数器",
      closed: true,
      sourceKind: "tag",
    });
    expect(result.artifacts[0]!.code).toBe("export default function Counter() { return <button>0</button>; }");
    expect(result.parts.map((p) => p.kind)).toEqual(["markdown", "artifact", "markdown"]);
  });

  it("流式阶段识别半截开标签与未闭合代码块，闭合后更新为 closed=true", () => {
    const partialHead = '正在构造：\n<antArtifact id="demo" type="text/ht';
    const r1 = parseMessageArtifacts(partialHead, { messageId: "m1" });
    expect(r1.hasPendingTag).toBe(true);
    expect(r1.artifacts).toHaveLength(0);
    expect(r1.parts).toEqual([{ kind: "markdown", text: "正在构造：\n" }]);

    const streamingBody = '<antArtifact id="demo" type="text/html" title="Demo">\n<h1>Hel';
    const r2 = parseMessageArtifacts(streamingBody, { messageId: "m1" });
    expect(r2.hasPendingTag).toBe(false);
    expect(r2.artifacts).toHaveLength(1);
    expect(r2.artifacts[0]).toMatchObject({
      id: "demo",
      type: "html",
      closed: false,
      code: "<h1>Hel",
    });

    const unclosedFence = "下面是流程图：\n\n```mermaid\ngraph TD\nA --> B";
    const r3 = parseMessageArtifacts(unclosedFence, { messageId: "m2" });
    expect(r3.artifacts).toHaveLength(1);
    expect(r3.artifacts[0]).toMatchObject({
      type: "mermaid",
      closed: false,
      sourceKind: "fence",
      code: "graph TD\nA --> B",
    });

    const closedFence = `${unclosedFence}\n\`\`\``;
    const r4 = parseMessageArtifacts(closedFence, { messageId: "m2" });
    expect(r4.artifacts[0]!.closed).toBe(true);
  });

  it("支持可配置代码块类型与最小行数门槛，并忽略普通代码围栏内的示例标签", () => {
    const sample = [
      "用法示例：",
      "```xml",
      '<antArtifact id="example" type="text/html"><p>demo</p></antArtifact>',
      "```",
      "",
      "```html",
      "<h1>Hi</h1>",
      "```",
      "",
      "```ts",
      "export const answer = 42;",
      "```",
    ].join("\n");

    const defaultRes = parseMessageArtifacts(sample, { messageId: "m1" });
    // xml 示例里的标签和 ts 代码块都不会被当成产物，仅独立 html 块被识别
    expect(defaultRes.artifacts).toHaveLength(1);
    expect(defaultRes.artifacts[0]!.type).toBe("html");

    const strictRes = parseMessageArtifacts(sample, {
      messageId: "m1",
      enabledCodeTypes: ["mermaid"],
    });
    expect(strictRes.artifacts).toHaveLength(0);

    const minLinesRes = parseMessageArtifacts(sample, {
      messageId: "m1",
      minCodeLines: 3,
    });
    expect(minLinesRes.artifacts).toHaveLength(0);
  });

  it("保证旧对话纯文本与常规代码消息完全向后兼容", () => {
    const legacyMsg = [
      "# 构建说明",
      "",
      "```bash",
      "npm run build",
      "```",
      "",
      "```python",
      "print('hello')",
      "```",
    ].join("\n");

    const res = parseMessageArtifacts(legacyMsg, { messageId: "legacy-1" });
    expect(res.artifacts).toHaveLength(0);
    expect(res.parts).toEqual([{ kind: "markdown", text: legacyMsg }]);
  });

  it("同一会话按 Artifact ID 聚合多版本演进并正确处理流式与中断状态", () => {
    const messages: ChatMessage[] = [
      {
        id: "u1",
        conversationId: "c1",
        role: "user",
        text: "画一个看板",
        status: "complete",
        createdAt: 1,
      },
      {
        id: "a1",
        conversationId: "c1",
        role: "assistant",
        text: '<antArtifact id="board" type="text/html" title="看板 v1"><div>v1</div></antArtifact>',
        status: "complete",
        createdAt: 2,
      },
      {
        id: "a2",
        conversationId: "c1",
        role: "assistant",
        text: '<antArtifact id="board" type="text/html" title="看板 v2"><div>v2</div>',
        status: "streaming",
        createdAt: 3,
      },
      {
        id: "a3",
        conversationId: "c1",
        role: "assistant",
        text: "```svg\n<svg><circle cx='5' cy='5' r='4'/>",
        status: "stopped",
        createdAt: 4,
      },
    ];

    const records = extractConversationArtifacts(messages);
    expect(records).toHaveLength(2);

    const board = records.find((r) => r.id === "board")!;
    expect(board.versions).toHaveLength(2);
    expect(board.versions[0]).toMatchObject({
      version: 1,
      isLatest: false,
      closed: true,
      isStreaming: false,
    });
    expect(board.versions[1]).toMatchObject({
      version: 2,
      isLatest: true,
      closed: false,
      isStreaming: true,
      title: "看板 v2",
    });
    expect(board.latestVersion.version).toBe(2);

    // 被停止的消息即便语法未闭合也不应卡死在 isStreaming=true
    const stoppedSvg = records.find((r) => r.type === "svg")!;
    expect(stoppedSvg.latestVersion.closed).toBe(false);
    expect(stoppedSvg.latestVersion.isStreaming).toBe(false);
  });

  it("正确计算导出文件扩展名与聊天区折叠策略", () => {
    expect(artifactFileExtension("html")).toBe("html");
    expect(artifactFileExtension("svg")).toBe("svg");
    expect(artifactFileExtension("mermaid")).toBe("mmd");
    expect(artifactFileExtension("react", "jsx")).toBe("jsx");
    expect(artifactFileExtension("react", "tsx")).toBe("tsx");
    expect(artifactFileExtension("markdown")).toBe("md");

    const smallHtml = parseMessageArtifacts("```html\n<b>hi</b>\n```").artifacts[0]!;
    expect(shouldCollapseArtifactInChat(smallHtml)).toBe(false);

    const tagHtml = parseMessageArtifacts('<antArtifact id="x" type="text/html"><b>hi</b></antArtifact>').artifacts[0]!;
    expect(shouldCollapseArtifactInChat(tagHtml)).toBe(true);
  });
});
