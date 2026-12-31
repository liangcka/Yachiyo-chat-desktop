import { useEffect, useMemo, useState } from "react";
import { FileTypeIcon } from "../../FileTypeIcon";
import { cachedFileIndex, loadFileIndex, recentFiles, searchFiles, type FileHit } from "../../../features/palette/file-index";
import { HighlightedText, type PaletteItem, type PaletteView } from "./view";

const MAX_RESULTS = 100;

interface FileViewOptions {
  active: boolean;
  workspace: string | null;
  text: string;
  /** 编辑器正在显示的文件，排在最近文件的末尾，回车即可切到上一个文件 */
  currentPath?: string;
  onOpen: (path: string) => void;
  ja: boolean;
}

function fileItem({ path, positions }: FileHit, onOpen: (path: string) => void): PaletteItem {
  const nameStart = path.lastIndexOf("/") + 1;
  return {
    key: path,
    run: () => onOpen(path),
    content: (
      <>
        <FileTypeIcon path={path} className="command-palette__icon" />
        <span className="command-palette__label"><HighlightedText text={path.slice(nameStart)} positions={positions} offset={nameStart} /></span>
        <span className="command-palette__detail"><HighlightedText text={path.slice(0, Math.max(0, nameStart - 1))} positions={positions} /></span>
      </>
    ),
  };
}

/** 按名字打开文件：清单只取一次，之后在界面侧筛选，输入时不等待磁盘 */
export function useFileView({ active, workspace, text, currentPath, onOpen, ja }: FileViewOptions): PaletteView {
  const [index, setIndex] = useState(() => cachedFileIndex(workspace));
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!active || workspace === null) return;
    let current = true;
    void loadFileIndex(workspace).then((next) => {
      if (!current) return;
      if (next === undefined) setFailed(true);
      else setIndex(next);
    });
    return () => { current = false; };
  }, [active, workspace]);

  return useMemo<PaletteView>(() => {
    if (!active || workspace === null) return { sections: [] };
    const status = index?.truncated === true
      ? (ja ? `ファイルが多いため、先頭の ${index.files.length} 件だけを対象にしています` : `文件过多，只在前 ${index.files.length} 个里查找`)
      : undefined;
    if (text === "") {
      const recent = recentFiles(workspace);
      const ordered = [...recent.filter((path) => path !== currentPath), ...recent.filter((path) => path === currentPath)];
      const known = new Set(recent);
      const others = (index?.files ?? []).filter((file) => !known.has(file.path)).slice(0, MAX_RESULTS - ordered.length);
      return {
        status,
        sections: [
          { key: "recent", heading: ja ? "最近開いたファイル" : "最近打开", items: ordered.map((path) => fileItem({ path, positions: [] }, onOpen)) },
          { key: "all", heading: ja ? "プロジェクトのファイル" : "项目文件", items: others.map(({ path }) => fileItem({ path, positions: [] }, onOpen)) },
        ],
        empty: index === undefined && !failed ? (ja ? "ファイル一覧を読み込み中…" : "正在读取文件清单…") : (ja ? "ファイルがありません" : "没有可打开的文件"),
      };
    }
    if (index === undefined) {
      return { sections: [], empty: failed ? (ja ? "ファイル一覧を読み込めませんでした" : "读取文件清单失败") : (ja ? "ファイル一覧を読み込み中…" : "正在读取文件清单…") };
    }
    return {
      status,
      sections: [{ key: "hits", items: searchFiles(index, text, MAX_RESULTS).map((hit) => fileItem(hit, onOpen)) }],
      empty: ja ? "一致するファイルはありません" : "没有匹配的文件",
    };
  }, [active, currentPath, failed, index, ja, onOpen, text, workspace]);
}
