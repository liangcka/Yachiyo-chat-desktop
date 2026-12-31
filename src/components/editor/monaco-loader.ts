import type * as Monaco from "monaco-editor";
import { editorTheme, type EditorThemeName } from "./editor-theme";

/**
 * Monaco 懒加载单例：仅在实际打开编辑器视图时才拉取 Monaco 主包与 worker，
 * Web/PWA 首屏不承担其体积成本。
 * Vite 8（rolldown）不支持 `?worker` 导入查询，worker 采用官方 `new URL` 内联字面量形式打包；
 * 路径须写死在 new URL 内（插件静态分析），相对本文件定位 node_modules。
 */
let monacoPromise: Promise<typeof import("monaco-editor")> | null = null;
let loadedMonaco: typeof Monaco | undefined;

/** 焦点所在编辑器里选中的文字；焦点不在编辑器里时返回 undefined */
export function focusedEditorSelection(): string | undefined {
  const editor = loadedMonaco?.editor.getEditors().find((candidate) => candidate.hasTextFocus());
  const selection = editor?.getSelection();
  return selection ? editor?.getModel()?.getValueInRange(selection) : undefined;
}

export function loadMonaco(): Promise<typeof import("monaco-editor")> {
  if (!monacoPromise) {
    monacoPromise = (async () => {
      const monaco = await import("monaco-editor");

      self.MonacoEnvironment = {
        getWorker(_workerId: string, label: string): Worker {
          if (label === "typescript" || label === "javascript") {
            return new Worker(
              new URL("../../../node_modules/monaco-editor/esm/vs/language/typescript/ts.worker.js", import.meta.url),
              { type: "module" },
            );
          }
          if (label === "css" || label === "scss" || label === "less") {
            return new Worker(
              new URL("../../../node_modules/monaco-editor/esm/vs/language/css/css.worker.js", import.meta.url),
              { type: "module" },
            );
          }
          if (label === "html" || label === "handlebars" || label === "razor") {
            return new Worker(
              new URL("../../../node_modules/monaco-editor/esm/vs/language/html/html.worker.js", import.meta.url),
              { type: "module" },
            );
          }
          if (label === "json") {
            return new Worker(
              new URL("../../../node_modules/monaco-editor/esm/vs/language/json/json.worker.js", import.meta.url),
              { type: "module" },
            );
          }
          return new Worker(
            new URL("../../../node_modules/monaco-editor/esm/vs/editor/editor.worker.js", import.meta.url),
            { type: "module" },
          );
        },
      };

      for (const name of ["yachiyo-dark", "yachiyo-light"] as const) monaco.editor.defineTheme(name, editorTheme(name));
      loadedMonaco = monaco;
      return monaco;
    })();
  }
  return monacoPromise;
}

export function editorThemeFor(resolvedTheme: "light" | "dark"): EditorThemeName {
  return resolvedTheme === "light" ? "yachiyo-light" : "yachiyo-dark";
}
