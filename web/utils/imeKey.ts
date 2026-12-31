// 按键是不是输入法组字的一部分（选字、上屏、取消组字）。这类按键不能当成发送、关闭或停止。
//
// 只看 isComposing 不够：WebKit 选字那一下的 keydown 常常已经是 isComposing=false、keyCode=229，
// 甚至 key 报成 Enter / Escape；compositionend 之后同一帧里的按键也要放过。
import type { KeyboardEvent as ReactKeyboardEvent } from "react";

const IME_KEY_CODE = 229;

/** 正在组字（或刚结束、还在同一帧里）的输入框。只拦它自己的按键，别处不受影响。 */
let composingTarget: EventTarget | null = null;

if (typeof document !== "undefined") {
  document.addEventListener("compositionstart", (event) => { composingTarget = event.target; }, true);
  document.addEventListener("compositionend", (event) => {
    const ended = event.target;
    setTimeout(() => { if (composingTarget === ended) composingTarget = null; }, 0);
  }, true);
  // 组字没有正常收尾（焦点被拿走）时不留标记，否则这个输入框之后的按键都会被当成组字。
  document.addEventListener("focusout", (event) => { if (composingTarget === event.target) composingTarget = null; }, true);
}

export function isImeKeyEvent(event: KeyboardEvent | ReactKeyboardEvent): boolean {
  const native = "nativeEvent" in event ? event.nativeEvent : event;
  return native.isComposing || native.keyCode === IME_KEY_CODE
    || (composingTarget !== null && composingTarget === native.target);
}
