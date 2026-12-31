import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import {
  ContextMenuItem, ContextMenuSeparator, ContextMenuSub, ContextMenuSubContent, ContextMenuSubTrigger,
} from "@/components/ui/context-menu";
import {
  DropdownMenuItem, DropdownMenuSeparator, DropdownMenuSub, DropdownMenuSubContent, DropdownMenuSubTrigger,
} from "@/components/ui/dropdown-menu";
import { useLaunchProfilesStore } from "@/stores/useLaunchProfilesStore";
import type { SshMachine } from "@/types";
import { claudeProfiles, sshMachineLabel, type LocalClaudeLaunch } from "./localClaude";

const PARTS = {
  dropdown: {
    Sub: DropdownMenuSub, Trigger: DropdownMenuSubTrigger, Content: DropdownMenuSubContent,
    Item: DropdownMenuItem, Separator: DropdownMenuSeparator,
  },
  context: {
    Sub: ContextMenuSub, Trigger: ContextMenuSubTrigger, Content: ContextMenuSubContent,
    Item: ContextMenuItem, Separator: ContextMenuSeparator,
  },
};

type Launch = (machineId: string, launch: LocalClaudeLaunch) => void;

/** 匹配到多台 SSH 主机时先选主机，再选凭证。 */
export function LocalClaudeMenuItems({ kind, machines, onLaunch }: {
  kind: keyof typeof PARTS;
  machines: SshMachine[];
  onLaunch: Launch;
}) {
  const { Sub, Trigger, Content } = PARTS[kind];
  if (machines.length === 1) return <CredentialItems kind={kind} onLaunch={(launch) => onLaunch(machines[0].id, launch)} />;
  return machines.map((machine) => (
    <Sub key={machine.id}>
      <Trigger><span className="truncate">{sshMachineLabel(machine)}</span></Trigger>
      <Content className="max-w-72">
        <CredentialItems kind={kind} onLaunch={(launch) => onLaunch(machine.id, launch)} />
      </Content>
    </Sub>
  ));
}

/** 选凭证：默认运行配置 / 指定运行配置 / 打开启动器挑供应商与账号。 */
function CredentialItems({ kind, onLaunch }: {
  kind: keyof typeof PARTS;
  onLaunch: (launch: LocalClaudeLaunch) => void;
}) {
  const { t } = useTranslation("sidebar");
  const profiles = claudeProfiles(useLaunchProfilesStore((s) => s.profiles));
  const { Item, Separator } = PARTS[kind];
  useEffect(() => {
    const store = useLaunchProfilesStore.getState();
    if (!store.loaded && !store.loading) void store.load().catch(() => undefined);
  }, []);
  return (
    <>
      <Item onSelect={() => onLaunch({})}>{t("launchProfileUseDefault")}</Item>
      {profiles.length > 0 && <Separator />}
      {profiles.map((profile) => (
        <Item key={profile.id} onSelect={() => onLaunch({ launchProfileId: profile.id })}>
          <span className="truncate">{profile.alias || profile.name}</span>
        </Item>
      ))}
      <Separator />
      <Item onSelect={() => onLaunch({ choose: true })}>{t("devices.localClaude.choose")}</Item>
    </>
  );
}

/** 远端项目菜单里的一项。没有配 SSH 主机时说明原因，而不是悄悄不显示。 */
export function LocalClaudeSubmenu({ kind, machines, disabled, onLaunch }: {
  kind: keyof typeof PARTS;
  machines: SshMachine[];
  disabled?: boolean;
  onLaunch: Launch;
}) {
  const { t } = useTranslation("sidebar");
  const { Sub, Trigger, Content, Item } = PARTS[kind];
  if (disabled || !machines.length) return <Item disabled>{t("devices.localClaude.needsSsh")}</Item>;
  return (
    <Sub>
      <Trigger>{t("devices.localClaude.open")}</Trigger>
      <Content className="max-w-72">
        <LocalClaudeMenuItems kind={kind} machines={machines} onLaunch={onLaunch} />
      </Content>
    </Sub>
  );
}
