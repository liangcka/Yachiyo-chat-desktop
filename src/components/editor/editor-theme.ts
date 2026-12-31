import type { editor } from "monaco-editor";

/** 主题名与全局主题状态（"light" | "dark"）直接对齐 */
export type EditorThemeName = "yachiyo-dark" | "yachiyo-light";

interface Palette {
  /** 与 features/highlight/highlight.css 的 --code-* 相同：编辑器与对话里的代码是同一套配色 */
  comment: string;
  keyword: string;
  string: string;
  number: string;
  title: string;
  type: string;
  attr: string;
  tag: string;
  meta: string;
  /** 其余取自 tokens.css：代码底色、浮层底色与文字 */
  background: string;
  overlay: string;
  text: string;
  muted: string;
  /** 行号等弱化文字 */
  dim: string;
  /** 选区、当前行与边框都由它加不同的透明度得到 */
  tint: string;
  added: string;
  removed: string;
}

export const editorPalettes: Record<EditorThemeName, Palette> = {
  "yachiyo-dark": {
    comment: "#8f94b2", keyword: "#b9a5ff", string: "#9ed6a6", number: "#f0b37e", title: "#8fb4ff",
    type: "#7dd0d6", attr: "#c9b6e8", tag: "#f296a4", meta: "#dcc588",
    background: "#11121a", overlay: "#1b1c26", text: "#e8e9f3", muted: "#b4b7cc", dim: "#5b5e78", tint: "#8f9bff",
    added: "#3fb950", removed: "#e5534b",
  },
  "yachiyo-light": {
    comment: "#62656f", keyword: "#6f3cc3", string: "#1b6b38", number: "#96480a", title: "#2450b5",
    type: "#0c636c", attr: "#6d3f86", tag: "#a82c46", meta: "#725500",
    background: "#ffffff", overlay: "#ffffff", text: "#1f1f1f", muted: "#55575e", dim: "#8c8c8c", tint: "#4a5bd4",
    added: "#1a7f37", removed: "#bf1323",
  },
};

export function editorTheme(name: EditorThemeName): editor.IStandaloneThemeData {
  const color = editorPalettes[name];
  const rule = (token: string, value: string) => ({ token, foreground: value.slice(1) });
  return {
    base: name === "yachiyo-dark" ? "vs-dark" : "vs",
    inherit: true,
    rules: [
      rule("", color.text),
      rule("comment", color.comment),
      rule("keyword", color.keyword),
      rule("string", color.string),
      rule("string.key", color.title),
      rule("regexp", color.string),
      rule("number", color.number),
      rule("type", color.type),
      rule("keyword.type", color.type),
      rule("type.identifier", color.type),
      rule("identifier", color.text),
      rule("delimiter", color.muted),
      rule("tag", color.tag),
      rule("metatag", color.meta),
      rule("annotation", color.meta),
      rule("attribute.name", color.attr),
      rule("attribute.value", color.string),
      rule("variable", color.attr),
    ],
    colors: {
      "editor.background": color.background,
      "editor.foreground": color.text,
      "editorLineNumber.foreground": color.dim,
      "editorLineNumber.activeForeground": color.muted,
      "editor.selectionBackground": `${color.tint}42`,
      "editor.inactiveSelectionBackground": `${color.tint}26`,
      "editor.lineHighlightBackground": `${color.tint}10`,
      "editor.lineHighlightBorder": "#00000000",
      "editor.wordHighlightBackground": `${color.tint}1f`,
      "editor.wordHighlightStrongBackground": `${color.tint}33`,
      "editor.findMatchBackground": `${color.number}66`,
      "editor.findMatchHighlightBackground": `${color.number}33`,
      "editorCursor.foreground": color.text,
      "editorIndentGuide.background1": `${color.tint}1a`,
      "editorIndentGuide.activeBackground1": `${color.tint}4d`,
      "editorBracketHighlight.foreground1": color.meta,
      "editorBracketHighlight.foreground2": color.keyword,
      "editorBracketHighlight.foreground3": color.title,
      "editorBracketMatch.background": `${color.tint}26`,
      "editorBracketMatch.border": "#00000000",
      "editorOverviewRuler.border": "#00000000",
      "editorWidget.background": color.overlay,
      "editorWidget.border": `${color.tint}26`,
      "editorSuggestWidget.background": color.overlay,
      "editorSuggestWidget.selectedBackground": `${color.tint}26`,
      "editorHoverWidget.background": color.overlay,
      "scrollbar.shadow": "#00000000",
      "scrollbarSlider.background": `${color.muted}26`,
      "scrollbarSlider.hoverBackground": `${color.muted}40`,
      "scrollbarSlider.activeBackground": `${color.muted}59`,
      "minimap.background": color.background,
      "diffEditor.insertedTextBackground": `${color.added}26`,
      "diffEditor.insertedLineBackground": `${color.added}14`,
      "diffEditor.removedTextBackground": `${color.removed}26`,
      "diffEditor.removedLineBackground": `${color.removed}14`,
    },
  };
}
