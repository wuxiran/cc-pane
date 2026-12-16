// 指针视图：该格子引用的会话归另一个格子所有（归属规则见
// stores/panes/sessionReferences.ts）。不挂 TerminalView、不订阅输出，只告诉用户
// 会话在哪儿并提供「前往」。拥有者关闭后本格自动变回普通格子并接管会话。
import { useContext, useMemo } from "react";
import { ExternalLink, Link2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { focusTab } from "@/hooks/useFocusTab";
import { usePanesStore } from "@/stores";
import { findSessionPointer, type SessionOwnerLocation } from "@/stores/panes/sessionReferences";
import { useSessionOwnershipStore } from "@/stores/useSessionOwnershipStore";
import { asTabId } from "@/types/ids";
import type { Tab, TerminalPaneLeaf } from "@/types";
import { collectTerminalLeaves } from "@/lib/paneSessions";
import { LayoutIdContext } from "@/contexts/LayoutVisibilityContext";

/** leafId → 拥有者位置（仅指针格子有条目）。选择器返回字符串，避免无关变化触发重渲染。 */
export function useSessionPointers(tab: Tab): ReadonlyMap<string, SessionOwnerLocation> {
  const owners = useSessionOwnershipStore((s) => s.owners);
  const layoutId = useContext(LayoutIdContext);
  const serialized = usePanesStore((state) => {
    if (tab.contentType !== "terminal" || !tab.terminalRootPane) return "";
    const entries: Array<[string, SessionOwnerLocation]> = [];
    for (const leaf of collectTerminalLeaves(tab.terminalRootPane)) {
      const owner = findSessionPointer(state, { layoutId, tabId: tab.id, leafId: leaf.id }, leaf, owners);
      if (owner) entries.push([leaf.id, owner]);
    }
    return entries.length > 0 ? JSON.stringify(entries) : "";
  });
  return useMemo(
    () => new Map<string, SessionOwnerLocation>(serialized ? JSON.parse(serialized) : []),
    [serialized],
  );
}

export function SessionPointerPanel({
  owner,
  leaf,
}: {
  owner: SessionOwnerLocation;
  leaf: Pick<TerminalPaneLeaf, "sessionId" | "savedSessionId">;
}) {
  const { t } = useTranslation("panes");
  return (
    <div
      className="flex h-full w-full items-center justify-center bg-background/95 px-6 py-8"
      data-session-pointer={leaf.sessionId ?? leaf.savedSessionId ?? undefined}
    >
      <div className="flex max-w-xl flex-col items-center text-center">
        <Link2 className="mb-3 h-8 w-8 text-muted-foreground" aria-hidden="true" />
        <p className="text-sm leading-6 text-foreground">
          {t("sessionPointer.openElsewhere", { layout: owner.layoutName, tab: owner.tabTitle })}
        </p>
        <p className="mt-1 text-xs leading-5 text-muted-foreground">{t("sessionPointer.hint")}</p>
        <Button
          size="sm"
          className="mt-4"
          onClick={() => focusTab(asTabId(owner.tabId), { switchAppView: true, focusContent: true })}
        >
          <ExternalLink className="h-4 w-4" />
          {t("sessionPointer.goTo")}
        </Button>
      </div>
    </div>
  );
}
