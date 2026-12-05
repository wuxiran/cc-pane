// 内置版短剧数据的交接：宿主启动时把 drama_projects / drama_episodes / drama_shots 三张表原样导成
// `legacy-import.json`（`{ projects, episodes, shots, exportedAt, source }`，列名是数据库的 snake_case），
// 这里把它映射成插件自己的存储布局（见 store.ts）。纯函数，不碰 host。
import { isSafeId, newId, normalizeEpisode, normalizeProject, normalizeShot, sortByOrdinal } from "./model";
import { SCHEMA_VERSION, type DramaEpisode, type DramaProject, type ProjectDoc, type ProjectIndexDoc } from "./types";

export interface LegacyCounts {
  projects: number;
  episodes: number;
  shots: number;
}

export interface LegacyMapping {
  index: ProjectIndexDoc;
  docs: ProjectDoc[];
  counts: LegacyCounts;
  /** 找不到所属项目 / 分集而丢掉的行数。 */
  orphans: { episodes: number; shots: number };
}

type Row = Record<string, unknown>;

const rows = (value: unknown): Row[] =>
  Array.isArray(value) ? value.filter((row): row is Row => typeof row === "object" && row !== null && !Array.isArray(row)) : [];

const text = (value: unknown): string | undefined => (typeof value === "string" ? value : undefined);

/** SQLite 的 INTEGER 导出为数字；兼容意外的字符串。 */
const integer = (value: unknown): number | undefined => {
  const n = typeof value === "string" && value.trim() !== "" ? Number(value) : value;
  return typeof n === "number" && Number.isFinite(n) ? n : undefined;
};

export function mapLegacyImport(raw: unknown): LegacyMapping {
  const source = (typeof raw === "object" && raw !== null ? raw : {}) as Row;
  const projectIds = new Map<string, string>();
  const projects: DramaProject[] = [];

  for (const row of rows(source.projects)) {
    const legacyId = text(row.id);
    if (!legacyId || projectIds.has(legacyId)) continue;
    // 项目 id 要做 data key（project-<id>）；不合规的换新 id
    const id = isSafeId(legacyId) ? legacyId : newId();
    const project = normalizeProject({
      id,
      workspaceId: text(row.workspace_id),
      title: text(row.title),
      description: text(row.description),
      createdAt: text(row.created_at),
      updatedAt: text(row.updated_at),
    });
    if (!project) continue;
    projectIds.set(legacyId, id);
    projects.push(project);
  }

  const episodesByProject = new Map<string, DramaEpisode[]>();
  const episodeOwner = new Map<string, DramaEpisode>();
  let orphanEpisodes = 0;
  rows(source.episodes).forEach((row, index) => {
    const projectId = projectIds.get(text(row.drama_id) ?? "");
    const episode = normalizeEpisode(
      {
        id: text(row.id),
        ordinal: integer(row.ordinal),
        title: text(row.title),
        screenplay: text(row.screenplay),
        createdAt: text(row.created_at),
        updatedAt: text(row.updated_at),
      },
      index,
    );
    if (!projectId || !episode || episodeOwner.has(episode.id)) {
      orphanEpisodes += 1;
      return;
    }
    episodeOwner.set(episode.id, episode);
    episodesByProject.set(projectId, [...(episodesByProject.get(projectId) ?? []), episode]);
  });

  let orphanShots = 0;
  let shotCount = 0;
  rows(source.shots).forEach((row, index) => {
    const episode = episodeOwner.get(text(row.episode_id) ?? "");
    const shot = normalizeShot(
      {
        id: text(row.id),
        ordinal: integer(row.ordinal),
        title: text(row.title),
        dialogue: text(row.dialogue),
        prompt: text(row.prompt),
        imageNodeId: text(row.image_node_id),
        imageRunId: text(row.image_run_id),
        videoNodeId: text(row.video_node_id),
        videoRunId: text(row.video_run_id),
        createdAt: text(row.created_at),
        updatedAt: text(row.updated_at),
      },
      index,
    );
    if (!episode || !shot) {
      orphanShots += 1;
      return;
    }
    episode.shots.push(shot);
    shotCount += 1;
  });

  const docs: ProjectDoc[] = projects.map((project) => ({
    schemaVersion: SCHEMA_VERSION,
    projectId: project.id,
    episodes: sortByOrdinal(episodesByProject.get(project.id) ?? []).map((episode) => ({
      ...episode,
      shots: sortByOrdinal(episode.shots),
    })),
  }));

  return {
    index: { schemaVersion: SCHEMA_VERSION, projects },
    docs,
    counts: { projects: projects.length, episodes: episodeOwner.size, shots: shotCount },
    orphans: { episodes: orphanEpisodes, shots: orphanShots },
  };
}
