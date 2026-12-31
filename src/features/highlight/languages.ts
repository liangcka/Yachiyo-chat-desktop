import type { LanguageFn } from "highlight.js";

type Loader = () => Promise<{ default: LanguageFn }>;

/** 每种语言单独成包，用到时才下载 */
export const LANGUAGES: Readonly<Record<string, Loader>> = {
  bash: () => import("highlight.js/lib/languages/bash"),
  c: () => import("highlight.js/lib/languages/c"),
  clojure: () => import("highlight.js/lib/languages/clojure"),
  cmake: () => import("highlight.js/lib/languages/cmake"),
  cpp: () => import("highlight.js/lib/languages/cpp"),
  csharp: () => import("highlight.js/lib/languages/csharp"),
  css: () => import("highlight.js/lib/languages/css"),
  dart: () => import("highlight.js/lib/languages/dart"),
  diff: () => import("highlight.js/lib/languages/diff"),
  dockerfile: () => import("highlight.js/lib/languages/dockerfile"),
  dos: () => import("highlight.js/lib/languages/dos"),
  elixir: () => import("highlight.js/lib/languages/elixir"),
  erlang: () => import("highlight.js/lib/languages/erlang"),
  fsharp: () => import("highlight.js/lib/languages/fsharp"),
  glsl: () => import("highlight.js/lib/languages/glsl"),
  go: () => import("highlight.js/lib/languages/go"),
  graphql: () => import("highlight.js/lib/languages/graphql"),
  groovy: () => import("highlight.js/lib/languages/groovy"),
  haskell: () => import("highlight.js/lib/languages/haskell"),
  http: () => import("highlight.js/lib/languages/http"),
  ini: () => import("highlight.js/lib/languages/ini"),
  java: () => import("highlight.js/lib/languages/java"),
  javascript: () => import("highlight.js/lib/languages/javascript"),
  json: () => import("highlight.js/lib/languages/json"),
  kotlin: () => import("highlight.js/lib/languages/kotlin"),
  latex: () => import("highlight.js/lib/languages/latex"),
  less: () => import("highlight.js/lib/languages/less"),
  lua: () => import("highlight.js/lib/languages/lua"),
  makefile: () => import("highlight.js/lib/languages/makefile"),
  markdown: () => import("highlight.js/lib/languages/markdown"),
  nginx: () => import("highlight.js/lib/languages/nginx"),
  nix: () => import("highlight.js/lib/languages/nix"),
  objectivec: () => import("highlight.js/lib/languages/objectivec"),
  perl: () => import("highlight.js/lib/languages/perl"),
  php: () => import("highlight.js/lib/languages/php"),
  powershell: () => import("highlight.js/lib/languages/powershell"),
  properties: () => import("highlight.js/lib/languages/properties"),
  protobuf: () => import("highlight.js/lib/languages/protobuf"),
  python: () => import("highlight.js/lib/languages/python"),
  r: () => import("highlight.js/lib/languages/r"),
  ruby: () => import("highlight.js/lib/languages/ruby"),
  rust: () => import("highlight.js/lib/languages/rust"),
  scala: () => import("highlight.js/lib/languages/scala"),
  scss: () => import("highlight.js/lib/languages/scss"),
  sql: () => import("highlight.js/lib/languages/sql"),
  swift: () => import("highlight.js/lib/languages/swift"),
  typescript: () => import("highlight.js/lib/languages/typescript"),
  vbnet: () => import("highlight.js/lib/languages/vbnet"),
  xml: () => import("highlight.js/lib/languages/xml"),
  yaml: () => import("highlight.js/lib/languages/yaml"),
};

/** 语法里嵌套了其他语言（JSX、模板字符串、style 与 script），缺了就退化成纯文本 */
export const EMBEDDED: Readonly<Record<string, ReadonlyArray<string>>> = {
  javascript: ["xml", "css"],
  typescript: ["javascript", "xml", "css"],
  xml: ["javascript", "css"],
  markdown: ["xml"],
  php: ["xml"],
};

const ALIASES: Readonly<Record<string, string>> = {
  astro: "xml", bat: "dos", batch: "dos", "c#": "csharp", "c++": "cpp", cc: "cpp", cjs: "javascript", clj: "clojure", cljs: "clojure",
  cmd: "dos", conf: "ini", console: "bash", cs: "csharp", cts: "typescript", cxx: "cpp", docker: "dockerfile", env: "properties",
  erl: "erlang", ex: "elixir", exs: "elixir", "f#": "fsharp", fish: "bash", frag: "glsl", fs: "fsharp", golang: "go", gql: "graphql",
  gradle: "groovy", h: "c", hbs: "xml", hpp: "cpp", hs: "haskell", htm: "xml", html: "xml", hxx: "cpp", js: "javascript", json5: "json",
  jsonc: "json", jsx: "javascript", kt: "kotlin", kts: "kotlin", make: "makefile", md: "markdown", mdx: "markdown", mjs: "javascript",
  mk: "makefile", mm: "objectivec", mts: "typescript", node: "javascript", objc: "objectivec", patch: "diff", pl: "perl", plist: "xml",
  proto: "protobuf", ps: "powershell", ps1: "powershell", psd1: "powershell", psm1: "powershell", pwsh: "powershell", py: "python",
  py3: "python", pyi: "python", python3: "python", rb: "ruby", rs: "rust", sass: "scss", sh: "bash", shell: "bash", shellscript: "bash",
  svelte: "xml", svg: "xml", tex: "latex", toml: "ini", ts: "typescript", tsx: "typescript", vb: "vbnet", vert: "glsl", vue: "xml",
  xaml: "xml", xhtml: "xml", yml: "yaml", zsh: "bash",
};

const FILE_NAMES: Readonly<Record<string, string>> = {
  "cmakelists.txt": "cmake", dockerfile: "dockerfile", gemfile: "ruby", makefile: "makefile", rakefile: "ruby",
};

/** 语言名归一；不认识的返回 undefined，按纯文本显示，不去猜 */
export function resolveLanguage(name: string): string | undefined {
  const key = name.trim().toLowerCase();
  if (Object.hasOwn(LANGUAGES, key)) return key;
  return Object.hasOwn(ALIASES, key) ? ALIASES[key] : undefined;
}

export function languageOfPath(path: string): string | undefined {
  const name = path.split(/[\\/]/u).at(-1)?.toLowerCase() ?? "";
  if (Object.hasOwn(FILE_NAMES, name)) return FILE_NAMES[name];
  if (name.startsWith(".env")) return "properties";
  const dot = name.lastIndexOf(".");
  return dot === -1 ? undefined : resolveLanguage(name.slice(dot + 1));
}
