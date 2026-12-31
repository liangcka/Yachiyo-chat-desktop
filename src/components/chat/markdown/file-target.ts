/** 识别正文里指向项目内文件的路径。宁可漏认，也不把包名、命令、网址、日期当成路径 */

export interface FileTarget {
  readonly path: string;
  readonly line?: number;
  readonly column?: number;
}

const EXTENSIONS = new Set((
  "astro bash bat c cc cfg cjs clj cmake conf cpp cs css csv cts cxx dart diff dockerfile ejs elm env erl ex exs fish frag glsl go "
  + "gradle graphql groovy h hbs hpp hs htm html hxx ini ipynb java js json json5 jsonc jsx kt kts less lock log lua m markdown md mdx "
  + "mjs mm mts nix patch php pl plist prisma properties proto ps1 psm1 py pyi r rb rs sass scala scss sh sql svelte svg swift tex tf "
  + "toml ts tsx txt vb vert vue wasm xml yaml yml zig zsh"
).split(" "));

/** 没有扩展名但确定是文件的名字 */
const KNOWN_FILES = /^(?:Dockerfile|Makefile|CMakeLists\.txt|LICENSE|Procfile|Gemfile|Rakefile|\.(?:gitignore|gitattributes|editorconfig|dockerignore|npmrc|nvmrc|prettierrc|eslintrc|env(?:\.[\w-]+)?))$/u;

/** `highlight.js`、`socket.io` 这类包名和单独的文件名长得一样，没有目录或行号时不认 */
const AMBIGUOUS_ALONE = new Set(["js", "io", "net"]);

const LOCATION = /(?::(\d{1,7})(?::(\d{1,5}))?(?:-\d{1,7})?|#L(\d{1,7})(?:C(\d{1,5}))?(?:-L?\d{1,7}(?:C\d{1,5})?)?)$/u;

export function parseFileTarget(raw: string): FileTarget | undefined {
  const text = raw.trim();
  if (text.length === 0 || text.length > 260 || /[\s<>"|?*`]/u.test(text)) return undefined;
  const location = LOCATION.exec(text);
  const path = (location === null ? text : text.slice(0, location.index)).replace(/\\/gu, "/").replace(/^(?:\.\/)+/u, "");
  // 盘符、协议、绝对路径、用户目录与作用域包名都不属于项目内的相对路径
  if (/^[/~@]|:/u.test(path)) return undefined;
  const segments = path.split("/");
  if (segments.some((segment) => segment === "" || segment === "." || segment === "..")) return undefined;
  const name = segments[segments.length - 1];
  const extension = /[^.]\.([A-Za-z][A-Za-z0-9]*)$/u.exec(name)?.[1].toLowerCase();
  const known = KNOWN_FILES.test(name) || (extension !== undefined && EXTENSIONS.has(extension));
  if (!known) return undefined;
  if (segments.length === 1 && location === null && extension !== undefined && AMBIGUOUS_ALONE.has(extension)) return undefined;
  const line = location?.[1] ?? location?.[3];
  const column = location?.[2] ?? location?.[4];
  return {
    path,
    ...(line !== undefined ? { line: Number(line) } : {}),
    ...(column !== undefined ? { column: Number(column) } : {}),
  };
}
