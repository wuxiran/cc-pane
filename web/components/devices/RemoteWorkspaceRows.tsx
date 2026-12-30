import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Folder, Loader2, Plus, SquareTerminal } from "lucide-react";
import {
  ContextMenu, ContextMenuContent, ContextMenuItem, ContextMenuSeparator, ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { toast } from "@/components/ui/toast";
import { useSshMachinesStore } from "@/stores/useSshMachinesStore";
import type { DeviceCliTool, DeviceSummary, DeviceWorkspace, DeviceWorkspaceProject } from "@/types/device";
import { getErrorMessage } from "@/utils";
import { getErrorCode } from "@/utils/errorTranslation";
import { remoteProjectName, type DeviceSessionRow } from "./devicesModel";
import { LocalClaudeSubmenu } from "./LocalClaudeMenu";
import { openLocalClaude, sshMachineForDevice, type LocalClaudeLaunch } from "./localClaude";
import { openRemoteSession, startRemoteSession } from "./openRemoteSession";

// 设备页和工作空间侧栏共用远程入口。路径属于对端，不能走本机 launcher。
export function useDeviceSessionActions(device: DeviceSummary) {
  const { t } = useTranslation("sidebar");
  const [busy, setBusy] = useState<string | null>(null);
  const machine = sshMachineForDevice(device, useSshMachinesStore((s) => s.machines));

  const run = async (key: string, action: () => Promise<unknown>) => {
    if (busy) return;
    setBusy(key);
    try {
      await action();
    } catch (error) {
      if (getErrorCode(error) === "SESSION_CLAIMED") {
        toast.warning(t("devices.sessionClaimed"));
      } else {
        toast.error(t("devices.openFailed", { error: getErrorMessage(error) }));
      }
    } finally {
      setBusy(null);
    }
  };

  return {
    busy,
    machine,
    launchLocalClaude: (path: string, launch: LocalClaudeLaunch, projectId?: string) =>
      run(`new:${projectId ?? path}`, async () => {
        if (!machine) throw new Error(t("devices.localClaude.needsSsh"));
        await openLocalClaude(machine.id, path, launch);
      }),
    attach: (session: DeviceSessionRow, fallbackPath: string) =>
      run(`open:${session.sessionId}`, () => openRemoteSession(device, session.sessionId, {
        projectPath: session.projectPath ?? fallbackPath,
        projectName: session.projectName,
        cliTool: session.cliTool,
      })),
    launch: (workspace: DeviceWorkspace, project: DeviceWorkspaceProject, cli: string) =>
      run(`new:${project.id}`, () => startRemoteSession(
        device, { path: project.path, name: remoteProjectName(project.path, project.alias) },
        { name: workspace.name, path: workspace.path }, cli,
      )),
  };
}

type Actions = ReturnType<typeof useDeviceSessionActions>;

export function RemoteProjectRow({ workspace, project, tools, actions }: {
  workspace: DeviceWorkspace;
  project: DeviceWorkspaceProject;
  tools: DeviceCliTool[];
  actions: Actions;
}) {
  const { t } = useTranslation("sidebar");
  const name = remoteProjectName(project.path, project.alias);
  const idle = actions.busy === null;
  // 右键与 + 下拉同一份菜单：本机项目靠右键启动，远程项目不给右键会被当成坏了。
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div className="group/project flex min-w-0 items-center gap-1.5 rounded px-2 py-1 hover:bg-[var(--app-hover)]" title={project.path}>
          {actions.busy === `new:${project.id}`
            ? <Loader2 className="size-3 shrink-0 animate-spin" />
            : <Folder className="size-3 shrink-0 text-[var(--app-text-tertiary)]" />}
          <span className="truncate text-[var(--app-text-secondary)]">{name}</span>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <button type="button" title={t("devices.newSession")} aria-label={t("devices.launchProject", { name })}
                disabled={actions.busy !== null}
                className="ml-auto flex size-5 shrink-0 items-center justify-center rounded text-[var(--app-text-secondary)] hover:bg-[var(--app-active)] disabled:opacity-50">
                <Plus className="size-3.5" />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              {tools.map((tool) => (
                <DropdownMenuItem key={tool.id} onSelect={() => void actions.launch(workspace, project, tool.id)}>
                  {tool.displayName ?? tool.id}
                </DropdownMenuItem>
              ))}
              <LocalClaudeSubmenu kind="dropdown" available={!!actions.machine}
                onLaunch={(launch) => void actions.launchLocalClaude(project.path, launch, project.id)} />
              <DropdownMenuSeparator />
              <DropdownMenuItem onSelect={() => void actions.launch(workspace, project, "none")}>
                {t("devices.shell")}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent>
        {tools.map((tool) => (
          <ContextMenuItem key={tool.id} disabled={!idle} onSelect={() => void actions.launch(workspace, project, tool.id)}>
            {tool.displayName ?? tool.id}
          </ContextMenuItem>
        ))}
        <LocalClaudeSubmenu kind="context" available={idle && !!actions.machine}
          onLaunch={(launch) => void actions.launchLocalClaude(project.path, launch, project.id)} />
        <ContextMenuSeparator />
        <ContextMenuItem disabled={!idle} onSelect={() => void actions.launch(workspace, project, "none")}>
          {t("devices.shell")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}

export function RemoteSessionButton({ session, fallbackPath, actions }: {
  session: DeviceSessionRow;
  fallbackPath: string;
  actions: Actions;
}) {
  const { t } = useTranslation("sidebar");
  return (
    <button type="button" title={t("devices.open")} disabled={actions.busy !== null}
      onClick={() => void actions.attach(session, fallbackPath)}
      className="flex w-full min-w-0 items-center gap-1.5 rounded px-1 py-1 text-left text-[11px] text-[var(--app-text-tertiary)] hover:bg-[var(--app-active)] disabled:opacity-60">
      {actions.busy === `open:${session.sessionId}`
        ? <Loader2 className="size-3 shrink-0 animate-spin" />
        : <SquareTerminal className="size-3 shrink-0" />}
      <span className="truncate text-[var(--app-text-primary)]">{session.projectName || t("devices.unknownProject")}</span>
      {session.cliTool && <span className="shrink-0">{session.cliTool}</span>}
      <span className="ml-auto shrink-0">{session.status}</span>
    </button>
  );
}
