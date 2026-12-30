// 回滚行数归一。libghostty-vt 1.1 起 scrollbackLimit 与 xterm 同样以「行」计，0 = 不留回滚
//（0.4.0 时是字节，且 0 表示不限，需要换算）。按 page 粒度裁剪，实际保留数是近似值。
export function scrollbackLineBudget(lines: number): number {
  return Number.isFinite(lines) && lines > 0 ? Math.floor(lines) : 0;
}
