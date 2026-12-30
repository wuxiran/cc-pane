import { useTranslation } from "react-i18next";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import type { NotificationCompleteAction, NotificationDelivery, NotificationSettings } from "@/types";
import { SearchableSetting } from "./SettingsSearchContext";
import { SettingsRow, SettingsSection, SettingsSwitchRow } from "./layout";

interface NotificationSectionProps {
  value: NotificationSettings;
  onChange: (value: NotificationSettings) => void;
}

const DELIVERY_OPTIONS: Array<{ value: NotificationDelivery; labelKey: string }> = [
  { value: "popup", labelKey: "notificationDeliveryPopup" },
  { value: "system", labelKey: "notificationDeliverySystem" },
  { value: "both", labelKey: "notificationDeliveryBoth" },
];

const COMPLETE_ACTION_OPTIONS: Array<{ value: NotificationCompleteAction; labelKey: string }> = [
  { value: "card", labelKey: "notificationCompleteActionCard" },
  { value: "popOutTerminal", labelKey: "notificationCompleteActionPopOut" },
];

const SELECT_TRIGGER_CLASS = "w-44 shrink-0 bg-[var(--app-content)] text-[length:var(--text-row)]";

export default function NotificationSection({ value, onChange }: NotificationSectionProps) {
  const { t } = useTranslation(["settings", "dialogs"]);

  function update<K extends keyof NotificationSettings>(key: K, v: NotificationSettings[K]) {
    onChange({ ...value, [key]: v });
  }

  const popupEnabled = value.enabled && value.delivery !== "system";

  return (
    <SearchableSetting sectionId="notification-controls">
      <SettingsSection title={t("notification")} description={t("notificationDesc", { ns: "dialogs" })}>
        <SettingsSwitchRow
          id="notification-enabled"
          title={t("enableNotification")}
          checked={value.enabled}
          onCheckedChange={(checked) => update("enabled", checked)}
        />
        <SettingsRow
          title={t("notificationDelivery")}
          description={t("notificationDeliveryDesc")}
          htmlFor="notification-delivery"
          control={(
            <Select
              value={value.delivery}
              disabled={!value.enabled}
              onValueChange={(next) => update("delivery", next as NotificationDelivery)}
            >
              <SelectTrigger id="notification-delivery" aria-label={t("notificationDelivery")} className={SELECT_TRIGGER_CLASS}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {DELIVERY_OPTIONS.map((option) => (
                  <SelectItem key={option.value} value={option.value}>{t(option.labelKey as never)}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
        />
        <SettingsSwitchRow
          id="notification-popup-follow-desktop"
          title={t("notificationPopupFollowDesktop")}
          description={t("notificationPopupFollowDesktopDesc")}
          checked={value.popupFollowDesktop}
          disabled={!popupEnabled}
          onCheckedChange={(checked) => update("popupFollowDesktop", checked)}
        />
        <SettingsSwitchRow
          id="notification-on-complete"
          title={t("notifyOnComplete")}
          checked={value.onComplete}
          disabled={!value.enabled}
          onCheckedChange={(checked) => update("onComplete", checked)}
        />
        <SettingsRow
          title={t("notificationCompleteAction")}
          description={t("notificationCompleteActionDesc")}
          htmlFor="notification-complete-action"
          control={(
            <Select
              value={value.completeAction}
              disabled={!popupEnabled || !value.onComplete}
              onValueChange={(next) => update("completeAction", next as NotificationCompleteAction)}
            >
              <SelectTrigger
                id="notification-complete-action"
                aria-label={t("notificationCompleteAction")}
                className={SELECT_TRIGGER_CLASS}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {COMPLETE_ACTION_OPTIONS.map((option) => (
                  <SelectItem key={option.value} value={option.value}>{t(option.labelKey as never)}</SelectItem>
                ))}
              </SelectContent>
            </Select>
          )}
        />
        <SettingsSwitchRow
          id="notification-on-exit"
          title={t("notifyOnExit")}
          checked={value.onExit}
          disabled={!value.enabled}
          onCheckedChange={(checked) => update("onExit", checked)}
        />
        <SettingsSwitchRow
          id="notification-on-waiting-input"
          title={t("notifyOnWaitingInput")}
          checked={value.onWaitingInput}
          disabled={!value.enabled}
          onCheckedChange={(checked) => update("onWaitingInput", checked)}
        />
        <SettingsSwitchRow
          id="notification-only-unfocused"
          title={t("notifyOnlyUnfocused")}
          description={t("notifyOnlyUnfocusedDesc")}
          checked={value.onlyWhenUnfocused}
          disabled={!value.enabled}
          onCheckedChange={(checked) => update("onlyWhenUnfocused", checked)}
        />
      </SettingsSection>
    </SearchableSetting>
  );
}
