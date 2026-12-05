// 素材工作区模板：plugins/library-space/template/** 在构建时以原文嵌进 web.js，
// 再按下表映射成目标目录里的路径（skills 放 `.claude/skills/` 让 Claude Code 原生发现，
// Codex 由 AGENTS.md 指过去；`gitignore` 落盘为 `.gitignore`）。
// 与原内置版 cc-panes-core/src/services/library_space_service.rs 的 TEMPLATE / DIRS 一一对应。
import type { PluginTreeFile } from "../../types/host";

const RAW = import.meta.glob<string>("../template/**/*", { query: "?raw", import: "default", eager: true });

/** [目标目录里的相对路径, template/ 下的源文件]。 */
export const TEMPLATE_MAP: ReadonlyArray<readonly [string, string]> = [
  ["CLAUDE.md", "CLAUDE.md"],
  ["AGENTS.md", "AGENTS.md"],
  [".gitignore", "gitignore"],
  [".claude/skills/ingest/SKILL.md", "skills/ingest/SKILL.md"],
  [".claude/skills/organize/SKILL.md", "skills/organize/SKILL.md"],
  [".claude/skills/video-transcribe/SKILL.md", "skills/video-transcribe/SKILL.md"],
  [".claude/skills/video-transcribe/scripts/transcribe.py", "skills/video-transcribe/scripts/transcribe.py"],
];

/** 一并建好的空目录。 */
export const TEMPLATE_DIRS: readonly string[] = ["inbox", "uploads", "works", ".trash"];

/** 嵌进来的模板源文件（相对 template/）。 */
export function templateSources(): string[] {
  return Object.keys(RAW)
    .map((key) => key.replace(/^\.\.\/template\//, ""))
    .sort();
}

function isScript(path: string): boolean {
  return path.endsWith(".py") || path.endsWith(".sh");
}

/** 交给 host.fs.writeTree / workspaces.create 的文件列表。 */
export function templateFiles(): PluginTreeFile[] {
  return TEMPLATE_MAP.map(([target, source]) => {
    const content = RAW[`../template/${source}`];
    if (typeof content !== "string") throw new Error(`library-space template is missing ${source}`);
    return isScript(target) ? { path: target, content, executable: true } : { path: target, content };
  });
}
