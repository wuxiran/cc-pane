import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ReactFlowProvider } from "@xyflow/react";
import { LayoutDashboard, Plus, Search } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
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
import { noteWorkbenchSelection } from "@/lib/navHistory/navController";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import { countByState, sortForDisplay } from "@/lib/workbench/threads";
import { canvasSearchTotal, searchCanvas } from "@/lib/workbench/canvasSearch";
import type { XY } from "@/lib/workbench/canvasLayout";
import type { OpenTerminalOptions } from "@/types";
import type { TaskThread, WorkbenchState } from "@/types/workbench";
import { WorkbenchCanvas } from "./canvas/WorkbenchCanvas";
import type { NewTaskOptions } from "./canvas/CanvasContextMenu";
import { useCanvasModel } from "./canvas/useCanvasModel";
import { useCanvasActions } from "./canvas/useCanvasActions";
import { CanvasTabs } from "./canvas/CanvasTabs";
import { ALL_CANVAS_ID, sheetIncludes, type SheetView } from "@/lib/workbench/canvasBook";
import { snoozeUntil, type SnoozeChoice } from "@/lib/workbench/snooze";
import { TaskDetailPanel } from "./TaskDetailPanel";
import { NewTaskDialog, type NewTaskDraft, type NewTaskSubmit } from "./NewTaskDialog";
import { WorkbenchTimeline } from "./WorkbenchTimeline";
import { ScheduleDialog } from "./schedule/ScheduleDialog";
import { workbenchScheduleService } from "@/services/workbenchScheduleService";
import { WorkbenchSwitchGraph } from "./WorkbenchSwitchGraph";
import { useTaskOperations } from "./useTaskOperations";
import { stateColor } from "./stateStyle";
import { bindLaunchToTask, popOutTask, runWorkbenchAction, sendToTask, takeMeThere } from "./workbenchActions";
import { useNow } from "./useNow";
import { WorkbenchFilterMenu } from "./WorkbenchFilterMenu";
import { useWorkbenchFilterStore } from "@/stores/useWorkbenchFilterStore";
import { applyFilter, passesFilter } from "@/lib/workbench/hostFilter";
import { useMachineResolver } from "./useMachineResolver";

export type WorkbenchViewMode = SheetView;

/** 已经处理过的定位请求（按对象身份；同一时刻只挂一份画布，见 workbenchDock.ts）。 */
let handledFocusRequest: object | null = null;

interface WorkbenchViewProps {
  onOpenTerminal: (opts: OpenTerminalOptions) => void;
  /** 回首页概览；不给就不显示这个按钮（右侧面板里没有概览）。 */
  onShowOverview?: () => void;
  /** 窄容器（右侧面板）：HUD 不叠成固定两行，按宽度换行，画布标签跟在 HUD 下方。 */
  compact?: boolean;
}

const COUNT_CHIPS: Array<{ key: "needsYou" | "running" | "parked"; state: WorkbenchState }> = [
  { key: "needsYou", state: "needs_you" },
  { key: "running", state: "running" },
  { key: "parked", state: "parked" },
];

/** 首页工作台（docs/118 §7.1）：任务画布 / 时间线 / 切换图 三个视图，数据全部来自后端真实会话。 */
export default function WorkbenchView({ onOpenTerminal, onShowOverview, compact = false }: WorkbenchViewProps) {
  const { t } = useTranslation("workbench");
  const threads = useWorkbenchStore((s) => s.threads);
  const loaded = useWorkbenchStore((s) => s.loaded);
  const error = useWorkbenchStore((s) => s.error);
  const focusRequest = useWorkbenchStore((s) => s.focusRequest);
  const init = useWorkbenchStore((s) => s.init);
  const now = useNow();
  const [query, setQuery] = useState("");
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [flyTo, setFlyTo] = useState<{ taskId: string; nonce: number } | null>(null);
  const [dialog, setDialog] = useState<{ draft: NewTaskDraft; at?: XY } | null>(null);
  const [pendingDelete, setPendingDelete] = useState<TaskThread | null>(null);

  useEffect(() => init(), [init]);
  // 选中的卡记进前进 / 后退历史：「带我去」后按后退回到画布时还选着它。
  useEffect(() => {
    noteWorkbenchSelection(selectedTaskId);
    return () => noteWorkbenchSelection(null);
  }, [selectedTaskId]);

  // 画布只放活跃任务（完成 / 归档不在主列表，docs/118 §5）；完成的留在画布上直到归档，方便看父任务进度。
  const visible = useMemo(() => threads.filter((thread) => thread.state !== "archived"), [threads]);
  const model = useCanvasModel(visible, loaded);
  const actions = useCanvasActions(model);
  const ops = useTaskOperations();
  // 主机 / 工作空间 / 项目筛选只影响「显示」：画布模型仍拿到全部任务，被筛掉的卡位置和绑定都保留，
  // 重新勾上时回到原处。三个视图、计数、搜索都按筛选后的这批。
  const hidden = useWorkbenchFilterStore((s) => s.hidden);
  const resolveMachine = useMachineResolver();
  const onSheet = useMemo(() => applyFilter(model.threads, hidden, resolveMachine), [model.threads, hidden, resolveMachine]);
  const viewModel = useMemo(
    () => (onSheet === model.threads ? model : { ...model, threads: onSheet }),
    [model, onSheet],
  );
  const view = model.sheet.view;
  const setView = model.setView;
  const counts = useMemo(() => countByState(onSheet), [onSheet]);
  // 搜卡片 / 工作空间 / 布局 / 区域框，命中的在画布上加彩色框（canvasSearch.ts）
  const matches = useMemo(() => searchCanvas(onSheet, model.sheet, query), [onSheet, model.sheet, query]);
  const matchCount = matches ? canvasSearchTotal(matches) : null;
  // 回车依次飞到下一张命中的卡（区域命中时飞到区域里的卡）
  const hitOrder = useMemo(
    () => (matches ? sortForDisplay(onSheet).filter((thread) => matches.cards.has(thread.id)).map((thread) => thread.id) : []),
    [matches, onSheet],
  );
  const hitCursor = useRef(-1);
  useEffect(() => {
    hitCursor.current = -1;
  }, [query]);
  const selected = selectedTaskId ? visible.find((thread) => thread.id === selectedTaskId) ?? null : null;

  const sheetRef = useRef(model.sheet);
  sheetRef.current = model.sheet;
  const hiddenRef = useRef(hidden);
  hiddenRef.current = hidden;
  const resolveRef = useRef(resolveMachine);
  resolveRef.current = resolveMachine;
  const resetFilter = useWorkbenchFilterStore((s) => s.reset);
  const fly = useCallback(
    (taskId: string) => {
      // 要去的卡被筛选藏着：先清掉筛选，不然飞过去什么也看不到。
      const target = visible.find((thread) => thread.id === taskId);
      if (target && !passesFilter(target, hiddenRef.current, resolveRef.current)) resetFilter();
      // 当前画布上没有这张卡：回到「全部任务」再飞。
      if (!sheetIncludes(sheetRef.current, taskId)) model.switchSheet(ALL_CANVAS_ID);
      model.setView("canvas");
      setSelectedTaskId(taskId);
      setFlyTo((current) => ({ taskId, nonce: (current?.nonce ?? 0) + 1 }));
    },
    [model, visible, resetFilter],
  );

  // 侧栏「去工作台」/ 自动切段提示等入口：飞到某张卡，或切到指定视图并选中它。
  useEffect(() => {
    // 每个请求只处理一次：工作台换挂载点（首页 ↔ 右侧面板）重新挂载时，不再对旧请求重飞一遍。
    if (!focusRequest || focusRequest === handledFocusRequest) return;
    handledFocusRequest = focusRequest;
    if (!focusRequest.view || focusRequest.view === "canvas") {
      fly(focusRequest.taskId);
      return;
    }
    if (!sheetIncludes(sheetRef.current, focusRequest.taskId)) model.switchSheet(ALL_CANVAS_ID);
    model.setView(focusRequest.view);
    setSelectedTaskId(focusRequest.taskId);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [focusRequest]);

  const flyToFirst = (state: WorkbenchState) => {
    const first = sortForDisplay(onSheet).find((thread) => thread.state === state);
    if (first) fly(first.id);
  };

  const openNewTask = useCallback((options: NewTaskOptions) => {
    const peer = options.sameWorkspaceAs;
    // 平行任务：沿用那张卡的工作空间与路径（路径决定机器），不挂父任务
    const draft: NewTaskDraft = peer
      ? { projectPath: peer.project.path, workspaceName: peer.project.workspace }
      : { parent: options.parent };
    setDialog({ draft, at: options.at });
  }, []);

  const submitNewTask = async ({ request, initialPrompt, launch, schedule }: NewTaskSubmit) => {
    const at = dialog?.at;
    const created = await ops.create(request);
    if (!created) return;
    // 定时 prompt 没填：用这次的第一句话（后端兜底是卡的目标）
    if (schedule) await runWorkbenchAction(() => workbenchScheduleService.setSchedule(created.id, { ...schedule, prompt: schedule.prompt ?? initialPrompt }));
    // 在自定义画布上新建的卡也放到这张画布上。
    if (model.sheet.id !== ALL_CANVAS_ID) model.addToSheet(model.sheet.id, [created.id]);
    if (at) model.reserveSlot(created.id, at);
    setSelectedTaskId(created.id);
    if (initialPrompt) {
      // 这次启动登记到卡上，新会话一出现就挂过来；同项目同 CLI 认领是兜底。
      // 启动参数与侧栏工作空间启动同一份（path = 工作空间根 / 所选机器的路径，request.projectPath 就是它）
      onOpenTerminal({
        ...launch,
        cliTool: request.pendingCli,
        initialPrompt,
        // 工作台看不到布局：落到这个工作空间自己的布局（没有就建一个），不跟着当前布局走
        layoutPlacement: "workspace",
        onLaunchId: bindLaunchToTask(created.id),
      });
    }
  };

  const handleTakeMeThere = useCallback((thread: TaskThread) => void takeMeThere(thread, onOpenTerminal), [onOpenTerminal]);

  const handlePopOut = useCallback((thread: TaskThread) => void popOutTask(thread, onOpenTerminal), [onOpenTerminal]);

  const handleSend = useCallback(
    async (thread: TaskThread, text: string) => (await sendToTask(thread, text, onOpenTerminal)) !== "unavailable",
    [onOpenTerminal],
  );

  const handleMakeParent = useCallback(
    (children: TaskThread[]) => {
      void ops.makeParent(children, t("defaultParentTitle", { count: children.length })).then((parent) => {
        if (parent) setSelectedTaskId(parent.id);
      });
    },
    [ops, t],
  );

  const handleSnooze = useCallback(
    (thread: TaskThread, choice: SnoozeChoice | null) => void ops.snooze(thread, choice ? snoozeUntil(choice) : null),
    [ops],
  );

  const handleSplitSession = useCallback(
    (thread: TaskThread, sessionId: string) => {
      void ops.splitSession(thread, sessionId, t("splitDefaultTitle", { title: thread.title })).then((created) => {
        if (!created) return;
        if (model.sheet.id !== ALL_CANVAS_ID) model.addToSheet(model.sheet.id, [created.id]);
        setSelectedTaskId(created.id);
      });
    },
    [model, ops, t],
  );

  const handleMoveSession = useCallback(
    (sessionId: string, target: TaskThread) => void ops.moveSession(sessionId, target),
    [ops],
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
      {/* 窄档：HUD 与画布标签放进同一个纵向容器，HUD 换行时标签顺势下移，不互相压住。 */}
      <div className={cn("pointer-events-none absolute left-0 right-0 top-0 z-20", compact && "flex flex-col")} data-compact={compact || undefined}>
      {/* HUD：视图切换 + 状态计数 + 搜索 + 新建 + 回概览 */}
      <div className={cn("pointer-events-none flex items-center gap-2", compact ? "flex-wrap px-2 py-2" : "absolute left-0 right-0 top-0 px-4 py-3")}>
        <div className="pointer-events-auto flex items-center gap-2">
          {!compact && <h2 className="text-[length:var(--text-title)] font-semibold text-[var(--app-text-primary)]">{t("title")}</h2>}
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
        <div className="pointer-events-auto flex flex-wrap items-center gap-1" role="group" aria-label={t("hud.counts")}>
          <WorkbenchFilterMenu threads={model.threads} />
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
        <div className={cn("pointer-events-auto ml-auto flex items-center gap-2", compact && "min-w-0")}>
          <label className="relative flex min-w-0 items-center">
            <Search className="pointer-events-none absolute left-2 size-3.5 text-[var(--app-text-tertiary)]" aria-hidden="true" />
            <input
              type="search"
              value={query}
              placeholder={t("search")}
              aria-label={t("search")}
              className={cn("h-7 rounded-md border border-[var(--app-border)] bg-[var(--app-panel-bg)] pl-7 text-[length:var(--text-small)] text-[var(--app-text-primary)] outline-none focus:border-[var(--app-accent)]", matchCount !== null ? "pr-12" : "pr-2", compact ? "w-32 min-w-0" : "w-56")}
              onChange={(event) => setQuery(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Escape") {
                  setQuery("");
                  return;
                }
                if (event.key !== "Enter" || hitOrder.length === 0) return;
                const step = event.shiftKey ? -1 : 1;
                hitCursor.current = (hitCursor.current + step + hitOrder.length) % hitOrder.length;
                fly(hitOrder[hitCursor.current]);
              }}
            />
            {matchCount !== null && (
              <span
                data-testid="workbench-search-count"
                className={cn(
                  "pointer-events-none absolute right-2 text-[length:var(--text-caption)] tabular-nums",
                  matchCount === 0 ? "text-[var(--app-status-danger)]" : "text-[var(--app-text-tertiary)]",
                )}
              >
                {t("searchCount", { count: matchCount })}
              </span>
            )}
          </label>
          <Button size="sm" className="h-7 gap-1" onClick={() => openNewTask({})}>
            <Plus className="size-3.5" aria-hidden="true" />
            {t("newTask")}
          </Button>
          {onShowOverview && (
            <Button size="sm" variant="outline" className="h-7 gap-1" onClick={onShowOverview} data-testid="workbench-show-overview">
              <LayoutDashboard className="size-3.5" aria-hidden="true" />
              {t("enterOverview")}
            </Button>
          )}
        </div>
      </div>

      {error && (
        <div className="absolute left-1/2 top-14 z-20 -translate-x-1/2 rounded-md border border-[var(--app-status-danger-border)] bg-[var(--app-status-danger-bg)] px-3 py-1.5 text-[length:var(--text-small)] text-[var(--app-status-danger)]">
          {t("errors.loadFailed", { message: error })}
        </div>
      )}

      {/* 画布多标签：所有视图共用（docs/118「画布多标签」） */}
      <div className={cn("pointer-events-none flex items-center", compact ? "px-2" : "absolute left-0 right-0 top-12 px-4")}>
        <div className="pointer-events-auto min-w-0 max-w-full">
          <CanvasTabs
            book={model.book}
            onSwitch={(id) => {
              model.switchSheet(id);
              setSelectedTaskId(null);
            }}
            onCreate={(name) => model.createSheet(name)}
            onRename={model.renameSheet}
            onClose={model.closeSheet}
            onRestore={model.restoreSheet}
          />
        </div>
      </div>
      </div>

      <div className="relative min-h-0 flex-1">
        {view === "canvas" && (
          <ReactFlowProvider key={model.sheet.id}>
            <WorkbenchCanvas
              allThreads={visible}
              model={viewModel}
              actions={actions}
              now={now}
              matches={matches}
              selectedTaskId={selectedTaskId}
              onSelectTask={setSelectedTaskId}
              flyTo={flyTo}
              ephemeralViewport={compact}
              onNewTask={openNewTask}
              onTakeMeThere={handleTakeMeThere}
              onPopOut={handlePopOut}
              onSetParent={(thread, parentId) => void ops.setParent(thread, parentId)}
              onMarkDone={(list) => void ops.markDone(list)}
              onReopen={(thread) => void ops.reopen(thread)}
              onArchive={(thread) => void ops.archive(thread)}
              onRefreshDigest={(thread) => void ops.refreshDigest(thread)}
              onDelete={setPendingDelete}
              onMakeParent={handleMakeParent}
              onSnooze={handleSnooze}
              onSplitSession={handleSplitSession}
              onMoveSession={handleMoveSession}
            />
          </ReactFlowProvider>
        )}
        {view === "timeline" && (
          <WorkbenchTimeline
            threads={onSheet}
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
            threads={onSheet}
            selectedTaskId={selectedTaskId}
            onSelectTask={setSelectedTaskId}
            onOpenTask={(taskId) => {
              const thread = visible.find((item) => item.id === taskId);
              if (thread) handleTakeMeThere(thread);
            }}
            onMergeBack={handleMergeBack}
          />
        )}

        {loaded && onSheet.length === 0 && model.threads.length > 0 && (
          <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-1 px-6 text-center" data-testid="workbench-filtered-empty">
            <p className="text-[length:var(--text-title)] font-semibold text-[var(--app-text-secondary)]">{t("filter.allHiddenTitle")}</p>
            <p className="max-w-md text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">{t("filter.allHiddenHint")}</p>
          </div>
        )}
        {loaded && model.threads.length === 0 && view === "canvas" && (
          <div className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center gap-1 px-6 text-center" data-testid="workbench-empty">
            <p className="text-[length:var(--text-title)] font-semibold text-[var(--app-text-secondary)]">
              {model.sheet.id === ALL_CANVAS_ID ? t("empty.title") : t("empty.sheetTitle")}
            </p>
            <p className="max-w-md text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">
              {model.sheet.id === ALL_CANVAS_ID ? t("empty.hint") : t("empty.sheetHint")}
            </p>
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
            onSend={handleSend}
            onPopOut={handlePopOut}
            onSnooze={handleSnooze}
          />
        )}
      </div>

      <NewTaskDialog
        open={dialog !== null}
        draft={dialog?.draft ?? null}
        onOpenChange={(open) => !open && setDialog(null)}
        onSubmit={submitNewTask}
      />
      <ScheduleDialog threads={visible} />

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
