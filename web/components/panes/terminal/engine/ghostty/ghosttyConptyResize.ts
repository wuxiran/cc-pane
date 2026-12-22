// Windows ConPTY 下的行数增长：对齐 xterm `windowsPty` 的行为。
//
// xterm 设了 windowsPty 之后，行数变多时只在底部补空行，不把回滚区的行拉回屏幕
// （Buffer.resize：「conpty reprints the screen with its view of the world. Once a line
// enters scrollback for conpty it remains there」）。libghostty-vt 没有这个开关：光标在
// 底部时它会把回滚区最后 N 行拉回屏幕顶部；紧接着 ConPTY 按自己的视图整屏重画，
// 这 N 行被覆盖掉——既不在屏幕上也不在回滚里，等于丢行（ghosttyConptyResize.test.ts 复现）。
//
// 补偿：resize 之后若回滚变短了 N 行，就把光标移到最后一行写 N 个 LF，把这 N 行
// 原样推回回滚区、底部留出 N 行空白，再把光标放回原位。结果与 xterm windowsPty 一致：
// 回滚不变、屏幕上原内容位置不变、底部多出空行，ConPTY 的重画落在正确位置。
//
// 已知限制（不补）：
//   - ConPTY build < 21376（Windows 10 全系）时 xterm 会关掉宽度变化的 reflow 并启用
//     换行启发式；libghostty-vt 的 reflow 关不掉，窄→宽 / 宽→窄后 ConPTY 重画可能与
//     reflow 结果叠出错行。
//   - 应用设置了 DECSTBM 滚动区域时 LF 只在区域内滚动，补偿不生效（极少见）。

/** 判定是否需要 ConPTY 兼容（与 XtermEngine 传 windowsPty 的条件一致）。 */
export function isConptyHost(buildNumber: number | undefined, platform = typeof navigator === "undefined" ? "" : navigator.platform): boolean {
  return platform.startsWith("Win") && typeof buildNumber === "number" && buildNumber > 0;
}

export interface ConptyResizeTarget {
  readonly cols: number;
  readonly rows: number;
  isAlternateScreen(): boolean;
  scrollbackLength(): number;
  cursor(): { x: number; y: number };
  resize(cols: number, rows: number): void;
  /** 直接写进仿真器（绕过 parser 钩子与应用回调）。 */
  writeRaw(data: string): void;
}

/** 返回被推回回滚区的行数（0 = 无需补偿）。 */
export function resizeLikeConpty(target: ConptyResizeTarget, cols: number, rows: number): number {
  const growing = rows > target.rows;
  if (!growing || target.isAlternateScreen()) {
    target.resize(cols, rows);
    return 0;
  }
  // 宽度先单独变（reflow 会改变回滚行数），再单独长高，才能准确算出「被拉回」的行数。
  if (cols !== target.cols) target.resize(cols, target.rows);
  const before = target.cursor();
  const scrollbackBefore = target.scrollbackLength();
  target.resize(cols, rows);
  const pulled = scrollbackBefore - target.scrollbackLength();
  if (pulled <= 0) return 0;
  target.writeRaw(`\x1b[${rows};1H${"\n".repeat(pulled)}\x1b[${before.y + 1};${before.x + 1}H`);
  return pulled;
}
