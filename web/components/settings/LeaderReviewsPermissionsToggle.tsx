// 「leader 代审 worker 权限请求」开关（docs/120 Phase 2）。默认关闭；与 McpYoloProfilesToggle 同构。
import { useTranslation } from "react-i18next";
import type { OrchestratorSettings } from "@/types";
import { SettingsSwitchRow } from "./layout";

export default function LeaderReviewsPermissionsToggle({
  orchestrator,
  onChange,
}: {
  orchestrator: OrchestratorSettings;
  onChange: (value: OrchestratorSettings) => void;
}) {
  const { t } = useTranslation("settings");
  return (
    <SettingsSwitchRow
      id="web-access-leader-reviews-worker-permissions"
      title={t("leaderReviewsWorkerPermissions")}
      description={t("leaderReviewsWorkerPermissionsHint")}
      checked={orchestrator.leaderReviewsWorkerPermissions ?? false}
      onCheckedChange={(checked) => onChange({ ...orchestrator, leaderReviewsWorkerPermissions: checked })}
    />
  );
}
