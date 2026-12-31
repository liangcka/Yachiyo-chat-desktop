import { useEffect, useRef, useState } from "react";
import { litPath } from "./moon";
import "./moon.css";

const RADIUS = 10;
const TRANSITION_MS = 600;

/** 用月相表示 0 到 1 的进度：新月为零，满月为一。数值变化时逐帧按几何重算，途中没有跳变 */
export function MoonPhase({ fraction, size = 18, className = "" }: { fraction: number; size?: number; className?: string }) {
  const lit = useRef<SVGPathElement>(null);
  const shown = useRef(fraction);
  // 首次渲染之后由动画改写路径，React 不再覆盖
  const [initialPath] = useState(() => litPath(fraction, RADIUS));

  useEffect(() => {
    const path = lit.current;
    const from = shown.current;
    if (path === null || from === fraction) return;
    const show = (value: number): void => {
      shown.current = value;
      path.setAttribute("d", litPath(value, RADIUS));
    };
    if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) {
      show(fraction);
      return;
    }
    let started: number | undefined;
    let frame = requestAnimationFrame(function step(now) {
      started ??= now;
      const progress = Math.min(1, (now - started) / TRANSITION_MS);
      show(from + (fraction - from) * (1 - (1 - progress) ** 3));
      if (progress < 1) frame = requestAnimationFrame(step);
    });
    return () => cancelAnimationFrame(frame);
  }, [fraction]);

  return (
    <svg className={`moon-phase ${className}`.trim()} width={size} height={size} viewBox="-12 -12 24 24" aria-hidden="true" focusable="false">
      <circle className="moon-phase__disc" r={RADIUS} />
      <path ref={lit} className="moon-phase__lit" d={initialPath} />
    </svg>
  );
}
