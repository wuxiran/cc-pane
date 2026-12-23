import { invoke } from "@tauri-apps/api/core";
import type { DiskArtifactUsage, DiskCleanOutcome, DiskCleanupReport, DiskVolume } from "@/types/diskCleanup";

/** 只在桌面端可用（设置页的 availability 已限制入口）。 */
export const diskCleanupService = {
  scan: (extraFolders: string[]) => invoke<DiskCleanupReport>("scan_disk_artifacts", { extraFolders }),
  measure: (path: string) => invoke<DiskArtifactUsage>("measure_disk_artifact", { path }),
  /** 永久删除，不进废纸篓。 */
  clean: (path: string) => invoke<DiskCleanOutcome>("clean_disk_artifact", { path }),
  /** 系统盘和放着项目的盘。 */
  projectVolumes: () => invoke<DiskVolume[]>("get_project_disk_volumes"),
  volumes: () => invoke<DiskVolume[]>("get_disk_volumes"),
};
