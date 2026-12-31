import { useEffect, useRef, useState } from "react";
import type { EditorFileTab } from "../../app/use-editor-workspace";
import { ConfirmDialog } from "../../components/ConfirmDialog";
import { exitDesktopApp, onExitRequested, setExitGuard } from "../../services/desktop-bridge";
import { provideExitConfirmation } from "../../services/exit-guard";

interface ExitGuardProps {
  ja: boolean;
  unsavedTabs: readonly EditorFileTab[];
  /** 正在运行的任务数，退出会中断它们 */
  running: number;
  onSave: (key: string) => Promise<boolean>;
  /** 有文件没保存成功，退出已取消 */
  onSaveFailed: (fileNames: string) => void;
}

const MAX_NAMES = 3;

const namesOf = (tabs: readonly EditorFileTab[]) =>
  tabs.slice(0, MAX_NAMES).map((tab) => tab.path.slice(tab.path.lastIndexOf("/") + 1)).join("、");

/** 退出会丢失修改或中断任务时，先让用户决定 */
export function ExitGuard({ ja, unsavedTabs, running, onSave, onSaveFailed }: ExitGuardProps) {
  const [open, setOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  /** 等待回答的一方：退出应用，或安装更新前的确认 */
  const resolve = useRef<((proceed: boolean) => void) | null>(null);
  const active = unsavedTabs.length > 0 || running > 0;
  const activeRef = useRef(active);
  useEffect(() => { activeRef.current = active; }, [active]);

  useEffect(() => { void setExitGuard(active); }, [active]);

  // 误按刷新键会丢掉编辑器里的修改；任务在本地网关中运行，刷新不影响
  const unsaved = unsavedTabs.length > 0;
  useEffect(() => {
    if (!unsaved) return;
    const handleUnload = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener("beforeunload", handleUnload);
    return () => window.removeEventListener("beforeunload", handleUnload);
  }, [unsaved]);

  useEffect(() => {
    const confirm = () => !activeRef.current ? Promise.resolve(true) : new Promise<boolean>((next) => {
      // 已经在询问时，之前的请求按取消处理
      resolve.current?.(false);
      resolve.current = next;
      setOpen(true);
    });
    const withdraw = provideExitConfirmation(confirm);
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onExitRequested(() => {
      // 让原生层知道界面仍在响应，否则再次请求时会直接退出
      void setExitGuard(activeRef.current);
      void confirm().then((proceed) => { if (proceed) void exitDesktopApp(true); });
    }).then((stop) => {
      if (disposed) stop();
      else unlisten = stop;
    });
    return () => {
      disposed = true;
      withdraw();
      unlisten?.();
    };
  }, []);

  const answer = (proceed: boolean) => {
    resolve.current?.(proceed);
    resolve.current = null;
    setOpen(false);
  };

  const saveAll = async () => {
    if (saving) return;
    setSaving(true);
    const failed: EditorFileTab[] = [];
    for (const tab of unsavedTabs) if (!(await onSave(tab.key))) failed.push(tab);
    setSaving(false);
    if (failed.length > 0) onSaveFailed(namesOf(failed));
    answer(failed.length === 0);
  };

  const names = namesOf(unsavedTabs);
  const reasons = [
    ...(unsaved ? [unsavedTabs.length > MAX_NAMES
      ? (ja ? `${names} など ${unsavedTabs.length} 個のファイルに未保存の変更があります。` : `${names} 等 ${unsavedTabs.length} 个文件有未保存的修改。`)
      : (ja ? `${names} に未保存の変更があります。` : `${names} 有未保存的修改。`)] : []),
    ...(running > 0 ? [ja ? `実行中のタスクが ${running} 件あり、終了すると中断されます。` : `还有 ${running} 个任务正在运行，退出后会中断。`] : []),
  ];
  return (
    <ConfirmDialog
      open={open}
      title={ja ? "Yachiyo Chat を終了しますか？" : "退出 Yachiyo Chat？"}
      {...(reasons.length > 0 ? { message: reasons.join("\n") } : {})}
      cancelLabel={ja ? "キャンセル" : "取消"}
      {...(unsaved
        ? {
          confirmLabel: ja ? "すべて保存して終了" : "全部保存并退出",
          alternative: { label: ja ? "保存せずに終了" : "不保存退出", onSelect: () => answer(true) },
          onConfirm: () => void saveAll(),
        }
        : { danger: true, confirmLabel: ja ? "中断して終了" : "中断任务并退出", onConfirm: () => answer(true) })}
      onCancel={() => answer(false)}
    />
  );
}
