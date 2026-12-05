// 主窗口挂一次：启动时加载已启用的界面插件（仅桌面版）。
import { useEffect } from "react";
import { usePluginRuntimeStore } from "./usePluginRuntimeStore";

export function usePluginRuntime(): void {
  useEffect(() => {
    // 网页版也调一次：refresh 会直接标记 ready，让停在插件视图上的持久化状态退回分屏
    void usePluginRuntimeStore.getState().refresh();
  }, []);
}
