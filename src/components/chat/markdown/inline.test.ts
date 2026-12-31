import { describe, expect, it } from "vitest";
import { parseFileTarget } from "./file-target";
import { parseInline, type Inline } from "./inline";

/** 还原成便于比对的标记文本 */
function show(tokens: ReadonlyArray<Inline>): string {
  return tokens.map((token) => {
    switch (token.type) {
      case "text": return token.text;
      case "code": return `<c>${token.text}</c>`;
      case "emote": return `<神态>${token.text}</神态>`;
      case "link": return `<a ${token.href}>${show(token.children)}</a>`;
      case "file": return `<f ${token.target.path}:${token.target.line ?? ""}>${show(token.children)}</f>`;
      default: return `<${token.type}>${show(token.children)}</${token.type}>`;
    }
  }).join("");
}

const parse = (text: string, unfinished = false): string => show(parseInline(text, { emotes: true, unfinished }));

describe("Markdown 行内解析", () => {
  it.each([
    ["**粗** 与 *斜*、***都有***、~~删~~", "<strong>粗</strong> 与 <em>斜</em>、<strong><em>都有</em></strong>、<del>删</del>"],
    ["**外层 *内层* 与 `**代码**`**", "<strong>外层 <em>内层</em> 与 <c>**代码**</c></strong>"],
    ["__粗__ _斜_ 但 snake_case_name 与 __init__.py 保持原样", "<strong>粗</strong> <em>斜</em> 但 snake_case_name 与 __init__.py 保持原样"],
    ["在 __main__ 里调用 __get_item__()", "在 __main__ 里调用 __get_item__()"],
    ["2 * 3 * 4 = 24，a*b*c，5**2", "2 * 3 * 4 = 24，a*b*c，5**2"],
    ["\\*不是斜体\\* 和 \\`不是代码\\`", "*不是斜体* 和 `不是代码`"],
    ["C:\\Users\\me\\.config 与 D:\\-dir", "C:\\Users\\me\\.config 与 D:\\-dir"],
    ["\\\\server\\share", "\\\\server\\share"],
    ["`` 含 ` 反引号 ``", "<c>含 ` 反引号</c>"],
    ["（微笑）你好(点头)", "<神态>（微笑）</神态>你好<神态>(点头)</神态>"],
  ])("%s", (source, expected) => {
    expect(parse(source)).toBe(expected);
  });

  it.each([
    ["见 https://a.test/x_(y)?q=1。", "见 <a https://a.test/x_(y)?q=1>https://a.test/x_(y)?q=1</a>。"],
    ["(https://a.test/b)", "(<a https://a.test/b>https://a.test/b</a>)"],
    ["访问https://a.test/路径后继续", "访问<a https://a.test/>https://a.test/</a>路径后继续"],
    ["[文档](https://a.test/x \"标题\") 与 <https://b.test>", "<a https://a.test/x>文档</a> 与 <a https://b.test>https://b.test</a>"],
    ["[危险](javascript:alert(1)) [本地](file:///c:/a)", "危险 本地"],
    ["[`src/a.ts`](src/a.ts#L17)", "<f src/a.ts:17><c>src/a.ts</c></f>"],
    ["![图](https://a.test/i.png)", "<a https://a.test/i.png>图</a>"],
    ["调用 items[0](event) 之外 [普通方括号]", "调用 items[0](event) 之外 [普通方括号]"],
  ])("链接：%s", (source, expected) => {
    expect(parse(source)).toBe(expected);
  });

  it("输出中途的语法先按最终样子显示，不露出半截标记", () => {
    expect(parse("看 [文档](https://a.te", true)).toBe("看 文档");
    expect(parse("**正在加粗", true)).toBe("<strong>正在加粗</strong>");
    expect(parse("运行 `npm te", true)).toBe("运行 <c>npm te</c>");
    expect(parse("见 https://a.te", true)).toBe("见 https://a.te");
    expect(parse("**没有收尾")).toBe("**没有收尾");
  });
});

describe("文件路径识别", () => {
  it.each([
    ["src/notes.js", { path: "src/notes.js" }],
    ["./src/notes.js:17", { path: "src/notes.js", line: 17 }],
    ["src\\main\\app.rs:17:5", { path: "src/main/app.rs", line: 17, column: 5 }],
    ["src/a.ts#L10-L20", { path: "src/a.ts", line: 10 }],
    ["src/a.ts:10-20", { path: "src/a.ts", line: 10 }],
    ["README.md", { path: "README.md" }],
    ["highlight.js:3", { path: "highlight.js", line: 3 }],
    ["docker/Dockerfile", { path: "docker/Dockerfile" }],
    [".github/workflows/ci.yml", { path: ".github/workflows/ci.yml" }],
  ])("%s 是项目内的文件", (text, target) => {
    expect(parseFileTarget(text)).toEqual(target);
  });

  it.each([
    "highlight.js", "socket.io", "@tauri-apps/api", "react/jsx-runtime", "npm run build", "https://a.test/x.js", "a.test/index",
    "/etc/hosts.conf", "C:\\Users\\a.txt", "~/notes.md", "../outside.ts", "src//a.ts", "2026/12/30", "1.2.3", "application/json",
    "a.b.c()", "src/", "and/or", "localhost:5173", "user:pass", "*.ts", "$HOME/a.sh ls", "",
  ])("%s 不当作文件", (text) => {
    expect(parseFileTarget(text)).toBeUndefined();
  });
});
