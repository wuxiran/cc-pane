// 官方插件：素材工作区（原内置「资料空间」，docs/108）。
// 活动栏一页：已有的资料空间一键打开素材助手；没有就选文件夹（默认 ~/CC-Panes-Library）创建——
// 铺模板（CLAUDE.md / AGENTS.md / .claude/skills/…）、建工作空间并登记项目，再在那里开 Claude Code。
import { useState } from "react";
import { Button, EmptyState, Input, Modal } from "@ccpanes/ui";
import type { PluginHost } from "../../types/host";
import { DEFAULT_ROOT, createLibrarySpace, findLibrarySpaces, launchAssistant } from "./flow";
import "./styles.css";

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

export function activate(host: PluginHost) {
  function CreateDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
    const [path, setPath] = useState("");
    const [busy, setBusy] = useState(false);

    const browse = async () => {
      try {
        const [selected] = await host.files.pick({ directory: true, title: host.t("选择资料空间文件夹", "Choose Library folder") });
        if (selected) setPath(selected);
      } catch (error) {
        host.notify(errorText(error), "error");
      }
    };

    const create = async () => {
      setBusy(true);
      try {
        const space = await createLibrarySpace(host, path.trim() || null);
        onClose();
        if (space.scaffold.kept.includes("CLAUDE.md")) {
          host.notify(
            host.t(
              "该文件夹已有 CLAUDE.md，未覆盖。素材助手可能不了解资料空间的约定，可参考模板手动合并。",
              "This folder already has a CLAUDE.md and it was not overwritten. The assistant may not know the Library conventions; merge them from the template manually.",
            ),
            "warning",
          );
        } else {
          host.notify(host.t(`资料空间已创建：${space.root}`, `Library created: ${space.root}`), "success");
        }
        launchAssistant(host, space.root, space.workspaceName);
      } catch (error) {
        host.notify(host.t(`创建资料空间失败：${errorText(error)}`, `Failed to create Library: ${errorText(error)}`), "error");
      } finally {
        setBusy(false);
      }
    };

    return (
      <Modal
        open={open}
        onClose={onClose}
        title={host.t("创建资料空间", "Create Library")}
        description={host.t(
          "资料空间是一个由 AI 维护的素材与作品文件夹：投进来的链接、视频、灵感会被整理成 Markdown，创作产出也放在这里。默认位置是 ~/CC-Panes-Library，也可以选择其他文件夹。",
          "The Library is an AI-maintained folder for materials and work: links, videos and ideas you drop in are organized as Markdown, and everything you create lands here too. Defaults to ~/CC-Panes-Library; you can pick another folder.",
        )}
        footer={
          <>
            <Button onClick={onClose}>{host.t("取消", "Cancel")}</Button>
            <Button variant="primary" loading={busy} onClick={() => void create()}>
              {host.t("创建并打开素材助手", "Create and open assistant")}
            </Button>
          </>
        }
      >
        <div className="ccp-library-space-path">
          <Input value={path} readOnly placeholder={DEFAULT_ROOT} aria-label={host.t("资料空间文件夹", "Library folder")} />
          <Button onClick={() => void browse()}>{host.t("浏览", "Browse")}</Button>
        </div>
      </Modal>
    );
  }

  function LibrarySpaceView() {
    host.useLang();
    const { workspaces } = host.workspaces.use();
    const spaces = findLibrarySpaces(workspaces);
    const [dialogOpen, setDialogOpen] = useState(false);

    const open = (root: string, name: string) => {
      try {
        launchAssistant(host, root, name);
      } catch (error) {
        host.notify(errorText(error), "error");
      }
    };

    return (
      <div className="ccp-library-space">
        <h1>{host.t("素材工作区", "Library Space")}</h1>
        <p className="ccp-library-space-hint">
          {host.t(
            "一键创建 AI 维护的素材文件夹，并拉起 Claude Code 素材助手负责收集、视频转写与整理。",
            "Create an AI-maintained materials folder and open a Claude Code assistant that collects, transcribes videos and organizes.",
          )}
        </p>
        {spaces.length === 0 ? (
          <EmptyState
            title={host.t("还没有资料空间", "No Library yet")}
            description={host.t("默认位置 ~/CC-Panes-Library，也可以选择其他文件夹。", "Defaults to ~/CC-Panes-Library; you can pick another folder.")}
            action={
              <Button variant="primary" onClick={() => setDialogOpen(true)}>
                {host.t("创建资料空间", "Create Library")}
              </Button>
            }
          />
        ) : (
          <ul className="ccp-library-space-list">
            {spaces.map((ws) => (
              <li key={ws.id}>
                <div className="ccp-library-space-item">
                  <span className="ccp-library-space-name">{ws.alias || ws.name}</span>
                  <span className="ccp-library-space-hint">{ws.projects[0].path}</span>
                </div>
                <Button variant="primary" onClick={() => open(ws.projects[0].path, ws.name)}>
                  {host.t("打开素材助手", "Open Library Assistant")}
                </Button>
              </li>
            ))}
          </ul>
        )}
        {/* 每次打开都是新的一份（路径清空，同原内置弹窗） */}
        {dialogOpen && <CreateDialog open onClose={() => setDialogOpen(false)} />}
      </div>
    );
  }

  host.register("activitybar.view", {
    id: "main",
    icon: "Library",
    title: { zh: "素材工作区", en: "Library Space" },
    component: LibrarySpaceView,
  });
}
