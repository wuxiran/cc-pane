import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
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
}

interface NewTaskDialogProps {
  open: boolean;
  draft: NewTaskDraft | null;
  onOpenChange: (open: boolean) => void;
  onSubmit: (submit: NewTaskSubmit) => void | Promise<void>;
}

const FALLBACK_CLI = "claude";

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
    setSubmitting(false);
    const preferred = draft?.parent?.project.path ?? draft?.projectPath;
    setProjectPath(projects.find((project) => project.path === preferred)?.path ?? projects[0]?.path ?? "");
  }, [open, draft, projects]);

  useEffect(() => {
    if (installedTools.length > 0 && !installedTools.some((tool) => tool.id === cli)) {
      setCli(installedTools[0].id);
    }
  }, [installedTools, cli]);

  const project = projects.find((item) => item.path === projectPath) ?? null;
  const canSubmit = title.trim().length > 0 && project !== null && !submitting;
  const hasPrompt = prompt.trim().length > 0;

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
        initialPrompt: hasPrompt ? prompt.trim() : null,
      });
      onOpenChange(false);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="w-[min(520px,calc(100vw-2rem))]" data-testid="workbench-new-task-dialog">
        <DialogHeader>
          <DialogTitle>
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
            <Label htmlFor="wb-new-prompt">{t("dialog.prompt")}</Label>
            <Textarea
              id="wb-new-prompt"
              rows={3}
              value={prompt}
              placeholder={t("dialog.promptPlaceholder")}
              onChange={(event) => setPrompt(event.target.value)}
            />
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
