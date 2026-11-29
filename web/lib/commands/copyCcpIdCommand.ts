// 「复制 CCP ID」命令：把当前（或右键指定的）标签的 tabId 复制到剪贴板。
// tabId 就是 MCP message_tab 的稳定地址（跨重启/会话恢复不变），复制出来的是裸 id。
// 从 builtinCommands.ts 拆出（行数棘轮约束）。
import { Hash } from "lucide-react";
import { toastErr, toastOk, toastWarn } from "@/lib/feedback";
import { copyTerminalSelection } from "@/components/panes/terminalClipboard";
import { getErrorMessage } from "@/utils";
import i18n from "@/i18n";
import { resolvePaneTab } from "./resolveTarget";
import type { CommandContext, CommandDescriptor } from "./types";

export const COPY_CCP_ID_COMMAND_ID = "copy-ccp-id";

// 命令标题跨命名空间动态解析，与 registry.ts 同样需要宽松签名。
const translate = i18n.t.bind(i18n) as unknown as (
  key: string,
  options?: Record<string, unknown>,
) => string;

/**
 * 复制目标标签的 tabId。返回复制出去的 id；没有可复制内容或写剪贴板失败时返回 null。
 * 剪贴板走 copyTerminalSelection：Tauri 插件优先，web 模式回落 navigator.clipboard。
 */
export async function copyCcpId(ctx: CommandContext = {}): Promise<string | null> {
  const tabId = resolvePaneTab(ctx)?.tab.id;
  if (!tabId) {
    toastWarn(translate("copyCcpIdEmpty", { ns: "shortcuts" }));
    return null;
  }
  try {
    await copyTerminalSelection(tabId);
  } catch (error) {
    toastErr(translate("copyCcpIdFailed", { ns: "shortcuts", error: getErrorMessage(error) }));
    return null;
  }
  toastOk(translate("copyCcpIdDone", { ns: "shortcuts", id: tabId }));
  return tabId;
}

export function buildCopyCcpIdCommand(): CommandDescriptor {
  return {
    id: COPY_CCP_ID_COMMAND_ID,
    titleKey: COPY_CCP_ID_COMMAND_ID,
    icon: Hash,
    group: "tab",
    // 不设 when：键盘/命令面板触发时即便没有激活标签也要给出提示，而不是静默跳过。
    run: async (ctx) => {
      await copyCcpId(ctx);
    },
  };
}
