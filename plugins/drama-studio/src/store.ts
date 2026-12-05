// 数据层：host.data 文档的读写。
//
// 布局（plugin-data/drama-studio/<key>.json）：
//   projects.json         { schemaVersion, projects: DramaProject[] }   所有工作空间的项目索引
//   project-<id>.json     { schemaVersion, projectId, episodes: [{ …, shots: [...] }] }
//   meta.json             { schemaVersion, legacyImport: { importedAt, projects, episodes, shots } | null }
//   legacy-import.json    宿主写的旧表导出；只读，导入后保留
//
// 所有写操作串行执行（一个队列），读-改-写不会互相覆盖。
import { mapLegacyImport, type LegacyCounts } from "./legacy";
import {
  emptyProjectDoc,
  newId,
  normalizeIndex,
  normalizeProjectDoc,
  nowIso,
  projectsForWorkspace,
} from "./model";
import { SCHEMA_VERSION, type DramaProject, type MetaDoc, type ProjectDoc, type ProjectIndexDoc, type ProjectPatch } from "./types";

export const INDEX_KEY = "projects";
export const META_KEY = "meta";
export const LEGACY_KEY = "legacy-import";
export const projectKey = (id: string) => `project-${id}`;

/** host.data 里用到的那部分。 */
export interface DataApi {
  get<T = unknown>(key: string, fallback?: T): Promise<T>;
  set(key: string, value: unknown): Promise<void>;
  delete(key: string): Promise<boolean>;
  list(prefix?: string): Promise<string[]>;
}

export class DramaStore {
  private queue: Promise<unknown> = Promise.resolve();

  constructor(private readonly data: DataApi) {}

  /** 写操作排队，前一个失败不影响后一个。 */
  private serial<T>(task: () => Promise<T>): Promise<T> {
    const run = this.queue.then(task, task);
    this.queue = run.catch(() => undefined);
    return run;
  }

  async loadIndex(): Promise<ProjectIndexDoc> {
    return normalizeIndex(await this.data.get<unknown>(INDEX_KEY, null));
  }

  async listProjects(workspaceId: string): Promise<DramaProject[]> {
    return projectsForWorkspace(await this.loadIndex(), workspaceId);
  }

  async loadProject(projectId: string): Promise<ProjectDoc> {
    return normalizeProjectDoc(await this.data.get<unknown>(projectKey(projectId), null), projectId);
  }

  createProject(workspaceId: string, title: string, description = ""): Promise<DramaProject> {
    return this.serial(async () => {
      const index = await this.loadIndex();
      const at = nowIso();
      const project: DramaProject = { id: newId(), workspaceId, title, description, createdAt: at, updatedAt: at };
      await this.data.set(projectKey(project.id), emptyProjectDoc(project.id));
      await this.data.set(INDEX_KEY, { ...index, projects: [project, ...index.projects] });
      return project;
    });
  }

  updateProject(projectId: string, patch: ProjectPatch): Promise<DramaProject> {
    return this.serial(async () => {
      const index = await this.loadIndex();
      const current = index.projects.find((project) => project.id === projectId);
      if (!current) throw new Error(`Drama project not found: ${projectId}`);
      const updated: DramaProject = {
        ...current,
        ...(patch.title !== undefined ? { title: patch.title } : {}),
        ...(patch.description !== undefined ? { description: patch.description } : {}),
        updatedAt: nowIso(),
      };
      await this.data.set(INDEX_KEY, {
        ...index,
        projects: index.projects.map((project) => (project.id === projectId ? updated : project)),
      });
      return updated;
    });
  }

  /** 先从索引摘掉再删文档：中途失败最多留下一个孤立文档，不会出现指向空文档的项目。 */
  deleteProject(projectId: string): Promise<void> {
    return this.serial(async () => {
      const index = await this.loadIndex();
      await this.data.set(INDEX_KEY, { ...index, projects: index.projects.filter((p) => p.id !== projectId) });
      await this.data.delete(projectKey(projectId));
    });
  }

  /** 读-改-写一个项目文档，返回写入后的文档。 */
  mutateProject(projectId: string, change: (doc: ProjectDoc) => ProjectDoc): Promise<ProjectDoc> {
    return this.serial(async () => {
      const next = change(await this.loadProject(projectId));
      await this.data.set(projectKey(projectId), next);
      return next;
    });
  }

  /**
   * 首次运行时导入内置版数据：还没有项目索引、且宿主写过 legacy-import.json 才导。
   * 顺序：项目文档 → 索引 → meta 标记；中途失败时索引还不存在，下次启动会重新导（文档按 id 覆盖，幂等）。
   * 返回导入的条数；没导返回 null。legacy-import.json 不删。
   */
  importLegacyIfNeeded(): Promise<LegacyCounts | null> {
    return this.serial(async () => {
      const meta = await this.data.get<Partial<MetaDoc> | null>(META_KEY, null);
      if (meta?.legacyImport) return null;
      const keys = await this.data.list();
      if (keys.includes(INDEX_KEY) || !keys.includes(LEGACY_KEY)) return null;

      const mapping = mapLegacyImport(await this.data.get<unknown>(LEGACY_KEY, null));
      for (const doc of mapping.docs) await this.data.set(projectKey(doc.projectId), doc);
      await this.data.set(INDEX_KEY, mapping.index);
      const nextMeta: MetaDoc = {
        schemaVersion: SCHEMA_VERSION,
        legacyImport: { importedAt: nowIso(), ...mapping.counts },
      };
      await this.data.set(META_KEY, nextMeta);
      return mapping.counts;
    });
  }
}

/** 测试与调试用的内存版 host.data。 */
export function memoryData(initial: Record<string, unknown> = {}): DataApi & { docs: Map<string, unknown> } {
  const docs = new Map<string, unknown>(Object.entries(initial).map(([k, v]) => [k, structuredClone(v)]));
  return {
    docs,
    async get<T>(key: string, fallback?: T) {
      return (docs.has(key) ? structuredClone(docs.get(key)) : fallback) as T;
    },
    async set(key, value) {
      docs.set(key, structuredClone(value));
    },
    async delete(key) {
      return docs.delete(key);
    },
    async list(prefix = "") {
      return [...docs.keys()].filter((key) => key.startsWith(prefix)).sort();
    },
  };
}
