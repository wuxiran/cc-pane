// 文档的纯函数操作：校验 / 规整读到的 JSON，以及分集、镜头的增删改排。
// 都返回新对象，不改入参（React 状态直接用）。
import {
  SCHEMA_VERSION,
  type DramaEpisode,
  type DramaProject,
  type DramaShot,
  type EpisodePatch,
  type ProjectDoc,
  type ProjectIndexDoc,
  type ShotDraft,
  type ShotPatch,
} from "./types";

/** host.data 的 key 规则：字母或数字开头，只含字母、数字、. _ -，最长 128。`project-` 占 8 个字符。 */
const SAFE_ID = /^[A-Za-z0-9][A-Za-z0-9._-]{0,119}$/;

export function isSafeId(id: unknown): id is string {
  return typeof id === "string" && SAFE_ID.test(id);
}

export function newId(): string {
  const cryptoApi = globalThis.crypto;
  if (cryptoApi && typeof cryptoApi.randomUUID === "function") return cryptoApi.randomUUID();
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 10)}`;
}

export function nowIso(): string {
  return new Date().toISOString();
}

export class NewerSchemaError extends Error {
  constructor(readonly version: number) {
    super(`Document schema v${version} is newer than supported v${SCHEMA_VERSION}`);
    this.name = "NewerSchemaError";
  }
}

function checkVersion(raw: Record<string, unknown>) {
  const version = typeof raw.schemaVersion === "number" ? raw.schemaVersion : SCHEMA_VERSION;
  if (version > SCHEMA_VERSION) throw new NewerSchemaError(version);
}

const str = (value: unknown, fallback = ""): string => (typeof value === "string" ? value : fallback);
const optStr = (value: unknown): string | null => (typeof value === "string" && value !== "" ? value : null);
const num = (value: unknown, fallback: number): number =>
  typeof value === "number" && Number.isFinite(value) ? value : fallback;
const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

export function normalizeProject(raw: unknown): DramaProject | null {
  if (!isObject(raw) || !isSafeId(raw.id)) return null;
  const createdAt = str(raw.createdAt, nowIso());
  return {
    id: raw.id,
    workspaceId: str(raw.workspaceId),
    title: str(raw.title),
    description: str(raw.description),
    createdAt,
    updatedAt: str(raw.updatedAt, createdAt),
  };
}

export function normalizeShot(raw: unknown, index: number): DramaShot | null {
  if (!isObject(raw) || typeof raw.id !== "string" || !raw.id) return null;
  const createdAt = str(raw.createdAt, nowIso());
  return {
    id: raw.id,
    ordinal: num(raw.ordinal, index),
    title: str(raw.title),
    dialogue: str(raw.dialogue),
    prompt: str(raw.prompt),
    imageNodeId: optStr(raw.imageNodeId),
    imageRunId: optStr(raw.imageRunId),
    videoNodeId: optStr(raw.videoNodeId),
    videoRunId: optStr(raw.videoRunId),
    createdAt,
    updatedAt: str(raw.updatedAt, createdAt),
  };
}

export function normalizeEpisode(raw: unknown, index: number): DramaEpisode | null {
  if (!isObject(raw) || typeof raw.id !== "string" || !raw.id) return null;
  const createdAt = str(raw.createdAt, nowIso());
  const shots = Array.isArray(raw.shots) ? raw.shots : [];
  return {
    id: raw.id,
    ordinal: num(raw.ordinal, index),
    title: str(raw.title),
    screenplay: str(raw.screenplay),
    shots: sortByOrdinal(shots.flatMap((shot, i) => normalizeShot(shot, i) ?? [])),
    createdAt,
    updatedAt: str(raw.updatedAt, createdAt),
  };
}

/** 读到的 `projects.json`；缺失为空索引，格式更新时抛 NewerSchemaError。 */
export function normalizeIndex(raw: unknown): ProjectIndexDoc {
  if (!isObject(raw)) return { schemaVersion: SCHEMA_VERSION, projects: [] };
  checkVersion(raw);
  const projects = Array.isArray(raw.projects) ? raw.projects : [];
  return { schemaVersion: SCHEMA_VERSION, projects: projects.flatMap((p) => normalizeProject(p) ?? []) };
}

export function normalizeProjectDoc(raw: unknown, projectId: string): ProjectDoc {
  if (!isObject(raw)) return emptyProjectDoc(projectId);
  checkVersion(raw);
  const episodes = Array.isArray(raw.episodes) ? raw.episodes : [];
  return {
    schemaVersion: SCHEMA_VERSION,
    projectId,
    episodes: sortByOrdinal(episodes.flatMap((e, i) => normalizeEpisode(e, i) ?? [])),
  };
}

export function emptyProjectDoc(projectId: string): ProjectDoc {
  return { schemaVersion: SCHEMA_VERSION, projectId, episodes: [] };
}

/** 按 ordinal、再按创建时间排（与内置版 SQL 的 ORDER BY 相同）。 */
export function sortByOrdinal<T extends { ordinal: number; createdAt: string }>(items: T[]): T[] {
  return [...items].sort((a, b) => a.ordinal - b.ordinal || a.createdAt.localeCompare(b.createdAt));
}

/** 把 ordinal 重排成 0..n-1。 */
function renumber<T extends { ordinal: number }>(items: T[]): T[] {
  return items.map((item, index) => (item.ordinal === index ? item : { ...item, ordinal: index }));
}

/** 项目列表：本工作空间的，最近更新的在前。 */
export function projectsForWorkspace(index: ProjectIndexDoc, workspaceId: string): DramaProject[] {
  return index.projects
    .filter((project) => project.workspaceId === workspaceId)
    .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
}

// ---- 分集 ----

export function addEpisode(doc: ProjectDoc, title: string, at = nowIso()): { doc: ProjectDoc; episode: DramaEpisode } {
  const ordinal = doc.episodes.reduce((max, e) => Math.max(max, e.ordinal), -1) + 1;
  const episode: DramaEpisode = { id: newId(), ordinal, title, screenplay: "", shots: [], createdAt: at, updatedAt: at };
  return { doc: { ...doc, episodes: [...doc.episodes, episode] }, episode };
}

export function updateEpisode(doc: ProjectDoc, episodeId: string, patch: EpisodePatch, at = nowIso()): ProjectDoc {
  return mapEpisode(doc, episodeId, (episode) => ({
    ...episode,
    ...(patch.title !== undefined ? { title: patch.title } : {}),
    ...(patch.screenplay !== undefined ? { screenplay: patch.screenplay } : {}),
    updatedAt: at,
  }));
}

export function removeEpisode(doc: ProjectDoc, episodeId: string): ProjectDoc {
  return { ...doc, episodes: doc.episodes.filter((episode) => episode.id !== episodeId) };
}

function mapEpisode(doc: ProjectDoc, episodeId: string, fn: (episode: DramaEpisode) => DramaEpisode): ProjectDoc {
  if (!doc.episodes.some((episode) => episode.id === episodeId)) throw new Error(`Episode not found: ${episodeId}`);
  return { ...doc, episodes: doc.episodes.map((episode) => (episode.id === episodeId ? fn(episode) : episode)) };
}

// ---- 镜头 ----

function makeShot(draft: ShotDraft, ordinal: number, at: string): DramaShot {
  return {
    id: newId(),
    ordinal,
    title: draft.title ?? "",
    dialogue: draft.dialogue ?? "",
    prompt: draft.prompt ?? "",
    imageNodeId: null,
    imageRunId: null,
    videoNodeId: null,
    videoRunId: null,
    createdAt: at,
    updatedAt: at,
  };
}

/** 追加镜头（手动添加一条，或拆分结果一批）。 */
export function appendShots(doc: ProjectDoc, episodeId: string, drafts: ShotDraft[], at = nowIso()): ProjectDoc {
  return mapEpisode(doc, episodeId, (episode) => {
    const start = episode.shots.reduce((max, s) => Math.max(max, s.ordinal), -1) + 1;
    const added = drafts.map((draft, i) => makeShot(draft, start + i, at));
    return { ...episode, shots: [...episode.shots, ...added], updatedAt: at };
  });
}

export function updateShot(doc: ProjectDoc, episodeId: string, shotId: string, patch: ShotPatch, at = nowIso()): ProjectDoc {
  return mapEpisode(doc, episodeId, (episode) => ({
    ...episode,
    shots: episode.shots.map((shot) =>
      shot.id === shotId
        ? {
            ...shot,
            ...(patch.title !== undefined ? { title: patch.title } : {}),
            ...(patch.dialogue !== undefined ? { dialogue: patch.dialogue } : {}),
            ...(patch.prompt !== undefined ? { prompt: patch.prompt } : {}),
            updatedAt: at,
          }
        : shot,
    ),
  }));
}

/** 删除一批镜头（单删也走这里），剩下的重新编号。 */
export function removeShots(doc: ProjectDoc, episodeId: string, shotIds: Iterable<string>, at = nowIso()): ProjectDoc {
  const doomed = new Set(shotIds);
  return mapEpisode(doc, episodeId, (episode) => ({
    ...episode,
    shots: renumber(episode.shots.filter((shot) => !doomed.has(shot.id))),
    updatedAt: at,
  }));
}

/** 镜头上移（delta = -1）/ 下移（delta = 1）；越界时原样返回。 */
export function moveShot(doc: ProjectDoc, episodeId: string, shotId: string, delta: number, at = nowIso()): ProjectDoc {
  const episode = doc.episodes.find((candidate) => candidate.id === episodeId);
  if (!episode) throw new Error(`Episode not found: ${episodeId}`);
  const from = episode.shots.findIndex((shot) => shot.id === shotId);
  const to = from + delta;
  if (from < 0 || to < 0 || to >= episode.shots.length) return doc;
  const shots = [...episode.shots];
  const [moved] = shots.splice(from, 1);
  shots.splice(to, 0, moved);
  return mapEpisode(doc, episodeId, (current) => ({ ...current, shots: renumber(shots), updatedAt: at }));
}

export function countShots(doc: ProjectDoc): number {
  return doc.episodes.reduce((sum, episode) => sum + episode.shots.length, 0);
}
