import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent, type PointerEvent } from "react";
import { CaseSensitive, FolderOpen, Regex, Search, WholeWord } from "lucide-react";
import type { EditorLocation } from "../../app/use-editor-workspace";
import type { PaletteCommand } from "../../features/palette/commands";
import { MODE_PREFIX, parsePaletteQuery, type PaletteMode } from "../../features/palette/query";
import { useLocale } from "../../i18n/locale-context";
import { isDesktopApp } from "../../services/app-platform";
import type { PaletteView } from "./palette/view";
import { useCommandView } from "./palette/use-command-view";
import { lastContentSearch, useContentView, type ContentOptions } from "./palette/use-content-view";
import { useFileView } from "./palette/use-file-view";
import "./palette/command-palette.css";

export interface CommandPaletteProps {
  commands: readonly PaletteCommand[];
  /** 查找文件与内容的项目 */
  workspace?: string | null;
  /** 打开时带入的内容，开头的符号决定模式 */
  initialQuery?: string;
  /** 编辑器正在显示的文件 */
  currentFile?: { path: string; lines: number };
  onOpenFile?: (path: string, location?: EditorLocation) => void;
  onPickProject?: () => void;
  onClose: () => void;
}

const STORAGE_CONTENT_OPTIONS = "yachiyo-content-search-options";
const PAGE = 8;

function readContentOptions(): ContentOptions {
  try {
    const stored = JSON.parse(localStorage.getItem(STORAGE_CONTENT_OPTIONS) ?? "{}") as Partial<ContentOptions> | null;
    return { caseSensitive: stored?.caseSensitive === true, wholeWord: stored?.wholeWord === true, regex: stored?.regex === true };
  } catch {
    return { caseSensitive: false, wholeWord: false, regex: false };
  }
}

/** 打开文件、执行命令、搜索内容与跳到行共用的面板。输入开头的符号决定模式，见 parsePaletteQuery */
export function CommandPalette({ commands, workspace = null, initialQuery = "", currentFile, onOpenFile, onPickProject, onClose }: CommandPaletteProps) {
  const ja = useLocale() === "ja-JP";
  // 浏览器版没有本地文件，只有命令一种模式，不需要前缀
  const desktop = isDesktopApp();
  const [query, setQuery] = useState(() => (initialQuery === MODE_PREFIX.content ? initialQuery + lastContentSearch() : initialQuery));
  const [index, setIndex] = useState(0);
  const [options, setOptions] = useState(readContentOptions);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const followSelection = useRef(false);

  useEffect(() => {
    const previous = document.activeElement;
    input.current?.focus();
    // 带入的搜索词保持选中，直接输入即可替换；前缀留在原处
    const start = Object.values(MODE_PREFIX).some((prefix) => prefix !== "" && initialQuery.startsWith(prefix)) ? 1 : 0;
    input.current?.setSelectionRange(start, input.current.value.length);
    return () => { if (previous instanceof HTMLElement && previous.isConnected) previous.focus(); };
    // 只在打开时执行一次
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const parsed = useMemo(() => (desktop ? parsePaletteQuery(query) : { mode: "command" as const, text: query.trim() }), [desktop, query]);
  const { mode, text, line, column } = parsed;

  const openFile = useCallback((path: string, location?: EditorLocation) => {
    onClose();
    onOpenFile?.(path, location);
  }, [onClose, onOpenFile]);
  const openAtLine = useCallback(
    (path: string) => openFile(path, line === undefined ? undefined : { line, ...(column !== undefined ? { column } : {}) }),
    [column, line, openFile],
  );

  const files = useFileView({ active: mode === "file", workspace, text, currentPath: currentFile?.path, onOpen: openAtLine, ja });
  const found = useCommandView(mode === "command", commands, text, ja);
  const content = useContentView(mode === "content", workspace, { text, ...options }, openFile, ja);
  const target = Math.min(line ?? 1, currentFile?.lines ?? 1);
  const goto: PaletteView = currentFile === undefined
    ? { sections: [], empty: ja ? "先にエディターでファイルを開いてください" : "先在编辑器里打开一个文件" }
    : line === undefined
      ? { sections: [], empty: ja ? `行番号を入力（1〜${currentFile.lines}）` : `输入行号（1 到 ${currentFile.lines}）` }
      : { sections: [{ key: "line", items: [{
        key: "line",
        run: () => openFile(currentFile.path, { line: target, ...(column !== undefined ? { column } : {}) }),
        content: <><span className="command-palette__label">{ja ? `${target} 行目へ移動` : `跳到第 ${target} 行`}</span><span className="command-palette__detail">{currentFile.path}</span></>,
      }] }] };
  const view = { file: files, command: found, content, line: goto }[mode];
  const items = view.sections.flatMap((section) => section.items);
  const selected = Math.min(index, items.length - 1);

  // 只跟随键盘移动，指针划过时不滚动列表
  useEffect(() => {
    if (!followSelection.current) return;
    followSelection.current = false;
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView?.({ block: "nearest" });
  }, [selected]);

  const change = (value: string) => {
    setQuery(value);
    setIndex(0);
    list.current?.scrollTo?.({ top: 0 });
  };

  const switchMode = (next: PaletteMode) => {
    change(MODE_PREFIX[next] + (next === "line" ? "" : text));
    input.current?.focus();
  };

  const choose = (at: number) => {
    const run = items[at]?.run;
    if (run === undefined) return;
    if (mode === "command") onClose();
    run();
  };

  const toggle = (option: keyof ContentOptions) => {
    const next = { ...options, [option]: !options[option] };
    setOptions(next);
    setIndex(0);
    try {
      localStorage.setItem(STORAGE_CONTENT_OPTIONS, JSON.stringify(next));
    } catch {
      /* 存储受限时只在本次生效 */
    }
  };

  const move = (step: number, wrap: boolean) => {
    if (items.length === 0) return;
    followSelection.current = true;
    setIndex(wrap ? (selected + step + items.length) % items.length : Math.max(0, Math.min(items.length - 1, selected + step)));
  };

  const handleKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    // 输入法选词时的回车与方向键属于输入法
    if (event.nativeEvent.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onClose();
    } else if (event.key === "Tab") {
      const stops = Array.from(event.currentTarget.querySelectorAll<HTMLElement>('input, button:not([tabindex="-1"])'));
      const at = stops.indexOf(document.activeElement as HTMLElement);
      event.preventDefault();
      stops[(at + (event.shiftKey ? -1 : 1) + stops.length) % stops.length]?.focus();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      move(event.key === "ArrowDown" ? 1 : -1, true);
    } else if (event.key === "PageDown" || event.key === "PageUp") {
      event.preventDefault();
      move(event.key === "PageDown" ? PAGE : -PAGE, false);
    } else if (event.key === "Enter" && event.target === input.current) {
      event.preventDefault();
      choose(selected);
    } else if (mode === "content" && event.altKey && !event.ctrlKey && !event.metaKey) {
      const option = ({ KeyC: "caseSensitive", KeyW: "wholeWord", KeyR: "regex" } as const)[event.code];
      if (option === undefined) return;
      event.preventDefault();
      toggle(option);
    }
  };

  const rowAt = (event: MouseEvent | PointerEvent): number | undefined => {
    const row = event.target instanceof Element ? event.target.closest<HTMLElement>("[data-index]") : null;
    return row === null ? undefined : Number(row.dataset.index);
  };

  const needsProject = desktop && workspace === null && (mode === "file" || mode === "content");
  const placeholder = !desktop ? (ja ? "会話・モデル・設定を検索…" : "搜索对话、模型或设置…") : ja ? "ファイル名で開く" : "输入文件名打开";
  const labels: Record<PaletteMode, string> = ja
    ? { file: "ファイル名で開く", command: "コマンド・会話・モデル・設定を検索", content: "プロジェクト内を検索", line: "行へ移動" }
    : { file: "按名字打开文件", command: "搜索命令、对话、模型或设置", content: "搜索项目内容", line: "跳到指定行" };
  const modes: [PaletteMode, string][] = ja
    ? [["file", "ファイル"], ["command", "コマンド"], ["content", "内容"], ["line", "行"]]
    : [["file", "文件"], ["command", "命令"], ["content", "内容"], ["line", "行"]];
  const toggles: [keyof ContentOptions, typeof Regex, string][] = [
    ["caseSensitive", CaseSensitive, ja ? "大文字と小文字を区別 (Alt+C)" : "区分大小写 (Alt+C)"],
    ["wholeWord", WholeWord, ja ? "単語単位 (Alt+W)" : "整词匹配 (Alt+W)"],
    ["regex", Regex, ja ? "正規表現 (Alt+R)" : "正则表达式 (Alt+R)"],
  ];

  let flat = -1;
  return (
    <div className="command-palette-backdrop" onPointerDown={(event) => { if (event.target === event.currentTarget) onClose(); }}>
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions -- 在对话框内统一处理 Tab 循环与列表导航 */}
      <section className="command-palette" role="dialog" aria-modal="true" aria-label={ja ? "コマンドパレット" : "命令面板"} onKeyDown={handleKeyDown}>
        <div className="command-palette__input">
          <Search size={17} aria-hidden="true" />
          <input
            ref={input}
            role="combobox"
            aria-label={labels[mode]}
            aria-controls="command-palette-results"
            aria-expanded="true"
            aria-activedescendant={selected >= 0 ? `command-palette-option-${selected}` : undefined}
            autoComplete="off"
            spellCheck={false}
            value={query}
            placeholder={placeholder}
            onChange={(event) => change(event.target.value)}
          />
          {mode === "content" ? (
            <span className="command-palette__options">
              {toggles.map(([option, Icon, label]) => (
                <button key={option} type="button" aria-pressed={options[option]} aria-label={label} title={label} onClick={() => { toggle(option); input.current?.focus(); }}>
                  <Icon size={15} />
                </button>
              ))}
            </span>
          ) : null}
        </div>
        <div
          ref={list}
          id="command-palette-results"
          role="listbox"
          tabIndex={-1}
          aria-label={labels[mode]}
          aria-busy={view.stale === true}
          className="command-palette__results"
          data-mode={mode}
          data-stale={view.stale === true ? "" : undefined}
          onClick={(event) => { const at = rowAt(event); if (at !== undefined) choose(at); }}
          onKeyDown={undefined}
          onPointerMove={(event) => { const at = rowAt(event); if (at !== undefined && at !== selected) setIndex(at); }}
        >
          {needsProject ? (
            <div className="command-palette__empty">
              <p>{ja ? "プロジェクトを開くと、ファイル名や内容で検索できます。" : "打开一个项目后，可以按名字打开文件、搜索项目内容。"}</p>
              <button type="button" className="command-palette__pick" onClick={() => { onClose(); onPickProject?.(); }}>
                <FolderOpen size={14} aria-hidden="true" /> {ja ? "プロジェクトを開く" : "打开项目"}
              </button>
            </div>
          ) : items.length === 0 ? <p className="command-palette__empty">{view.empty}</p> : view.sections.map((section) => section.items.length === 0 ? null : (
            <div key={section.key} role="group" className="command-palette__section">
              {section.heading !== undefined ? <div className="command-palette__heading" role="presentation">{section.heading}</div> : null}
              {section.items.map((item) => {
                flat += 1;
                return (
                  <button
                    key={item.key}
                    id={`command-palette-option-${flat}`}
                    data-index={flat}
                    type="button"
                    role="option"
                    tabIndex={-1}
                    aria-selected={flat === selected}
                    aria-disabled={item.run === undefined}
                    className="command-palette__row"
                  >
                    {item.content}
                  </button>
                );
              })}
            </div>
          ))}
        </div>
        {desktop ? (
          <footer className="command-palette__footer">
            <span className="command-palette__modes">
              {modes.map(([key, label]) => (
                <button key={key} type="button" aria-pressed={mode === key} onClick={() => switchMode(key)}>
                  {MODE_PREFIX[key] !== "" ? <kbd aria-hidden="true">{MODE_PREFIX[key]}</kbd> : null}{label}
                </button>
              ))}
            </span>
            <span className="command-palette__status" role="status">{view.status}</span>
          </footer>
        ) : null}
      </section>
    </div>
  );
}
