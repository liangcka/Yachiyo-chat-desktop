/** 月相的历法与几何。这里只有纯函数，绘制见 MoonPhase 与 NightSky */

const SYNODIC_MONTH_MS = 29.530588853 * 86_400_000;
/** 2000 年 1 月 6 日 18:14（UTC）的朔 */
const REFERENCE_NEW_MOON = Date.UTC(2000, 0, 6, 18, 14);

export interface LunarPhase {
  /** 亮面占圆盘的比例，0 为新月，1 为满月 */
  readonly fraction: number;
  /** 满月之后由右侧开始变暗 */
  readonly waning: boolean;
}

/** 按平均朔望月推算。与真实朔望最多差十几个小时，画月亮已经足够，也不需要联网 */
export function lunarPhase(ms: number): LunarPhase {
  const elapsed = (ms - REFERENCE_NEW_MOON) % SYNODIC_MONTH_MS;
  const age = (elapsed < 0 ? elapsed + SYNODIC_MONTH_MS : elapsed) / SYNODIC_MONTH_MS;
  return { fraction: (1 - Math.cos(2 * Math.PI * age)) / 2, waning: age > 0.5 };
}

/** 明暗界线投影成半个椭圆。返回它的有向横半轴：1 为新月，0 为半月，−1 为满月 */
export function terminatorScale(fraction: number): number {
  if (Number.isNaN(fraction)) return 1;
  return 1 - 2 * Math.min(1, Math.max(0, fraction));
}

/** 右侧受光时亮面的 SVG 路径，圆心在原点。新月返回空路径，避免边缘留下一条细线 */
export function litPath(fraction: number, radius: number): string {
  const x = terminatorScale(fraction);
  if (x >= 1) return "M0 0";
  const inner = Math.abs(x) * radius;
  return `M0 ${-radius}A${radius} ${radius} 0 0 1 0 ${radius}A${inner} ${radius} 0 0 ${x > 0 ? 0 : 1} 0 ${-radius}Z`;
}
