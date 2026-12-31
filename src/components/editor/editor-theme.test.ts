import { beforeAll, describe, expect, it, vi } from "vitest";
import { editorPalettes, editorTheme } from "./editor-theme";

describe("编辑器配色", () => {
  let css = "";
  beforeAll(async () => {
    // Vitest 会清空导入的样式内容，只能直接读文件
    const { readFileSync } = await vi.importActual<{ readFileSync: (path: string, encoding: "utf8") => string }>("node:fs");
    css = readFileSync("src/features/highlight/highlight.css", "utf8");
  });

  const codeColors = (selector: string) => {
    const block = css.slice(css.indexOf(`${selector} {`)).split("}")[0] ?? "";
    return Object.fromEntries([...block.matchAll(/--code-(\w+):\s*(#[0-9a-f]{6})/gu)].map((match) => [match[1], match[2]]));
  };

  it.each([["yachiyo-dark", ":root"], ["yachiyo-light", "[data-theme=\"light\"]"]] as const)("%s 的语法颜色与对话里的代码一致", (name, selector) => {
    const colors = codeColors(selector);
    expect(Object.keys(colors)).toHaveLength(9);
    expect(editorPalettes[name]).toMatchObject(colors);
  });

  it("颜色都是 Monaco 能识别的格式", () => {
    for (const name of ["yachiyo-dark", "yachiyo-light"] as const) {
      const theme = editorTheme(name);
      expect(theme.rules.every((rule) => /^[0-9a-f]{6}$/u.test(rule.foreground ?? ""))).toBe(true);
      expect(Object.values(theme.colors).every((color) => /^#[0-9a-f]{6}([0-9a-f]{2})?$/u.test(color ?? ""))).toBe(true);
    }
  });
});
