let ask: (() => Promise<boolean>) | undefined;

/** 由界面注册询问方式；返回取消注册的函数 */
export function provideExitConfirmation(confirm: () => Promise<boolean>): () => void {
  ask = confirm;
  return () => { if (ask === confirm) ask = undefined; };
}

/** 即将结束进程的操作（例如安装更新）先调用它；没有需要确认的内容时直接返回 true */
export function confirmExit(): Promise<boolean> {
  return ask?.() ?? Promise.resolve(true);
}
