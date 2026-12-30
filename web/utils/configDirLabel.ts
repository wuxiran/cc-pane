// 状态栏里显示配置目录用的短写法。

/** 用户主目录换成 `~`。 */
export function homeRelativePath(path: string): string {
  return path.replace(/^(?:\/Users\/[^/]+|\/home\/[^/]+|[A-Za-z]:\\Users\\[^\\]+)(?=[/\\]|$)/, "~");
}

/** 主目录写成 `~`；层级深时只留开头一层和末尾两层（账号名通常在那里）。 */
export function compactConfigDir(path: string): string {
  const short = homeRelativePath(path);
  const separator = short.includes("\\") ? "\\" : "/";
  const parts = short.split(separator);
  if (parts.length <= 4) return short;
  return [...parts.slice(0, 2), "…", ...parts.slice(-2)].join(separator);
}
