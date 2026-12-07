import { useState } from "react";
import type { Locale } from "../../domain/chat";
import { desktopDiagnosticsBridge } from "../../services/desktop-bridge";

const zh = {
  title: "本地诊断",
  description: "查看脱敏后的运行与崩溃记录，或将诊断记录和版本信息保存为 ZIP。",
  preview: "查看日志",
  export: "导出诊断包",
  exported: "诊断包已保存。",
  empty: "暂无诊断记录。",
  failed: "无法读取或导出诊断记录，请重试。",
};
const ja: typeof zh = {
  title: "ローカル診断",
  description: "機密情報を除いた動作・クラッシュログを確認し、バージョン情報とともに ZIP として保存できます。",
  preview: "ログを表示",
  export: "診断 ZIP を保存",
  exported: "診断 ZIP を保存しました。",
  empty: "診断ログはありません。",
  failed: "診断ログを読み込みまたは保存できませんでした。再試行してください。",
};

export function DesktopDiagnosticsSettings({ locale }: { locale: Locale }) {
  const t = locale === "ja-JP" ? ja : zh;
  const [preview, setPreview] = useState<string>();
  const [action, setAction] = useState<"preview" | "export">();
  const [result, setResult] = useState<"exported" | "failed">();

  const run = async (next: "preview" | "export") => {
    setAction(next);
    setResult(undefined);
    try {
      if (next === "preview") setPreview(await desktopDiagnosticsBridge.preview());
      else if (await desktopDiagnosticsBridge.exportZip()) setResult("exported");
    } catch {
      setResult("failed");
    } finally {
      setAction(undefined);
    }
  };

  return (
    <section className="settings-card-group" aria-label={t.title}>
      <h4 className="settings-card-group__title">{t.title}</h4>
      <div className="settings-item-card">
        <div className="settings-item-card__lead">
          <span className="settings-item-card__desc">{t.description}</span>
          <div className="settings-desktop-actions">
            <button className="settings-btn" disabled={action !== undefined} onClick={() => void run("preview")} type="button">{t.preview}</button>
            <button className="settings-btn" disabled={action !== undefined} onClick={() => void run("export")} type="button">{t.export}</button>
          </div>
          {result && <span className="settings-item-card__desc" role="status">{t[result]}</span>}
          {preview !== undefined && (
            <textarea aria-label={t.preview} className="settings-desktop-diagnostics" readOnly rows={8} value={preview || t.empty} />
          )}
        </div>
      </div>
    </section>
  );
}
