// 新标签页的「最近会话」：列出这个项目里聊过的终端会话和 Agent 对话，点一下续接。
// 数据和行组件与侧栏「最近」共用（置顶、改名、移除在两处一致）；更早的就地翻页。
// 终端会话走 pendingLaunch 全局通道（App 级 useOpenTerminal 消费），这里不能挂 useOpenTerminal。
import { useMemo, useState } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { useTranslation } from "react-i18next";
import { openPaletteSession, usePaletteSessions, type PaletteSession } from "@/components/commandPalette/PaletteSessions";
import RecentSessionRow from "@/components/sidebar/RecentSessionRow";
import { samePath } from "@/components/agentchat/chatPaths";
import { applyRecentSessionPrefs, useRecentSessionPrefsStore } from "@/stores/useRecentSessionPrefsStore";
import { useDialogStore } from "@/stores/useDialogStore";
import { useWorkspacesStore } from "@/stores";
import { formatRelativeTime } from "@/utils";
import type { CliTool, OpenTerminalOptions, Workspace } from "@/types";

/** 新标签页每页列这么多条（置顶的不占名额，每页都显示在最上面）。 */
export const NEW_TAB_RECENT_LIMIT = 8;

/** 取第 page 页（从 1 开始）；页码越界时夹到合法范围（例如移除会话后最后一页空了）。 */
export function paginate<T>(items: readonly T[], page: number, size: number): { items: T[]; page: number; pageCount: number } {
  const pageCount = Math.max(1, Math.ceil(items.length / size));
  const current = Math.min(Math.max(1, Math.floor(page) || 1), pageCount);
  return { items: items.slice((current - 1) * size, current * size), page: current, pageCount };
}

type Scope = "project" | "all";

/**
 * 「本项目」的范围：项目本身 + 它所在工作空间的根目录（在工作空间根上开的对话也算这个项目的，
 * 与手机端一致）；当前就在工作空间根上时，再带上它下面的各个项目。
 */
export function projectScopePaths(projectPath: string, workspaces: readonly Pick<Workspace, "path" | "projects">[]): string[] {
  const paths = [projectPath];
  for (const workspace of workspaces) {
    const root = workspace.path?.trim();
    const projects = workspace.projects ?? [];
    if (root && samePath(root, projectPath)) {
      paths.push(...projects.map((project) => project.path).filter(Boolean));
    } else if (root && projects.some((project) => samePath(project.path, projectPath))) {
      paths.push(root);
    }
  }
  return [...new Set(paths)];
}

function inProject(session: PaletteSession, scope: readonly string[]): boolean {
  if (session.kind === "chat") return scope.some((path) => samePath(session.chat.cwd, path));
  return scope.some((path) => samePath(session.entry.cwd, path) || samePath(session.entry.projectPathNorm, path));
}

export default function NewTabRecentSessions({ projectPath, layoutId }: { projectPath: string; layoutId: string }) {
  const { t } = useTranslation(["panes", "sidebar"]);
  const [scope, setScope] = useState<Scope>("project");
  const [page, setPage] = useState(1);
  const all = usePaletteSessions(true);
  const pinned = useRecentSessionPrefsStore((s) => s.pinned);
  const hidden = useRecentSessionPrefsStore((s) => s.hidden);
  const titles = useRecentSessionPrefsStore((s) => s.titles);

  const workspaces = useWorkspacesStore((s) => s.workspaces);
  const scopePaths = useMemo(
    () => (projectPath ? projectScopePaths(projectPath, workspaces) : []),
    [projectPath, workspaces],
  );
  const mine = useMemo(
    () => (scopePaths.length > 0 ? all.filter((session) => inProject(session, scopePaths)) : []),
    [all, scopePaths],
  );
  // 这个项目还没有会话时直接列全部，不留一个空的「本项目」。
  const effectiveScope: Scope = mine.length > 0 ? scope : "all";
  const source = effectiveScope === "project" ? mine : all;
  const visible = applyRecentSessionPrefs(source, { pinned, hidden, titles }, Infinity);
  const top = visible.filter((session) => pinned.includes(session.key));
  const paged = paginate(visible.filter((session) => !pinned.includes(session.key)), page, NEW_TAB_RECENT_LIMIT);
  const sessions = [...top, ...paged.items];
  if (all.length === 0) return null;
  const pagerButton = "flex size-5 items-center justify-center rounded transition-colors duration-[var(--dur-fast)] "
    + "hover:bg-[var(--app-hover)] disabled:pointer-events-none disabled:opacity-40 "
    + "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]";

  const openTerminal = (opts: OpenTerminalOptions) => useDialogStore.getState().setPendingLaunch({
    path: opts.path,
    launchCwd: opts.launchCwd,
    workspaceName: opts.workspaceName,
    workspacePath: opts.workspacePath,
    providerId: opts.providerId ?? "",
    providerAccountId: opts.providerAccountId,
    providerSelection: opts.providerSelection ?? "inherit",
    launchProfileId: opts.launchProfileId,
    cliTool: opts.cliTool as CliTool | undefined,
    resumeId: opts.resumeId,
    ssh: opts.ssh,
    wsl: opts.wsl,
    machineName: opts.machineName,
    targetLayoutId: layoutId,
  });

  return <section aria-labelledby="new-tab-recent-heading" data-testid="new-tab-recent">
    <div className="mb-2 flex items-center gap-2">
      <h2 id="new-tab-recent-heading" className="text-xs font-medium text-[var(--app-text-tertiary)]">{t("newTabPage.recent")}</h2>
      {mine.length > 0 && <div role="group" aria-label={t("newTabPage.recent")}
        className="flex overflow-hidden rounded border border-[var(--app-border)] text-[length:var(--text-micro)] text-[var(--app-text-secondary)]">
        {(["project", "all"] as const).map((option) => <button key={option} type="button" aria-pressed={effectiveScope === option}
          onClick={() => { setScope(option); setPage(1); }}
          className="px-1.5 py-px transition-colors duration-[var(--dur-fast)] hover:bg-[var(--app-hover)] aria-pressed:bg-[var(--app-active-bg)] aria-pressed:text-[var(--app-text-primary)]">
          {t(option === "project" ? "newTabPage.recentScopeProject" : "newTabPage.recentScopeAll")}
        </button>)}
      </div>}
    </div>
    <ul className="-mx-2 flex flex-col">
      {sessions.map((session) => <li key={session.key} className="flex min-w-0 items-center">
        <div className="min-w-0 flex-1">
          <RecentSessionRow session={session} pinned={pinned.includes(session.key)}
            onOpen={() => openPaletteSession(session, openTerminal, t("sessionHistory.rolloutMissing", { ns: "sidebar" }))} />
        </div>
        <span className="shrink-0 whitespace-nowrap pl-2 pr-2 text-[length:var(--text-micro)] text-[var(--app-text-tertiary)]">
          {effectiveScope === "all" && session.place ? `${session.place} · ` : ""}{formatRelativeTime(new Date(session.time).toISOString())}
        </span>
      </li>)}
    </ul>
    {paged.pageCount > 1 && <nav aria-label={t("newTabPage.recentPager")}
      className="mt-1 flex items-center justify-end gap-1 text-[length:var(--text-micro)] text-[var(--app-text-tertiary)]">
      <button type="button" aria-label={t("newTabPage.recentPrevPage")} title={t("newTabPage.recentPrevPage")}
        disabled={paged.page <= 1} onClick={() => setPage(paged.page - 1)} className={pagerButton}>
        <ChevronLeft className="size-3.5" aria-hidden="true" />
      </button>
      <span aria-live="polite" aria-label={t("newTabPage.recentPageStatus", { page: paged.page, total: paged.pageCount })}
        className="min-w-[3ch] text-center tabular-nums">{paged.page} / {paged.pageCount}</span>
      <button type="button" aria-label={t("newTabPage.recentNextPage")} title={t("newTabPage.recentNextPage")}
        disabled={paged.page >= paged.pageCount} onClick={() => setPage(paged.page + 1)} className={pagerButton}>
        <ChevronRight className="size-3.5" aria-hidden="true" />
      </button>
    </nav>}
  </section>;
}
