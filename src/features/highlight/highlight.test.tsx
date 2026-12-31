import { render, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { MarkdownContent } from "../../components/chat/MarkdownContent";
import { EditFileDiff } from "../../components/tools/EditFileDiff";

describe("语法高亮", () => {
  it("代码先原样展示，异步着色后仍保留文本与节点", async () => {
    const source = 'const tag = "<img src=x onerror=alert(1)>&amp;";';
    const { container } = render(<MarkdownContent text={`~~~ts\n${source}\n~~~`} />);
    const code = container.querySelector("pre code")!;
    expect(code.textContent?.trimEnd()).toBe(source);
    expect(code.children).toHaveLength(0);
    await waitFor(() => expect(code.querySelector("span")).toHaveTextContent("const"));
    expect(container.querySelector("pre code")).toBe(code);
    expect(code.querySelector("img")).toBeNull();
    expect(code.textContent?.trimEnd()).toBe(source);
  });

  it("差异前后两侧的注释按各自的多行上下文着色", async () => {
    const { container } = render(<EditFileDiff locale="zh-CN" args={{
      path: "src/a.ts", old_string: "/*\nold\n*/", new_string: "/*\nnew\n*/",
    }} />);
    await waitFor(() => {
      const comments = Array.from(container.querySelectorAll("code .hljs-comment"), node => node.textContent);
      expect(comments).toContain("old");
      expect(comments).toContain("new");
    });
  });

});
