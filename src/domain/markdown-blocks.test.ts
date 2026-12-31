import { describe, expect, it } from "vitest";
import { createBlockParser, parseBlocks, splitTableRow, type Block } from "./markdown-blocks";

function shape(blocks: ReadonlyArray<Block>): unknown[] {
  return blocks.map((block) => {
    switch (block.type) {
      case "list": return { [block.ordered ? "ol" : "ul"]: block.items.map((item) => [item.number ?? item.checked ?? "•", ...shape(item.blocks)]) };
      case "quote": return { quote: shape(block.blocks) };
      case "line": return block.text;
      case "code": return { code: block.code, info: block.info };
      case "spacer": return "␣";
      default: return block.type;
    }
  });
}

const parse = (text: string): unknown[] => shape(parseBlocks(text).map(({ block }) => block));

/** 流式输出中容易改变前文含义的写法 */
const SAMPLES = [
  "正文\n\n```c++ title=\"a b.cpp\"\nint a; // `x`\n\n# 不是标题\n```\n\n之后",
  "- 一\n  - 二\n\n    第二段\n\n    ```sh\n    ls | wc\n    ```\n  1. 有序\n- [x] 完成\n\n- 隔一行仍是同一个列表\n文字",
  "1. 首项\n```js\n顶格的代码()\n```\n2. 次项\n   续行\n\n\n10) 换了记号",
  "a | b\n--- | :-:\n1 | `x|y`\n2 \\| 3 | 4\n结束\n| 不是 | 表格 |",
  "> 引用\n> - 列表\n>\n> ```\n> 代码\n> ```\n普通\n\n---\n***\n## 标题 ##\n",
  "~~~md\n```\n嵌套\n```\n~~~\n- \n-\n\n-- \n",
  "- 列表里没有缩进的代码\n  ```py\nprint(1)\n  ```\n- 下一项\n\n\ttab 缩进的续行\n",
];

describe("Markdown 块级解析", () => {
  it.each(SAMPLES)("逐字追加与一次性解析的结果始终一致：%j", (sample) => {
    const feed = createBlockParser();
    for (let end = 1; end <= sample.length; end += 1) {
      const text = sample.slice(0, end);
      expect(feed(text)).toEqual(parseBlocks(text));
    }
  });

  it("随机拼接与随机分段下仍然一致", () => {
    // 固定种子的线性同余，失败时可以复现
    let seed = 20261231;
    const next = (limit: number): number => {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      return seed % limit;
    };
    const lines = [...new Set(SAMPLES.flatMap((sample) => sample.split("\n")))];
    for (let round = 0; round < 60; round += 1) {
      const text = Array.from({ length: 14 }, () => lines[next(lines.length)]).join("\n");
      const feed = createBlockParser();
      for (let end = 0; end < text.length;) {
        end = Math.min(text.length, end + 1 + next(9));
        expect(feed(text.slice(0, end))).toEqual(parseBlocks(text.slice(0, end)));
      }
    }
  });

  it("追加文字时，之前的块沿用同一个对象；内容被改写后重新解析", () => {
    const feed = createBlockParser();
    const before = feed("第一段\n\n第二段\n\n第三段\n\n第四");
    const after = feed("第一段\n\n第二段\n\n第三段\n\n第四段写完了");
    expect(after.slice(0, 6).every((entry, index) => entry === before[index])).toBe(true);
    expect(after.at(-1)).not.toBe(before.at(-1));
    expect(feed("改写")).toEqual(parseBlocks("改写"));
  });

  it("嵌套列表保留层级、原编号和任务状态，列表项可以带段落与代码", () => {
    expect(parse("3. 三\n   - 子项\n     1. 孙项\n\n   补充说明\n4. 四\n- [ ] 待办\n- [X] 完成")).toEqual([
      { ol: [["3.", "三", { ul: [["•", "子项", { ol: [["1.", "孙项"]] }]] }, "␣", "补充说明"], ["4.", "四"]] },
      { ul: [[false, "待办"], [true, "完成"]] },
    ]);
  });

  it("围栏按标记与长度配对，附加信息原样保留，没有闭合时到末尾都是代码", () => {
    expect(parse("````md\n```\n内层\n```\n````")).toEqual([{ code: "```\n内层\n```", info: "md" }]);
    expect(parse("~~~c#\n```\n~~~")).toEqual([{ code: "```", info: "c#" }]);
    expect(parse("```python\n# 注释\n- x\n")).toEqual([{ code: "# 注释\n- x\n", info: "python" }]);
    expect(parse("```单行``` 不是围栏")).toEqual(["```单行``` 不是围栏"]);
  });

  it("单元格里的转义竖线与行内代码不拆列", () => {
    expect(splitTableRow("| a \\| b | `x | y` | ``p ` | q`` |")).toEqual(["a | b", "`x | y`", "``p ` | q``"]);
    expect(splitTableRow("未闭合 ` 的反引号 | 照常拆列")).toEqual(["未闭合 ` 的反引号", "照常拆列"]);
    expect(splitTableRow("| 空 | |")).toEqual(["空", ""]);
  });
});
