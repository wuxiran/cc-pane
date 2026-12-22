// 鼠标滚轮 → 应用鼠标上报。ghostty-web 0.4.0 不向应用转发任何鼠标事件：备用屏里
// 滚轮被硬翻成方向键（Claude Code / Codex 输入框里会变成翻历史），开启了鼠标跟踪的
// TUI 也收不到滚轮。这里在应用开启鼠标跟踪（DECSET 1000/1002/1003）时改发标准
// 滚轮上报；未开启时返回 null，交回 ghostty-web 默认行为（主屏滚回滚区）。

/** DEC 私有模式查询（ghostty-web wasmTerm.getMode(mode, false) 的形状）。 */
export type DecModeQuery = (mode: number) => boolean;

const MOUSE_TRACKING_MODES = [1000, 1002, 1003];
const SGR_MOUSE_MODE = 1006;

export function isMouseTrackingEnabled(getMode: DecModeQuery): boolean {
  return MOUSE_TRACKING_MODES.some((mode) => getMode(mode));
}

/**
 * 编码一次滚轮事件。col / row 为 0 起的格坐标。每 ~33px 记一格，最多 5 格。
 * 返回 null 表示应用未开启鼠标跟踪。
 */
export function encodeWheelReport(
  deltaY: number,
  col: number,
  row: number,
  getMode: DecModeQuery,
): string | null {
  if (deltaY === 0 || !isMouseTrackingEnabled(getMode)) return null;
  const button = deltaY < 0 ? 64 : 65;
  const steps = Math.max(1, Math.min(5, Math.round(Math.abs(deltaY) / 33)));
  const x = Math.max(0, col) + 1;
  const y = Math.max(0, row) + 1;
  let report: string;
  if (getMode(SGR_MOUSE_MODE)) {
    report = `\x1b[<${button};${x};${y}M`;
  } else {
    // X10 / normal 编码：坐标 +32 后单字节，超过 223 无法表达，夹到上限。
    const enc = (value: number) => String.fromCharCode(Math.min(value, 223) + 32);
    report = `\x1b[M${enc(button)}${enc(x)}${enc(y)}`;
  }
  return report.repeat(steps);
}
