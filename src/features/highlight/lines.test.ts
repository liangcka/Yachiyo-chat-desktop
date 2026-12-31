import { describe, expect, it } from "vitest";
import { highlightLines } from "./index";

describe("按行着色", () => {
  it("跨行字符串保留空行、末尾换行及实体原文", async () => {
    const source = "const s = `a\n\n<&'b`;\n";
    const lines = await highlightLines(source, "tsx");
    expect(lines?.map(line => line.map(part => part.text).join("")).join("\n")).toBe(source);
    expect(lines?.[2][0].className).toContain("hljs-string");
  });

  it.each(["sh", "ps1", "c#", "c++", "vue", "ts", "tsx"])("支持别名 %s", async language => {
    expect(await highlightLines("test", language)).toHaveLength(1);
  });

  it("未知语言、超出字节或行数上限时降级", async () => {
    for (const lang of ["", "unknown-lang", "constructor"]) expect(await highlightLines("const a = 1", lang)).toBeUndefined();
    expect(await highlightLines("中".repeat(35000), "ts")).toBeUndefined();
    expect(await highlightLines("\n".repeat(3000), "ts")).toBeUndefined();
  });
});
