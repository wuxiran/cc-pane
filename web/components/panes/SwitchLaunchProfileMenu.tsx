// 「切换运行配置」子菜单：同一个 Claude 会话换一份运行配置（启动程序 / 账号）原位重开并续接。
import { useEffect } from "react";
import { ArrowLeftRight, Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  ContextMenuItem,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import { launchProfileDisplayName, profileMatchesCli } from "@/lib/launchProfileDisplay";
import { launchProfileIdForLaunch } from "@/lib/launchProfileSnapshot";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import type { Tab } from "@/types";
import { handleError } from "@/utils/errorHandler";

export default function SwitchLaunchProfileMenu({ tab }: { tab: Tab }) {
  const { t } = useTranslation("panes");
  const profiles = useLaunchProfilesStore((state) => state.profiles);
  const loaded = useLaunchProfilesStore((state) => state.loaded);
  useEffect(() => {
    if (!loaded) void useLaunchProfilesStore.getState().load();
  }, [loaded]);

  const currentId = launchProfileIdForLaunch(tab);
  const choices = profiles.filter((profile) => profileMatchesCli(profile, "claude"));
  if (!choices.some((profile) => profile.id !== currentId)) return null;

  return (
    <ContextMenuSub>
      <ContextMenuSubTrigger><ArrowLeftRight /> {t("switchLaunchProfile")}</ContextMenuSubTrigger>
      <ContextMenuSubContent className="max-h-96 w-56 overflow-y-auto">
        {choices.map((profile) => {
          const name = launchProfileDisplayName(profile);
          const current = profile.id === currentId;
          return (
            <ContextMenuItem
              key={profile.id}
              disabled={current}
              title={profile.name}
              onSelect={() => {
                void import("@/hooks/relaunchClaudeTerminals")
                  .then((m) => m.switchClaudeLaunchProfile(tab.id, { id: profile.id, name }))
                  .catch((error) => handleError(error, "switch launch profile"));
              }}
            >
              <span className="min-w-0 flex-1 truncate">{name}</span>
              {current && <Check />}
            </ContextMenuItem>
          );
        })}
      </ContextMenuSubContent>
    </ContextMenuSub>
  );
}
