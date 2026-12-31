import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as bridge from "../../services/desktop-bridge";
import { MarkdownContent } from "./MarkdownContent";
import { OpenFileContext } from "./review-context";

afterEach(() => { vi.restoreAllMocks(); });

describe("Markdown 流式与块级结构", () => {
  it("围栏尚未闭合时保留原文；收尾时复用同一个代码块", () => {
    const prefix = "示例\n\n```python\n# 注释\n- x\n";
    const { container, rerender } = render(<MarkdownContent text={prefix} isAssistant isStreaming />);
    const block = container.querySelector("pre code");
    expect(block?.textContent?.trimEnd()).toBe("# 注释\n- x");
    expect(screen.queryByRole("heading")).toBeNull();
    expect(screen.queryByRole("list")).toBeNull();
    rerender(<MarkdownContent text={prefix + "```"} isAssistant />);
    expect(container.querySelector("pre code")).toBe(block);
    expect(block?.textContent?.trimEnd()).toBe("# 注释\n- x");
  });

  it.each(["```c++", "```c#", "```ts title=a.ts", "~~~js"])("识别 %s，未闭合时读到末尾", (opening) => {
    const { container } = render(<MarkdownContent text={opening + "\n**原文**\n- 原文"} isAssistant />);
    expect(container.querySelector("pre code")?.textContent?.trimEnd()).toBe("**原文**\n- 原文");
    expect(container).toHaveTextContent(opening.slice(3).split(" ")[0]);
  });

  it("长围栏允许正文包含较短的同类围栏和其他围栏", () => {
    const text = "````md\n```ts\nx\n```\n~~~\n````\n# 下文";
    const { container } = render(<MarkdownContent text={text} isAssistant />);
    expect(container.querySelector("pre code")?.textContent?.trimEnd()).toBe("```ts\nx\n```\n~~~");
    expect(screen.getByRole("heading")).toHaveTextContent("下文");
  });

  it("保留编号与嵌套关系，续段和缩进代码属于同一个列表项", () => {
    const text = "3. 准备\n   - 检查\n\n     说明\n\n     ```sh\n     echo ok\n     ```\n8. 完成";
    const { container } = render(<MarkdownContent text={text} />);
    const child = container.querySelector("ol > li ul > li");
    expect(child).toHaveTextContent("检查");
    expect(child).toHaveTextContent("说明");
    expect(child?.querySelector("pre code")?.textContent?.trimEnd()).toBe("echo ok");
    expect(container.querySelectorAll("ol > li")).toHaveLength(2);
    expect(container).toHaveTextContent("3.");
    expect(container).toHaveTextContent("8.");
  });

  it("任务清单用有状态说明的只读图标", () => {
    const { container } = render(<MarkdownContent text={"- [x] 编译\n- [ ] 测试"} />);
    expect(container).not.toHaveTextContent(/\[[x ]\]/u);
    expect(screen.queryByRole("checkbox")).toBeNull();
    expect(screen.getByLabelText(/已完成/u)).toBeInTheDocument();
    expect(screen.getByLabelText(/未完成/u)).toBeInTheDocument();
  });

  it("表格中的转义竖线和行内代码竖线不分列", () => {
    render(<MarkdownContent text={"| A | B | C |\n|---|---|---|\n| 甲\\|乙 | `a|b` | 丙 |"} />);
    expect(screen.getAllByRole("cell").map((cell) => cell.textContent)).toEqual(["甲|乙", "a|b", "丙"]);
    expect(screen.getByText("a|b").tagName).toBe("CODE");
  });
});

describe("Markdown 行内语法", () => {
  it("支持删除线、粗斜体和词边界下划线，忽略转义与标识符中的强调", () => {
    const text = "~~旧~~ ***重点*** _倾斜_ snake_case_name \\*字面\\*";
    const { container } = render(<MarkdownContent text={text} />);
    expect(container.querySelector("del, s")).toHaveTextContent("旧");
    expect(container.querySelector("strong em, em strong")).toHaveTextContent("重点");
    expect(screen.getByText("倾斜").tagName).toBe("EM");
    expect(container).toHaveTextContent("snake_case_name *字面*");
  });

  it("行内代码保留强调、神态、链接和转义原文，代码外照常解析神态", () => {
    const literal = "**强调** （微笑） https://a.test \\*";
    const { container } = render(<MarkdownContent text={"`" + literal + "` （点头）"} isAssistant />);
    expect(container.querySelector("code")?.textContent).toBe(literal);
    expect(container.querySelector("code *")).toBeNull();
    expect(screen.getByTitle("八千代神态动作")).toHaveTextContent("（点头）");
  });

  it("行内代码里的产物示例保持源码，不生成卡片", () => {
    const artifact = '<antArtifact id="demo" type="text/html" title="示例"><div>ok</div></antArtifact>';
    const { container } = render(<MarkdownContent text={"写法是 `" + artifact + "`"} isAssistant />);
    expect(container.querySelector(".markdown-artifact-card")).toBeNull();
    expect(container.querySelector("code")?.textContent).toBe(artifact);
  });

  it("标签与目标域名不同时提示完整目标；各类外链均由外部桥打开并剔除句尾标点", () => {
    const open = vi.spyOn(bridge, "openExternalUrl").mockResolvedValue(true);
    const text = "[safe.test](https://real.test/path?q=1) <mailto:a@test.org> http://a.test/x。 https://b.test/y,";
    render(<MarkdownContent text={text} />);
    expect(screen.getByRole("link", { name: "safe.test" }).title).toContain("https://real.test/path?q=1");
    const links = screen.getAllByRole("link");
    expect(links.map((link) => link.textContent)).toEqual(["safe.test", "mailto:a@test.org", "http://a.test/x", "https://b.test/y"]);
    links.forEach((link) => fireEvent.click(link));
    expect(open.mock.calls.map(([url]) => url)).toEqual(["https://real.test/path?q=1", "mailto:a@test.org", "http://a.test/x", "https://b.test/y"]);
  });

  it("危险协议和非白名单协议不可点击，保留可读文字", () => {
    const { container } = render(<MarkdownContent text="[脚本](javascript:alert(1)) <file:///etc/passwd> ftp://a.test/x [数据](data:text/plain,x)" />);
    expect(screen.queryByRole("link")).toBeNull();
    expect(container).toHaveTextContent("脚本");
    expect(container).toHaveTextContent("数据");
  });

  it.each(["[示例](https://a.test", "<https://a.test", "https://a.test"])("流式末尾的 %s 尚不提供点击", (text) => {
    const { rerender } = render(<MarkdownContent text={text} isStreaming />);
    expect(screen.queryByRole("link")).toBeNull();
    const end = text.startsWith("[") ? ")" : text.startsWith("<") ? ">" : "";
    rerender(<MarkdownContent text={text + end} />);
    expect(screen.getByRole("link")).toBeInTheDocument();
  });
});

describe("Markdown 项目文件定位", () => {
  it.each([
    ["`src/notes.js`", "src/notes.js", {}],
    ["`src/notes.js:17`", "src/notes.js:17", { line: 17 }],
    ["`src\\notes.js:17:5`", "src\\notes.js:17:5", { line: 17, column: 5 }],
    ["[跳转](src/notes.js#L17)", "跳转", { line: 17 }],
  ] as const)("点击 %s 打开文件并传递位置", (text, label, location) => {
    const open = vi.fn();
    render(<OpenFileContext.Provider value={open}><MarkdownContent text={text} /></OpenFileContext.Provider>);
    fireEvent.click(screen.getByText(label));
    expect(open).toHaveBeenCalledWith({ path: "src/notes.js", ...location });
  });

  it("包名、命令、网址、日期和越界路径保持普通代码", () => {
    const open = vi.fn();
    const cases = ["react", "@types/node", "npm test", "node src/notes.js", "https://a.test/x.js", "2026/12/30", "../notes.js", "src/../../notes.js", "C:\\notes.js"];
    const text = cases.map((value) => "`" + value + "`").join(" ");
    render(<OpenFileContext.Provider value={open}><MarkdownContent text={text} /></OpenFileContext.Provider>);
    for (const value of cases) fireEvent.click(screen.getByText(value));
    expect(open).not.toHaveBeenCalled();
    expect(screen.queryByRole("link")).toBeNull();
  });

  it("没有打开文件的提供方时路径保持普通代码", () => {
    render(<MarkdownContent text="`src/notes.js:17`" />);
    expect(screen.getByText("src/notes.js:17").tagName).toBe("CODE");
    expect(screen.queryByRole("link")).toBeNull();
    expect(screen.queryByRole("button")).toBeNull();
  });
});
