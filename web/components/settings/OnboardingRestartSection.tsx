// 设置 → 关于 → 上手清单顶部：「重新查看新手引导」。全应用唯一的新手引导入口（原在「常规」页尾）。
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { isSettingsWindow, sendActionToMainWindow } from "@/services/settingsWindowService";
import { useDialogStore } from "@/stores";
import type { GeneralSettings } from "@/types";
import { SettingsRow, SettingsSection } from "./layout";

interface OnboardingRestartSectionProps {
  value: GeneralSettings;
  onChange: (value: GeneralSettings) => void;
}

export default function OnboardingRestartSection({ value, onChange }: OnboardingRestartSectionProps) {
  const { t } = useTranslation("settings");
  return (
    <SettingsSection sectionId="setup-guide-onboarding">
      <SettingsRow
        title={t("restartOnboarding", { ns: "onboarding" })}
        description={t("restartOnboardingDesc", { ns: "onboarding" })}
        control={(
          <Button
            variant="secondary"
            size="sm"
            onClick={() => {
              onChange({ ...value, onboardingCompleted: false });
              if (isSettingsWindow()) void sendActionToMainWindow({ type: "openOnboarding" });
              else useDialogStore.getState().openOnboarding();
            }}
          >
            {t("restartOnboarding", { ns: "onboarding" })}
          </Button>
        )}
      />
    </SettingsSection>
  );
}
