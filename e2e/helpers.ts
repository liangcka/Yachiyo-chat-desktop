import { expect, type Page } from "@playwright/test";

/** 与 DesktopLayout 的窄视口阈值一致：更窄时侧栏默认收起，设置与账户入口都在侧栏里 */
export function hasNarrowViewport(page: Page): boolean {
  return page.viewportSize()!.width < 900;
}

/** 使用侧栏里的入口之前调用；宽屏的侧栏本来就展开着 */
export async function openSidebar(page: Page): Promise<void> {
  if (hasNarrowViewport(page)) await page.getByRole("button", { name: "展开侧边栏" }).click();
}

/** 窄屏的侧栏盖在对话上，继续操作对话前要收起 */
export async function closeSidebar(page: Page): Promise<void> {
  if (hasNarrowViewport(page)) await page.getByRole("button", { name: /^(折叠侧边栏|サイドバーを折りたたむ)$/ }).click();
}

/** 界面直接进入工作台；发送前等待后台会话建立，避免首次请求与鉴权竞争。 */
export async function enterApp(page: Page): Promise<void> {
  await page.goto("/");
  await expect(page.getByRole("textbox", { name: "想问什么都可以，@ 引用文件，/ 执行动作" })).toBeEnabled();
  await expect.poll(async () => {
    return page.evaluate(async () => {
      const response = await fetch("/api/session", { credentials: "include" });
      const session: unknown = await response.json();
      return response.ok && typeof session === "object" && session !== null
        && "authenticated" in session && session.authenticated === true;
    });
  }).toBe(true);
}
