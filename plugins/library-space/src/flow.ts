// 素材工作区的业务流程（与原内置 create_library_space 同序）：
//   铺模板 → 建工作空间（同名已有就只补模板）→ 把目录登记为项目 → 在那里开 Claude Code。
// 业务逻辑本身都在模板的 CLAUDE.md / skills 里，由拉起的素材助手会话执行。
import type { PluginHost, PluginTreeReport, PluginWorkspace } from "../../types/host";
import { TEMPLATE_DIRS, templateFiles } from "./template";

/** 没选文件夹时的默认位置（宿主把 `~/` 展开成主目录）。 */
export const DEFAULT_ROOT = "~/CC-Panes-Library";

/** 工作空间名按创建时的界面语言落盘；切换语言后两个名字都要认（与内置版同名，老用户的资料空间照常识别）。 */
export const WORKSPACE_NAMES = { zh: "资料空间", en: "Library" } as const;
const KNOWN_NAMES = new Set<string>(Object.values(WORKSPACE_NAMES));

export function workspaceName(host: PluginHost): string {
  return host.t(WORKSPACE_NAMES.zh, WORKSPACE_NAMES.en);
}

/** 已登记过项目的素材工作区。 */
export function findLibrarySpaces(workspaces: readonly PluginWorkspace[]): PluginWorkspace[] {
  return workspaces.filter((ws) => KNOWN_NAMES.has(ws.name) && ws.projects.length > 0);
}

export interface LibrarySpace {
  root: string;
  workspaceName: string;
  /** false = 同名工作空间已存在，本次只补模板与项目登记。 */
  createdWorkspace: boolean;
  scaffold: PluginTreeReport;
}

/**
 * 铺模板 + 建 / 补工作空间 + 登记项目。`pickedPath` 为用户在选择框里选的文件夹（已是 fs 授权目录），
 * 为空时用 `~/CC-Panes-Library`。
 */
export async function createLibrarySpace(host: PluginHost, pickedPath: string | null): Promise<LibrarySpace> {
  const name = workspaceName(host);
  const files = templateFiles();
  const dirs = [...TEMPLATE_DIRS];
  const existing = host.workspaces.list().find((ws) => ws.name === name);

  let root: string;
  let workspaceId: string;
  let scaffold: PluginTreeReport;
  if (!existing) {
    // 新建工作空间时顺手铺模板：先铺再登记，工作空间初始化就不会写通用 CLAUDE.md
    const created = await host.workspaces.create({ name, path: pickedPath ?? DEFAULT_ROOT, files, dirs });
    scaffold = created.scaffold ?? { root: created.workspace.path ?? "", written: [], kept: [] };
    root = created.workspace.path ?? scaffold.root;
    workspaceId = created.workspace.id;
  } else {
    // 同名工作空间已在（例如项目被移除过）：只能往用户刚选的文件夹里补模板
    if (!pickedPath) {
      throw new Error(host.t("请先选择资料空间文件夹", "Choose a Library folder first"));
    }
    scaffold = await host.fs.writeTree(pickedPath, files, { dirs });
    root = scaffold.root || pickedPath;
    workspaceId = existing.id;
  }
  if (!root) throw new Error("library-space: the host did not return the workspace path");
  await host.workspaces.addProject(workspaceId, root);
  return { root, workspaceName: name, createdWorkspace: !existing, scaffold };
}

export function assistantPrompt(host: PluginHost): string {
  return host.t(
    "你是资料空间的素材助手。严格按当前目录 CLAUDE.md 的约定工作：用户投来的链接、文字、图片按 ingest skill 收进 uploads/，视频链接按 video-transcribe skill 下载并转写，整理按 organize skill，创作产出写到 works/。用户刚打开你时，简短问候并说明可以直接把链接或想法发给你。",
    "You are the Library assistant. Follow the conventions in CLAUDE.md in the current directory: file links, text and images the user sends into uploads/ with the ingest skill, download and transcribe video links with the video-transcribe skill, organize with the organize skill, and write created work to works/. When first opened, greet briefly and say the user can just send you links or ideas.",
  );
}

/** 在素材工作区里开 Claude Code 素材助手（新标签，切回分屏）。 */
export function launchAssistant(host: PluginHost, root: string, workspace: string): void {
  host.sessions.launch({ cli: "claude", cwd: root, workspaceId: workspace, appendSystemPrompt: assistantPrompt(host) });
}
