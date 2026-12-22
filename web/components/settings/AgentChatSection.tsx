// 设置 → 工具 → Agent Chat：引擎相关偏好（镜像 cc-panes-core AgentChatSettings）。
// 「Codex 始终使用 ACP 兼容模式」由后端在启动「Codex」新会话时读取，已有会话不受影响。
// 这是排障用的传输开关，默认收进「高级」折叠区；搜索命中本面板时自动展开。
import { useTranslation } from "react-i18next";
import type { AgentChatSettings } from "@/types/settings";
import { SettingsAdvancedDisclosure } from "./SettingsAdvancedDisclosure";
import { SettingsSection, SettingsSwitchRow } from "./layout";

interface AgentChatSectionProps {
  value: AgentChatSettings;
  onChange: (value: AgentChatSettings) => void;
}

const REVEAL_SECTION_IDS = ["agent-chat-root"] as const;

export default function AgentChatSection({ value, onChange }: AgentChatSectionProps) {
  const { t } = useTranslation("settings");
  return (
    <SettingsSection>
      <SettingsAdvancedDisclosure
        variant="row"
        data-testid="agent-chat-advanced"
        title={t("agentChat.advancedTitle")}
        description={t("agentChat.advancedDescription")}
        revealSectionIds={REVEAL_SECTION_IDS}
      >
        <SettingsSwitchRow
          id="agent-chat-codex-force-acp"
          title={t("agentChat.codexForceAcp")}
          description={t("agentChat.codexForceAcpDesc")}
          checked={value.codexForceAcp}
          onCheckedChange={(checked) => onChange({ ...value, codexForceAcp: checked === true })}
        />
      </SettingsAdvancedDisclosure>
    </SettingsSection>
  );
}
