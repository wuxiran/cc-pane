// 短剧数据模型（项目 → 分集 → 镜头），与内置版 cc-panes-core/src/models/drama.rs 字段一一对应。
// 存储布局见 store.ts。

/** 当前文档格式版本；读到更新的版本时拒绝写入，免得旧插件覆盖新数据。 */
export const SCHEMA_VERSION = 1;

export interface DramaProject {
  id: string;
  workspaceId: string;
  title: string;
  description: string;
  createdAt: string;
  updatedAt: string;
}

export interface DramaShot {
  id: string;
  ordinal: number;
  title: string;
  dialogue: string;
  prompt: string;
  /** 内置版媒体画布的节点 / 运行引用。媒体工作室已移除，这里只原样保留。 */
  imageNodeId: string | null;
  imageRunId: string | null;
  videoNodeId: string | null;
  videoRunId: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface DramaEpisode {
  id: string;
  ordinal: number;
  title: string;
  screenplay: string;
  shots: DramaShot[];
  createdAt: string;
  updatedAt: string;
}

/** `projects.json`：所有工作空间的项目索引。 */
export interface ProjectIndexDoc {
  schemaVersion: number;
  projects: DramaProject[];
}

/** `project-<id>.json`：一个项目的分集与镜头。 */
export interface ProjectDoc {
  schemaVersion: number;
  projectId: string;
  episodes: DramaEpisode[];
}

/** `meta.json`：迁移标记等。 */
export interface MetaDoc {
  schemaVersion: number;
  legacyImport: { importedAt: string; projects: number; episodes: number; shots: number } | null;
}

export interface ShotDraft {
  title?: string;
  dialogue?: string;
  prompt?: string;
}

export type ShotPatch = ShotDraft;

export interface EpisodePatch {
  title?: string;
  screenplay?: string;
}

export interface ProjectPatch {
  title?: string;
  description?: string;
}
