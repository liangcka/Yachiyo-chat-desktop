import "@testing-library/jest-dom/vitest";
import "fake-indexeddb/auto";
import { cleanup, configure } from "@testing-library/react";
import { afterEach, vi } from "vitest";

// 机器繁忙时，首次载入按需加载的面板会超过默认的 1 秒
configure({ asyncUtilTimeout: 4_000 });
afterEach(() => cleanup());

const matchMedia = vi.fn((query: string): MediaQueryList => ({
  matches: false,
  media: query,
  onchange: null,
  addListener: vi.fn(),
  removeListener: vi.fn(),
  addEventListener: vi.fn(),
  removeEventListener: vi.fn(),
  dispatchEvent: vi.fn(() => false),
}));

vi.stubGlobal("matchMedia", matchMedia);
Element.prototype.scrollIntoView = vi.fn();
Element.prototype.scrollTo = vi.fn() as typeof Element.prototype.scrollTo;
vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
HTMLCanvasElement.prototype.getContext = vi.fn(() => null) as typeof HTMLCanvasElement.prototype.getContext;
vi.stubGlobal(
  "fetch",
  vi.fn(() => Promise.reject(new Error("Network access is disabled in unit tests."))),
);
