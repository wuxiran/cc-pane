// 插件设置：存在 host.storage 的 "settings" 键（localStorage，按插件隔离）。
// 动画强度三档与内置 canvas 的「动画设置」菜单（CanvasAnimationMenu）相同：full / reduced / off。

export type AnimationIntensity = "full" | "reduced" | "off";

export interface CanvasEffectsSettings {
  /** 总开关（状态栏按钮切换）。 */
  enabled: boolean;
  /** 动画强度。 */
  intensity: AnimationIntensity;
  /** 画 master → worker 的管道。 */
  showPipes: boolean;
  /** 管道上一直流动的小粒子（没有事件时也有）。关掉后只在管道事件发生时有动画。 */
  ambientFlow: boolean;
  /** 管道中点显示最新一条载荷摘要。 */
  showLabels: boolean;
  /** 连线两端窗格按会话状态描边（等你回答时呼吸、跑完时闪一下）。 */
  paneOutline: boolean;
  /** 连线出现时先播一遍「握手」预览（排队 → 流动 → 送达）。 */
  connectPreview: boolean;
  /** 状态栏显示开关按钮。 */
  statusbarToggle: boolean;
}

export const SETTINGS_KEY = "settings";

export const DEFAULT_SETTINGS: Readonly<CanvasEffectsSettings> = Object.freeze({
  enabled: true,
  intensity: "full",
  showPipes: true,
  ambientFlow: true,
  showLabels: true,
  paneOutline: true,
  connectPreview: true,
  statusbarToggle: true,
});

const INTENSITIES: readonly AnimationIntensity[] = ["full", "reduced", "off"];

export function isIntensity(value: unknown): value is AnimationIntensity {
  return typeof value === "string" && (INTENSITIES as readonly string[]).includes(value);
}

/** 存储里的值可能来自旧版本或被手改：逐项校验，缺的、不对的用默认值。 */
export function normalizeSettings(raw: unknown): CanvasEffectsSettings {
  const source = raw && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
  const bool = (key: keyof CanvasEffectsSettings) =>
    typeof source[key] === "boolean" ? (source[key] as boolean) : (DEFAULT_SETTINGS[key] as boolean);
  return {
    enabled: bool("enabled"),
    intensity: isIntensity(source.intensity) ? source.intensity : DEFAULT_SETTINGS.intensity,
    showPipes: bool("showPipes"),
    ambientFlow: bool("ambientFlow"),
    showLabels: bool("showLabels"),
    paneOutline: bool("paneOutline"),
    connectPreview: bool("connectPreview"),
    statusbarToggle: bool("statusbarToggle"),
  };
}

const RANK: Record<AnimationIntensity, number> = { off: 0, reduced: 1, full: 2 };

/**
 * 实际生效的动画强度：取插件设置与宿主外观里较低的一档；系统「减少动态效果」时最多 reduced
 * （与内置 ParticleCanvasLayer 的 reducedMotion → reduced 相同）。
 */
export function effectiveIntensity(
  setting: AnimationIntensity,
  host: { reducedMotion: boolean; animationIntensity?: AnimationIntensity },
): AnimationIntensity {
  let level = RANK[setting];
  if (host.animationIntensity) level = Math.min(level, RANK[host.animationIntensity]);
  if (host.reducedMotion) level = Math.min(level, RANK.reduced);
  return INTENSITIES.find((intensity) => RANK[intensity] === level) ?? "off";
}
