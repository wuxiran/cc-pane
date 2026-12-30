// ghostty 引擎的 DOM 输入面：焦点与右键菜单按应用（xterm）的口径收口。
//
// ghostty-web 把整个容器设成 contenteditable，焦点可能落在容器上；应用靠「焦点在隐藏
// textarea 上」判断终端是否聚焦（⌘V 菜单粘贴、快捷键让路）。这里让焦点始终落在 textarea。
// 输入法预编辑、候选窗定位、直接插入的文字（中文标点、听写）由 ghostty-web 自己处理。

export interface GhosttyInputSurfaceOptions {
  root: HTMLElement;
  textarea: HTMLTextAreaElement;
  onCompositionStart(): void;
}

export interface GhosttyInputSurface {
  focus(): void;
  dispose(): void;
}

export function attachGhosttyInputSurface({ root, textarea, onCompositionStart }: GhosttyInputSurfaceOptions): GhosttyInputSurface {
  const listeners = new AbortController();
  const { signal } = listeners;
  for (const name of ["contenteditable", "role", "aria-label", "aria-multiline"]) root.removeAttribute(name);
  root.tabIndex = -1;

  const focus = () => textarea.focus({ preventScroll: true });
  root.addEventListener("focus", focus, { signal });
  textarea.addEventListener("compositionstart", onCompositionStart, { signal });

  // ghostty-web 在 canvas 上借 textarea 弹系统菜单（会移动 textarea 并抢焦点），而应用有自己的
  // 右键菜单。不让事件到达 canvas，改从根容器重新派发给应用。
  root.addEventListener("contextmenu", (event) => {
    if (event.target === root) return;
    event.stopPropagation();
    const forwarded = new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
      composed: true,
      button: event.button,
      buttons: event.buttons,
      clientX: event.clientX,
      clientY: event.clientY,
      screenX: event.screenX,
      screenY: event.screenY,
      ctrlKey: event.ctrlKey,
      shiftKey: event.shiftKey,
      altKey: event.altKey,
      metaKey: event.metaKey,
    });
    if (!root.dispatchEvent(forwarded)) event.preventDefault();
  }, { signal, capture: true });

  return { focus, dispose: () => listeners.abort() };
}
