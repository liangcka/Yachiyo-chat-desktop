import { describe, expect, it } from "vitest";
import { splitMarkdownCode, stripCitationMarkers } from "./markdown-code";

const codeIn = (text: string) => splitMarkdownCode(text).filter((part) => part.code).map((part) => part.text.trimEnd());

describe("区分代码与正文", () => {
  it("识别围栏、更长的围栏、列表和引用里的围栏，以及行内代码", () => {
    expect(codeIn("看\n```js\na[0]\n```\n再看 `b[1]` 与 ``c`[2]``")).toEqual(["```js\na[0]\n```", "`b[1]`", "``c`[2]``"]);
    expect(codeIn("````md\n```\n内层\n```\n````\n后文")).toEqual(["````md\n```\n内层\n```\n````"]);
    expect(codeIn("- 步骤\n  ~~~\n  x\n  ~~~\n中间\n> ```\n> y\n> ```")).toEqual(["  ~~~\n  x\n  ~~~", "> ```\n> y\n> ```"]);
  });

  it("围栏写在列表项或引用的第一行时也认得出，里面出现的 > 与更短的围栏不会提前结束它", () => {
    expect(codeIn("1. ```text\n   @C:/Docs/demo.txt\n   items[0]\n   ```\n后文")).toEqual(["1. ```text\n   @C:/Docs/demo.txt\n   items[0]\n   ```"]);
    expect(codeIn("- [ ] ~~~\n  a[0]\n  ~~~\n- 下一项 [1]")).toEqual(["- [ ] ~~~\n  a[0]\n  ~~~"]);
    expect(codeIn("> - ```js\n>   a[0]\n>\n>   b[1]\n>   ```\n外面 [1]")).toEqual(["> - ```js\n>   a[0]\n>\n>   b[1]\n>   ```"]);
    expect(codeIn("```md\n> ```\n仍是代码[0]\n```\n后文")).toEqual(["```md\n> ```\n仍是代码[0]\n```"]);
  });

  it("用反斜杠转义的反引号是普通文字", () => {
    expect(codeIn("按 \\` 键，再按 \\` 键")).toEqual([]);
    expect(codeIn("路径 \\\\`a[0]`")).toEqual(["`a[0]`"]);
  });

  it("没有收尾的围栏到末尾为止；落单的反引号不算代码，也不跨行配对", () => {
    expect(codeIn("```ts\nconst a = 1;\n还在输出")).toEqual(["```ts\nconst a = 1;\n还在输出"]);
    expect(codeIn("键盘上的 ` 键\n另一个 ` 键")).toEqual([]);
    expect(codeIn("```同一行``` 之后是正文")).toEqual(["```同一行```"]);
  });

  it("拼起来就是原文", () => {
    const text = "前\r\n```\r\na\r\n```\r\n中 `b` 后\n~~~\n未收尾";
    expect(splitMarkdownCode(text).map((part) => part.text).join("")).toBe(text);
  });

  it("引用标记只从正文里去掉", () => {
    expect(stripCitationMarkers("结论[1][12]，见 `items[0]`：\n```js\nconst first = items[0];\n```\n完[3]"))
      .toBe("结论，见 `items[0]`：\n```js\nconst first = items[0];\n```\n完");
  });
});
