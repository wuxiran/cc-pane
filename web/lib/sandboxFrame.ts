// 展示模型生成内容的 iframe 共用的沙箱约束（AI 面板 + Agent Chat 内嵌预览）。
const THEME_TOKENS = [
  "--app-content",
  "--app-panel-bg",
  "--app-text-primary",
  "--app-text-secondary",
  "--app-text-tertiary",
  "--app-border",
  "--app-accent",
  "--app-status-success",
  "--app-status-warning",
  "--app-status-danger",
] as const;

/** 不给 same-origin / 弹窗 / 表单 / 下载 / 顶层跳转。 */
export const SANDBOX_FRAME_PERMISSIONS = "allow-scripts";

/** 全部网络默认拒绝，只留内嵌样式与 data: 图片；脚本来源由调用方给。 */
export function sandboxFrameCsp(scriptSrc: string): string {
  return `default-src 'none'; img-src data:; style-src 'unsafe-inline'; script-src ${scriptSrc}; connect-src 'none'; font-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; form-action 'none'; base-uri 'none'`;
}

/** 当前主题的 token 声明串，拼进 iframe 的 `:root{}`。 */
export function sandboxFrameThemeCss(): string {
  const styles = getComputedStyle(document.documentElement);
  return THEME_TOKENS
    .map((token) => `${token}:${styles.getPropertyValue(token).trim()};`)
    .join("");
}
