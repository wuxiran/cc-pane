// 设置 → 后台服务 → 终端会话共享（daemon）：daemon 开关 + 孤儿会话回收。
// 后台能力都依赖终端会话共享，所以从「终端与快捷键」搬到这里；存储仍在 TerminalSettings。
import { useTranslation } from "react-i18next";
import { Input } from "@/components/ui/input";
import { isTauriRuntime } from "@/services/runtime";
import type { TerminalSettings } from "@/types";
import { SettingsRow, SettingsSection, SettingsSwitchRow } from "./layout";

interface TerminalDaemonSectionProps {
  value: TerminalSettings;
  onChange: (value: TerminalSettings) => void;
}

export default function TerminalDaemonSection({ value, onChange }: TerminalDaemonSectionProps) {
  const { t } = useTranslation("settings");
  const daemonEnabled = value.daemonEnabled ?? true;
  const desktop = isTauriRuntime();

  function update<K extends keyof TerminalSettings>(key: K, v: TerminalSettings[K]) {
    onChange({ ...value, [key]: v });
  }

  return (
    <SettingsSection>
      <SettingsSwitchRow
        id="terminal-daemon-enabled"
        title={t("terminalDaemon")}
        description={t(desktop ? "terminalDaemonHint" : "terminalDaemonDesktopOnly")}
        checked={daemonEnabled}
        disabled={!desktop}
        onCheckedChange={(checked) => update("daemonEnabled", checked)}
      />
      <SettingsSwitchRow
        id="terminal-daemon-orphan-reaper-disabled"
        title={t("daemonOrphanReaperDisabled")}
        description={t("daemonOrphanReaperDisabledHint")}
        checked={value.daemonOrphanReaperDisabled ?? false}
        disabled={!daemonEnabled}
        onCheckedChange={(checked) => update("daemonOrphanReaperDisabled", checked)}
      />
      <SettingsRow
        title={t("daemonOrphanTtl")}
        description={t("daemonOrphanTtlHint")}
        htmlFor="terminal-daemon-orphan-ttl"
        control={(
          <Input
            id="terminal-daemon-orphan-ttl"
            type="number"
            className="w-32"
            min={1}
            max={10080}
            step={1}
            value={value.daemonOrphanTtlMinutes ?? 1440}
            onChange={(e) => update("daemonOrphanTtlMinutes", Number(e.target.value))}
            onBlur={(e) => {
              const next = Math.min(10080, Math.max(1, Math.round(Number(e.target.value) || 1440)));
              if (next !== value.daemonOrphanTtlMinutes) update("daemonOrphanTtlMinutes", next);
            }}
            disabled={!daemonEnabled || (value.daemonOrphanReaperDisabled ?? false)}
          />
        )}
      />
    </SettingsSection>
  );
}
