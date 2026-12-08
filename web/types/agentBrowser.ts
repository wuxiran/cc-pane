/** Agent 做浏览器任务时优先用的浏览器（只改 core MCP 给 Agent 的说明）。 */
export type AgentBrowser = "builtin" | "ego";

/** ego lite 的 `ego-browser` 命令探测结果；旧后端没有此字段。 */
export interface EgoBrowserStatus {
  installed: boolean;
  version: string | null;
  path?: string | null;
}
