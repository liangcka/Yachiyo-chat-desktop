import { fireEvent, render } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { lunarPhase, terminatorScale } from "./moon";
import { NightSky } from "./NightSky";

describe("空白页夜空", () => {
  it("画出当天的真实月相，不进入无障碍树", () => {
    // 满月（2026-12-24）之后几天是亏月：受光面在左，明暗界线的半径由亮面比例决定
    vi.useFakeTimers({ now: Date.UTC(2026, 11, 28) });
    const { container } = render(<NightSky visible />);
    vi.useRealTimers();
    const { fraction, waning } = lunarPhase(Date.UTC(2026, 11, 28));
    expect(waning).toBe(true);
    expect(container.querySelector(".night-sky")).toHaveAttribute("aria-hidden", "true");
    const lit = container.querySelector("mask path");
    expect(lit).toHaveAttribute("transform", "scale(-1 1)");
    expect(lit?.getAttribute("d")).toContain(`A${Math.abs(terminatorScale(fraction)) * 100} 100`);
  });

  it("发出第一条消息后先淡出，过渡结束才卸载；再次空白时重新出现", () => {
    const { container, rerender } = render(<NightSky visible />);
    rerender(<NightSky visible={false} />);
    const sky = container.querySelector(".night-sky")!;
    expect(sky).toBeInTheDocument();
    fireEvent.transitionEnd(sky, { propertyName: "opacity" });
    expect(container.querySelector(".night-sky")).toBeNull();
    rerender(<NightSky visible />);
    expect(container.querySelector(".night-sky")).toBeInTheDocument();
  });

  it("一开始就有消息时不渲染", () => {
    const { container } = render(<NightSky visible={false} />);
    expect(container).toBeEmptyDOMElement();
  });
});
