// 任务跑在哪个 CLI：卡片 / 详情会话行上的品牌标（复用空态与任务面板的 CliIcon）。
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { CliIcon, cliDisplayName } from "@/components/panes/emptyStateShared";
import type { TaskThread } from "@/types/workbench";

function timeOf(value: string | null | undefined): number {
  const ms = value ? Date.parse(value) : NaN;
  return Number.isNaN(ms) ? 0 : ms;
}

/**
 * 任务涉及的不同 CLI，按「主会话在前 → 活着的在前 → 最近加入的在前」排；
 * 还没会话但已指定了待认领的 CLI 时，用它。都没有返回空数组。
 */
export function threadClis(thread: Pick<TaskThread, "sessions" | "pendingCli">): string[] {
  const ordered = thread.sessions
    .filter((session) => Boolean(session.cli))
    .slice()
    .sort((a, b) => {
      const role = Number(b.role === "main") - Number(a.role === "main");
      if (role !== 0) return role;
      const alive = Number(b.alive) - Number(a.alive);
      if (alive !== 0) return alive;
      return timeOf(b.joinedAt) - timeOf(a.joinedAt);
    });
  const out: string[] = [];
  for (const session of ordered) {
    if (!out.includes(session.cli)) out.push(session.cli);
  }
  if (thread.pendingCli && !out.includes(thread.pendingCli)) out.push(thread.pendingCli);
  return out;
}

/** 一排 CLI 图标，悬停显示 CLI 名。空列表不渲染。 */
export function TaskCliIcons({
  clis,
  className,
  iconClassName = "size-3.5",
}: {
  clis: readonly string[];
  className?: string;
  iconClassName?: string;
}) {
  const { t } = useTranslation("workbench");
  if (clis.length === 0) return null;
  const names = clis.map((cli) => cliDisplayName(cli, t as unknown as (key: string, opts?: Record<string, unknown>) => string));
  return (
    <span
      role="img"
      aria-label={names.join(", ")}
      title={names.join(" · ")}
      data-testid="workbench-cli-icons"
      className={cn("inline-flex shrink-0 items-center gap-0.5 text-[var(--app-text-primary)]", className)}
    >
      {clis.map((cli) => (
        <CliIcon key={cli} cliTool={cli} className={cn("shrink-0", iconClassName)} />
      ))}
    </span>
  );
}
