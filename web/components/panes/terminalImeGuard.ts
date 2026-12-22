import type { TerminalEngine } from "./terminal/engine/types";
import { summarizeTerminalInputData, type TerminalInputTraceLogger } from "./terminalInputTrace";

const SELECTION_SPACE_SUPPRESS_MS = 250;
const SELECTION_SPACE_FOLLOWUP_SUPPRESS_MS = 100;
const SKIPPED_COMPOSITION_KEYDOWN_MS = 1000;

type TerminalInputTarget = Pick<TerminalEngine, "input">;

interface TerminalImeGuardOptions {
  textarea: HTMLTextAreaElement;
  terminal: TerminalInputTarget;
  enabled?: boolean;
  logger?: TerminalInputTraceLogger;
  now?: () => number;
}

export interface TerminalImeGuardController {
  dispose: () => void;
  handleKeyEvent: (event: KeyboardEvent) => boolean;
  clearNativeEditState: (reason?: string) => void;
}

export function isLinuxWebKitImeEnvironment(
  platform = typeof navigator === "undefined" ? "" : navigator.platform,
  userAgent = typeof navigator === "undefined" ? "" : navigator.userAgent,
): boolean {
  return (
    /Linux/i.test(platform) &&
    /AppleWebKit/i.test(userAgent) &&
    !/(Chrome|Chromium|CriOS|Edg|Firefox)/i.test(userAgent)
  );
}

function isInsertFromComposition(event: InputEvent): boolean {
  return event.inputType === "insertFromComposition" && Boolean(event.data);
}

function isSpaceKey(event: KeyboardEvent): boolean {
  return event.key === " " || event.key === "Spacebar";
}

function isSpaceText(data: string | null): boolean {
  return data === " " || data === "\u00a0";
}

function hasTrailingSelectionSpace(data: string, textareaValue: string): boolean {
  if (!data || !textareaValue) return false;
  const trimmed = textareaValue.replace(/[ \u00a0]+$/u, "");
  return trimmed.length < textareaValue.length && trimmed.endsWith(data);
}

function isImeProcessKey(event: KeyboardEvent): boolean {
  return event.keyCode === 229 || event.key === "Unidentified";
}

function stopEvent(event: Event): void {
  event.preventDefault();
  event.stopPropagation();
  event.stopImmediatePropagation();
}

function clearTextarea(textarea: HTMLTextAreaElement): void {
  textarea.value = "";
  try {
    textarea.setSelectionRange(0, 0);
  } catch {
    // Hidden xterm helper textarea may reject selection changes on some WebViews.
  }
}

// Reasons where wiping the document selection would destroy the very thing the
// caller just handed to the clipboard. On Linux WebKit an async clipboard write
// is not necessarily committed to the X11/Wayland selection by the time the
// promise resolves, so removeAllRanges() right after a copy loses it. The
// hidden textarea is still cleared — only the document selection is preserved.
// See docs/27-linux-clipboard-fix.md (follow-up to 5089593).
const SELECTION_PRESERVING_REASONS = new Set(["copy-selection"]);

function clearDocumentSelection(textarea: HTMLTextAreaElement): void {
  try {
    textarea.ownerDocument.getSelection()?.removeAllRanges();
  } catch {
    // Some WebViews can reject selection changes while native edit menus are open.
  }
}

function eventPayload(event: InputEvent | CompositionEvent | KeyboardEvent, textarea: HTMLTextAreaElement): Record<string, unknown> {
  const inputEvent = event instanceof InputEvent ? event : null;
  const compositionEvent = event instanceof CompositionEvent ? event : null;
  const keyboardEvent = event instanceof KeyboardEvent ? event : null;
  return {
    type: event.type,
    inputType: inputEvent?.inputType,
    key: keyboardEvent?.key,
    keyCode: keyboardEvent?.keyCode,
    data: summarizeTerminalInputData(inputEvent?.data ?? compositionEvent?.data),
    isComposing: inputEvent?.isComposing ?? keyboardEvent?.isComposing,
    textarea: {
      value: summarizeTerminalInputData(textarea.value),
      valueLength: textarea.value.length,
      selectionStart: textarea.selectionStart,
      selectionEnd: textarea.selectionEnd,
    },
  };
}

function noopController(clearNativeEditState: TerminalImeGuardController["clearNativeEditState"]): TerminalImeGuardController {
  return {
    dispose: () => {},
    handleKeyEvent: () => true,
    clearNativeEditState,
  };
}

export function attachTerminalImeGuard(options: TerminalImeGuardOptions): TerminalImeGuardController {
  const { textarea, terminal } = options;
  const now = options.now ?? (() => performance.now());
  const log = (event: string, payload: Record<string, unknown> = {}) => {
    options.logger?.(`ime-guard.${event}`, payload);
  };

  // When the guard is disabled (non Linux-WebKit, e.g. Windows WebView2 / macOS),
  // clearNativeEditState must be a true no-op. Clearing the hidden textarea value +
  // document selection during paste/copy corrupts the WebView2 IME session (paste
  // kills the IME and the next keystroke gets swallowed). The destructive clearing
  // is only needed for the Linux WebKit IME workaround (the enabled branch below).
  if (!options.enabled) return noopController(() => {});

  const cleanups: Array<() => void> = [];
  let sawCompositionStart = false;
  let handledMalformedComposition = false;
  let handledSkippedKeydownText = false;
  let skippedCompositionKeydownUntil = 0;
  let suppressSelectionSpaceUntil = 0;
  const handledEvents = new WeakSet<Event>();

  const clearNativeEditState = (reason = "manual") => {
    const preserveDocumentSelection = SELECTION_PRESERVING_REASONS.has(reason);
    // 清 DOM 状态之外必须同步重置 guard 的组合态：WebKitGTK + Fcitx 在粘贴打断
    // 组合后可能永远不发 compositionend，残留的 composing 标志会吞掉后续所有
    // insertFromComposition 中文输入，直到窗口失焦重建 IME 上下文（issue #41）。
    const hadCompositionState =
      sawCompositionStart ||
      handledMalformedComposition ||
      handledSkippedKeydownText ||
      skippedCompositionKeydownUntil > 0 ||
      suppressSelectionSpaceUntil > 0;
    sawCompositionStart = false;
    handledMalformedComposition = false;
    handledSkippedKeydownText = false;
    skippedCompositionKeydownUntil = 0;
    suppressSelectionSpaceUntil = 0;
    clearTextarea(textarea);
    if (!preserveDocumentSelection) {
      clearDocumentSelection(textarea);
    }
    log("native-edit-state.cleared", {
      reason,
      preserveDocumentSelection,
      hadCompositionState,
      textarea: {
        valueLength: textarea.value.length,
        selectionStart: textarea.selectionStart,
        selectionEnd: textarea.selectionEnd,
      },
    });
  };

  const addListener = <K extends keyof HTMLElementEventMap>(
    type: K,
    handler: (event: HTMLElementEventMap[K]) => void,
  ) => {
    const wrapped = (event: Event) => {
      if (event.target !== textarea || handledEvents.has(event)) return;
      handledEvents.add(event);
      handler(event as HTMLElementEventMap[K]);
    };

    // The document capture listener runs before xterm's target capture listener.
    // Keep the target listener too, so detached textarea tests and unusual DOM paths
    // still exercise the same guard logic.
    const ownerDocument = textarea.ownerDocument;
    ownerDocument.addEventListener(type, wrapped, true);
    textarea.addEventListener(type, wrapped, true);
    cleanups.push(() => ownerDocument.removeEventListener(type, wrapped, true));
    cleanups.push(() => textarea.removeEventListener(type, wrapped, true));
  };

  const shouldSuppressSelectionSpace = () => suppressSelectionSpaceUntil > 0 && now() <= suppressSelectionSpaceUntil;
  const hasFreshSkippedCompositionKeydown = () => now() <= skippedCompositionKeydownUntil;

  const markMalformedCompositionHandled = (event: InputEvent, source: "beforeinput" | "input") => {
    const data = event.data ?? "";
    const shouldSuppressSelectionSpaceAfterForward = hasTrailingSelectionSpace(data, textarea.value);
    handledMalformedComposition = true;
    handledSkippedKeydownText = false;
    skippedCompositionKeydownUntil = 0;
    suppressSelectionSpaceUntil = shouldSuppressSelectionSpaceAfterForward
      ? now() + SELECTION_SPACE_SUPPRESS_MS
      : 0;
    stopEvent(event);
    terminal.input(data, true);
    clearTextarea(textarea);
    log("malformed-composition.forwarded", {
      source,
      forwarded: summarizeTerminalInputData(data),
      shouldSuppressSelectionSpaceAfterForward,
      suppressSelectionSpaceUntil,
      event: eventPayload(event, textarea),
    });
  };

  const markSkippedKeydownTextHandled = (event: InputEvent, source: "beforeinput" | "input") => {
    const data = event.data ?? "";
    handledSkippedKeydownText = true;
    skippedCompositionKeydownUntil = 0;
    stopEvent(event);
    terminal.input(data, true);
    clearTextarea(textarea);
    log("skipped-keydown-text.forwarded", {
      source,
      forwarded: summarizeTerminalInputData(data),
      event: eventPayload(event, textarea),
    });
  };

  const maybeSuppressSelectionSpaceInput = (event: InputEvent, source: "beforeinput" | "input"): boolean => {
    if (
      event.inputType !== "insertText" ||
      !isSpaceText(event.data) ||
      !shouldSuppressSelectionSpace()
    ) {
      return false;
    }

    stopEvent(event);
    clearTextarea(textarea);
    suppressSelectionSpaceUntil = 0;
    log("selection-space.suppressed", {
      source,
      event: eventPayload(event, textarea),
    });
    return true;
  };

  addListener("compositionstart", (event) => {
    sawCompositionStart = true;
    handledMalformedComposition = false;
    handledSkippedKeydownText = false;
    skippedCompositionKeydownUntil = 0;
    log("compositionstart", eventPayload(event as CompositionEvent, textarea));
  });

  addListener("beforeinput", (event) => {
    const inputEvent = event as InputEvent;
    if (maybeSuppressSelectionSpaceInput(inputEvent, "beforeinput")) return;

    if (
      hasFreshSkippedCompositionKeydown() &&
      inputEvent.inputType === "insertText" &&
      Boolean(inputEvent.data)
    ) {
      markSkippedKeydownTextHandled(inputEvent, "beforeinput");
      return;
    }

    if (!sawCompositionStart && isInsertFromComposition(inputEvent)) {
      markMalformedCompositionHandled(inputEvent, "beforeinput");
    }
  });

  addListener("input", (event) => {
    const inputEvent = event as InputEvent;
    if (maybeSuppressSelectionSpaceInput(inputEvent, "input")) return;

    if (handledSkippedKeydownText && inputEvent.inputType === "insertText") {
      stopEvent(inputEvent);
      clearTextarea(textarea);
      log("skipped-keydown-text.input-cleared", eventPayload(inputEvent, textarea));
      return;
    }

    if (handledMalformedComposition && inputEvent.inputType === "insertFromComposition") {
      stopEvent(inputEvent);
      clearTextarea(textarea);
      log("malformed-composition.input-cleared", eventPayload(inputEvent, textarea));
      return;
    }

    if (!sawCompositionStart && isInsertFromComposition(inputEvent)) {
      markMalformedCompositionHandled(inputEvent, "input");
    }
  });

  addListener("compositionend", (event) => {
    if (handledMalformedComposition) {
      stopEvent(event);
      clearTextarea(textarea);
      log("compositionend.suppressed", eventPayload(event as CompositionEvent, textarea));
    }
    sawCompositionStart = false;
    handledMalformedComposition = false;
    handledSkippedKeydownText = false;
    skippedCompositionKeydownUntil = 0;
  });

  log("enabled", {
    platform: typeof navigator === "undefined" ? "" : navigator.platform,
    userAgent: typeof navigator === "undefined" ? "" : navigator.userAgent,
  });

  return {
    dispose: () => {
      while (cleanups.length > 0) {
        cleanups.pop()?.();
      }
      log("disposed", {});
    },
    handleKeyEvent: (event: KeyboardEvent) => {
      if (
        event.type === "keydown" &&
        !sawCompositionStart &&
        isImeProcessKey(event) &&
        textarea.value.length > 0
      ) {
        skippedCompositionKeydownUntil = now() + SKIPPED_COMPOSITION_KEYDOWN_MS;
        log("composition-keydown.skipped", {
          skippedCompositionKeydownUntil,
          event: eventPayload(event, textarea),
        });
        return false;
      }

      if (
        (event.type === "keydown" || event.type === "keypress") &&
        isSpaceKey(event) &&
        shouldSuppressSelectionSpace()
      ) {
        stopEvent(event);
        clearTextarea(textarea);
        suppressSelectionSpaceUntil = now() + SELECTION_SPACE_FOLLOWUP_SUPPRESS_MS;
        log("selection-space.key-suppressed", eventPayload(event, textarea));
        return false;
      }
      return true;
    },
    clearNativeEditState,
  };
}
