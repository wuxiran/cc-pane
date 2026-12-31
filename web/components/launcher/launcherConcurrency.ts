import { collectTerminalLeaves, collectTerminalTabs } from "@/lib/paneSessions";
import { eachLayoutTree } from "@/stores/paneLayoutHelpers";
import type { PanesState } from "@/stores/panesStoreTypes";
import type { Tab, TerminalPaneLeaf, TerminalStatusInfo } from "@/types";
import { projectPathsEquivalent } from "@/utils/projectIdentity";

type LayoutState = Pick<PanesState, "layouts" | "rootPane" | "currentLayoutId">;

function matchingSession(
  tab: Tab,
  terminal: TerminalPaneLeaf | Tab,
  cwd: string,
  statuses: Map<string, TerminalStatusInfo>,
): string | null {
  if (tab.ssh || tab.wsl || terminal.ssh || terminal.wsl || terminal.disconnected) return null;
  const cliTool = terminal.cliTool ?? tab.cliTool;
  if (cliTool === "none" || (!cliTool && !(terminal.launchClaude ?? tab.launchClaude))) return null;
  const sessionId = terminal.sessionId ?? terminal.savedSessionId;
  if (!sessionId) return null;
  const status = statuses.get(sessionId);
  if (status?.status === "exited" || (!terminal.sessionId && !status)) return null;
  if (status?.runtimeKind && status.runtimeKind !== "local") return null;
  const launchCwd = terminal.launchExtras?.launchCwd ?? terminal.workspacePath ?? tab.projectPath;
  return projectPathsEquivalent(launchCwd, cwd) ? sessionId : null;
}

export function countLocalAiSessionsAtCwd(
  state: LayoutState,
  statuses: Map<string, TerminalStatusInfo>,
  cwd: string,
): number {
  if (!cwd.trim()) return 0;
  const sessions = new Set<string>();
  eachLayoutTree(state as PanesState, (_layout, tree) => {
    for (const tab of collectTerminalTabs(tree)) {
      const terminals = tab.terminalRootPane ? collectTerminalLeaves(tab.terminalRootPane) : [tab];
      for (const terminal of terminals) {
        const sessionId = matchingSession(tab, terminal, cwd, statuses);
        if (sessionId) sessions.add(sessionId);
      }
    }
  });
  return sessions.size;
}
