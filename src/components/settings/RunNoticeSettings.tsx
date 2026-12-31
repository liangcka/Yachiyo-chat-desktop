import { useState } from "react";
import type { Locale } from "../../domain/chat";
import { runNoticesEnabled, setRunNoticesEnabled } from "../../services/run-notices";

const zh = {
  title: "通知",
  name: "任务完成或等待审批时提醒",
  description: "窗口不在前台时发送系统通知，并让任务栏图标闪烁。点击通知可以回到对应的对话。",
};
const ja: typeof zh = {
  title: "通知",
  name: "タスクの完了時と承認待ちのときに知らせる",
  description: "ウィンドウが前面にないときにシステム通知を送り、タスクバーのアイコンを点滅させます。通知をクリックすると該当の会話に戻ります。",
};

export function RunNoticeSettings({ locale }: { locale: Locale }) {
  const t = locale === "ja-JP" ? ja : zh;
  const [enabled, setEnabled] = useState(runNoticesEnabled);
  const toggle = () => {
    setRunNoticesEnabled(!enabled);
    setEnabled(!enabled);
  };
  return (
    <section className="settings-card-group" aria-label={t.title}>
      <h4 className="settings-card-group__title">{t.title}</h4>
      <div className="settings-item-card">
        <div className="settings-item-card__lead">
          <strong className="settings-item-card__name">{t.name}</strong>
          <span className="settings-item-card__desc">{t.description}</span>
        </div>
        <div className="settings-item-card__action">
          <button
            type="button"
            role="switch"
            aria-checked={enabled}
            className={`settings-toggle-switch ${enabled ? "settings-toggle-switch--active" : ""}`}
            onClick={toggle}
            aria-label={t.name}
          >
            <span className="settings-toggle-knob" />
          </button>
        </div>
      </div>
    </section>
  );
}
