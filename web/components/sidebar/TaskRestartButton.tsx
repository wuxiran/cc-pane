// 任务视图「出错」卡片旁的「重启」按钮（0.14.3）：这一轮以 API 错误结束（账号不可用 / 限流…）的
// Claude 会话停在输入框上，一键原位重开并续接。与标签菜单「重启会话」同一条路径。
import { RotateCw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { handleError } from "@/utils/errorHandler";

interface TaskRestartButtonProps {
  tabId: string;
  sessionId: string;
  title: string;
}

export default function TaskRestartButton({ tabId, sessionId, title }: TaskRestartButtonProps) {
  const { t } = useTranslation("sidebar");
  return (
    <button
      type="button"
      data-testid="task-restart-session"
      aria-label={t("taskBoard.restartSessionFor", { title })}
      title={t("taskBoard.restartSessionHint")}
      className="flex shrink-0 items-center gap-1 rounded-md px-1.5 py-1 text-[length:var(--text-caption)] text-[var(--app-status-danger)] outline-none transition-colors hover:bg-[var(--app-hover)] focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
      onClick={() => {
        void import("@/hooks/relaunchClaudeTerminals")
          .then((m) => m.confirmAndRestartClaudeSession(tabId, sessionId))
          .catch((error) => handleError(error, "restart session"));
      }}
    >
      <RotateCw className="size-3.5" aria-hidden="true" />
      {t("taskBoard.restartSession")}
    </button>
  );
}
