import { File, FileCode, FileJson, FileText, Image as ImageIcon } from "lucide-react";

const CODE = new Set(["ts", "tsx", "js", "jsx", "mjs", "cjs", "rs", "go", "py", "c", "h", "cpp", "java", "kt", "swift", "rb", "php", "cs", "vue", "css", "scss", "html", "sh", "ps1"]);
const DATA = new Set(["json", "yaml", "yml", "toml"]);
const TEXT = new Set(["md", "txt", "doc", "rst"]);
const IMAGE = new Set(["png", "jpg", "jpeg", "svg", "webp", "gif", "ico"]);

/** 按扩展名选择图标；className 之外再带上 --code / --data / --text / --img 修饰类，供各处配色 */
export function FileTypeIcon({ path, className, size = 14 }: { path: string; className: string; size?: number }) {
  const extension = path.split(".").pop()?.toLowerCase() ?? "";
  const [Icon, kind] = CODE.has(extension) ? [FileCode, "code"] as const
    : DATA.has(extension) ? [FileJson, "data"] as const
      : TEXT.has(extension) ? [FileText, "text"] as const
        : IMAGE.has(extension) ? [ImageIcon, "img"] as const
          : [File, undefined] as const;
  return <Icon size={size} aria-hidden="true" className={kind === undefined ? className : `${className} ${className}--${kind}`} />;
}
