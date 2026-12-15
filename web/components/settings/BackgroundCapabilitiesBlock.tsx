import { useTranslation } from "react-i18next";
import type { OrchestratorBackgroundSettings, OrchestratorSettings } from "@/types/orchestratorSettings";
import { SettingsSection, SettingsSwitchRow } from "./layout";
import { SearchableSetting } from "./SettingsSearchContext";

const groups = [
  {
    id: "web-access-background",
    name: "services",
    keys: ["acp", "preparedEngines", "bots", "meshDiscovery", "im", "automations", "sharedMcp", "heavyJobs"],
  },
  {
    id: "web-access-background-controls",
    name: "controls",
    keys: ["loginStartup", "remoteApproval"],
  },
] as const satisfies readonly {
  id: string;
  name: string;
  keys: readonly (keyof OrchestratorBackgroundSettings)[];
}[];

interface Props {
  orchestrator: OrchestratorSettings;
  onChange: (value: OrchestratorSettings) => void;
}

export default function BackgroundCapabilitiesBlock({ orchestrator, onChange }: Props) {
  const { t } = useTranslation("settings");
  const { background } = orchestrator;

  // Edit only the selected preference. Host selection and related permissions stay independent.
  function update(key: keyof OrchestratorBackgroundSettings, enabled: boolean) {
    onChange({ ...orchestrator, background: { ...background, [key]: enabled } });
  }

  return groups.map(({ id, name, keys }) => (
    <SearchableSetting key={id} sectionId={id}>
      <SettingsSection
        title={t(`backgroundCapabilities.${name}.title`)}
        description={t(`backgroundCapabilities.${name}.description`)}
      >
        {keys.map((key) => (
          <SettingsSwitchRow
            key={key}
            id={`orchestrator-background-${key}`}
            title={t(`backgroundCapabilities.${key}.title`)}
            description={t(`backgroundCapabilities.${key}.description`)}
            checked={background?.[key] === true}
            onCheckedChange={(enabled) => update(key, enabled)}
          />
        ))}
      </SettingsSection>
    </SearchableSetting>
  ));
}
