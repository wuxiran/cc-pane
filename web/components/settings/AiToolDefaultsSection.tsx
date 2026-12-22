// 设置 → AI 工具 → 默认 CLI 与浏览器：新建会话默认用哪个 CLI、Agent 默认用哪个浏览器。
// 两行原在「常规」，存储仍在 GeneralSettings（defaultCliTool / agentBrowser）。
import { useTranslation } from "react-i18next";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { useCliTools } from "@/hooks/useCliTools";
import type { GeneralSettings } from "@/types";
import AgentBrowserSetting from "./AgentBrowserSetting";
import { SettingsRow, SettingsSection } from "./layout";

const selectTriggerClass = "w-44 shrink-0 bg-[var(--app-content)] text-[length:var(--text-row)]";

interface AiToolDefaultsSectionProps {
  value: GeneralSettings;
  onChange: (value: GeneralSettings) => void;
}

export default function AiToolDefaultsSection({ value, onChange }: AiToolDefaultsSectionProps) {
  const { t } = useTranslation("settings");
  const { tools: cliTools } = useCliTools();

  return (
    <SettingsSection>
      <SettingsRow
        title={t("defaultCliTool")}
        description={t("defaultCliToolDesc")}
        htmlFor="general-default-cli-tool"
        control={(
          <Select value={value.defaultCliTool ?? "claude"} onValueChange={(next) => onChange({ ...value, defaultCliTool: next })}>
            <SelectTrigger id="general-default-cli-tool" aria-label={t("defaultCliTool")} className={selectTriggerClass}>
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {cliTools.map((tool) => (
                <SelectItem key={tool.id} value={tool.id}>{tool.displayName}</SelectItem>
              ))}
            </SelectContent>
          </Select>
        )}
      />
      <AgentBrowserSetting
        value={value.agentBrowser}
        onChange={(agentBrowser) => onChange({ ...value, agentBrowser })}
        selectTriggerClass={selectTriggerClass}
      />
    </SettingsSection>
  );
}
