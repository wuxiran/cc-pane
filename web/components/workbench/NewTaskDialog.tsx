import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Paperclip } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import ChatAttachmentList from "@/components/agentchat/ChatAttachmentList";
import { useComposerAttachments } from "@/components/agentchat/useComposerAttachments";
import { formatTerminalPathsForShell, type TerminalRuntimeKind } from "@/components/panes/terminalDropPaths";
import { useSshMachinesStore, useWorkspacesStore } from "@/stores";
import { useCliTools } from "@/hooks/useCliTools";
import { insertAtCursor, useAttachmentDropPaste } from "./useAttachmentDropPaste";
import {
  INHERIT_ENV,
  applyNewTaskEnv,
  envIncomplete,
  machinesOf,
  preferredSelection,
  workspaceOptions,
  type NewTaskEnv,
  type NewTaskLaunch,
} from "./newTaskWorkspaces";
import LauncherProviderRow from "@/components/launcher/LauncherProviderRow";
import { createDefaultDraft, type LauncherDraft } from "@/components/launcher/launcherModel";
import type { CreateWorkbenchTaskRequest, TaskThread } from "@/types/workbench";
import type { SetWorkbenchScheduleRequest } from "@/types/workbenchSchedule";
import { emptyScheduleDraft, requestFromDraft, type ScheduleDraft } from "@/lib/workbench/scheduleRules";
import { NewTaskScheduleSection } from "./schedule/NewTaskScheduleSection";

export interface NewTaskDraft {
  /** 父任务（新建子任务时） */
  parent?: TaskThread;
  /** 右键某张卡新建时那张卡的路径：默认选它所在的工作空间（SSH 路径还决定默认机器） */
  projectPath?: string;
  /** 「在此工作空间新建任务」：那张卡的工作空间名（优先于按路径反查） */
  workspaceName?: string | null;
}

export interface NewTaskSubmit {
  request: CreateWorkbenchTaskRequest;
  /** 填了第一句话 = 立刻开会话发出去 */
  initialPrompt: string | null;
  /** 开会话用的启动参数：与侧栏工作空间「在 Claude / Codex 中打开」同一份（工作空间根目录、所选机器），原样交给 openTerminal */
  launch: NewTaskLaunch;
  /** 展开了「定时」区：建好卡后挂上这条定时（prompt 为空时用第一句话） */
  schedule?: SetWorkbenchScheduleRequest | null;
}

interface NewTaskDialogProps {
  open: boolean;
  draft: NewTaskDraft | null;
  onOpenChange: (open: boolean) => void;
  onSubmit: (submit: NewTaskSubmit) => void | Promise<void>;
}

const FALLBACK_CLI = "claude";
/** 附件草稿的存放键（与 agent 对话共用同一个草稿仓库）。 */
const DRAFT_ID = "workbench-new-task";

/** 第一句话 + 附件路径：CLI 收到的是路径，由 agent 自己去读文件或看图。 */
export function promptWithAttachments(
  prompt: string,
  paths: readonly string[],
  runtimeKind: TerminalRuntimeKind,
): string | null {
  const files = formatTerminalPathsForShell([...paths], { runtimeKind });
  return [prompt.trim(), files].filter(Boolean).join("\n") || null;
}

/** 新建任务（docs/118 §7.1）：标题必填；填了第一句话就开会话，由该会话认领这张卡。 */
export function NewTaskDialog({ open, draft, onOpenChange, onSubmit }: NewTaskDialogProps) {
  const { t } = useTranslation("workbench");
  const workspaces = useWorkspacesStore((s) => s.workspaces);
  const { installedTools } = useCliTools();
  const [title, setTitle] = useState("");
  const [goal, setGoal] = useState("");
  const [prompt, setPrompt] = useState("");
  const [workspaceId, setWorkspaceId] = useState("");
  const [cli, setCli] = useState(FALLBACK_CLI);
  const [submitting, setSubmitting] = useState(false);
  // 启动环境（供应商 / 账号 / 启动档）：跨次打开保留上次的选择，和启动器一样默认跟随绑定
  const [env, setEnv] = useState<NewTaskEnv>(INHERIT_ENV);
  const [scheduleOn, setScheduleOn] = useState(false);
  const [scheduleDraft, setScheduleDraft] = useState<ScheduleDraft>(() => emptyScheduleDraft());
  const [scheduleValid, setScheduleValid] = useState(false);

  const promptRef = useRef<HTMLTextAreaElement | null>(null);
  const dropZoneRef = useRef<HTMLDivElement | null>(null);
  const [attachNotice, setAttachNotice] = useState<string | null>(null);
  const { attachments, clearAttachments, removeAttachment, attachFromDialog, attachPaths } =
    useComposerAttachments(DRAFT_ID, false, { nativeDrop: false, onNotice: setAttachNotice });
  useEffect(() => setAttachNotice(null), [attachments]);
  const attachedRef = useRef<string[]>([]);
  attachedRef.current = attachments.flatMap((item) => (item.path ? [item.path] : []));
  // 拖放 / 粘贴与详情面板输入框同一套：整个弹窗都能接，复制的文件先于位图（避免贴进文件图标）。
  const { dragActive, onPaste } = useAttachmentDropPaste({
    hostRef: dropZoneRef,
    inputRef: promptRef,
    enabled: open,
    onPaths: (paths) => {
      const fresh = paths.filter((path) => !attachedRef.current.includes(path));
      if (fresh.length > 0) void attachPaths(fresh);
    },
    insertText: (text) => insertAtCursor(promptRef.current, setPrompt, text),
  });

  const sshMachines = useSshMachinesStore((s) => s.machines);
  // 工作空间 × 能去的机器；启动参数随所选 CLI 变（CLI 各自的默认运行位置、运行配置过滤）
  const options = useMemo(() => workspaceOptions(workspaces, cli, sshMachines), [workspaces, cli, sshMachines]);
  const machines = useMemo(() => machinesOf(options), [options]);
  const [machineKey, setMachineKey] = useState("");
  const machineOptions = useMemo(() => options.filter((option) => option.machine.key === machineKey), [options, machineKey]);

  useEffect(() => {
    if (!open) return;
    setMachineKey("");
    setTitle("");
    setGoal("");
    setPrompt("");
    clearAttachments();
    setAttachNotice(null);
    setSubmitting(false);
    setWorkspaceId("");
    setScheduleOn(false);
    setScheduleDraft(emptyScheduleDraft());
  }, [open, draft, clearAttachments]);

  // 单独一个 effect：弹窗开着时工作空间列表会刷新，不能把填到一半的内容一起清掉
  useEffect(() => {
    if (!open || machineOptions.some((option) => option.id === workspaceId)) return;
    const preferred = preferredSelection(options, workspaces, {
      workspaceName: draft?.parent?.project.workspace ?? draft?.workspaceName,
      path: draft?.parent?.project.path ?? draft?.projectPath,
      activeWorkspaceId: useWorkspacesStore.getState().expandedWorkspaceId ?? undefined,
    });
    if (!preferred) return;
    // 机器还在就只补选工作空间（用户刚换了机器）；否则连机器一起定
    if (machines.some((machine) => machine.key === machineKey)) {
      const sameMachine = machineOptions.find((option) => option.id === preferred.workspaceId) ?? machineOptions[0];
      setWorkspaceId(sameMachine?.id ?? "");
    } else {
      setMachineKey(preferred.machineKey);
      setWorkspaceId(preferred.workspaceId);
    }
  }, [open, draft, options, workspaces, machines, machineKey, machineOptions, workspaceId]);

  useEffect(() => {
    if (installedTools.length > 0 && !installedTools.some((tool) => tool.id === cli)) {
      setCli(installedTools[0].id);
    }
  }, [installedTools, cli]);

  const target = machineOptions.find((option) => option.id === workspaceId) ?? null;
  const envDraft = useMemo<LauncherDraft>(() => createDefaultDraft({ cliTool: cli, ...env }), [cli, env]);
  const patchEnv = useCallback((patch: Partial<LauncherDraft>) => setEnv((prev) => ({
    providerSelection: patch.providerSelection ?? prev.providerSelection,
    providerId: "providerId" in patch ? patch.providerId : prev.providerId,
    providerAccountId: "providerAccountId" in patch ? patch.providerAccountId : prev.providerAccountId,
    launchProfileId: "launchProfileId" in patch ? patch.launchProfileId : prev.launchProfileId,
  })), []);
  const attachedPaths = attachments.flatMap((item) => (item.path ? [item.path] : []));
  const initialPrompt = promptWithAttachments(prompt, attachedPaths, target?.runtimeKind ?? "local");
  const hasPrompt = initialPrompt !== null;
  const canSubmit = title.trim().length > 0 && target !== null && !submitting && (!scheduleOn || scheduleValid) && (!hasPrompt || !envIncomplete(env));
  // 远程机器读不到本机文件：路径不会发过去，直接说明而不是悄悄丢掉
  const remoteAttachments = target?.runtimeKind === "ssh" && attachedPaths.length > 0;

  const submit = async () => {
    if (!canSubmit || !target) return;
    setSubmitting(true);
    try {
      await onSubmit({
        request: {
          title: title.trim(),
          goal: goal.trim() || undefined,
          // 与侧栏工作空间启动后自动建的卡一致：路径记启动路径（工作空间根），按工作空间名归组
          projectPath: target.launch.path,
          workspaceName: target.name,
          parent: draft?.parent?.id,
          // 记下用哪个 CLI：填了第一句话的马上开会话认领；没填的之后点「继续」再开（docs/118 §7.1）
          pendingCli: cli,
          origin: "user",
        },
        initialPrompt,
        launch: hasPrompt ? applyNewTaskEnv(target.launch, env) : target.launch,
        schedule: scheduleOn ? requestFromDraft(scheduleDraft) : null,
      });
      onOpenChange(false);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        ref={dropZoneRef}
        className="max-h-[calc(100vh-2rem)] w-[min(560px,calc(100vw-2rem))] overflow-y-auto sm:max-w-none data-[drop-active]:ring-2 data-[drop-active]:ring-[var(--app-accent)]"
        data-drop-active={dragActive || undefined}
        data-testid="workbench-new-task-dialog">
        <DialogHeader>
          <DialogTitle className="line-clamp-2 pr-6 leading-snug">
            {draft?.parent ? t("dialog.childTitle", { parent: draft.parent.title }) : t("dialog.title")}
          </DialogTitle>
          <DialogDescription className="sr-only">{t("dialog.promptPlaceholder")}</DialogDescription>
        </DialogHeader>
        <form
          className="flex flex-col gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="wb-new-title">{t("dialog.name")}</Label>
            <Input
              id="wb-new-title"
              autoFocus
              value={title}
              placeholder={t("dialog.namePlaceholder")}
              onChange={(event) => setTitle(event.target.value)}
            />
          </div>
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="wb-new-goal">{t("dialog.goal")}</Label>
            <Input
              id="wb-new-goal"
              value={goal}
              placeholder={t("dialog.goalPlaceholder")}
              onChange={(event) => setGoal(event.target.value)}
            />
          </div>
          <div className="flex gap-3">
            {machines.length > 1 && (
              <div className="flex w-36 flex-col gap-1.5">
                <Label>{t("dialog.machine")}</Label>
                <Select value={machineKey} onValueChange={setMachineKey}>
                  <SelectTrigger aria-label={t("dialog.machine")}>
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    {machines.map((machine) => (
                      <SelectItem key={machine.key} value={machine.key}>
                        {machine.kind === "local" ? t("dialog.machineLocal") : machine.label}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            )}
            <div className="flex min-w-0 flex-1 flex-col gap-1.5">
              <Label>{t("dialog.workspace")}</Label>
              {options.length === 0 ? (
                <p className="text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">{t("dialog.noWorkspaces")}</p>
              ) : (
                <Select value={workspaceId} onValueChange={setWorkspaceId}>
                  <SelectTrigger aria-label={t("dialog.workspace")}>
                    <SelectValue placeholder={t("dialog.workspacePlaceholder")} />
                  </SelectTrigger>
                  <SelectContent>
                    {machineOptions.map((option) => (
                      <SelectItem key={option.id} value={option.id}>
                        {option.label}
                        <span className="ml-1 text-[var(--app-text-tertiary)]">
                          · {t("dialog.workspaceProjects", { count: option.projectCount })}
                        </span>
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              )}
            </div>
            <div className="flex w-36 flex-col gap-1.5">
              <Label>{t("dialog.cli")}</Label>
              <Select value={cli} onValueChange={setCli}>
                <SelectTrigger aria-label={t("dialog.cli")}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {(installedTools.length > 0 ? installedTools : [{ id: FALLBACK_CLI, displayName: "Claude" }]).map((tool) => (
                    <SelectItem key={tool.id} value={tool.id}>
                      {tool.displayName}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
          </div>
          <fieldset disabled={!hasPrompt} className="flex min-w-0 flex-col gap-1.5" data-testid="workbench-new-task-env">
            <Label>{t("dialog.environment")}</Label>
            <LauncherProviderRow draft={envDraft} onChange={patchEnv} remote={target ? target.runtimeKind !== "local" : false} />
            {!hasPrompt && <p className="text-xs text-muted-foreground">{t("dialog.environmentHint")}</p>}
          </fieldset>
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between">
              <Label htmlFor="wb-new-prompt">{t("dialog.prompt")}</Label>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="h-6 gap-1 px-2 text-[length:var(--text-small)] text-[var(--app-text-secondary)]"
                onClick={() => void attachFromDialog()}
              >
                <Paperclip className="size-3.5" aria-hidden="true" />
                {t("dialog.attach")}
              </Button>
            </div>
            {attachments.length > 0 && <ChatAttachmentList attachments={attachments} onRemove={removeAttachment} />}
            <Textarea
              id="wb-new-prompt"
              ref={promptRef}
              rows={4}
              onPaste={onPaste}
              value={prompt}
              placeholder={t("dialog.promptPlaceholder")}
              onChange={(event) => setPrompt(event.target.value)}
            />
            {(attachNotice || remoteAttachments) && (
              <p role="status" className="text-[length:var(--text-small)] text-[var(--app-status-warning)]">
                {remoteAttachments ? t("dialog.attachRemote") : attachNotice}
              </p>
            )}
          </div>
          <NewTaskScheduleSection
            open={scheduleOn}
            onOpenChange={setScheduleOn}
            draft={scheduleDraft}
            onChange={setScheduleDraft}
            onValidity={setScheduleValid}
            fallbackPrompt={prompt.trim() || goal.trim() || null}
          />
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => onOpenChange(false)}>
              {t("dialog.cancel")}
            </Button>
            <Button type="submit" disabled={!canSubmit}>
              {hasPrompt ? t("dialog.createAndStart") : t("dialog.create")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
