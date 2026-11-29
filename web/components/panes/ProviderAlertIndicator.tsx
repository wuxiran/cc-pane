// 状态栏上的供应商提醒（缓存命中率偏低 / 上次检测发现提示词注入）。
// 两种都收成同一个红色感叹号，紧跟上下文用量显示；悬停看具体问题。只是小图标，不弹窗、不横幅。
import { Suspense, useState } from "react";
import { CircleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import type { ActiveTerminalContext } from "@/hooks/useActiveTerminalSession";
import { usePrivacyFeature } from "@/hooks/usePrivacyFeature";
import { lazyWithRetry } from "@/lib/lazyRetry";
import { useProviderAlerts } from "./providerAlerts";

const PurityDialog = lazyWithRetry(() => import("@/components/providers/PurityDialog"), "PurityDialog");

const TOOLTIP_CLASS = "w-[260px] space-y-1 rounded-sm border border-[var(--app-border)] bg-[var(--app-overlay)] px-2.5 py-2 text-left text-[11px] text-[var(--app-text-secondary)] shadow-lg text-pretty";

export default function ProviderAlertIndicator({ terminalContext }: { terminalContext: ActiveTerminalContext }) {
  const { t } = useTranslation("common");
  const alerts = useProviderAlerts(terminalContext);
  const purityEnabled = usePrivacyFeature("channelPurity");
  const [dialogOpen, setDialogOpen] = useState(false);
  if (!alerts || (!alerts.cacheLow && !alerts.injection)) return null;
  const { provider, cacheLow, injection } = alerts;
  // 只有检出注入、且隐私里开了检测时才能点开检测弹窗；否则只是提示。
  const clickable = Boolean(injection) && purityEnabled;
  const label = [
    injection ? t("providerAlert.injectionTitle") : null,
    cacheLow ? t("providerAlert.cacheLowTitle") : null,
  ].filter(Boolean).join(" · ");

  return (
    <>
      <Tooltip>
        <TooltipTrigger asChild>
          <button
            type="button"
            data-testid="provider-alert"
            data-cache-low={cacheLow ? "true" : undefined}
            data-injection={injection ? "true" : undefined}
            aria-label={label}
            // 不用原生 disabled：WebKit 对 disabled 按钮不派发 hover，tooltip 弹不出来，键盘也聚焦不到。
            aria-disabled={!clickable}
            className="flex shrink-0 items-center rounded p-0.5 aria-[disabled=false]:hover:bg-[var(--app-hover)] aria-disabled:cursor-default"
            style={{ color: "var(--app-status-danger)" }}
            onClick={() => {
              if (clickable) setDialogOpen(true);
            }}
          >
            <CircleAlert className="size-3.5" aria-hidden="true" />
          </button>
        </TooltipTrigger>
        <TooltipContent side="top" sideOffset={8} className={TOOLTIP_CLASS}>
          {injection ? (
            <>
              <p className="font-semibold text-[var(--app-text-primary)]">{t("providerAlert.injectionTitle")}</p>
              <p>{t("providerAlert.injectionBody", { name: provider.name, date: new Date(injection.checkedAt).toLocaleString() })}</p>
            </>
          ) : null}
          {cacheLow ? (
            <>
              <p className="font-semibold text-[var(--app-text-primary)]">{t("providerAlert.cacheLowTitle")}</p>
              <p>{t("providerAlert.cacheLowBody", { name: provider.name, ratio: Math.round(cacheLow.ratio * 100) })}</p>
            </>
          ) : null}
          <p className="text-[var(--app-text-tertiary)]">{t("providerAlert.settingsHint")}</p>
        </TooltipContent>
      </Tooltip>
      {dialogOpen && clickable ? (
        <Suspense fallback={null}>
          <PurityDialog provider={provider} accountId={alerts.accountId} onClose={() => setDialogOpen(false)} />
        </Suspense>
      ) : null}
    </>
  );
}
