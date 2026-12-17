/**
 * 工作台写操作：调后端 → 回填 store。
 */
import { useCallback, useMemo } from "react";
import i18n from "@/i18n";
import { toast } from "@/components/ui/toast";
import { workbenchService } from "@/services/workbenchService";
import { useWorkbenchStore } from "@/stores/useWorkbenchStore";
import type { CreateWorkbenchTaskRequest, TaskThread, UpdateWorkbenchTaskRequest } from "@/types/workbench";
import { runWorkbenchAction } from "./workbenchActions";

export interface TaskOperations {
  create: (request: CreateWorkbenchTaskRequest) => Promise<TaskThread | null>;
  update: (id: string, request: UpdateWorkbenchTaskRequest) => Promise<TaskThread | null>;
  markDone: (threads: readonly TaskThread[]) => Promise<void>;
  reopen: (thread: TaskThread) => Promise<void>;
  archive: (thread: TaskThread) => Promise<void>;
  setParent: (thread: TaskThread, parentId: string | null) => Promise<void>;
  makeParent: (threads: readonly TaskThread[], title: string) => Promise<TaskThread | null>;
  refreshDigest: (thread: TaskThread) => Promise<void>;
  remove: (thread: TaskThread) => Promise<void>;
  mergeInto: (source: TaskThread, target: TaskThread) => Promise<void>;
  rename: (thread: TaskThread, title: string) => Promise<void>;
  /** 稍后提醒（到点前算搁置）；null = 取消 */
  snooze: (thread: TaskThread, until: string | null) => Promise<void>;
  /** 从当前会话拆出新任务 */
  splitSession: (thread: TaskThread, sessionId: string, title: string) => Promise<TaskThread | null>;
  /** 把会话移到另一个任务 */
  moveSession: (sessionId: string, target: TaskThread) => Promise<void>;
}

function store() {
  return useWorkbenchStore.getState();
}

async function updateAndApply(id: string, request: UpdateWorkbenchTaskRequest): Promise<TaskThread | null> {
  const thread = await runWorkbenchAction(() => workbenchService.updateTask(id, request));
  if (thread) store().applyThread(thread);
  // 父子 / 完成会改变别的卡的汇总状态：整表重拉一次。
  void store().load();
  return thread;
}

export function useTaskOperations(): TaskOperations {
  const create = useCallback(async (request: CreateWorkbenchTaskRequest) => {
    const thread = await runWorkbenchAction(() => workbenchService.createTask(request));
    if (thread) {
      store().applyThread(thread);
      toast.success(i18n.t("workbench:toasts.created", { title: thread.title }));
      void store().load();
    }
    return thread;
  }, []);

  const update = useCallback((id: string, request: UpdateWorkbenchTaskRequest) => updateAndApply(id, request), []);

  const markDone = useCallback(async (threads: readonly TaskThread[]) => {
    const targets = threads.filter((thread) => thread.lifecycle !== "done");
    await Promise.all(targets.map((thread) => updateAndApply(thread.id, { lifecycle: "done" })));
  }, []);

  const reopen = useCallback(async (thread: TaskThread) => {
    await updateAndApply(thread.id, { lifecycle: "active" });
  }, []);

  const archive = useCallback(async (thread: TaskThread) => {
    await updateAndApply(thread.id, { lifecycle: "archived" });
  }, []);

  const setParent = useCallback(async (thread: TaskThread, parentId: string | null) => {
    await updateAndApply(thread.id, { parent: parentId });
  }, []);

  const makeParent = useCallback(
    async (threads: readonly TaskThread[], title: string) => {
      const first = threads[0];
      if (!first) return null;
      const parent = await create({
        title,
        projectPath: first.project.path,
        workspaceName: first.project.workspace ?? undefined,
      });
      if (!parent) return null;
      await Promise.all(threads.map((thread) => updateAndApply(thread.id, { parent: parent.id })));
      return parent;
    },
    [create],
  );

  const refreshDigest = useCallback(async (thread: TaskThread) => {
    const result = await runWorkbenchAction(() => workbenchService.refreshDigest(thread.id));
    if (result) store().applyThread(result);
  }, []);

  const remove = useCallback(async (thread: TaskThread) => {
    const removed = await runWorkbenchAction(() => workbenchService.deleteTask(thread.id));
    if (removed) store().removeThread(thread.id);
    void store().load();
  }, []);

  const mergeInto = useCallback(async (source: TaskThread, target: TaskThread) => {
    const merged = await runWorkbenchAction(() => workbenchService.mergeTasks(source.id, target.id));
    if (!merged) return;
    store().removeThread(source.id);
    store().applyThread(merged);
    toast.success(i18n.t("workbench:toasts.merged", { title: merged.title }));
    void store().load();
  }, []);

  const rename = useCallback(async (thread: TaskThread, title: string) => {
    const trimmed = title.trim();
    if (!trimmed || trimmed === thread.title) return;
    await updateAndApply(thread.id, { title: trimmed });
  }, []);

  const snooze = useCallback(async (thread: TaskThread, until: string | null) => {
    await updateAndApply(thread.id, { snoozeUntil: until });
  }, []);

  const splitSession = useCallback(async (thread: TaskThread, sessionId: string, title: string) => {
    const created = await runWorkbenchAction(() => workbenchService.splitSession(thread.id, sessionId, title));
    if (!created) return null;
    store().applyThread(created);
    toast.success(i18n.t("workbench:toasts.split", { title: created.title }));
    void store().load();
    return created;
  }, []);

  const moveSession = useCallback(async (sessionId: string, target: TaskThread) => {
    const moved = await runWorkbenchAction(() => workbenchService.attachSession(target.id, sessionId));
    if (!moved) return;
    store().applyThread(moved);
    toast.success(i18n.t("workbench:toasts.sessionMoved", { title: moved.title }));
    void store().load();
  }, []);

  return useMemo(
    () => ({
      create, update, markDone, reopen, archive, setParent, makeParent, refreshDigest, remove, mergeInto, rename,
      snooze, splitSession, moveSession,
    }),
    [
      create, update, markDone, reopen, archive, setParent, makeParent, refreshDigest, remove, mergeInto, rename,
      snooze, splitSession, moveSession,
    ],
  );
}
