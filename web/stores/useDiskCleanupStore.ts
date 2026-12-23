// 磁盘清理的扫描结果与勾选。放 store 里：离开设置页再回来不用重扫。
import { create } from "zustand";
import { immer } from "zustand/middleware/immer";
import { diskCleanupService } from "@/services/diskCleanupService";
import type { DiskArtifact, DiskArtifactUsage, DiskCleanOutcome, DiskProject, DiskVolume } from "@/types/diskCleanup";
import { handleErrorSilent } from "@/utils";

const FOLDERS_KEY = "cc-panes.disk-cleanup.folders";
const MEASURE_CONCURRENCY = 4;
/** 小于这个大小的目录不列出来，清了也没意义。和别处共用的也算：一起清理时能腾出来。 */
export const MIN_LISTED_BYTES = 1024 * 1024;
const STALE_MS = 30 * 24 * 60 * 60 * 1000;

export type CleanFailure = { path: string; outcome: Exclude<DiskCleanOutcome, { status: "cleaned" }> };

interface DiskCleanupState {
  phase: "idle" | "scanning" | "measuring" | "ready" | "cleaning";
  error: string | null;
  projects: DiskProject[];
  volumes: DiskVolume[];
  usage: Record<string, DiskArtifactUsage>;
  /** 测不出大小的目录：不列出、不可勾选。 */
  unmeasured: Record<string, true>;
  selected: Record<string, true>;
  folders: string[];
  freedBytes: number | null;
  failures: CleanFailure[];
  scan: () => Promise<void>;
  setSelected: (paths: string[], selected: boolean) => void;
  addFolder: (path: string) => void;
  removeFolder: (path: string) => void;
  cleanSelected: () => Promise<void>;
}

function loadFolders(): string[] {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(FOLDERS_KEY) ?? "[]");
    return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
  } catch {
    return [];
  }
}

/** 编译产物看产物和源码谁更新；依赖装好后不再变化，主要靠源码判断还在不在用。 */
export function lastActiveMs(artifact: DiskArtifact, usage: DiskArtifactUsage | undefined): number | null {
  return Math.max(usage?.modifiedMs ?? 0, artifact.projectActiveMs ?? 0) || null;
}

export function isStale(artifact: DiskArtifact, usage: DiskArtifactUsage | undefined, now = Date.now()): boolean {
  const active = lastActiveMs(artifact, usage);
  return active !== null && now - active > STALE_MS;
}

export const useDiskCleanupStore = create<DiskCleanupState>()(
  immer((set, get) => {
    const saveFolders = (folders: string[]) => {
      localStorage.setItem(FOLDERS_KEY, JSON.stringify(folders));
      set((state) => { state.folders = folders; });
    };

    const measureAll = async (artifacts: DiskArtifact[]) => {
      const queue = [...artifacts];
      const worker = async () => {
        for (let next = queue.shift(); next; next = queue.shift()) {
          const { path } = next;
          try {
            const usage = await diskCleanupService.measure(path);
            set((state) => { state.usage[path] = usage; });
          } catch (error) {
            handleErrorSilent(error, "measure disk artifact");
            set((state) => { state.unmeasured[path] = true; });
          }
        }
      };
      await Promise.all(Array.from({ length: MEASURE_CONCURRENCY }, worker));
    };

    /** 删掉一处之后，和它共用数据的目录就能腾出更多了。 */
    const refreshSizes = async () => {
      const paths = get().projects
        .flatMap((project) => project.artifacts.map((artifact) => artifact.path))
        .filter((path) => get().usage[path]);
      const sizes = await diskCleanupService.estimate(paths.map((path) => [path]));
      set((state) => {
        paths.forEach((path, index) => {
          const usage = state.usage[path];
          usage.sharedBytes += usage.sizeBytes - sizes[index];
          usage.sizeBytes = sizes[index];
        });
      });
    };

    return {
      phase: "idle",
      error: null,
      projects: [],
      volumes: [],
      usage: {},
      unmeasured: {},
      selected: {},
      folders: loadFolders(),
      freedBytes: null,
      failures: [],

      scan: async () => {
        if (!["idle", "ready"].includes(get().phase)) return;
        set((state) => {
          state.phase = "scanning";
          state.error = null;
          state.freedBytes = null;
          state.failures = [];
        });
        try {
          const report = await diskCleanupService.scan(get().folders);
          set((state) => {
            state.phase = "measuring";
            state.projects = report.projects;
            state.volumes = report.volumes;
            state.usage = {};
            state.unmeasured = {};
            state.selected = {};
          });
          await measureAll(report.projects.flatMap((project) => project.artifacts));
          set((state) => { state.phase = "ready"; });
        } catch (error) {
          set((state) => {
            state.phase = state.projects.length > 0 ? "ready" : "idle";
            state.error = String(error);
          });
        }
      },

      setSelected: (paths, selected) => set((state) => {
        for (const path of paths) {
          if (selected) state.selected[path] = true;
          else delete state.selected[path];
        }
      }),

      addFolder: (path) => {
        const { folders } = get();
        if (!folders.includes(path)) saveFolders([...folders, path]);
      },
      removeFolder: (path) => saveFolders(get().folders.filter((folder) => folder !== path)),

      cleanSelected: async () => {
        if (get().phase !== "ready") return;
        const paths = Object.keys(get().selected);
        set((state) => { state.phase = "cleaning"; state.freedBytes = 0; state.failures = []; });
        for (const path of paths) {
          const outcome = await diskCleanupService.clean(path)
            .catch((error): DiskCleanOutcome => ({ status: "failed", detail: String(error) }));
          set((state) => {
            delete state.selected[path];
            if (outcome.status === "cleaned") {
              state.freedBytes = (state.freedBytes ?? 0) + outcome.freedBytes;
              for (const project of state.projects) {
                project.artifacts = project.artifacts.filter((artifact) => artifact.path !== path);
              }
              return;
            }
            state.failures.push({ path, outcome });
            if (outcome.status !== "inUse") return;
            for (const artifact of state.projects.flatMap((project) => project.artifacts)) {
              if (artifact.path === path) artifact.inUseBy = outcome.process;
            }
          });
        }
        try {
          await refreshSizes();
          const volumes = await diskCleanupService.volumes();
          set((state) => { state.volumes = volumes; });
        } catch (error) {
          handleErrorSilent(error, "refresh disk usage");
        }
        set((state) => { state.phase = "ready"; });
      },
    };
  }),
);
