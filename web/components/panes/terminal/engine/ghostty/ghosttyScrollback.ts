// 回滚上限换算：xterm 的 scrollback 以「行」计，而 libghostty-vt 的 scrollbackLimit
// 以「字节」计（按 page 粒度裁剪）。ghostty-web 把 options.scrollback 原样当字节传进
// WASM，于是 scrollback: 10000 实际只留约 500 行。这里按实测每格约 14 字节换算
// （100 列 / 200 列下 10MB 分别留 7107 / 3565 行，即 ~14.0 B/cell）。
// 列数取创建时与 120 的较大值：窄终端日后拉宽时仍大致够用。

export const GHOSTTY_BYTES_PER_CELL = 14;
const MIN_COLS_FOR_BUDGET = 120;

export function scrollbackLinesToBytes(lines: number, cols: number): number {
  // 0 在 libghostty-vt 里表示「不限」，与 xterm 的「不留回滚」相反；夹到 1 字节＝最小一页。
  if (!Number.isFinite(lines) || lines <= 0) return 1;
  const width = Math.max(MIN_COLS_FOR_BUDGET, Math.floor(cols) || 0);
  return Math.ceil(lines * width * GHOSTTY_BYTES_PER_CELL);
}
