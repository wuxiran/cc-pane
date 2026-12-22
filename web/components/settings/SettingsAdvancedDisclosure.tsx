/**
 * 设置里的「高级」折叠区：排障项 / 内部调参默认收起，普通用户只看到常用开关。
 *
 * - `variant="row"`：放在 SettingsSection 卡片内，表现为一行可点的标题，展开后子行接在下面；
 * - `variant="block"`：放在多个 Section 之间，展开后里面可以是若干完整 Section。
 * - `revealSectionIds`：搜索命中或跳转高亮到其中任一锚点时自动展开，命中的设置不会被藏住。
 */
import { useId, useState, type ReactNode } from "react";
import { ChevronRight } from "lucide-react";
import { cn } from "@/lib/utils";
import { useSettingsSearchReveals } from "./SettingsSearchContext";

interface SettingsAdvancedDisclosureProps {
  title: ReactNode;
  description?: ReactNode;
  variant?: "row" | "block";
  revealSectionIds?: readonly string[];
  defaultOpen?: boolean;
  "data-testid"?: string;
  children: ReactNode;
}

const NO_IDS: readonly string[] = [];

export function SettingsAdvancedDisclosure({
  title,
  description,
  variant = "block",
  revealSectionIds = NO_IDS,
  defaultOpen = false,
  "data-testid": testId,
  children,
}: SettingsAdvancedDisclosureProps) {
  const [open, setOpen] = useState(defaultOpen);
  const revealed = useSettingsSearchReveals(revealSectionIds);
  const expanded = open || revealed;
  const contentId = useId();
  const isRow = variant === "row";

  return (
    <div data-testid={testId} className={cn("flex flex-col", !isRow && "gap-4")}>
      <button
        type="button"
        aria-expanded={expanded}
        aria-controls={expanded ? contentId : undefined}
        onClick={() => setOpen(!expanded)}
        className={cn(
          "flex w-full items-start gap-2 text-left transition-colors duration-[var(--dur-fast)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]",
          isRow ? "px-4 py-3 hover:bg-[var(--app-hover)]" : "rounded-md px-1 py-1 hover:text-[var(--app-text-primary)]",
        )}
      >
        <ChevronRight
          aria-hidden="true"
          size={14}
          strokeWidth={1.8}
          className={cn(
            "mt-[3px] shrink-0 text-[var(--app-text-tertiary)] transition-transform duration-[var(--dur-fast)]",
            expanded && "rotate-90",
          )}
        />
        <span className="min-w-0 flex-1">
          <span className="block text-[length:var(--text-row)] font-medium leading-5 text-[var(--app-text-secondary)]">
            {title}
          </span>
          {description ? (
            <span className="mt-0.5 block text-[length:var(--text-small)] leading-5 text-[var(--app-text-tertiary)]">
              {description}
            </span>
          ) : null}
        </span>
      </button>
      {expanded ? (
        <div
          id={contentId}
          className={cn(
            "flex flex-col",
            isRow ? "divide-y divide-[var(--app-border)] border-t border-[var(--app-border)]" : "gap-7",
          )}
        >
          {children}
        </div>
      ) : null}
    </div>
  );
}
