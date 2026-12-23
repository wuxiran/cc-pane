// ghostty-web 的字格测量有三个问题，这里换成 xterm 的口径：
//   1. 字宽向上取整到整数 CSS 像素（7.2 → 8）：字距发散、制表线断开、方块字符有缝，每行还少一成列；
//   2. 行高按字母 M 的墨迹高度算，字体的上下伸部没有算进去；
//   3. devicePixelRatio 只在构造时读一次，窗口移到另一块屏幕后会发虚。
// 字格对齐到设备像素：宽向下取整、高向上取整。

interface MetricsRenderer {
  fontSize: number;
  fontFamily: string;
  devicePixelRatio: number;
  metrics: { width: number; height: number; baseline: number };
  measureFont(): { width: number; height: number; baseline: number };
  remeasureFont(): void;
  getCanvas(): HTMLCanvasElement;
}

export function cellMetricsFrom(
  measured: Pick<TextMetrics, "width" | "actualBoundingBoxAscent" | "actualBoundingBoxDescent"> &
    Partial<Pick<TextMetrics, "fontBoundingBoxAscent" | "fontBoundingBoxDescent">>,
  fontSize: number,
  dpr: number,
): { width: number; height: number; baseline: number } {
  const ascent = measured.fontBoundingBoxAscent || measured.actualBoundingBoxAscent || fontSize * 0.8;
  const descent = measured.fontBoundingBoxDescent || measured.actualBoundingBoxDescent || fontSize * 0.2;
  return {
    width: Math.max(1, Math.floor(measured.width * dpr)) / dpr,
    height: Math.max(1, Math.ceil((ascent + descent) * dpr)) / dpr,
    baseline: Math.round(ascent * dpr) / dpr,
  };
}

/**
 * 渲染器每帧比较 canvas.width 与「列数 × 字宽 × dpr」来判断要不要重建画布。画布尺寸只能是整数，
 * 乘积在 125% / 150% 缩放下却可能带小数，一旦不等就每帧整屏重绘。这里让读回来的是写入的原值。
 */
function rememberExactSize(canvas: HTMLCanvasElement, key: "width" | "height"): void {
  const native = Object.getOwnPropertyDescriptor(HTMLCanvasElement.prototype, key);
  if (!native?.get || !native.set) return;
  let requested = native.get.call(canvas) as number;
  Object.defineProperty(canvas, key, {
    configurable: true,
    get: () => requested,
    set: (value: number) => {
      requested = value;
      native.set?.call(canvas, Math.round(value));
    },
  });
}

/** 返回 refreshPixelRatio：屏幕缩放变了就重新测量，返回是否有变化。 */
export function installFontMetrics(target: object): { refreshPixelRatio(): boolean } {
  const renderer = target as MetricsRenderer;
  const canvas = renderer.getCanvas();
  rememberExactSize(canvas, "width");
  rememberExactSize(canvas, "height");
  const context = document.createElement("canvas").getContext("2d");
  renderer.measureFont = () => {
    const dpr = window.devicePixelRatio || 1;
    renderer.devicePixelRatio = dpr;
    if (!context) return renderer.metrics;
    context.font = `${renderer.fontSize}px ${renderer.fontFamily}`;
    return cellMetricsFrom(context.measureText("W"), renderer.fontSize, dpr);
  };
  renderer.remeasureFont();
  return {
    refreshPixelRatio: () => {
      if (renderer.devicePixelRatio === (window.devicePixelRatio || 1)) return false;
      renderer.remeasureFont();
      return true;
    },
  };
}
