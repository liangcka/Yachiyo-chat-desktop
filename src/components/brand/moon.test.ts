import { describe, expect, it } from "vitest";
import { lunarPhase, terminatorScale } from "./moon";

describe("月面投影", () => {
  it.each([0, 0.25, 0.5, 0.75, 1, 0.01893, 0.697216])("亮面占圆盘的 %s", (fraction) => {
    // 亮面是右半圆减去有向半椭圆。半椭圆的面积与横轴成正比。
    const x = terminatorScale(fraction);
    expect((Math.PI / 2 - x * Math.PI / 2) / Math.PI).toBeCloseTo(fraction, 12);
    expect(Math.abs(x)).toBeLessThanOrEqual(1);
  });

  it("超出范围时停在端点，无效进度显示新月", () => {
    expect(terminatorScale(-1)).toBe(1);
    expect(terminatorScale(2)).toBe(-1);
    expect(terminatorScale(NaN)).toBe(1);
  });

  it.each([
    ["2000-01-06T18:14Z", 0],
    ["2024-04-08T18:21Z", 0],
    ["2024-04-23T23:49Z", 1],
    ["2022-11-08T11:02Z", 1],
    ["1999-08-11T11:08Z", 0],
  ] as const)("朔望月估算与 %s 的朔望相符", (date, fraction) => {
    expect(Math.abs(lunarPhase(Date.parse(date)).fraction - fraction)).toBeLessThan(0.02);
  });

  it("上弦与下弦朝向相反", () => {
    expect(lunarPhase(Date.parse("2024-04-15T19:13Z")).waning).toBe(false);
    expect(lunarPhase(Date.parse("2024-05-01T11:27Z")).waning).toBe(true);
  });
});
