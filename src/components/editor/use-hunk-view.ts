import { useCallback, useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { ReviewHunk } from "./diff-merge";

/** 一次最多渲染这么多行，锁文件之类的大改动由用户决定是否继续显示 */
const ROWS_PER_PAGE = 2000;
const WRAP_KEY = "yachiyo-review-wrap";

function readWrap(): boolean {
  try { return localStorage.getItem(WRAP_KEY) === "true"; } catch { return false; }
}

export interface HunkView {
  readonly hunks: ReadonlyArray<ReviewHunk>;
  /** 当前所在的块，从 0 开始 */
  readonly current: number;
  /** 渲染的行数上限 */
  readonly rows: number;
  readonly wrap: boolean;
  readonly jump: (delta: 1 | -1) => void;
  readonly showMore: () => void;
  readonly toggleWrap: () => void;
  /** 用户滚动后更新当前所在的块 */
  readonly followScroll: () => void;
}

/**
 * 差异区的浏览状态：逐块跳转（F7 / Shift+F7）、自动换行偏好与分批显示。换文件后从头开始。
 * 返回视图与滚动容器的 ref，两者都交给 HunkList
 */
export function useHunkView(hunks: ReadonlyArray<ReviewHunk>, file: string | null): [HunkView, RefObject<HTMLDivElement | null>] {
  const listRef = useRef<HTMLDivElement>(null);
  const [wrap, setWrap] = useState(readWrap);
  const [saved, setSaved] = useState({ file, current: 0, rows: ROWS_PER_PAGE });
  const position = saved.file === file ? saved : { file, current: 0, rows: ROWS_PER_PAGE };
  const current = Math.min(position.current, Math.max(0, hunks.length - 1));
  const { rows } = position;
  const pendingJump = useRef<number | undefined>(undefined);
  /** 跳转后的滚动位置：末尾的块到不了顶部，由此产生的滚动事件不得改写当前块 */
  const jumpedTo = useRef<number | undefined>(undefined);

  const jump = useCallback((delta: 1 | -1) => {
    if (hunks.length === 0) return;
    const next = Math.min(hunks.length - 1, Math.max(0, current + delta));
    const needed = hunks.slice(0, next + 1).reduce((total, hunk) => total + hunk.lines.length, 0);
    pendingJump.current = next;
    setSaved({ file, current: next, rows: Math.max(rows, needed) });
  }, [hunks, current, file, rows]);

  // 目标块可能刚刚才渲染出来，等提交后再滚动
  useLayoutEffect(() => {
    const list = listRef.current;
    if (pendingJump.current === undefined || list === null) return;
    const target = list.querySelectorAll<HTMLElement>("[data-hunk]")[pendingJump.current];
    pendingJump.current = undefined;
    if (target === undefined) return;
    list.scrollTop = target.offsetTop;
    jumpedTo.current = list.scrollTop;
  });

  const followScroll = useCallback(() => {
    const list = listRef.current;
    if (list === null) return;
    if (jumpedTo.current !== undefined && Math.abs(list.scrollTop - jumpedTo.current) < 2) return;
    jumpedTo.current = undefined;
    const above = Array.from(list.querySelectorAll<HTMLElement>("[data-hunk]")).filter((element) => element.offsetTop <= list.scrollTop + 1);
    const visible = Math.max(0, above.length - 1);
    setSaved((value) => (value.file === file && value.current === visible ? value : { file, current: visible, rows }));
  }, [file, rows]);

  const showMore = useCallback(() => setSaved({ file, current, rows: rows + ROWS_PER_PAGE }), [file, current, rows]);

  const toggleWrap = useCallback(() => {
    const next = !wrap;
    setWrap(next);
    try { localStorage.setItem(WRAP_KEY, String(next)); } catch { /* 存储受限时只在本次有效 */ }
  }, [wrap]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent): void => {
      if (event.key !== "F7" || event.ctrlKey || event.altKey || event.metaKey) return;
      // 终端里的程序与代码编辑器有自己的 F7
      if (event.target instanceof Element && event.target.closest("[data-terminal], .monaco-editor")) return;
      event.preventDefault();
      jump(event.shiftKey ? -1 : 1);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [jump]);

  return [{ hunks, current, rows, wrap, jump, showMore, toggleWrap, followScroll }, listRef];
}
