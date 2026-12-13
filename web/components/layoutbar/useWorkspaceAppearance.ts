// 布局分组的展示名与颜色变量。
// - useWorkspaceAppearance：按工作空间名取（别名优先）。
// - useLayoutGroupAppearance：手动分组；用户起的名 / 选的色优先，其次来源工作空间，最后兜底。
import { useTranslation } from "react-i18next";
import { workspaceColorVar } from "@/components/sidebar/WorkspaceColorDot";
import { useWorkspacesStore } from "@/stores";
import type { LayoutGroup } from "@/types";

export function useWorkspaceAppearance(name: string) {
  const workspace = useWorkspacesStore((s) => s.workspaces.find((item) => item.name === name));
  return {
    label: workspace?.alias || name,
    color: workspaceColorVar(workspace?.color),
  };
}

export function useLayoutGroupAppearance(group: LayoutGroup | null | undefined) {
  const { t } = useTranslation("panes");
  const workspaceName = group?.workspaceName ?? "";
  const workspace = useWorkspacesStore((s) =>
    workspaceName ? s.workspaces.find((item) => item.name === workspaceName) : undefined);
  const fallbackLabel = workspaceName ? workspace?.alias || workspaceName : t("layoutGroupUnnamed");
  return {
    label: group?.name || fallbackLabel,
    color: workspaceColorVar(group?.color ?? workspace?.color),
  };
}
