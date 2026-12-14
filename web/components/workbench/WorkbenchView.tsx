import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { ReactFlowProvider } from "@xyflow/react";
import { LayoutDashboard, Plus, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { SegmentedTabs } from "@/components/ui/segmented";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { countByState, matchesSearch, sortForDisplay } from "@/lib/workbench/threads";
import type { XY } from "@/lib/workbench/canvasLayout";
import type { OpenTerminalOptions } from "@/types";
import type { TaskThread, WorkbenchState } from "@/types/workbench";
import { WorkbenchCanvas } from "./canvas/WorkbenchCanvas";
import { useCanvasModel } from "./canvas/useCanvasModel";
import { TaskDetailPanel } from "./TaskDetailPanel";
import { NewTaskDialog, type NewTaskDraft, type NewTaskSubmit } from "./NewTaskDialog";
import { WorkbenchTimeline } from "./WorkbenchTimeline";
import { WorkbenchSwitchGraph } from "./WorkbenchSwitchGraph";
import { useTaskOperations } from "./useTaskOperations";
import { stateColor } from "./stateStyle";
import { bindLaunchToTask, takeMeThere } from "./workbenchActions";
import { useNow } from "./useNow";

export type WorkbenchViewMode = "canvas" | "timeline" | "switch";

interface WorkbenchViewProps {
  onOpenTerminal: (opts: OpenTerminalOptions) => void;
  onShowOverview: () => void;
}

const COUNT_CHIPS: Array<{ key: "needsYou" | "running" | "parked"; state: WorkbenchState }> = [
  { key: "needsYou", state: "needs_you" },
  { key: "running", state: "running" },
  { key: "parked", state: "parked" },
];

/** 首页工作台（docs/118 §7.1）：任务画布 / 时间线 / 切换图 三个视图，数据全部来自后端真实会话。 */
export default function WorkbenchView({ onOpenTerminal, onShowOverview }: WorkbenchViewProps) {
  const { t } = useTranslation("workbench");
  const threads = useWorkbenchStore((s) => s.threads);
  const loaded = useWorkbenchStore((s) => s.loaded);
  const error = useWorkbenchStore((s) => s.error);
  const focusRequest = useWorkbenchStore((s) => s.focusRequest);
  const init = useWorkbenchStore((s) => s.init);
  const now = useNow();
  const [view, setView] = useState<WorkbenchViewMode>("canvas");
  const [query, setQuery] = useState("");
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [flyTo, setFlyTo] = useState<{ taskId: string; nonce: number } | null>(null);
  const [dialog, setDialog] = useState<{ draft: NewTaskDraft; at?: XY } | null>(null);
  const [pendingDelete, setPendingDelete] = useState<TaskThread | null>(null);

  useEffect(() => init(), [init]);

  // 画布只放活跃任务（完成 / 归档不在主列表，docs/118 §5）；完成的留在画布上直到归档，方便看父任务进度。
  const visible = useMemo(() => threads.filter((thread) => thread.state !== "archived"), [threads]);
  const model = useCanvasModel(visible, loaded);
  const ops = useTaskOperations(model.history.push);
  const counts = useMemo(() => countByState(visible), [visible]);
  const matches = useMemo(() => {
    if (!query.trim()) return null;
    return new Set(visible.filter((thread) => matchesSearch(thread, query)).map((thread) => thread.id));
  }, [visible, query]);
  const selected = selectedTaskId ? visible.find((thread) => thread.id === selectedTaskId) ?? null : null;

  const fly = useCallback((taskId: string) => {
    setView("canvas");
    setSelectedTaskId(taskId);
    setFlyTo((current) => ({ taskId, nonce: (current?.nonce ?? 0) + 1 }));
  }, []);

  // 侧栏「去工作台」/ 其它入口请求飞到某张卡。
  useEffect(() => {
    if (focusRequest) fly(focusRequest.taskId);
  }, [focusRequest, fly]);

  const flyToFirst = (state: WorkbenchState) => {
    const first = sortForDisplay(visible).find((thread) => thread.state === state);
    if (first) fly(first.id);
  };

  const openNewTask = useCallback((options: { at?: XY; parent?: TaskThread }) => {
    setDialog({ draft: { parent: options.parent }, at: options.at });
  }, []);

  const submitNewTask = async ({ request, initialPrompt }: NewTaskSubmit) => {
    const at = dialog?.at;
    const created = await ops.create(request);
    if (!created) return;
    if (at) model.reserveSlot(created.id, at);
    setSelectedTaskId(created.id);
    if (initialPrompt) {
      // 这次启动登记到卡上，新会话一出现就挂过来；同项目同 CLI 认领是兜底。
      onOpenTerminal({
        path: request.projectPath,
        workspaceName: request.workspaceName,
        cliTool: request.pendingCli,
        initialPrompt,
        onLaunchId: bindLaunchToTask(created.id),
      });
    }
  };

  const handleTakeMeThere = useCallback((thread: TaskThread) => void takeMeThere(thread, onOpenTerminal), [onOpenTerminal]);

  const handleMakeParent = useCallback(
    (children: TaskThread[]) => {
      void ops.makeParent(children, t("defaultParentTitle", { count: children.length })).then((parent) => {
        if (parent) setSelectedTaskId(parent.id);
      });
    },
    [ops, t],
  );

  const handleMergeBack = useCallback(
    (fromTaskId: string, toTaskId: string) => {
      const source = visible.find((thread) => thread.id === fromTaskId);
      const target = visible.find((thread) => thread.id === toTaskId);
      if (source && target) void ops.mergeInto(source, target);
    },
    [ops, visible],
  );

  return (
    <div className="relative flex h-full flex-col overflow-hidden" data-testid="workbench-view" style={{ background: "var(--app-bg-deep)" }}>
      {/* HUD：视图切换 + 状态计数 + 搜索 + 新建 + 回概览 */}
      <div className="pointer-events-none absolute left-0 right-0 top-0 z-20 flex items-center gap-2 px-4 py-3">
        <div className="pointer-events-auto flex items-center gap-2">
          <h2 className="text-[length:var(--text-title)] font-semibold text-[var(--app-text-primary)]">{t("title")}</h2>
          <SegmentedTabs
            size="sm"
            value={view}
            onValueChange={setView}
            aria-label={t("hud.views")}
            items={[
              { value: "canvas", label: t("views.canvas") },
              { value: "timeline", label: t("views.timeline") },
              { value: "switch", label: t("views.switch") },
            ]}
          />
        </div>
        <div className="pointer-events-auto flex items-center gap-1" role="group" aria-label={t("hud.counts")}>
          {COUNT_CHIPS.map(({ key, state }) => (
            <button
              key={key}
              type="button"
              data-testid={`workbench-count-${key}`}
              className="inline-flex items-center gap-1.5 rounded-full border border-[var(--app-border)] bg-[var(--app-panel-bg)] px-2.5 py-0.5 text-[length:var(--text-caption)] text-[var(--app-text-secondary)] hover:bg-[var(--app-hover)] disabled:opacity-50"
              disabled={counts[key] === 0}
              onClick={() => flyToFirst(state)}
            >
              <span className="size-1.5 rounded-full" style={{ background: stateColor(state) }} aria-hidden="true" />
              {t(`counts.${key}`, { count: counts[key] })}
            </button>
          ))}
        </div>
        <div className="pointer-events-auto ml-auto flex items-center gap-2">
          <label className="relative flex items-center">
            <Search className="pointer-events-none absolute left-2 size-3.5 text-[var(--app-text-tertiary)]" aria-hidden="true" />
            <input
              type="search"
              value={query}
              placeholder={t("search")}
              aria-label={t("search")}
              className="h-7 w-48 rounded-md border border-[var(--app-border)] bg-[var(--app-panel-bg)] pl-7 pr-2 text-[length:var(--text-small)] text-[var(--app-text-primary)] outline-none focus:border-[var(--app-accent)]"
              onChange={(event) => setQuery(event.target.value)}
              onKeyDown={(event) => {
                if (event.key !== "Enter" || !matches) return;
                const first = sortForDisplay(visible).find((thread) => matches.has(thread.id));
                if (first) fly(first.id);
              }}
            />
          </label>
          <Button size="sm" className="h-7 gap-1" onClick={() => openNewTask({})}>
            <Plus className="size-3.5" aria-hidden="true" />
            {t("newTask")}
          </Button>
          <Button size="sm" variant="outline" className="h-7 gap-1" onClick={onShowOverview} data-testid="workbench-show-overview">
            <LayoutDashboard className="size-3.5" aria-hidden="true" />
            {t("enterOverview")}
          </Button>
        </div>
      </div>

      {error && (
        <div className="absolute left-1/2 top-14 z-20 -translate-x-1/2 rounded-md border border-[var(--app-status-danger-border)] bg-[var(--app-status-danger-bg)] px-3 py-1.5 text-[length:var(--text-small)] text-[var(--app-status-danger)]">
          {t("errors.loadFailed", { message: error })}
        </div>
      )}

      <div className="relative min-h-0 flex-1">
        {view === "canvas" && (
          <ReactFlowProvider>
            <WorkbenchCanvas
              threads={visible}
              model={model}
              now={now}
              matches={matches}
              selectedTaskId={selectedTaskId}
              onSelectTask={setSelectedTaskId}
              flyTo={flyTo}
              onNewTask={openNewTask}
              onTakeMeThere={handleTakeMeThere}
              onSetParent={(thread, parentId) => void ops.setParent(thread, parentId)}
              onMarkDone={(list) => void ops.markDone(list)}
              onReopen={(thread) => void ops.reopen(thread)}
              onArchive={(thread) => void ops.archive(thread)}
              onRefreshDigest={(thread) => void ops.refreshDigest(thread)}
              onDelete={setPendingDelete}
              onMakeParent={handleMakeParent}
            />
          </ReactFlowProvider>
        )}
        {view === "timeline" && (
          <WorkbenchTimeline
            threads={visible}
            now={now}
            selectedTaskId={selectedTaskId}
            onSelectTask={setSelectedTaskId}
            onOpenTask={(taskId) => {
              const thread = visible.find((item) => item.id === taskId);
              if (thread) handleTakeMeThere(thread);
            }}
          />
        )}
        {view === "switch" && (
          <WorkbenchSwitchGraph
            threads={visible}
            selectedTaskId={selectedTaskId}
            onSelectTask={setSelectedTaskId}
            onOpenTask={(taskId) => {
              const thread = visible.find((item) => item.id === taskId);
              if (thread) handleTakeMeThere(thread);
            }}
            onMergeBack={handleMergeBack}
          />
        )}

        {loaded && visible.length === 0 && view === "canvas" && (
          <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-1 px-6 text-center" data-testid="workbench-empty">
            <p className="text-[length:var(--text-title)] font-semibold text-[var(--app-text-secondary)]">{t("empty.title")}</p>
            <p className="max-w-md text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">{t("empty.hint")}</p>
          </div>
        )}
        {!loaded && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">
            {t("loading")}
          </div>
        )}

        {selected && (
          <TaskDetailPanel
            key={selected.id}
            thread={selected}
            threads={visible}
            now={now}
            rect={model.panel}
            onRectChange={model.setPanel}
            onClose={() => setSelectedTaskId(null)}
            onTakeMeThere={handleTakeMeThere}
            onSelectTask={fly}
            onMarkDone={(thread) => void ops.markDone([thread])}
            onReopen={(thread) => void ops.reopen(thread)}
            onRefreshDigest={(thread) => void ops.refreshDigest(thread)}
            onRename={(thread, title) => void ops.rename(thread, title)}
          />
        )}
      </div>

      <NewTaskDialog
        open={dialog !== null}
        draft={dialog?.draft ?? null}
        onOpenChange={(open) => !open && setDialog(null)}
        onSubmit={submitNewTask}
      />

      <AlertDialog open={pendingDelete !== null} onOpenChange={(open) => !open && setPendingDelete(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("confirmDelete.title", { title: pendingDelete?.title ?? "" })}</AlertDialogTitle>
            <AlertDialogDescription>{t("confirmDelete.description")}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{t("confirmDelete.cancel")}</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                if (pendingDelete) void ops.remove(pendingDelete);
                if (pendingDelete?.id === selectedTaskId) setSelectedTaskId(null);
                setPendingDelete(null);
              }}
            >
              {t("confirmDelete.confirm")}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}
