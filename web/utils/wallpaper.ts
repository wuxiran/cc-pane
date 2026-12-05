// 壁纸合并 / 收敛纯函数：不碰 store、不碰 Tauri，可独立单测。
// 合并语义（docs/39）：off → null；custom → 以全局为底逐字段浅覆盖（未设字段回落全局）；
// inherit/未设 → 全局；全局 enabled === false（且非 custom）→ null。
import type {
  WallpaperOverrideConfig,
  WallpaperSettings,
  WorkspaceWallpaperOverride,
} from "@/types";

export const DEFAULT_WALLPAPER: WallpaperSettings = {
  enabled: false,
  kind: "none",
  file: null,
  fit: "cover",
  opacity: 1,
  blur: 0,
  dim: 0.35,
  terminalOpacity: 0.85,
  glassBlur: 0,
};

function clampNumber(value: unknown, min: number, max: number, fallback: number): number {
  if (typeof value !== "number" || !Number.isFinite(value)) return fallback;
  return Math.min(max, Math.max(min, value));
}

function oneOf<T extends string>(value: unknown, allowed: readonly T[], fallback: T): T {
  return allowed.includes(value as T) ? (value as T) : fallback;
}

/** 收敛数值到合法域、枚举回落默认（与 Rust merge_missing_defaults 同口径） */
export function clampWallpaper(settings: WallpaperSettings): WallpaperSettings {
  return {
    ...settings,
    // 老配置的 "video" 已移到 live-wallpaper 插件：核心按没有壁纸处理
    kind: oneOf(settings.kind, ["none", "image"] as const, "none"),
    fit: oneOf(settings.fit, ["cover", "contain", "tile", "center"] as const, "cover"),
    opacity: clampNumber(settings.opacity, 0.1, 1, 1),
    blur: clampNumber(settings.blur, 0, 64, 0),
    dim: clampNumber(settings.dim, 0, 0.9, 0.35),
    terminalOpacity: clampNumber(settings.terminalOpacity, 0, 1, 0.85),
    glassBlur: clampNumber(settings.glassBlur, 0, 24, 0),
  };
}

/**
 * 逐字段浅覆盖：partial 里为 undefined 的字段回落 base。老 workspace.json 可能还带着
 * video / music 覆盖（已移到插件），只取核心认识的字段，多余的键丢掉。
 */
function mergeWallpaper(
  base: WallpaperSettings,
  partial: WallpaperOverrideConfig,
): WallpaperSettings {
  const overrides = definedFields(partial) as Record<string, unknown>;
  const merged: Record<string, unknown> = { ...base };
  for (const key of Object.keys(base)) {
    if (key in overrides) merged[key] = overrides[key];
  }
  return merged as unknown as WallpaperSettings;
}

function definedFields<T extends object>(value: T): Partial<T> {
  const out: Partial<T> = {};
  for (const [key, entry] of Object.entries(value)) {
    if (entry !== undefined && entry !== null) {
      (out as Record<string, unknown>)[key] = entry;
    }
  }
  return out;
}

/**
 * 解析当前生效的壁纸配置。返回 null 表示壁纸未激活（界面走原始不透明路径）。
 */
export function resolveWallpaper(
  global: WallpaperSettings | null | undefined,
  override: WorkspaceWallpaperOverride | null | undefined,
): WallpaperSettings | null {
  const base = global ?? DEFAULT_WALLPAPER;
  const mode = override?.mode ?? "inherit";
  if (mode === "off") return null;
  if (mode === "custom") {
    const merged = clampWallpaper(mergeWallpaper(base, override?.config ?? {}));
    return merged.enabled ? merged : null;
  }
  return base.enabled ? clampWallpaper(base) : null;
}
