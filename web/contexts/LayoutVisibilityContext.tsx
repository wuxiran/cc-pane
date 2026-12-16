import { createContext } from "react";

export const LayoutVisibilityContext = createContext<boolean>(true);

/**
 * 子树所属布局的 id（LayoutStage 逐布局提供）。会话归属的格子身份含 layoutId：
 * 跨布局同 tabId + leafId 的副本是不同格子。null = 未知（旧路径），按当前布局优先解析。
 */
export const LayoutIdContext = createContext<string | null>(null);
