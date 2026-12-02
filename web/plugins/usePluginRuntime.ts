// 主窗口挂一次：启动时加载已启用的界面插件（仅桌面版）。
import { useEffect } from "react";
import { isTauriRuntime } from "@/services/runtime";
import { usePluginRuntimeStore } from "./usePluginRuntimeStore";

export function usePluginRuntime(): void {
  useEffect(() => {
    if (!isTauriRuntime()) return;
    void usePluginRuntimeStore.getState().refresh();
  }, []);
}
