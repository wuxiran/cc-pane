import { useEffect } from "react";
import { navigateHistoryBack, navigateHistoryForward, startNavHistoryTracking } from "@/lib/navHistory/navController";
import { installNavInput } from "@/lib/navHistory/navInput";

/** 主窗口的前进 / 后退：记录页面 / 标签切换，接鼠标侧键、⌘[ / ⌘]、Alt+← / → 与 macOS 原生事件。 */
export function useNavHistory(): void {
  useEffect(() => {
    const stopTracking = startNavHistoryTracking();
    const uninstall = installNavInput({
      back: () => void navigateHistoryBack(),
      forward: () => void navigateHistoryForward(),
    });
    return () => {
      uninstall();
      stopTracking();
    };
  }, []);
}
