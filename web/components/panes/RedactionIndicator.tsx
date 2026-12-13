// 状态栏上的脱敏网关标记（docs/117）：开关开着且该会话确实走网关时，显示一个小盾牌和
// 「替换了几个不同的密钥」。开关开着但该会话**确定**不经网关（WSL·SSH / 其他 CLI /
// 后端明确答没登记路由）时，显示明确的「未脱敏」标记和原因，免得用户以为已经受保护。
// 后端答不了（web 端、旧 daemon、读取失败）时不显示任何标记。开关关着时整段不渲染。
import { ShieldCheck, ShieldOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import type { ActiveTerminalContext } from "@/hooks/useActiveTerminalSession";
import { usePrivacyFeature } from "@/hooks/usePrivacyFeature";
import { useRedactionStatsState } from "@/hooks/useRedactionStats";
import { useProvidersStore } from "@/stores";
import { isDefaultLoginAccount, providerDefaultAccount } from "@/types/provider";
import { findProviderAccount } from "@/utils/providerAccounts";
import {
  isRedactionCandidate,
  redactionGapReason,
  type RedactionGapReason,
} from "@/utils/redactionCoverage";

const TOOLTIP_CLASS = "w-[280px] space-y-1 rounded-sm border border-[var(--app-border)] bg-[var(--app-overlay)] px-2.5 py-2 text-left text-[11px] text-[var(--app-text-secondary)] shadow-lg text-pretty";

interface RedactionIndicatorProps {
  terminalContext: ActiveTerminalContext;
  enabled?: boolean;
}

/** 这次会话用的账号类型；供应商未加载 / 找不到时返回 null（不猜）。 */
function useAccountKind(providerId: string | null, accountId: string | null | undefined): "api_key" | "login" | null {
  return useProvidersStore((s) => {
    if (!providerId) return null;
    if (isDefaultLoginAccount(accountId)) return "login";
    const provider = s.providers.find((item) => item.id === providerId);
    if (!provider) return null;
    const account = accountId ? findProviderAccount(provider, accountId) : providerDefaultAccount(provider);
    return account?.kind ?? null;
  });
}

function NotRedactedMark({ reason }: { reason: RedactionGapReason }) {
  const { t } = useTranslation("common");
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          data-testid="redaction-gap-indicator"
          data-reason={reason}
          aria-label={t("redactGateway.notRedacted")}
          className="flex shrink-0 items-center gap-0.5"
          style={{ color: "var(--app-status-warning)" }}
        >
          <ShieldOff className="size-3.5" aria-hidden="true" />
          {t("redactGateway.notRedacted")}
        </span>
      </TooltipTrigger>
      <TooltipContent side="top" sideOffset={8} className={TOOLTIP_CLASS}>
        <p className="font-semibold text-[var(--app-text-primary)]">{t("redactGateway.notRedactedTitle")}</p>
        <p>{t(`redactGateway.gapReason.${reason}`)}</p>
        <p className="text-[var(--app-text-tertiary)]">{t("redactGateway.coverage")}</p>
      </TooltipContent>
    </Tooltip>
  );
}

export default function RedactionIndicator({ terminalContext, enabled = true }: RedactionIndicatorProps) {
  const { t } = useTranslation("common");
  const featureOn = usePrivacyFeature("redactGateway");
  const accountKind = useAccountKind(terminalContext.providerId, terminalContext.providerAccountId);
  const coverageInput = {
    featureOn,
    cliTool: terminalContext.cliTool,
    ssh: terminalContext.ssh,
    wsl: terminalContext.wsl === true,
    providerId: terminalContext.providerId,
    accountKind,
  };
  // 只有可能走网关的会话（本机 Claude / Codex）才去问后端。
  const candidate = isRedactionCandidate(coverageInput);
  const sessionId = candidate ? terminalContext.sessionId ?? null : null;
  const { stats, route } = useRedactionStatsState(sessionId, enabled);
  const gap = redactionGapReason(coverageInput, sessionId === null ? "pending" : route);
  if (gap) return <NotRedactedMark reason={gap} />;
  // 后端答不了（unknown）或还没答（pending）：不下结论，什么都不显示，免得误报「未脱敏」。
  if (!candidate || !stats) return null;

  const kinds = Object.entries(stats.byKind).sort(([a], [b]) => a.localeCompare(b));
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          data-testid="redaction-indicator"
          aria-label={t("redactGateway.title")}
          className="flex shrink-0 items-center gap-0.5 tabular-nums"
          style={{ color: "var(--app-text-tertiary)" }}
        >
          <ShieldCheck className="size-3.5" aria-hidden="true" />
          {stats.distinct > 0 ? stats.distinct : null}
        </span>
      </TooltipTrigger>
      <TooltipContent side="top" sideOffset={8} className={TOOLTIP_CLASS}>
        <p className="font-semibold text-[var(--app-text-primary)]">{t("redactGateway.title")}</p>
        <p>
          {stats.distinct > 0
            ? t("redactGateway.body", { distinct: stats.distinct, replacements: stats.replacements, requests: stats.requests })
            : t("redactGateway.none", { requests: stats.requests })}
        </p>
        {kinds.length > 0 ? (
          <ul data-testid="redaction-kinds" className="font-mono">
            {kinds.map(([kind, count]) => (
              <li key={kind} className="flex justify-between gap-2">
                <span>{kind}</span>
                <span className="text-[var(--app-text-primary)]">{count}</span>
              </li>
            ))}
          </ul>
        ) : null}
        {stats.passthrough > 0 ? <p>{t("redactGateway.passthrough", { n: stats.passthrough })}</p> : null}
        <p className="text-[var(--app-text-tertiary)]">{t("redactGateway.scope")}</p>
      </TooltipContent>
    </Tooltip>
  );
}
