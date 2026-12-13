/**
 * 启动期存储降级状态（get_storage_health）。
 *
 * 主库/记忆库打不开时后端退回内存库保证 app 能打开，但退出即丢数据；
 * 前端据此显示「确认前不消失」的告警横幅。Web 运行时不走这条（见 /api/health）。
 */
import { invoke } from "@tauri-apps/api/core";
import { isTauriRuntime } from "./apiClient";

export type StorageComponent = "database" | "memory";

export interface StorageFallback {
  component: StorageComponent;
  path: string;
  error: string;
}

export interface StorageHealthSnapshot {
  degraded: boolean;
  fallbacks: StorageFallback[];
}

export const storageHealthService = {
  async getStorageHealth(): Promise<StorageHealthSnapshot | null> {
    if (!isTauriRuntime()) return null;
    return invoke<StorageHealthSnapshot>("get_storage_health");
  },
};
