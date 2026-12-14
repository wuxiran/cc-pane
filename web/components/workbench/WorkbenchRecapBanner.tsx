import { useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";
import { collectTerminalSessionIds } from "@/lib/paneSessions";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { Tab } from "@/types";

/** 回顾横幅停留时长（docs/118 §7.3：开始输入或 8 秒后自动收起）。 */
export const RECAP_VISIBLE_MS = 8000;

interface WorkbenchRecapBannerProps {
  tab: Tab;
}

/** 「带我去」落地后贴在目标窗格顶部的回顾：上次停在哪、在等你什么。 */
export default function WorkbenchRecapBanner({ tab }: WorkbenchRecapBannerProps) {
  const { t } = useTranslation("workbench");
  const recap = useWorkbenchStore((s) => s.recap);
  const dismiss = useWorkbenchStore((s) => s.dismissRecap);
  const sessionIds = useMemo(() => collectTerminalSessionIds(tab).map(String), [tab]);
  const matched = recap !== null && (sessionIds.includes(recap.sessionId) || tab.sessionId === recap.sessionId);
  const shownAt = recap?.shownAt;

  useEffect(() => {
    if (!matched || shownAt === undefined) return;
    const timer = window.setTimeout(dismiss, RECAP_VISIBLE_MS);
    // 开始输入就收起：键盘事件在捕获阶段拿，xterm 吞掉的按键也算。
    const onKey = (event: KeyboardEvent) => {
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      dismiss();
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [matched, shownAt, dismiss]);

  if (!matched || !recap) return null;
  return (
    <div
      role="status"
      data-testid="workbench-recap-banner"
      className="pointer-events-auto absolute left-1/2 z-30 flex max-w-[min(640px,calc(100%-24px))] -translate-x-1/2 items-start gap-2 rounded-lg border border-[var(--app-border)] bg-[var(--app-panel-bg)] px-3 py-2 shadow-lg"
      style={{ top: "calc(var(--notch-bar-height, 0px) + 8px)" }}
    >
      <div className="min-w-0 flex-1">
        <div className="truncate text-[length:var(--text-small)] font-semibold text-[var(--app-text-primary)]">
          {t("recap.title", { title: recap.title })}
        </div>
        {recap.stoppedAt && (
          <div className="truncate text-[length:var(--text-caption)] text-[var(--app-text-secondary)]">
            {t("recap.stoppedAt", { text: recap.stoppedAt })}
          </div>
        )}
        {recap.question && (
          <div className="truncate text-[length:var(--text-caption)] text-[var(--app-status-warning)]">
            {t("recap.question", { text: recap.question })}
          </div>
        )}
      </div>
      <IconTooltipButton label={t("recap.dismiss")} onClick={dismiss}>
        <X className="size-3.5" />
      </IconTooltipButton>
    </div>
  );
}
