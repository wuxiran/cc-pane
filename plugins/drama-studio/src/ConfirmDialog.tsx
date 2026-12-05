// 确认框（基于 @ccpanes/ui 的 Modal）。useConfirm() 返回 [ask, 元素]。
import { useCallback, useState, type ReactNode } from "react";
import { Button, Modal } from "@ccpanes/ui";
import type { Translate } from "./i18n";

interface Pending {
  message: string;
  resolve: (ok: boolean) => void;
}

export function useConfirm(t: Translate): [(message: string) => Promise<boolean>, ReactNode] {
  const [pending, setPending] = useState<Pending | null>(null);
  const ask = useCallback((message: string) => new Promise<boolean>((resolve) => setPending({ message, resolve })), []);
  const close = (ok: boolean) => {
    pending?.resolve(ok);
    setPending(null);
  };
  const element = (
    <Modal
      open={pending !== null}
      onClose={() => close(false)}
      title={pending?.message ?? ""}
      footer={
        <>
          <Button onClick={() => close(false)}>{t("cancel")}</Button>
          <Button variant="danger" onClick={() => close(true)}>{t("ok")}</Button>
        </>
      }
    />
  );
  return [ask, element];
}
