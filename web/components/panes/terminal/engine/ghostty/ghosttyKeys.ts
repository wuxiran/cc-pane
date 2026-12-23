// ghostty-web 0.4.0 的按键编码与 xterm 不一致的部分，在这里按 xterm 口径补齐：
//   - 只按 Shift 时它丢掉修饰键（Shift+Tab 变成 Tab、Shift+Home 变成 Home）；
//   - Ctrl+Enter / Ctrl+[ 等发出 modifyOtherKeys / CSI u 序列，而应用没有协商过这些协议，
//     程序会当成乱码（vim 的 Ctrl+[ 不再是 Esc）；
//   - Home / End 不看应用光标模式；macOS 上 Option 组字（å、“）整个丢失。
// 返回 null = 与 xterm 一致，交还给 ghostty-web；"" = 吞掉不发。

export interface GhosttyKeyContext {
  applicationCursor: boolean;
  isMac: boolean;
}

type KeyLike = Pick<
  KeyboardEvent,
  "key" | "keyCode" | "shiftKey" | "ctrlKey" | "altKey" | "metaKey"
>;

const FUNCTION_LETTERS: Readonly<Record<string, string>> = { F1: "P", F2: "Q", F3: "R", F4: "S" };
const TILDE_CODES: Readonly<Record<string, number>> = {
  Insert: 2, Delete: 3, F5: 15, F6: 17, F7: 18, F8: 19, F9: 20, F10: 21, F11: 23, F12: 24,
};
const CTRL_PUNCTUATION: Readonly<Record<string, string>> = { "[": "\x1b", "\\": "\x1c", "]": "\x1d" };
const CTRL_SHIFT_PUNCTUATION: Readonly<Record<string, string>> = { "@": "\x00", "^": "\x1e", _: "\x1f" };

/** macOS 的 Option 组字：按出来的字符原样输入（xterm macOptionIsMeta=false）。空格键除外。 */
function isMacOptionText(event: KeyLike, isMac: boolean): boolean {
  return isMac && event.altKey && !event.ctrlKey && event.key.length === 1 && event.keyCode > 47;
}

export function encodeXtermCompatibleKey(event: KeyLike, context: GhosttyKeyContext): string | null {
  const { key, shiftKey, ctrlKey, altKey } = event;
  if (event.metaKey) return null;
  if (isMacOptionText(event, context.isMac)) return key;

  const modifier = 1 + (shiftKey ? 1 : 0) + (altKey ? 2 : 0) + (ctrlKey ? 4 : 0);
  switch (key) {
    case "Tab":
      return shiftKey ? "\x1b[Z" : "\t";
    case "Enter":
      return altKey ? "\x1b\r" : "\r";
    case "Escape":
      return altKey ? "\x1b\x1b" : "\x1b";
    case "Home":
    case "End": {
      const final = key === "Home" ? "H" : "F";
      if (modifier > 1) return `\x1b[1;${modifier}${final}`;
      return context.applicationCursor ? `\x1bO${final}` : `\x1b[${final}`;
    }
  }
  if (modifier > 1 && FUNCTION_LETTERS[key]) return `\x1b[1;${modifier}${FUNCTION_LETTERS[key]}`;
  if (modifier > 1 && TILDE_CODES[key]) return `\x1b[${TILDE_CODES[key]};${modifier}~`;

  if (ctrlKey && !altKey && key.length === 1) {
    if (shiftKey) return CTRL_SHIFT_PUNCTUATION[key] ?? "";
    return CTRL_PUNCTUATION[key] ?? null;
  }
  return null;
}

/** Shift+PageUp / PageDown 翻本地历史（xterm 行为），不发给程序。返回翻页方向。 */
export function localScrollDirection(event: KeyLike): -1 | 0 | 1 {
  if (!event.shiftKey || event.ctrlKey || event.altKey || event.metaKey) return 0;
  if (event.key === "PageUp") return -1;
  return event.key === "PageDown" ? 1 : 0;
}
