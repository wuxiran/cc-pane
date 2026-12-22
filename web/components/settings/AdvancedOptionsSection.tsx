// 设置 → 性能 → 其他高级选项：记忆库文件路径、WSL 免打扰（用量统计）。
// 两行原在「常规」页尾，存储仍在 GeneralSettings（memoryDbPath / disableWslUsageScan）。
import { useTranslation } from "react-i18next";
import { Input } from "@/components/ui/input";
import type { GeneralSettings } from "@/types";
import { SettingsRow, SettingsSection, SettingsSwitchRow } from "./layout";

interface AdvancedOptionsSectionProps {
  value: GeneralSettings;
  onChange: (value: GeneralSettings) => void;
}

export default function AdvancedOptionsSection({ value, onChange }: AdvancedOptionsSectionProps) {
  const { t } = useTranslation("settings");

  return (
    <SettingsSection>
      {/* 记忆库路径：允许 dev / release 共用一份记忆 */}
      <SettingsRow
        title={t("memoryDbPath")}
        description={`${t("memoryDbPathDesc")} ${t("dataDirRestartHint")}`}
        htmlFor="general-memory-db-path"
      >
        <Input
          id="general-memory-db-path"
          value={value.memoryDbPath ?? ""}
          onChange={(e) => onChange({ ...value, memoryDbPath: e.target.value.trim() ? e.target.value : null })}
          placeholder={t("memoryDbPathPlaceholder")}
          className="h-8 font-mono text-xs"
        />
      </SettingsRow>
      <SettingsSwitchRow
        id="general-disable-wsl-usage-scan"
        title={t("disableWslUsageScan")}
        description={t("disableWslUsageScanDesc")}
        checked={value.disableWslUsageScan ?? false}
        onCheckedChange={(checked) => onChange({ ...value, disableWslUsageScan: checked })}
      />
    </SettingsSection>
  );
}
