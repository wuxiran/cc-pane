/**
 * 额外账号目录的写法检查，与后端 `services/account_dirs.rs` 的规则一致；后端保存时会再查一遍
 * （这里不知道主目录的真实路径，写成绝对路径的主目录只有后端拦得住）。
 */
export type AccountPathError = "notAbsolute" | "parentDir" | "wildcard" | "tooBroad" | "pointerWildcard";

const ABSOLUTE = /^(~$|~[\\/]|\/|[A-Za-z]:[\\/]|\\\\)/;
/** 根目录或主目录本身。 */
const TOO_BROAD = /^(~|[A-Za-z]:)?([\\/]+\.?)*$/;

function checkPath(path: string): AccountPathError | null {
  if (!ABSOLUTE.test(path)) return "notAbsolute";
  if (path.split(/[\\/]/).includes("..")) return "parentDir";
  return null;
}

export function accountDirError(path: string): AccountPathError | null {
  const error = checkPath(path);
  if (error) return error;
  if (path.split("*").length > 2) return "wildcard";
  return TOO_BROAD.test(path) ? "tooBroad" : null;
}

export function accountPointerError(path: string): AccountPathError | null {
  return checkPath(path) ?? (path.includes("*") ? "pointerWildcard" : null);
}
