import { describe, expect, it } from "vitest";
import { cleanCommitMessage, commitPrompt, subjectLength } from "./commit-message";

describe("cleanCommitMessage", () => {
  it("去掉代码块、引导语与多余空行", () => {
    expect(cleanCommitMessage("```text\n提交说明：修复月相计算\r\n\r\n\r\n- 改用朔望月长度\n```\n")).toBe("修复月相计算\n\n- 改用朔望月长度");
  });

  it("流式输出到一半时也不会露出代码块标记", () => {
    expect(cleanCommitMessage("```\n修复月")).toBe("修复月");
  });

  it("正文里的内容原样保留", () => {
    const message = "feat: 支持导出\n\n用法：\n- `export --all`";
    expect(cleanCommitMessage(message)).toBe(message);
  });
});

it("按用户看到的字数计算标题长度", () => {
  expect(subjectLength("修复 🌙 图标  \n正文")).toBe(7);
});

describe("commitPrompt", () => {
  const material = { summary: "M\tsrc/a.ts", diff: "-1\n+2\n", truncated: false, recent: ["feat: 初始版本"] };

  it("带上历史标题、草稿、文件与差异", () => {
    const prompt = commitPrompt(material, "修一下 a", false);
    for (const part of ["- feat: 初始版本", "修一下 a", "M\tsrc/a.ts", "-1\n+2"]) expect(prompt).toContain(part);
  });

  it("没有的部分不留空标题，差异被截断时说明", () => {
    const prompt = commitPrompt({ ...material, recent: [], truncated: true }, "", false);
    expect(prompt).not.toContain("最近的提交标题");
    expect(prompt).not.toContain("草稿");
    expect(prompt).toContain("省略了一部分");
  });
});
