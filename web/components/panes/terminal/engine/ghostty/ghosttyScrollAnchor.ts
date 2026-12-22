// ghostty-web 每次 write 都会把视口拽回底部；xterm 的行为是：用户往上翻看历史时，
// 新输出不动视口（停在原来那几行上）。这里在写入前后保存并校正「距底部行数」。
interface ScrollableTerminal {
  viewportY: number;
  wasmTerm?: { getScrollbackLength(): number; isAlternateScreen(): boolean };
}

export function writeKeepingViewport(terminal: object, write: () => void): void {
  const target = terminal as ScrollableTerminal;
  const offset = target.viewportY;
  const wasm = target.wasmTerm;
  if (!wasm || !(offset > 0)) {
    write();
    return;
  }
  const before = wasm.getScrollbackLength();
  target.viewportY = 0; // 让 ghostty-web 认为已在底部，不触发跳转和滚动事件
  try {
    write();
  } finally {
    const after = wasm.getScrollbackLength();
    // 进了备用屏（TUI）就没有历史可看，留在底部；历史被清空时同样夹到 0。
    target.viewportY = wasm.isAlternateScreen() ? 0 : Math.min(after, Math.max(0, offset + after - before));
  }
}
