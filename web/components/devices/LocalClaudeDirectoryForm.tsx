import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import type { SshMachine } from "@/types";
import { LocalClaudeMenuItems } from "./LocalClaudeMenu";
import type { useDeviceSessionActions } from "./RemoteWorkspaceRows";

/** 对方的 CC-Panes 没开时看不到工作空间列表，但 SSH 通就能直接填目录打开。 */
export function LocalClaudeDirectoryForm({ machines, actions }: {
  machines: SshMachine[];
  actions: ReturnType<typeof useDeviceSessionActions>;
}) {
  const { t } = useTranslation("sidebar");
  const [path, setPath] = useState((machines.length === 1 && machines[0].defaultPath) || "");
  const busy = actions.busy !== null;
  return (
    <div className="flex flex-col gap-1.5 px-2 pt-1 pb-2">
      <p className="text-[11px] text-[var(--app-text-tertiary)]">{t("devices.localClaude.directoryHint")}</p>
      <div className="flex min-w-0 gap-1.5">
        <Input value={path} onChange={(event) => setPath(event.target.value)} disabled={busy}
          aria-label={t("devices.localClaude.directory")} placeholder={t("devices.localClaude.directoryPlaceholder")}
          className="h-7 min-w-0 flex-1 text-xs" />
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button size="sm" variant="secondary" className="h-7 px-2 text-xs" disabled={busy || !path.trim()}>
              {busy ? <Loader2 className="size-3.5 animate-spin" /> : t("devices.open")}
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="max-w-72">
            <LocalClaudeMenuItems kind="dropdown" machines={machines}
              onLaunch={(machineId, launch) => void actions.launchLocalClaude(machineId, path.trim(), launch)} />
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
    </div>
  );
}
