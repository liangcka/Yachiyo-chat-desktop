import { useState } from "react";
import { lunarPhase, terminatorScale } from "./moon";
import "./moon.css";

const RADIUS = 100;

/** 月海在正面圆盘上的位置：[x, y, 横半轴, 纵半轴, 深浅]，北在上。每片海由几个椭圆叠成，边缘才不会过于规整 */
const MARIA = [
  // 雨海与虹湾、冷海
  [-27, -55, 26, 22, 0.9], [-17, -46, 19, 16, 0.7], [-37, -70, 8, 6, 0.6], [4, -84, 34, 4, 0.5], [-28, -82, 17, 4, 0.5],
  // 风暴洋向南连到湿海、云海
  [-63, -32, 17, 32, 0.8], [-71, -50, 9, 16, 0.6], [-55, -6, 20, 17, 0.8], [-35, 3, 13, 9, 0.6], [-59, 42, 10, 11, 0.9],
  [-25, 35, 19, 14, 0.7], [-38, 26, 14, 10, 0.6],
  // 澄海、汽海、静海、酒海、丰富海、危海
  [27, -47, 18, 17, 0.9], [6, -24, 8, 7, 0.4], [48, -17, 20, 16, 1], [37, -5, 13, 11, 0.7], [59, -7, 11, 13, 0.8],
  [54, 27, 9, 10, 0.7], [74, 10, 10, 15, 0.8], [70, 25, 7, 11, 0.6], [81, -29, 7, 11, 1],
] as const;

/** 明亮的辐射纹环形山：第谷、哥白尼、开普勒 */
const CRATERS = [[-14, 68, 5], [-33, -17, 3.6], [-60, -14, 2.4]] as const;

/** 稀疏的星点：[x, y, 半径, 亮度]，画布为 1000 × 600，刻意避开中间的输入框 */
const STARS = [
  [72, 96, 1.1, 0.5], [148, 236, 0.8, 0.35], [214, 58, 0.9, 0.42], [318, 132, 0.7, 0.3], [402, 44, 1.2, 0.55], [536, 92, 0.7, 0.32],
  [598, 28, 0.8, 0.4], [902, 262, 1, 0.45], [958, 70, 0.8, 0.38], [944, 418, 0.7, 0.28], [52, 432, 0.8, 0.3], [128, 540, 1, 0.34],
  [866, 548, 0.8, 0.3],
] as const;

/** 受光的半边一直延伸到圆盘之外，模糊只落在明暗界线上，月轮边缘保持清晰 */
function litRegion(fraction: number): string {
  const x = terminatorScale(fraction);
  const outside = RADIUS * 1.4;
  return `M0 ${-RADIUS}A${Math.abs(x) * RADIUS} ${RADIUS} 0 0 ${x > 0 ? 1 : 0} 0 ${RADIUS}V${outside}H${outside}V${-outside}H0Z`;
}

function Sky({ visible, onGone }: { visible: boolean; onGone: () => void }) {
  const [phase] = useState(() => lunarPhase(Date.now()));
  return (
    <div className={`night-sky${visible ? "" : " night-sky--leaving"}`} aria-hidden="true"
      onTransitionEnd={(event) => { if (!visible && event.target === event.currentTarget) onGone(); }}>
      <div className="night-sky__scene">
        <svg className="night-sky__stars" viewBox="0 0 1000 600" preserveAspectRatio="xMidYMid slice" focusable="false">
          {STARS.map(([x, y, r, opacity]) => <circle key={`${x} ${y}`} cx={x} cy={y} r={r} opacity={opacity} />)}
        </svg>
        <svg className="night-sky__moon" viewBox="-200 -200 400 400" focusable="false">
          <defs>
            <radialGradient id="night-sky-halo">
              <stop offset="0.5" stopOpacity="1" />
              <stop offset="0.62" stopOpacity="0.38" />
              <stop offset="0.8" stopOpacity="0.09" />
              <stop offset="1" stopOpacity="0" />
            </radialGradient>
            <radialGradient id="night-sky-surface" cx="0.5" cy="0.5" r="0.5">
              <stop offset="0.55" className="night-sky__surface-center" />
              <stop offset="1" className="night-sky__surface-limb" />
            </radialGradient>
            <clipPath id="night-sky-disc"><circle r={RADIUS} /></clipPath>
            <filter id="night-sky-terminator" x="-1" y="-1" width="3" height="3"><feGaussianBlur stdDeviation="5" /></filter>
            <filter id="night-sky-maria" x="-0.2" y="-0.2" width="1.4" height="1.4"><feGaussianBlur stdDeviation="2.8" /></filter>
            {/* 高地与环形山的细碎明暗 */}
            <filter id="night-sky-relief" x="0" y="0" width="1" height="1" colorInterpolationFilters="sRGB">
              <feTurbulence type="fractalNoise" baseFrequency="0.055" numOctaves="4" seed="8" />
              <feColorMatrix values="0 0 0 0 0.36  0 0 0 0 0.38  0 0 0 0 0.46  1.5 0 0 0 -0.56" />
            </filter>
            <mask id="night-sky-lit" maskUnits="userSpaceOnUse" x={-RADIUS} y={-RADIUS} width={RADIUS * 2} height={RADIUS * 2}>
              <path d={litRegion(phase.fraction)} fill="#fff" filter="url(#night-sky-terminator)"
                transform={phase.waning ? "scale(-1 1)" : undefined} />
            </mask>
          </defs>
          <circle className="night-sky__halo" r="196" fill="url(#night-sky-halo)" opacity={0.3 + 0.7 * phase.fraction} />
          <g transform="rotate(-18)" clipPath="url(#night-sky-disc)">
            <circle className="night-sky__shade" r={RADIUS} />
            <circle className="night-sky__earthshine" r={RADIUS} />
            <g mask="url(#night-sky-lit)">
              <circle r={RADIUS} fill="url(#night-sky-surface)" />
              <circle className="night-sky__relief" r={RADIUS} filter="url(#night-sky-relief)" />
              <g className="night-sky__maria" filter="url(#night-sky-maria)">
                {MARIA.map(([x, y, rx, ry, depth]) => <ellipse key={`${x} ${y}`} cx={x} cy={y} rx={rx} ry={ry} opacity={depth} />)}
              </g>
              <g className="night-sky__craters" filter="url(#night-sky-maria)">
                {CRATERS.map(([x, y, r]) => <circle key={`${x} ${y}`} cx={x} cy={y} r={r * 1.6} />)}
              </g>
            </g>
          </g>
        </svg>
      </div>
    </div>
  );
}

/** 空白对话背后的夜空，月相取自当天。离开空白页时先淡出再卸载，再次打开重新取当天的月相 */
export function NightSky({ visible }: { visible: boolean }) {
  const [mounted, setMounted] = useState(visible);
  if (visible && !mounted) setMounted(true);
  return mounted ? <Sky visible={visible} onGone={() => setMounted(false)} /> : null;
}
