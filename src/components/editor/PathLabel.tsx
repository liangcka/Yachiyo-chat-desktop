import "./path-label.css";

/** 文件路径：空间不够时先压缩目录，文件名尽量完整 */
export function PathLabel({ path }: { path: string }) {
  const split = path.lastIndexOf("/") + 1;
  return (
    <span className="path-label">
      {split > 0 ? <span className="path-label__directory">{path.slice(0, split)}</span> : null}
      <span className="path-label__name">{path.slice(split)}</span>
    </span>
  );
}
