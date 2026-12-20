// 允许远程会话回连本机编排（docs/111「远程会话回连本机编排」）：本机在其他电脑上启动的会话
// 会多一条指回本机的 ccpanes MCP（访客令牌）。默认关；下次编排启动时生效。
// 与 FollowAgentLaunchToggle 同构，放在编排绑定模式旁边。
import { useTranslation } from "react-i18next";
import type { OrchestratorSettings } from "@/types";
import { SettingsSwitchRow } from "./layout";

export default function AllowRemoteCallersToggle({
  orchestrator,
  onChange,
}: {
  orchestrator: OrchestratorSettings;
  onChange: (value: OrchestratorSettings) => void;
}) {
  const { t } = useTranslation("settings");
  return (
    <SettingsSwitchRow
      id="web-access-allow-remote-callers"
      title={t("allowRemoteCallers")}
      description={t("allowRemoteCallersHint")}
      checked={orchestrator.allowRemoteCallers === true}
      onCheckedChange={(checked) => onChange({ ...orchestrator, allowRemoteCallers: checked })}
    />
  );
}
