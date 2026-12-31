import { useCallback, useEffect, useRef, useState, type RefObject } from "react";

/** 距离底部不超过这个高度时视为停在底部 */
const NEAR_BOTTOM_PX = 80;
/** 用户操作之后这段时间内的变化视为由它引起 */
const RECENT_MS = 1000;
/** 平滑滚动的最长时间：Chromium 按距离计算，上限 0.72 秒 */
const SMOOTH_SCROLL_MS = 750;

const distanceToBottom = (element: HTMLElement): number => element.scrollHeight - element.scrollTop - element.clientHeight;
const isRecent = (time: number): boolean => performance.now() - time < RECENT_MS;

/**
 * 内容变长时停留在底部。文字之外，工具卡片、审批、改动小结与失败提示也会改变高度，所以观察尺寸而不是消息内容。
 * 用户向上翻阅后不再跟随，回到底部附近时恢复
 */
export function useStickToBottom(containerRef: RefObject<HTMLElement | null>, contentRef: RefObject<HTMLElement | null>): {
  /** 已经离开底部，需要提供返回的入口 */
  away: boolean;
  scrollToBottom: (smooth: boolean) => void;
} {
  const [away, setAway] = useState(false);
  const state = useRef({ following: true, lastTop: 0, steeredAt: -Infinity, clickedAt: -Infinity, smoothUntil: 0, settle: 0 });

  const scrollToBottom = useCallback((smooth: boolean) => {
    const container = containerRef.current;
    if (container === null) return;
    const current = state.current;
    current.following = true;
    current.clickedAt = -Infinity;
    window.clearTimeout(current.settle);
    if (smooth && !window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      current.smoothUntil = performance.now() + SMOOTH_SCROLL_MS;
      container.scrollTo({ behavior: "smooth", top: container.scrollHeight });
      // 动画的终点在开始时就定下了，期间内容可能又变长
      current.settle = window.setTimeout(() => {
        if (current.following) container.scrollTop = container.scrollHeight;
      }, SMOOTH_SCROLL_MS);
    } else {
      current.smoothUntil = 0;
      container.scrollTop = container.scrollHeight;
    }
  }, [containerRef]);

  useEffect(() => {
    const container = containerRef.current;
    const content = contentRef.current;
    if (container === null || content === null) return;
    const current = state.current;
    const refreshAway = (): void => setAway(!current.following && distanceToBottom(container) > NEAR_BOTTOM_PX);

    const onScroll = (): void => {
      const { scrollTop } = container;
      const distance = distanceToBottom(container);
      // 跟随与平滑滚动只会向下移动，向上移动才是用户在翻阅。有滚轮等操作时移动一点就停止跟随，否则流式输出会不断把人拉回底部
      if (scrollTop < current.lastTop && distance > (isRecent(current.steeredAt) ? 2 : NEAR_BOTTOM_PX)) current.following = false;
      else if (distance <= 2 || (scrollTop > current.lastTop && distance <= NEAR_BOTTOM_PX)) current.following = true;
      current.lastTop = scrollTop;
      refreshAway();
    };
    const steer = (): void => { current.steeredAt = performance.now(); };
    const onWheel = (event: WheelEvent): void => { if (event.deltaY < 0) steer(); };
    const onClick = (): void => { current.clickedAt = performance.now(); };

    const observer = new ResizeObserver(() => {
      if (current.following && isRecent(current.clickedAt)) {
        // 由点击展开的内容留在原位，方便从头看起
        current.following = distanceToBottom(container) <= NEAR_BOTTOM_PX;
      } else if (current.following && performance.now() >= current.smoothUntil) {
        container.scrollTop = container.scrollHeight;
      }
      refreshAway();
    });
    observer.observe(container);
    observer.observe(content);
    container.addEventListener("scroll", onScroll, { passive: true });
    container.addEventListener("wheel", onWheel, { passive: true });
    container.addEventListener("touchmove", steer, { passive: true });
    container.addEventListener("keydown", steer);
    container.addEventListener("click", onClick, true);
    return () => {
      window.clearTimeout(current.settle);
      observer.disconnect();
      container.removeEventListener("scroll", onScroll);
      container.removeEventListener("wheel", onWheel);
      container.removeEventListener("touchmove", steer);
      container.removeEventListener("keydown", steer);
      container.removeEventListener("click", onClick, true);
    };
  }, [containerRef, contentRef]);

  return { away, scrollToBottom };
}
