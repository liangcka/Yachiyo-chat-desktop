import { useEffect, useRef } from "react";
import { languageForPath } from "../editor/editor-language";
import { editorThemeFor, loadMonaco } from "../editor/monaco-loader";

type Monaco = typeof import("monaco-editor");
type DiffEditor = import("monaco-editor").editor.IStandaloneDiffEditor;

/** 整份文件的只读对比；宽度足够时左右并排，不够时由 Monaco 改为上下穿插 */
export function CompareView({ path, before, after, resolvedTheme }: { path: string; before: string; after: string; resolvedTheme: "light" | "dark" }) {
  const container = useRef<HTMLDivElement>(null);
  const editor = useRef<DiffEditor | null>(null);

  useEffect(() => {
    let disposed = false;
    let models: ReturnType<typeof createModels> | undefined;
    const createModels = (monaco: Monaco) => {
      const language = languageForPath(path);
      return { original: monaco.editor.createModel(before, language), modified: monaco.editor.createModel(after, language) };
    };
    void loadMonaco().then((monaco) => {
      if (disposed || container.current === null) return;
      editor.current ??= monaco.editor.createDiffEditor(container.current, {
        readOnly: true, renderSideBySide: true, automaticLayout: true, fontSize: 12, renderOverviewRuler: false, originalEditable: false, scrollBeyondLastLine: false,
      });
      models = createModels(monaco);
      editor.current.setModel(models);
    });
    return () => {
      disposed = true;
      editor.current?.setModel(null);
      models?.original.dispose();
      models?.modified.dispose();
    };
  }, [path, before, after]);

  // 主题是全局设置，与文件内容分开更新
  useEffect(() => {
    void loadMonaco().then((monaco) => monaco.editor.setTheme(editorThemeFor(resolvedTheme)));
  }, [resolvedTheme]);

  useEffect(() => () => {
    editor.current?.dispose();
    editor.current = null;
  }, []);

  return <div ref={container} className="review-compare" />;
}
