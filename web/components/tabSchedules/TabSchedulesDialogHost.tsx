import { Suspense } from "react";
import { lazyWithRetry } from "@/lib/lazyRetry";
import { useTabScheduleDialogStore } from "./tabScheduleDialogStore";

const TabSchedulesDialog = lazyWithRetry(() => import("./TabSchedulesDialog"), "TabSchedulesDialog");

/** 主窗口里只挂一份；弹窗本体（含规则编辑器）第一次打开时才加载。 */
export default function TabSchedulesDialogHost() {
  const tabId = useTabScheduleDialogStore((s) => s.tabId);
  if (!tabId) return null;
  return <Suspense fallback={null}><TabSchedulesDialog key={tabId} tabId={tabId} /></Suspense>;
}
