// 与 cc-panes-core/src/models/disk_cleanup.rs 对应。
export type DiskArtifactCategory = "build" | "dependencies" | "cache";

export interface DiskArtifact {
  path: string;
  linkedFrom: string | null;
  location: string;
  tool: string;
  category: DiskArtifactCategory;
  volume: string | null;
  projectActiveMs: number | null;
  inUseBy: string | null;
}

export interface DiskProject {
  path: string;
  name: string;
  shared: boolean;
  artifacts: DiskArtifact[];
}

export interface DiskVolume {
  mount: string;
  name: string;
  totalBytes: number;
  availableBytes: number;
}

export interface DiskCleanupReport {
  projects: DiskProject[];
  volumes: DiskVolume[];
}

export interface DiskArtifactUsage {
  /** 单独清理它能腾出的空间。 */
  sizeBytes: number;
  /** 和别处共用、单独清理腾不出来的部分。 */
  sharedBytes: number;
  modifiedMs: number | null;
  kept: string[];
}

export type DiskCleanOutcome =
  | { status: "cleaned"; freedBytes: number }
  | { status: "inUse"; process: string }
  | { status: "notCleanable" }
  | { status: "failed"; detail: string };
