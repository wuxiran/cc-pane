// 设置 → 隐私与安全：每个开关对应 PrivacySettings 的一个字段。全部默认关闭（Dev 也一样），
// 打开后相关入口才出现；改动请求 / 启动环境的只作用于 API key 账号，不碰订阅登录账号。
// 版式走 ./layout 原语（page → section → row），搜索锚点 privacy-root 由 SettingsPaneContent 外层提供。
import { Shield } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { PrivacySettings } from "@/types";
import { SettingsBlock, SettingsSection, SettingsSwitchRow } from "./layout";
import { SettingsMoreInfo } from "./SettingsMoreInfo";
import MacPermissionsPanel, { useMacPrivacyStatus } from "./MacPermissionsPanel";

interface PrivacySectionProps {
  value: PrivacySettings;
  onChange: (value: PrivacySettings) => void;
}

const FEATURES = [
  { id: "channelPurity", labelKey: "privacy.channelPurity", descKey: "privacy.channelPurityDesc" },
  { id: "disableTelemetry", labelKey: "privacy.disableTelemetry", descKey: "privacy.disableTelemetryDesc", detailKey: "privacy.disableTelemetryDetail" },
  { id: "hideAccounts", labelKey: "privacy.hideAccounts", descKey: "privacy.hideAccountsDesc" },
  { id: "redactGateway", labelKey: "privacy.redactGateway", descKey: "privacy.redactGatewayDesc", detailKey: "privacy.redactGatewayDetail" },
] as const satisfies readonly { id: keyof PrivacySettings; labelKey: string; descKey: string; detailKey?: string }[];

export default function PrivacySection({ value, onChange }: PrivacySectionProps) {
  const { t } = useTranslation("settings");
  const { status: macStatus, reload: reloadMac } = useMacPrivacyStatus();

  return (
    <>
      {/* macOS 系统权限（完全磁盘访问 / 辅助功能）：只在 macOS 桌面端出现，启动弹框里是同一块 */}
      {macStatus && (
        <SettingsSection
          className="mb-4"
          sectionId="privacy-mac-permissions"
          title={t("macPermissions.sectionTitle")}
          description={t("macPermissions.sectionDesc")}
        >
          <SettingsBlock>
            <MacPermissionsPanel status={macStatus} onChanged={reloadMac} />
          </SettingsBlock>
        </SettingsSection>
      )}
      <SettingsSection>
        {/* 说明作为卡片首行：这些功能会真实调用模型，默认关闭，打开后入口才出现 */}
        <SettingsBlock className="flex items-start gap-2 py-3">
          <Shield aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-[var(--app-accent)]" />
          <p className="m-0 text-[length:var(--text-small)] leading-5 text-[var(--app-text-secondary)]">
            {t("privacy.notice")}
          </p>
        </SettingsBlock>
        {FEATURES.map((feature) => {
          const { id, labelKey, descKey } = feature;
          const detailKey = "detailKey" in feature ? feature.detailKey : undefined;
          return (
            <SettingsSwitchRow
              key={id}
              id={`privacy-${id}`}
              title={t(labelKey)}
              description={detailKey
                ? <SettingsMoreInfo detail={t(detailKey)}>{t(descKey)}</SettingsMoreInfo>
                : t(descKey)}
              checked={value[id] === true}
              onCheckedChange={(checked) => onChange({ ...value, [id]: checked === true })}
            />
          );
        })}
      </SettingsSection>
    </>
  );
}
