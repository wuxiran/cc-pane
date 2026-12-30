// 全局静音（与托盘「暂停所有提醒」是同一个状态）：通知卡片窗口与通知面板共用。
// 时长选择是行内展开而不是浮层：卡片窗口只有内容那么大，浮层会被窗口边界裁掉。
import { useEffect, useState } from "react";
import { BellOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { snoozeUntil } from "./NotificationPreferenceControls";

const PRESET_MINUTES = [15, 30, 60, 120] as const;
const DEFAULT_CUSTOM_MINUTES = 90;
const MAX_MINUTES = 10_080;
/** 后端的「直到手动恢复」是 u64::MAX；自选时长最多 7 天，超过一年的都按永久显示。 */
const INDEFINITE_AFTER_MS = 365 * 86_400_000;

/** 静音截止（ms）；没在静音时为 null。到点自动重渲染。 */
export function useActiveMute(until: number | null | undefined): number | null {
  const [, refresh] = useState(0);
  useEffect(() => {
    const remaining = (until ?? 0) - Date.now();
    if (remaining <= 0 || remaining > INDEFINITE_AFTER_MS) return;
    const timer = setTimeout(() => refresh((n) => n + 1), Math.min(remaining + 50, 2 ** 31 - 1));
    return () => clearTimeout(timer);
  }, [until]);
  return until && until > Date.now() ? until : null;
}

/** 选静音多久。失败时留在原地显示原因。 */
export function MuteDurationPicker({ onMute }: { onMute: (until: number) => Promise<void> }) {
  const { t } = useTranslation("notifications");
  const [custom, setCustom] = useState(String(DEFAULT_CUSTOM_MINUTES));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const minutes = Number(custom);
  const valid = Number.isInteger(minutes) && minutes >= 1 && minutes <= MAX_MINUTES;

  const mute = async (duration: number) => {
    setBusy(true);
    setError(null);
    try {
      await onMute(snoozeUntil("custom", duration));
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-1.5 text-[length:var(--text-small)]" role="group" aria-label={t("mute.title")}>
      <p className="text-[var(--app-text-secondary)]">{t("mute.description")}</p>
      <div className="flex flex-wrap items-center gap-1">
        {PRESET_MINUTES.map((preset) => (
          <Button
            key={preset}
            size="sm"
            variant="secondary"
            className="h-6 px-2 text-[length:var(--text-small)]"
            disabled={busy}
            onClick={() => void mute(preset)}
          >
            {preset < 60 ? t("mute.minutes", { count: preset }) : t("mute.hours", { count: preset / 60 })}
          </Button>
        ))}
      </div>
      <form
        className="flex items-center gap-1.5"
        onSubmit={(event) => {
          event.preventDefault();
          if (valid && !busy) void mute(minutes);
        }}
      >
        <input
          type="number"
          min={1}
          max={MAX_MINUTES}
          value={custom}
          aria-label={t("mute.customLabel")}
          onChange={(event) => setCustom(event.target.value)}
          className="h-6 w-16 rounded border border-[var(--app-border)] bg-[var(--app-content)] px-1.5 tabular-nums text-[var(--app-text-primary)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
        />
        <span className="text-[var(--app-text-secondary)]">{t("mute.minutesUnit")}</span>
        <Button
          type="submit"
          size="sm"
          variant="secondary"
          className="h-6 px-2 text-[length:var(--text-small)]"
          disabled={busy || !valid}
        >
          {t("mute.apply")}
        </Button>
      </form>
      {error && <p role="alert" className="text-destructive">{error}</p>}
    </div>
  );
}

/** 通知面板里的静音状态条：静音到几点 + 恢复提醒。 */
export function MutedBanner({ until, onResume }: { until: number; onResume: () => Promise<void> }) {
  const { t } = useTranslation("notifications");
  const [error, setError] = useState<string | null>(null);
  const end = new Date(until);
  const sameDay = end.toDateString() === new Date().toDateString();
  const time = sameDay
    ? end.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
    : end.toLocaleString([], { month: "numeric", day: "numeric", hour: "2-digit", minute: "2-digit" });
  return (
    <div className="border-b border-[var(--app-border)] px-3 py-1.5 text-[length:var(--text-small)]">
      <div className="flex items-center gap-1.5 text-[var(--app-text-secondary)]">
        <BellOff aria-hidden="true" size={12} />
        <span className="min-w-0 flex-1 truncate">
          {until - Date.now() > INDEFINITE_AFTER_MS ? t("mute.activeIndefinite") : t("mute.activeUntil", { time })}
        </span>
        <Button
          size="sm"
          variant="ghost"
          className="h-6 px-2 text-[length:var(--text-small)]"
          onClick={() => {
            setError(null);
            void onResume().catch((e) => setError(String(e)));
          }}
        >
          {t("mute.resume")}
        </Button>
      </div>
      {error && <p role="alert" className="text-destructive">{error}</p>}
    </div>
  );
}
