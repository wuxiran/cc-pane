// 通知卡 / 历史行 / 通知卡片窗口共用的两个会话动作：「弹出终端」与「去布局」。
// 只管渲染与文案；动作本身由调用方传入（主窗口直接调 notificationActions，
// 卡片窗口经事件请主窗口代办），这样两个 WebView 能用同一套按钮。
import { useTranslation } from "react-i18next";
import { ExternalLink, LayoutPanelLeft } from "lucide-react";
import { Button } from "@/components/ui/button";
import { IconTooltipButton } from "@/components/ui/IconTooltipButton";

export interface SessionLocationActionsProps {
  /** 布局名；缺省（旧版主窗口没推）时提示只写「去布局」 */
  layoutName?: string | null;
  /** 1 起的窗格序号 */
  paneIndex?: number | null;
  onPopOut: () => void;
  onGoToLayout: () => void;
  /** icon = 历史行里的紧凑图标按钮；默认 text = 卡片动作行的文字按钮 */
  variant?: "text" | "icon";
}

export function useGoToLayoutTooltip(layoutName?: string | null, paneIndex?: number | null): string {
  const { t } = useTranslation("notifications");
  if (!layoutName) return t("center.goToLayout");
  return t("center.goToLayoutTooltip", { layout: layoutName, index: paneIndex ?? 1 });
}

export default function SessionLocationActions({
  layoutName,
  paneIndex,
  onPopOut,
  onGoToLayout,
  variant = "text",
}: SessionLocationActionsProps) {
  const { t } = useTranslation("notifications");
  const goToLayoutTooltip = useGoToLayoutTooltip(layoutName, paneIndex);

  if (variant === "icon") {
    return (
      <>
        <IconTooltipButton
          label={t("center.popOut")}
          side="top"
          data-testid="notification-action-pop-out"
          onClick={(event) => {
            event.stopPropagation();
            onPopOut();
          }}
        >
          <ExternalLink aria-hidden="true" size={13} />
        </IconTooltipButton>
        <IconTooltipButton
          label={goToLayoutTooltip}
          side="top"
          data-testid="notification-action-go-to-layout"
          onClick={(event) => {
            event.stopPropagation();
            onGoToLayout();
          }}
        >
          <LayoutPanelLeft aria-hidden="true" size={13} />
        </IconTooltipButton>
      </>
    );
  }

  return (
    <>
      <Button
        size="sm"
        variant="ghost"
        className="h-6 px-2 text-[length:var(--text-small)]"
        title={t("center.popOutTooltip")}
        data-testid="notification-action-pop-out"
        onClick={onPopOut}
      >
        {t("center.popOut")}
      </Button>
      <Button
        size="sm"
        variant="secondary"
        className="h-6 px-2 text-[length:var(--text-small)]"
        title={goToLayoutTooltip}
        data-testid="notification-action-go-to-layout"
        onClick={onGoToLayout}
      >
        {t("center.goToLayout")}
      </Button>
    </>
  );
}
