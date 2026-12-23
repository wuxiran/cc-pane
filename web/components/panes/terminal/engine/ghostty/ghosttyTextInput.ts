// ghostty 引擎的文字输入面。
//
// ghostty-web 把整个容器设成 contenteditable 并把焦点放在容器上：输入法的候选窗和正在拼的字
// 出现在容器左上角；不经过组字直接插入的文字（中文标点、听写、表情面板）被它的
// beforeinput 拦截丢掉；应用也认不出焦点在终端里（⌘V 菜单粘贴、快捷键让路都依赖它）。
// 这里改成和 xterm 一样：焦点始终在隐藏 textarea 上，textarea 跟着光标走，拼音显示在光标处。
//
// 键盘与 compositionend 仍由 ghostty-web 挂在容器上的监听处理（事件从 textarea 冒泡上去），
// 本模块只补上它不管的部分：定位、预编辑显示、非组字的直接插入。

export interface GhosttyTextInputOptions {
  root: HTMLElement;
  textarea: HTMLTextAreaElement;
  /** 字格尺寸（CSS 像素）；未就绪时返回 null。 */
  getCell(): { width: number; height: number } | null;
  /** 光标在可视区的位置（列、行）。 */
  getCursor(): { x: number; y: number };
  getStyle(): { fontSize: number; fontFamily: string; background: string; foreground: string };
  send(text: string): void;
  onCompositionStart?(): void;
}

export interface GhosttyTextInput {
  focus(): void;
  /** 光标可能移动后调用；没有焦点时不做任何事。 */
  sync(): void;
  dispose(): void;
}

const COMPOSITION_INPUT_TYPES = new Set(["insertCompositionText", "insertFromComposition", "deleteCompositionText"]);

export function attachGhosttyTextInput(options: GhosttyTextInputOptions): GhosttyTextInput {
  const { root, textarea } = options;
  const listeners = new AbortController();
  const { signal } = listeners;
  let composing = false;

  for (const name of ["contenteditable", "role", "aria-label", "aria-multiline"]) root.removeAttribute(name);
  root.tabIndex = -1;

  const preedit = document.createElement("div");
  preedit.className = "cc-ghostty-preedit";
  preedit.setAttribute("aria-hidden", "true");
  preedit.style.cssText =
    "position:absolute;display:none;white-space:pre;text-decoration:underline;pointer-events:none;z-index:5";
  root.appendChild(preedit);

  const place = () => {
    const cell = options.getCell();
    if (!cell) return;
    const { fontSize, fontFamily, background, foreground } = options.getStyle();
    const cursor = options.getCursor();
    const font = { fontSize: `${fontSize}px`, fontFamily, lineHeight: `${cell.height}px`, height: `${cell.height}px` };
    Object.assign(preedit.style, font, { background, color: foreground });
    const preeditWidth = composing ? preedit.offsetWidth : 0;
    // 靠近右边界时整体左移，拼音和候选窗都不出界。
    const left = Math.max(0, Math.min(cursor.x * cell.width, root.clientWidth - Math.max(preeditWidth, cell.width)));
    const top = Math.max(0, Math.min(cursor.y * cell.height, root.clientHeight - cell.height));
    const position = { left: `${left}px`, top: `${top}px` };
    Object.assign(preedit.style, position);
    // 每次写全：ghostty-web 的复制兜底会把这个 textarea 挪到屏幕外。
    Object.assign(textarea.style, font, position, {
      position: "absolute",
      width: `${Math.max(preeditWidth, cell.width)}px`,
      opacity: "0",
      clipPath: "none",
      pointerEvents: "none",
      zIndex: "0",
      outline: "none",
    });
  };

  const hidePreedit = () => {
    composing = false;
    preedit.textContent = "";
    preedit.style.display = "none";
  };

  const focus = () => textarea.focus({ preventScroll: true });

  // 选区管理器等处会把焦点放到容器上，转交给 textarea。
  root.addEventListener("focus", focus, { signal });
  textarea.addEventListener("focus", place, { signal });
  textarea.addEventListener("blur", hidePreedit, { signal });
  // 容器上有一个无条件 preventDefault 的 beforeinput 监听，不能让它看到。
  textarea.addEventListener("beforeinput", (event) => event.stopPropagation(), { signal });

  textarea.addEventListener("compositionstart", () => {
    composing = true;
    options.onCompositionStart?.();
    place();
  }, { signal });
  textarea.addEventListener("compositionupdate", (event) => {
    preedit.textContent = event.data;
    preedit.style.display = event.data ? "block" : "none";
    place();
  }, { signal });
  textarea.addEventListener("compositionend", () => {
    hidePreedit();
    // 浏览器可能在 compositionend 之后才把文字写进 textarea，等这一轮事件结束再清。
    setTimeout(() => {
      if (!composing) textarea.value = "";
    }, 0);
  }, { signal });
  textarea.addEventListener("input", (event) => {
    const { data, inputType, isComposing } = event as InputEvent;
    if (composing || isComposing || COMPOSITION_INPUT_TYPES.has(inputType)) return;
    textarea.value = "";
    if (data) options.send(data);
  }, { signal });

  return {
    focus,
    sync: () => {
      if (composing || root.ownerDocument.activeElement === textarea) place();
    },
    dispose: () => {
      listeners.abort();
      preedit.remove();
    },
  };
}
