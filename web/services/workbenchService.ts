import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  WORKBENCH_CHANGED_EVENT,
  type CreateWorkbenchTaskRequest,
  type ListWorkbenchTasksQuery,
  type TaskThread,
  type UpdateWorkbenchTaskRequest,
} from "@/types/workbench";

/** 工作台（docs/118）的 invoke 封装。全部返回 `ccpanes.task-thread/1`。 */
export const workbenchService = {
  listTasks(query?: ListWorkbenchTasksQuery): Promise<TaskThread[]> {
    return invoke<TaskThread[]>("workbench_list_tasks", { query: query ?? null });
  },

  getTask(id: string): Promise<TaskThread | null> {
    return invoke<TaskThread | null>("workbench_get_task", { id });
  },

  createTask(request: CreateWorkbenchTaskRequest): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_create_task", { request });
  },

  updateTask(id: string, request: UpdateWorkbenchTaskRequest): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_update_task", { id, request });
  },

  deleteTask(id: string): Promise<boolean> {
    return invoke<boolean>("workbench_delete_task", { id });
  },

  /** 合并回去：source 并进 target */
  mergeTasks(source: string, target: string): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_merge_tasks", { source, target });
  },

  /** 对账：把已经活着、工作台还不认识的 agent 会话归入任务。返回新接入的任务 id。 */
  reconcile(): Promise<string[]> {
    return invoke<string[]>("workbench_reconcile");
  },

  /** 从卡上开了一个终端：登记这次启动，新会话第一次出现就归到这张卡。 */
  expectLaunch(taskId: string, launchId: string): Promise<void> {
    return invoke<void>("workbench_expect_launch", { taskId, launchId });
  },

  /** 从当前会话拆出新任务：之后的轮次归新任务，新任务接续原任务。 */
  splitSession(taskId: string, sessionId: string, title: string): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_split_session", { taskId, sessionId, title });
  },

  attachSession(taskId: string, sessionId: string): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_attach_session", { taskId, sessionId });
  },

  /** 用户看到了这个会话：清「待验收」 */
  markSeen(sessionId: string): Promise<boolean> {
    return invoke<boolean>("workbench_mark_seen", { sessionId });
  },

  /** 面板发出去的话：立刻记进脉络（hook 稍后回报同一句时后端去重）。 */
  noteSentPrompt(taskId: string, sessionId: string | null, text: string): Promise<boolean> {
    return invoke<boolean>("workbench_note_sent_prompt", { taskId, sessionId, text });
  },

  refreshDigest(id: string): Promise<TaskThread> {
    return invoke<TaskThread>("workbench_refresh_digest", { id });
  },

  onChanged(handler: (taskId: string | null) => void): Promise<UnlistenFn> {
    return listen<{ taskId?: string | null }>(WORKBENCH_CHANGED_EVENT, (event) => {
      handler(event.payload?.taskId ?? null);
    });
  },
};
