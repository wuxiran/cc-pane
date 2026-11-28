// 状态栏上的脱敏网关标记（docs/117）：开关开着且该会话确实走网关时，显示一个小盾牌和
// 「替换了几个不同的密钥」。不弹窗、不横幅；开关关着或会话不走网关时整段不渲染。
import { ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import type { ActiveTerminalContext } from "@/hooks/useActiveTerminalSession";
import { usePrivacyFeature } from "@/hooks/usePrivacyFeature";
import { useRedactionStats } from "@/hooks/useRedactionStats";

const TOOLTIP_CLASS = "w-[280px] space-y-1 rounded-sm border border-[var(--app-border)] bg-[var(--app-overlay)] px-2.5 py-2 text-left text-[11px] text-[var(--app-text-secondary)] shadow-lg text-pretty";

interface RedactionIndicatorProps {
  terminalContext: ActiveTerminalContext;
  enabled?: boolean;
}

export default function RedactionIndicator({ terminalContext, enabled = true }: RedactionIndicatorProps) {
  const { t } = useTranslation("common");
  const featureOn = usePrivacyFeature("redactGateway");
  const { cliTool, ssh } = terminalContext;
  // 只有本机 Claude / Codex 才可能走网关；其余不发请求。
  const candidate = featureOn && !ssh && (cliTool === "claude" || cliTool === "codex");
  const stats = useRedactionStats(candidate ? terminalContext.sessionId ?? null : null, enabled);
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
