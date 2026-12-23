import { isStale, MIN_LISTED_BYTES } from "@/stores/useDiskCleanupStore";
import type { DiskArtifact, DiskArtifactUsage, DiskProject, DiskVolume } from "@/types/diskCleanup";

export interface ArtifactView extends DiskArtifact {
  /** null = 还在计算 */
  sizeBytes: number | null;
  usage: DiskArtifactUsage | undefined;
  stale: boolean;
  selectable: boolean;
}

export interface ProjectView extends Omit<DiskProject, "artifacts"> {
  artifacts: ArtifactView[];
  sizeBytes: number;
  measuring: boolean;
}

export interface VolumeView extends DiskVolume {
  reclaimableBytes: number;
  paths: string[];
}

export const sumBytes = (items: readonly { sizeBytes: number | null }[]) =>
  items.reduce((total, item) => total + (item.sizeBytes ?? 0), 0);

const listedBytes = (usage: DiskArtifactUsage | undefined) => usage ? usage.sizeBytes + usage.sharedBytes : Infinity;

export const pathsOf = (items: readonly { path: string }[]) => items.map((item) => item.path);

export function buildProjectViews(
  projects: readonly DiskProject[],
  usage: Readonly<Record<string, DiskArtifactUsage>>,
  unmeasured: Readonly<Record<string, true>>,
): ProjectView[] {
  return projects
    .map((project): ProjectView => {
      const artifacts = project.artifacts
        .filter(({ path }) => !unmeasured[path] && listedBytes(usage[path]) >= MIN_LISTED_BYTES)
        .map((artifact): ArtifactView => {
          const measured = usage[artifact.path];
          return {
            ...artifact,
            usage: measured,
            sizeBytes: measured?.sizeBytes ?? null,
            stale: isStale(artifact, measured),
            selectable: measured !== undefined && artifact.inUseBy === null,
          };
        })
        .sort((a, b) => (b.sizeBytes ?? -1) - (a.sizeBytes ?? -1));
      return {
        ...project,
        artifacts,
        sizeBytes: sumBytes(artifacts),
        measuring: artifacts.some((artifact) => artifact.sizeBytes === null),
      };
    })
    .filter((project) => project.artifacts.length > 0)
    .sort((a, b) => b.sizeBytes - a.sizeBytes);
}

/** 只列出真的有垃圾的磁盘：清外置盘不会给系统盘腾空间，必须分开看。 */
export function buildVolumeViews(volumes: readonly DiskVolume[], projects: readonly ProjectView[]): VolumeView[] {
  const artifacts = projects.flatMap((project) => project.artifacts);
  return volumes
    .map((volume) => {
      const own = artifacts.filter((artifact) => artifact.volume === volume.mount);
      return { volume, own };
    })
    .filter(({ own }) => own.length > 0)
    .map(({ volume, own }) => ({ ...volume, reclaimableBytes: sumBytes(own), paths: pathsOf(own) }));
}

/** 相对工作副本的写法：`cc-pane-wt-x / node_modules`；仓库外的目录直接给完整路径。 */
export function artifactLabel(artifact: DiskArtifact, project: DiskProject): string {
  const { path, location } = artifact;
  if (!path.startsWith(location) || !/[\\/]/.test(path.charAt(location.length))) return path;
  const inside = path.slice(location.length + 1);
  if (location === project.path) return inside;
  return `${location.split(/[\\/]/).pop()} / ${inside}`;
}
