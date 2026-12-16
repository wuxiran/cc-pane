import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Paperclip } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import ChatAttachmentList from "@/components/agentchat/ChatAttachmentList";
import { useStartPageAttachments } from "@/components/agentchat/useStartPageAttachments";
import { formatTerminalPathsForShell, type TerminalRuntimeKind } from "@/components/panes/terminalDropPaths";
import { useWorkspacesStore } from "@/stores";
import { useCliTools } from "@/hooks/useCliTools";
import { projectName } from "@/lib/workbench/threads";
import type { CreateWorkbenchTaskRequest, TaskThread } from "@/types/workbench";

export interface NewTaskDraft {
  /** 父任务（新建子任务时） */
  parent?: TaskThread;
  /** 默认项目（右键某张卡新建时沿用它的项目） */
  projectPath?: string;
}

export interface NewTaskSubmit {
  request: CreateWorkbenchTaskRequest;
  /** 填了第一句话 = 立刻开会话发出去 */
  initialPrompt: string | null;
}

interface ProjectOption {
  path: string;
  label: string;
  workspaceName: string;
  runtimeKind: TerminalRuntimeKind;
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
  const [projectPath, setProjectPath] = useState("");
  const [cli, setCli] = useState(FALLBACK_CLI);
  const [submitting, setSubmitting] = useState(false);

  const promptRef = useRef<HTMLTextAreaElement | null>(null);
  const [attachNotice, setAttachNotice] = useState<string | null>(null);
  const { attachments, clearAttachments, removeAttachment, attachFromDialog, handlePaste } =
    useStartPageAttachments(DRAFT_ID, promptRef, setPrompt, setAttachNotice);
  useEffect(() => setAttachNotice(null), [attachments]);

  const projects = useMemo<ProjectOption[]>(() => {
    const out: ProjectOption[] = [];
    const seen = new Set<string>();
    for (const workspace of workspaces) {
      if (workspace.archivedAt) continue;
      for (const project of workspace.projects) {
        if (project.archivedAt || seen.has(project.path)) continue;
        seen.add(project.path);
        out.push({
          path: project.path,
          label: project.alias || projectName(project.path),
          workspaceName: workspace.name,
          runtimeKind: project.ssh ? "ssh" : project.wslRemotePath ? "wsl" : "local",
        });
      }
    }
    return out;
  }, [workspaces]);

  useEffect(() => {
    if (!open) return;
    setTitle("");
    setGoal("");
    setPrompt("");
    clearAttachments();
    setAttachNotice(null);
    setSubmitting(false);
    setProjectPath("");
  }, [open, draft, clearAttachments]);

  // 单独一个 effect：弹窗开着时项目列表会刷新，不能把填到一半的内容一起清掉
  useEffect(() => {
    if (!open || projects.some((project) => project.path === projectPath)) return;
    const preferred = draft?.parent?.project.path ?? draft?.projectPath;
    setProjectPath(projects.find((project) => project.path === preferred)?.path ?? projects[0]?.path ?? "");
  }, [open, draft, projects, projectPath]);

  useEffect(() => {
    if (installedTools.length > 0 && !installedTools.some((tool) => tool.id === cli)) {
      setCli(installedTools[0].id);
    }
  }, [installedTools, cli]);

  const project = projects.find((item) => item.path === projectPath) ?? null;
  const canSubmit = title.trim().length > 0 && project !== null && !submitting;
  const attachedPaths = attachments.flatMap((item) => (item.path ? [item.path] : []));
  const initialPrompt = promptWithAttachments(prompt, attachedPaths, project?.runtimeKind ?? "local");
  const hasPrompt = initialPrompt !== null;
  // 远程项目读不到本机文件：路径不会发过去，直接说明而不是悄悄丢掉
  const remoteAttachments = project?.runtimeKind === "ssh" && attachedPaths.length > 0;

  const submit = async () => {
    if (!canSubmit || !project) return;
    setSubmitting(true);
    try {
      await onSubmit({
        request: {
          title: title.trim(),
          goal: goal.trim() || undefined,
          projectPath: project.path,
          workspaceName: project.workspaceName,
          parent: draft?.parent?.id,
          // 记下用哪个 CLI：填了第一句话的马上开会话认领；没填的之后点「继续」再开（docs/118 §7.1）
          pendingCli: cli,
          origin: "user",
        },
        initialPrompt,
      });
      onOpenChange(false);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        className="w-[min(560px,calc(100vw-2rem))] sm:max-w-none"
        data-agent-chat-drop-zone="" data-testid="workbench-new-task-dialog">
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
            <div className="flex min-w-0 flex-1 flex-col gap-1.5">
              <Label>{t("dialog.project")}</Label>
              {projects.length === 0 ? (
                <p className="text-[length:var(--text-small)] text-[var(--app-text-tertiary)]">{t("dialog.noProjects")}</p>
              ) : (
                <Select value={projectPath} onValueChange={setProjectPath}>
                  <SelectTrigger aria-label={t("dialog.project")}>
                    <SelectValue placeholder={t("dialog.projectPlaceholder")} />
                  </SelectTrigger>
                  <SelectContent>
                    {projects.map((option) => (
                      <SelectItem key={option.path} value={option.path}>
                        {option.label}
                        <span className="ml-1 text-[var(--app-text-tertiary)]">· {option.workspaceName}</span>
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
              onPaste={handlePaste}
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
