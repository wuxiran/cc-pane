// 设置 → 远程访问 → 本机：主机名（卡片标题）/ 操作系统 / 本机 Web 地址。
// 应用版本与检查更新只在「关于」页（不在这里重复）。
// 主机名与系统版本来自桌面端命令 `get_local_device_info`；Web 端或命令失败时标题退回「本机」、系统退回 UA 推断。
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getLocalDeviceInfo } from "@/services/deviceService";
import { isTauriRuntime } from "@/services/runtime";
import type { WebAccessStatus } from "@/types";
import type { LocalDeviceInfo } from "@/types/device";
import { SettingsRow, SettingsSection, SettingsValue } from "./layout";

/** 从 WebView 的 UA 推断操作系统（无后端调用）。 */
export function describeLocalOs(userAgent: string, platform: string): string {
  if (/Mac/i.test(userAgent) || /Mac/i.test(platform)) return "macOS";
  if (/Windows/i.test(userAgent) || /Win/i.test(platform)) return "Windows";
  if (/Linux/i.test(userAgent) || /Linux/i.test(platform)) return "Linux";
  return platform || "—";
}

/** 桌面端读一次本机信息；失败 / Web 端为 null。 */
function useLocalDeviceInfo(): LocalDeviceInfo | null {
  const [info, setInfo] = useState<LocalDeviceInfo | null>(null);
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let cancelled = false;
    Promise.resolve()
      .then(() => getLocalDeviceInfo())
      .then((result) => { if (!cancelled) setInfo(result); })
      .catch((error) => console.warn("[DeviceInfoSection] get_local_device_info failed:", error));
    return () => { cancelled = true; };
  }, []);
  return info;
}

export default function DeviceInfoSection({ status }: { status: WebAccessStatus | null }) {
  const { t } = useTranslation("settings");
  const localInfo = useLocalDeviceInfo();
  const hostname = localInfo?.hostname?.trim() || null;

  return (
    <SettingsSection
      sectionId="web-access-device"
      title={hostname ?? t("deviceAccess.local.title")}
      description={hostname ? t("deviceAccess.local.title") : undefined}
      data-testid="device-info-section"
    >
      <SettingsRow
        title={t("deviceAccess.local.os")}
        control={(
          <span data-testid="device-info-os" className="text-[length:var(--text-row)] text-[var(--app-text-secondary)]">
            {localInfo?.os?.trim() || describeLocalOs(navigator.userAgent, navigator.platform)}
          </span>
        )}
      />
      {status?.running ? (
        <SettingsRow title={t("deviceAccess.local.webUrl")} description={t("deviceAccess.local.webUrlHint")}>
          <SettingsValue title={status.url}>{status.url}</SettingsValue>
        </SettingsRow>
      ) : null}
    </SettingsSection>
  );
}
