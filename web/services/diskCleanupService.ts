import { invoke } from "@tauri-apps/api/core";
import type { DiskArtifactUsage, DiskCleanOutcome, DiskCleanupReport, DiskVolume } from "@/types/diskCleanup";

/** 只在桌面端可用（设置页的 availability 已限制入口）。 */
export const diskCleanupService = {
  scan: (extraFolders: string[]) => invoke<DiskCleanupReport>("scan_disk_artifacts", { extraFolders }),
  measure: (path: string) => invoke<DiskArtifactUsage>("measure_disk_artifact", { path }),
  /** 每组目录一起清理能腾出多少空间；逐个相加会漏掉它们互相共用的部分。 */
  estimate: (groups: string[][]) => invoke<number[]>("estimate_disk_cleanup", { groups }),
  /** 永久删除，不进废纸篓。 */
  clean: (path: string) => invoke<DiskCleanOutcome>("clean_disk_artifact", { path }),
  /** 系统盘和放着项目的盘。 */
  projectVolumes: () => invoke<DiskVolume[]>("get_project_disk_volumes"),
  volumes: () => invoke<DiskVolume[]>("get_disk_volumes"),
};
