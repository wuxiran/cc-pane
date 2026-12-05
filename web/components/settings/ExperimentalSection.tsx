// 设置 → 实验性功能：每个开关对应 ExperimentalSettings 的一个字段。当前没有需要
// 手动开启的实验项，先展示空态；新增实验项时在这里加 SettingsSwitchRow。
import { FlaskConical } from "lucide-react";
import { useTranslation } from "react-i18next";
import PerformanceDiagnosticsCard from "./PerformanceDiagnosticsCard";
import { SettingsBlock, SettingsSection } from "./layout";

export default function ExperimentalSection() {
  const { t } = useTranslation("settings");

  return (
    <>
      <SettingsSection>
        <SettingsBlock className="flex items-start gap-2 py-3">
          <FlaskConical aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-[var(--app-text-tertiary)]" />
          <div className="space-y-1">
            <p className="m-0 text-[length:var(--text-small)] font-medium text-[var(--app-text-primary)]">
              {t("experimental.emptyTitle")}
            </p>
            <p className="m-0 text-[length:var(--text-small)] leading-5 text-[var(--app-text-secondary)]">
              {t("experimental.emptyDescription")}
            </p>
          </div>
        </SettingsBlock>
      </SettingsSection>
      <PerformanceDiagnosticsCard />
    </>
  );
}
