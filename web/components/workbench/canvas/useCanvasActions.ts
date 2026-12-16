/**
 * 画布上的成组 / 绑定 / 排列 / 画布成员操作。每个操作都是画布历史里的一步（带说明，可撤回）。
 * 多选工具条、右键菜单、快捷键共用这一份。
 */
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { tidyLayout, ZONE_GAP, type XY } from "@/lib/workbench/canvasLayout";
import {
  addZone,
  arrange,
  bindTasks,
  boundTasks,
  groupTasks,
  removeZone,
  renameZone,
  tasksInsideZone,
  unbindTasks,
  type ArrangeMode,
  type ManualZone,
} from "@/lib/workbench/canvasBook";
import type { TaskThread } from "@/types/workbench";
import type { CanvasModel } from "./useCanvasModel";
import type { HistoryLabelKey } from "./shortcuts";

export const NEW_ZONE_SIZE = { width: 360, height: 240 };

export interface CanvasActions {
  /** 绑定成组：返回新区域框 id（标题进入编辑） */
  group: (taskIds: readonly string[]) => string | null;
  ungroup: (zoneId: string) => void;
  bind: (taskIds: readonly string[], zoneId: string) => void;
  unbind: (taskIds: readonly string[]) => void;
  arrange: (taskIds: readonly string[], mode: ArrangeMode) => void;
  /** 在这个点新建一个空区域框，返回 id */
  newZone: (center: XY) => string;
  renameZone: (zoneId: string, name: string) => void;
  removeZone: (zoneId: string) => void;
  /** 把区域框里的卡都绑定成一组 */
  bindInside: (zoneId: string) => void;
  /** 解绑区域里所有卡片 */
  unbindAll: (zoneId: string) => void;
  /** 区域里绑定的卡排成网格 */
  arrangeZone: (zoneId: string) => void;
  /** 加到另一张画布；sheetId 为 null 时新建一张 */
  addToCanvas: (taskIds: readonly string[], sheetId: string | null) => void;
  removeFromCanvas: (taskIds: readonly string[]) => void;
  /** 整理；`aspect` 是画布容器的宽 / 高，整理结果按它分行，fitView 后正好铺满一屏。 */
  tidy: (threads: readonly TaskThread[], aspect?: number) => void;
}

export function useCanvasActions(model: CanvasModel): CanvasActions {
  const { t } = useTranslation("workbench");
  return useMemo(() => {
    const zoneName = (zoneId: string) => model.sheet.zones.find((zone: ManualZone) => zone.id === zoneId)?.name ?? "";
    const titleOf = (taskId: string) => model.threads.find((thread) => thread.id === taskId)?.title ?? "";
    const label = (key: HistoryLabelKey, options: Record<string, unknown> = {}) => t(`history.${key}`, options);

    return {
      group: (taskIds) => {
        if (taskIds.length === 0) return null;
        const result = groupTasks(model.sheet, taskIds, t("zones.newGroupName"), model.sizeOf);
        if (!result) return null;
        model.commitSheet(model.sheet, result.sheet, label("group", { count: taskIds.length }));
        return result.zoneId;
      },
      ungroup: (zoneId) =>
        model.editSheet(label("ungroup", { name: zoneName(zoneId) }), (sheet) => removeZone(sheet, zoneId)),
      bind: (taskIds, zoneId) =>
        model.editSheet(label("bind", { count: taskIds.length, name: zoneName(zoneId) }), (sheet) => bindTasks(sheet, taskIds, zoneId)),
      unbind: (taskIds) => model.editSheet(label("unbind", { count: taskIds.length }), (sheet) => unbindTasks(sheet, taskIds)),
      arrange: (taskIds, mode) =>
        model.editSheet(label(`arrange_${mode}` as const, { count: taskIds.length }), (sheet) => ({
          ...sheet,
          positions: arrange(sheet.positions, taskIds, mode, model.sizeOf),
        })),
      newZone: (center) => {
        const rect = {
          x: center.x - NEW_ZONE_SIZE.width / 2,
          y: center.y - NEW_ZONE_SIZE.height / 2,
          ...NEW_ZONE_SIZE,
        };
        const result = addZone(model.sheet, rect, t("zones.newZoneName"));
        model.commitSheet(model.sheet, result.sheet, label("newZone"));
        return result.zoneId;
      },
      renameZone: (zoneId, name) => {
        if (!name.trim() || name.trim() === zoneName(zoneId)) return;
        model.editSheet(label("renameZone", { name: name.trim() }), (sheet) => renameZone(sheet, zoneId, name));
      },
      removeZone: (zoneId) =>
        model.editSheet(label("removeZone", { name: zoneName(zoneId) }), (sheet) => removeZone(sheet, zoneId)),
      bindInside: (zoneId) =>
        model.editSheet(label("bindInside", { name: zoneName(zoneId) }), (sheet) =>
          bindTasks(sheet, tasksInsideZone(sheet, zoneId, model.sizeOf), zoneId),
        ),
      unbindAll: (zoneId) =>
        model.editSheet(label("unbindAll", { name: zoneName(zoneId) }), (sheet) => unbindTasks(sheet, boundTasks(sheet, zoneId))),
      arrangeZone: (zoneId) =>
        model.editSheet(label("arrangeZone", { name: zoneName(zoneId) }), (sheet) => ({
          ...sheet,
          positions: arrange(sheet.positions, boundTasks(sheet, zoneId), "grid", model.sizeOf),
        })),
      addToCanvas: (taskIds, sheetId) => {
        if (sheetId) {
          model.addToSheet(sheetId, taskIds);
          return;
        }
        const name = taskIds.length === 1 ? titleOf(taskIds[0]) : t("canvases.defaultName", { index: model.book.sheets.length });
        model.createSheet(name, taskIds);
      },
      removeFromCanvas: (taskIds) => model.removeFromSheet(taskIds, label("removeFromCanvas", { count: taskIds.length })),
      // 整理只动没绑定的卡（绑定的跟着自己的框），整理好的放在所有区域框右边，不压到框上。
      tidy: (threads, aspect) =>
        model.editSheet(label("tidy"), (sheet) => {
          const free = threads.filter((thread) => !sheet.bindings[thread.id]);
          const laid = tidyLayout(free, { aspect });
          const right = sheet.zones.length > 0 ? Math.max(...sheet.zones.map((zone) => zone.x + zone.width)) + ZONE_GAP : 0;
          const positions = { ...sheet.positions };
          for (const [id, at] of Object.entries(laid)) positions[id] = { x: at.x + right, y: at.y };
          return { ...sheet, positions };
        }),
    };
  }, [model, t]);
}
