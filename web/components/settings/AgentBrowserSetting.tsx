// 设置 → AI 工具「Agent 默认浏览器」：CC-Panes 内置 / ego lite。
// 只改 core MCP 给 Agent 的说明（新会话生效），两套工具都保留；旁边显示本机是否装了 `ego-browser` 命令。
import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { egoBrowserStatus } from "@/services/environmentService";
import { terminalPathLinkService } from "@/services/terminalPathLinkService";
import { handleErrorSilent } from "@/utils";
import type { AgentBrowser, EgoBrowserStatus } from "@/types/settings";
import { SettingsHint, SettingsRow } from "./layout";

export const EGO_LITE_URL = "https://lite.ego.app/";

interface AgentBrowserSettingProps {
  value: AgentBrowser | undefined;
  onChange: (value: AgentBrowser) => void;
  selectTriggerClass: string;
}

export default function AgentBrowserSetting({ value, onChange, selectTriggerClass }: AgentBrowserSettingProps) {
  const { t } = useTranslation("settings");
  const [status, setStatus] = useState<EgoBrowserStatus | null>(null);
  const [checking, setChecking] = useState(false);

  const recheck = useCallback(() => {
    setChecking(true);
    egoBrowserStatus()
      // 旧后端没有该命令时可能返回空值：当作「未知」不显示状态
      .then((next) => setStatus(next && typeof next.installed === "boolean" ? next : null))
      .catch((e) => handleErrorSilent(e, "probe ego-browser"))
      .finally(() => setChecking(false));
  }, []);

  useEffect(recheck, [recheck]);

  const current = value ?? "builtin";
  const missing = status !== null && !status.installed;

  return (
    <SettingsRow
      title={t("agentBrowser")}
      description={t("agentBrowserDesc")}
      htmlFor="general-agent-browser"
      data-testid="agent-browser-setting"
      control={(
        <Select value={current} onValueChange={(next) => onChange(next as AgentBrowser)}>
          <SelectTrigger id="general-agent-browser" aria-label={t("agentBrowser")} className={selectTriggerClass}>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="builtin">{t("agentBrowserBuiltin")}</SelectItem>
            <SelectItem value="ego">{t("agentBrowserEgo")}</SelectItem>
          </SelectContent>
        </Select>
      )}
    >
      {status ? (
        <div className="flex flex-wrap items-center gap-2 text-[length:var(--text-small)] text-[var(--app-text-secondary)]">
          <span data-testid="ego-browser-status">
            {status.installed
              ? t("agentBrowserEgoInstalled", { version: status.version ?? "" }).replace(/\s+$/, "")
              : t("agentBrowserEgoMissing")}
          </span>
          {missing ? (
            <Button
              size="sm"
              variant="secondary"
              onClick={() => {
                terminalPathLinkService
                  .openExternalUrl(EGO_LITE_URL)
                  .catch((e) => handleErrorSilent(e, "open ego lite site"));
              }}
            >
              {t("agentBrowserEgoDownload")}
            </Button>
          ) : null}
          <Button size="sm" variant="secondary" disabled={checking} onClick={recheck}>
            {t("agentBrowserEgoRecheck")}
          </Button>
        </div>
      ) : null}
      {missing && current === "ego" ? <SettingsHint>{t("agentBrowserEgoHint")}</SettingsHint> : null}
    </SettingsRow>
  );
}
