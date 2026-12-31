import type { ReactNode } from "react";

export interface PaletteItem {
  key: string;
  content: ReactNode;
  /** 缺省时该项不能执行，内容里应写明原因 */
  run?: () => void;
}

export interface PaletteSection {
  key: string;
  heading?: ReactNode;
  items: readonly PaletteItem[];
}

/** 一种模式当前要显示的内容；键盘导航、选中与执行由面板统一处理 */
export interface PaletteView {
  sections: readonly PaletteSection[];
  /** 没有任何结果时的说明 */
  empty?: ReactNode;
  /** 底部的状态文字：数量、截断说明或错误 */
  status?: ReactNode;
  /** 结果属于上一次查询，新的结果还没到 */
  stale?: boolean;
}

/** 高亮命中的字符。offset 是 text 在被匹配文字中的起点，positions 按被匹配文字计 */
export function HighlightedText({ text, positions, offset = 0 }: { text: string; positions: readonly number[]; offset?: number }) {
  const parts: ReactNode[] = [];
  let end = 0;
  for (let index = 0; index < positions.length; index += 1) {
    const start = positions[index] - offset;
    if (start < end || start >= text.length) continue;
    let stop = start + 1;
    while (index + 1 < positions.length && positions[index + 1] - offset === stop && stop < text.length) {
      stop += 1;
      index += 1;
    }
    if (start > end) parts.push(text.slice(end, start));
    parts.push(<mark key={start}>{text.slice(start, stop)}</mark>);
    end = stop;
  }
  if (end < text.length) parts.push(text.slice(end));
  return <>{parts}</>;
}
