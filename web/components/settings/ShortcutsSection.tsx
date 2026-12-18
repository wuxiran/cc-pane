import { useState } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { toastWarn } from "@/lib/feedback";
import { parseKeyEvent, formatKeyCombo, findConflict } from "@/stores";
import { DEFAULT_SHORTCUT_BINDINGS } from "@/stores/shortcutDefaults";
import type { ShortcutSettings } from "@/types";
import { cn } from "@/lib/utils";
import { SearchableSetting } from "./SettingsSearchContext";
import { SettingsRow, SettingsSection } from "./layout";

interface ShortcutsSectionProps {
  value: ShortcutSettings;
  onChange: (value: ShortcutSettings) => void;
}

/** Action key to shortcuts namespace i18n key mapping */
const actionI18nKeys: Record<string, string> = {
  "toggle-sidebar": "toggle-sidebar",
  "toggle-fullscreen": "toggle-fullscreen",
  "new-tab": "new-tab",
  "close-tab": "close-tab",
  "reopen-closed-tab": "reopen-closed-tab",
  settings: "settings",
  "command-palette": "command-palette",
  "toggle-layouts": "toggle-layouts",
  "split-right": "split-right",
  "split-down": "split-down",
  "focus-pane-left": "focus-pane-left",
  "focus-pane-right": "focus-pane-right",
  "focus-pane-up": "focus-pane-up",
  "focus-pane-down": "focus-pane-down",
  "next-tab": "next-tab",
  "prev-tab": "prev-tab",
  "terminal-zoom-in": "terminal-zoom-in",
  "terminal-zoom-out": "terminal-zoom-out",
  "terminal-zoom-reset": "terminal-zoom-reset",
  "terminal-rebuild-display": "terminal-rebuild-display",
  "voice-input": "voice-input",
  "copy-ccp-id": "copy-ccp-id",
  "toggle-right-dock": "toggle-right-dock",
};

/**
 * 设置页要列出的动作：默认表里的全部动作（含已解绑 / 老配置被抢键而缺失的）+
 * 用户配置里的其余动作。空串 = 用户主动解绑，Rust 合并默认值时不会回填。
 */
/** 前进 / 后退：固定键位（不进绑定表），这里只展示。按平台给出键盘组合，见 lib/navHistory/navInput.ts。 */
const NAV_ROWS = [
  { id: "nav-back", mac: "Ctrl+[", other: "Alt+Left" },
  { id: "nav-forward", mac: "Ctrl+]", other: "Alt+Right" },
] as const;

function isMacPlatform(): boolean {
  return typeof navigator !== "undefined" && /mac/i.test(navigator.platform);
}

function listedActions(bindings: Record<string, string>): string[] {
  const actions = Object.keys(DEFAULT_SHORTCUT_BINDINGS);
  const known = new Set(actions);
  return [...actions, ...Object.keys(bindings).filter((action) => !known.has(action))];
}

export default function ShortcutsSection({ value, onChange }: ShortcutsSectionProps) {
  const { t } = useTranslation(["settings", "shortcuts"]);
  const [editingAction, setEditingAction] = useState<string | null>(null);

  /** Map action keys to their i18n labels */
  function getActionLabel(action: string): string {
    // switch-tab-N -> use the parameterized key "switch-tab" with index
    const switchTabMatch = action.match(/^switch-tab-(\d+)$/);
    if (switchTabMatch) {
      return t("shortcuts:switch-tab", { index: switchTabMatch[1] });
    }
    // switch-layout-N -> use the parameterized key "switch-layout" with index
    const switchLayoutMatch = action.match(/^switch-layout-(\d+)$/);
    if (switchLayoutMatch) {
      return t("shortcuts:switch-layout", { index: switchLayoutMatch[1] });
    }
    const dockViewMatch = action.match(/^focus-dock-view-(\d+)$/);
    if (dockViewMatch) {
      return t("shortcuts:focus-dock-view", { index: dockViewMatch[1] });
    }
    // Other actions use the static mapping
    if (action in actionI18nKeys) {
      return t(`shortcuts:${actionI18nKeys[action]}` as "shortcuts:toggle-sidebar");
    }
    return action;
  }

  function handleKeyDown(e: React.KeyboardEvent) {
    if (!editingAction) return;
    e.preventDefault();
    e.stopPropagation();

    const combo = parseKeyEvent(e.nativeEvent);
    if (!combo) return;

    if (combo === "Escape") {
      setEditingAction(null);
      return;
    }

    const conflict = findConflict(value.bindings, editingAction, combo);
    if (conflict) {
      toastWarn(t("settings:shortcutConflict", { combo, label: getActionLabel(conflict) }));
      return;
    }

    const newBindings = { ...value.bindings, [editingAction]: combo };
    setEditingAction(null);
    onChange({ bindings: newBindings });
  }

  return (
    // 键盘捕获挂在外层：编辑中的按键（含冲突提示）都由这里统一处理
    <div className="outline-none" tabIndex={-1} onKeyDown={handleKeyDown}>
      <SearchableSetting sectionId="shortcuts-list">
        <SettingsSection title={t("settings:shortcutsTitle")} description={t("settings:shortcutsHint")}>
          {listedActions(value.bindings).map((action) => {
            const combo = value.bindings[action] ?? "";
            const editing = editingAction === action;
            const label = getActionLabel(action);
            return (
              <SettingsRow
                key={action}
                data-testid={`shortcut-row-${action}`}
                className="py-2"
                title={label}
                control={(
                  <div className="flex items-center gap-1">
                    <button
                      type="button"
                      className={cn(
                        "shape-control min-w-[80px] cursor-default rounded-md border px-2.5 py-[3px] text-center font-mono text-xs transition-colors duration-[var(--dur-fast)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]",
                        editing
                          ? "border-[var(--app-accent)] bg-[var(--app-active-bg)] text-[var(--app-accent)]"
                          : "border-[var(--app-border)] bg-[var(--app-hover)] text-[var(--app-text-primary)]",
                      )}
                      onClick={() => setEditingAction(action)}
                    >
                      {editing ? t("settings:pressNewKey") : combo ? formatKeyCombo(combo) : t("settings:shortcutUnbound")}
                    </button>
                    {combo && !editing && (
                      <button
                        type="button"
                        aria-label={t("settings:clearShortcut", { label })}
                        title={t("settings:clearShortcut", { label })}
                        className="rounded p-0.5 text-[var(--app-text-tertiary)] hover:bg-[var(--app-hover)] hover:text-[var(--app-text-primary)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--app-accent)]"
                        onClick={() => onChange({ bindings: { ...value.bindings, [action]: "" } })}
                      >
                        <X className="h-3.5 w-3.5" />
                      </button>
                    )}
                  </div>
                )}
              />
            );
          })}
        </SettingsSection>
      </SearchableSetting>
      <SearchableSetting sectionId="shortcuts-navigation">
        <SettingsSection title={t("settings:navShortcutsTitle")} description={t("settings:navShortcutsHint")}>
          {NAV_ROWS.map((row) => (
            <SettingsRow
              key={row.id}
              data-testid={`shortcut-row-${row.id}`}
              className="py-2"
              title={t(`shortcuts:${row.id}` as "shortcuts:nav-back")}
              control={(
                <span className="shape-control min-w-[80px] rounded-md border border-[var(--app-border)] bg-[var(--app-hover)] px-2.5 py-[3px] text-center font-mono text-xs text-[var(--app-text-secondary)]">
                  {formatKeyCombo(isMacPlatform() ? row.mac : row.other)}
                </span>
              )}
            />
          ))}
        </SettingsSection>
      </SearchableSetting>
    </div>
  );
}
