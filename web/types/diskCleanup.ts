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
  sizeBytes: number;
  modifiedMs: number | null;
  kept: string[];
}

export type DiskCleanOutcome =
  | { status: "cleaned" }
  | { status: "inUse"; process: string }
  | { status: "notCleanable" }
  | { status: "failed"; detail: string };
