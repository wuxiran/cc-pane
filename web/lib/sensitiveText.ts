// 「设置 → 隐私 → 截图隐藏账号」的打码规则（纯逻辑，无 React）。
//
// 打码发生在渲染之前：被遮的原文根本不进 DOM，悬停（title / tooltip）、选中复制、读屏都拿不到。
// 不用 CSS 模糊——模糊只是视觉效果，复制和 DOM 里仍是原文。
// 编辑表单里的输入框不走这里（正在编辑的账号得看得见）。

/** 打码占位。固定长度，不泄露原文长度。 */
export const SENSITIVE_MASK = "••••••";

/**
 * - `text`：账号名、邮箱等整段身份信息，整段换成占位。
 * - `url`：中转地址，只遮域名（含端口），保留协议与路径，方便看出是哪类接口。
 * - `member`：Magpie 成员 `账号/模型`，只遮斜杠前的账号部分；没有斜杠的是模型名，原样保留。
 */
export type SensitiveKind = "text" | "url" | "member";

function maskUrl(value: string): string {
  const match = /^([a-z][a-z0-9+.-]*:\/\/)([^/?#]*)(.*)$/i.exec(value.trim());
  if (!match) return SENSITIVE_MASK;
  const [, scheme, authority, rest] = match;
  if (!authority) return SENSITIVE_MASK;
  return `${scheme}${SENSITIVE_MASK}${rest}`;
}

function maskMember(value: string): string {
  const slash = value.indexOf("/");
  if (slash <= 0) return value;
  return `${SENSITIVE_MASK}${value.slice(slash)}`;
}

/**
 * 把一段敏感文本换成占位。空值原样返回空串（没东西可遮，也不该凭空冒出占位）。
 * `ordinal` 用在下拉选项里：全遮成一样就没法选了，带个序号区分（序号不暴露身份）。
 */
export function maskSensitive(
  value: string | null | undefined,
  kind: SensitiveKind = "text",
  ordinal?: number,
): string {
  if (!value) return "";
  if (kind === "url") return maskUrl(value);
  if (kind === "member") return maskMember(value);
  return ordinal === undefined ? SENSITIVE_MASK : `${SENSITIVE_MASK} ${ordinal}`;
}

/** 看起来像 URL 的值（环境变量预览里按值判断要不要遮域名）。 */
export function looksLikeUrl(value: string): boolean {
  return /^[a-z][a-z0-9+.-]*:\/\/[^/?#\s]+/i.test(value.trim());
}

/** 账号名打码的开关参数：false / undefined = 不遮；对象 = 遮，可带序号。 */
export type SensitiveHide = false | undefined | { ordinal?: number };
