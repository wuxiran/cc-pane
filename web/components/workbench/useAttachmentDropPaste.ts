// 工作台里两个输入框（新建任务的「第一句话」、详情面板底部的输入框）共用的拖放 / 粘贴接线，
// 保证两处行为一致：
// - 系统文件拖放（Tauri 给绝对路径）：落在 host 里就交给 onPaths。DOM 的 drop 事件拿不到路径。
// - 文字拖放（选中的文字拖进来）：插到光标处。
// - 粘贴：先问后端剪贴板里有没有文件（Finder / 资源管理器复制的文件）——必须排在位图前面，
//   因为 macOS 复制文件时剪贴板里还带着文件图标的位图，先看位图就会把图标当成截图贴进来；
//   没有文件再看截图位图（落盘后给路径）；纯文字照常粘贴。
// - 桌面端的 ⌘V / Ctrl+V：不指望 WebView 的原生粘贴（macOS 上 ⌘V 可能被原生层接走、
//   网页 paste 事件根本不来），在输入框上直接拦下，自己按「文件 → 位图 → 文字」读系统剪贴板；
//   原生层转发来的菜单粘贴（INPUT_APP_MENU_PASTE_EVENT）走同一条路。
import { useCallback, useEffect, useRef, useState, type ClipboardEvent, type RefObject } from "react";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { resolveTerminalPastePayload } from "@/components/panes/terminalClipboard";
import { isTerminalPasteShortcut } from "@/components/panes/terminalKeyboard";
import { IS_MAC } from "@/components/panes/terminalViewHelpers";
import { CLIPBOARD_INPUT_ATTR, INPUT_APP_MENU_PASTE_EVENT } from "@/utils/appMenuPaste";
import { isDropInsideTerminalHost } from "@/components/panes/terminalDrop";
import { isTauriRuntime } from "@/services/runtime";

export interface AttachmentDropPasteOptions {
  /** 拖放命中区域（整个弹窗 / 面板），不只是输入框本身。 */
  hostRef: RefObject<HTMLElement | null>;
  /** 文件 / 图片路径（绝对路径）。 */
  onPaths: (paths: string[]) => void;
  /** 拖进来或从剪贴板兜底读到的文字，插到光标处。 */
  insertText: (text: string) => void;
  /** 宿主挂载后才为 true（弹窗打开）；变化时重新接线。 */
  enabled?: boolean;
  /** 焦点在 host 里任何地方（不只是输入框）时粘贴也接住。别的输入框里的粘贴不管。 */
  pasteAnywhere?: boolean;
  /** 输入框本身：桌面端在它上面接管 ⌘V / Ctrl+V 和菜单粘贴。 */
  inputRef?: RefObject<HTMLTextAreaElement | null>;
}

export interface AttachmentDropPasteApi {
  /** 系统文件拖放正悬停在 host 上（用于高亮）。 */
  dragActive: boolean;
  onPaste: (event: ClipboardEvent<HTMLTextAreaElement>) => void;
}

function plainTextOnly(dataTransfer: DataTransfer | null | undefined): boolean {
  if (!dataTransfer) return false;
  const types = Array.from(dataTransfer.types ?? []);
  return types.includes("text/plain") && !types.includes("Files");
}

/** 读系统剪贴板：复制的文件 → 截图位图 → 文字。 */
function pasteFromSystemWith(
  data: DataTransfer | null,
  onPaths: (paths: string[]) => void,
  insertText: (text: string) => void,
): void {
  void resolveTerminalPastePayload(data)
    .then((payload) => {
      if (payload.kind === "file") onPaths(payload.filePaths);
      else if (payload.kind === "image") onPaths([payload.filePath]);
      else if (payload.kind === "text") insertText(payload.text);
    })
    .catch(() => {});
}

export function useAttachmentDropPaste({
  hostRef,
  onPaths,
  insertText,
  enabled = true,
  pasteAnywhere = false,
  inputRef,
}: AttachmentDropPasteOptions): AttachmentDropPasteApi {
  const [dragActive, setDragActive] = useState(false);
  // 回调走 ref：监听只在 host 变化时重挂，不跟着每次渲染重注册（Tauri 的注册是异步的）。
  const onPathsRef = useRef(onPaths);
  const insertTextRef = useRef(insertText);
  onPathsRef.current = onPaths;
  insertTextRef.current = insertText;
  // host 可能晚于本组件挂载（弹窗内容在 portal 里、打开后下一次提交才出现）：
  // 每次渲染后看一眼 ref，元素变了再重挂 DOM 监听。用 passive effect：它在整次提交（含父组件的 ref）
  // 都挂好之后才跑，layout effect 跑的时候父组件的 ref 可能还是 null。
  const [host, setHost] = useState<HTMLElement | null>(null);
  const [input, setInput] = useState<HTMLTextAreaElement | null>(null);
  useEffect(() => {
    if (hostRef.current !== host) setHost(hostRef.current);
    const nextInput = inputRef?.current ?? null;
    if (nextInput !== input) setInput(nextInput);
  });

  useEffect(() => {
    if (!enabled || !isTauriRuntime()) return;
    let disposed = false;
    let unlisten: (() => void) | null = null;
    try {
      void getCurrentWebview()
        .onDragDropEvent((event) => {
          const payload = event.payload;
          const host = hostRef.current;
          if (disposed || !host) return;
          if (payload.type === "enter" || payload.type === "over") {
            setDragActive(isDropInsideTerminalHost(host, payload.position));
            return;
          }
          setDragActive(false);
          if (payload.type !== "drop" || payload.paths.length === 0) return;
          if (!isDropInsideTerminalHost(host, payload.position)) return;
          onPathsRef.current(payload.paths.filter((path) => path.length > 0));
        })
        .then((stop) => {
          if (disposed) stop();
          else unlisten = stop;
        })
        .catch(() => {});
    } catch {
      // 没有 webview（浏览器 / 测试环境）：只剩 DOM 拖放。
    }
    return () => {
      disposed = true;
      unlisten?.();
      setDragActive(false);
    };
  }, [enabled, hostRef]);

  useEffect(() => {
    if (!enabled || !host) return;
    const over = (event: DragEvent) => {
      // 文件也要 preventDefault：否则浏览器模式下会把文件当页面打开。
      event.preventDefault();
    };
    const drop = (event: DragEvent) => {
      event.preventDefault();
      if (!plainTextOnly(event.dataTransfer)) return;
      const text = event.dataTransfer?.getData("text/plain") ?? "";
      if (text) insertTextRef.current(text);
    };
    host.addEventListener("dragover", over);
    host.addEventListener("drop", drop);
    return () => {
      host.removeEventListener("dragover", over);
      host.removeEventListener("drop", drop);
    };
  }, [enabled, host]);

  const pasteFromSystem = (data: DataTransfer | null) =>
    pasteFromSystemWith(data, (paths) => onPathsRef.current(paths), (text) => insertTextRef.current(text));

  // 桌面端：⌘V（Windows / Linux 是 Ctrl+V）在输入框上直接接管；原生层转发来的菜单粘贴同样处理。
  useEffect(() => {
    if (!enabled || !input || !isTauriRuntime()) return;
    const keydown = (event: KeyboardEvent) => {
      if (event.isComposing || !isTerminalPasteShortcut(event, IS_MAC)) return;
      event.preventDefault();
      event.stopPropagation();
      pasteFromSystemWith(null, (paths) => onPathsRef.current(paths), (text) => insertTextRef.current(text));
    };
    const menuPaste = () =>
      pasteFromSystemWith(null, (paths) => onPathsRef.current(paths), (text) => insertTextRef.current(text));
    input.setAttribute(CLIPBOARD_INPUT_ATTR, "true");
    input.addEventListener("keydown", keydown);
    input.addEventListener(INPUT_APP_MENU_PASTE_EVENT, menuPaste);
    return () => {
      input.removeAttribute(CLIPBOARD_INPUT_ATTR);
      input.removeEventListener("keydown", keydown);
      input.removeEventListener(INPUT_APP_MENU_PASTE_EVENT, menuPaste);
    };
  }, [enabled, input]);

  /** 自己处理就返回 true（调用方要 preventDefault）；纯文字且 `textInPlace` 时交给默认粘贴。 */
  const handleClipboard = useCallback((data: DataTransfer | null, textInPlace: boolean): boolean => {
    const types = Array.from(data?.types ?? []);
    const hasFiles = types.includes("Files") || Array.from(data?.items ?? []).some((item) => item.kind === "file");
    const plain = data?.getData("text/plain") ?? "";
    // 纯文字：在输入框里浏览器默认粘贴就对；在面板别处就插进输入框。
    // 带文件 / 位图，或文字为空（可能是复制的文件）才去问剪贴板。
    if (!hasFiles && plain.length > 0) {
      if (textInPlace) return false;
      insertTextRef.current(plain);
      return true;
    }
    pasteFromSystem(data);
    return true;
  }, []);

  const onPaste = useCallback((event: ClipboardEvent<HTMLTextAreaElement>) => {
    if (handleClipboard(event.clipboardData, true)) event.preventDefault();
  }, [handleClipboard]);

  useEffect(() => {
    if (!enabled || !pasteAnywhere || !host) return;
    const paste = (event: globalThis.ClipboardEvent) => {
      const target = event.target as HTMLElement | null;
      // 输入框（含我们自己的 textarea，它有 React 的 onPaste）里的粘贴不重复处理。
      if (event.defaultPrevented || target?.closest("input,textarea,[contenteditable=true]")) return;
      if (handleClipboard(event.clipboardData, false)) event.preventDefault();
    };
    host.addEventListener("paste", paste);
    return () => host.removeEventListener("paste", paste);
  }, [enabled, pasteAnywhere, host, handleClipboard]);

  return { dragActive, onPaste };
}

/** 在 textarea 光标处插入文字（受控组件：通过 setter 改值）。 */
export function insertAtCursor(
  element: HTMLTextAreaElement | null,
  setValue: (update: (previous: string) => string) => void,
  text: string,
): void {
  setValue((previous) => {
    const start = element?.selectionStart ?? previous.length;
    const end = element?.selectionEnd ?? start;
    return previous.slice(0, start) + text + previous.slice(end);
  });
  element?.focus();
}
