// 官方插件示例：活动栏全屏页 + host.data 持久化 + host.notify。
// 构建：npm run build:plugins → src-tauri/resources/plugins/hello-view/web.js
import { useEffect, useState } from "react";
import { Button, Textarea } from "@ccpanes/ui";
import type { PluginHost } from "../../types/host";
import "./styles.css";

interface Note {
  text: string;
  savedAt: string | null;
}

const EMPTY: Note = { text: "", savedAt: null };

export function activate(host: PluginHost) {
  function HelloView() {
    host.useLang();
    const note = host.data.use<Note>("note", EMPTY);
    const [draft, setDraft] = useState(note.text);
    const [saving, setSaving] = useState(false);
    // 首次读到磁盘上的笔记时同步到输入框
    useEffect(() => setDraft(note.text), [note.text]);

    const save = async () => {
      setSaving(true);
      try {
        await host.data.set("note", { text: draft, savedAt: new Date().toISOString() });
        host.notify(host.t("已保存", "Saved"), "success");
      } catch (error) {
        host.notify(error instanceof Error ? error.message : String(error), "error");
      } finally {
        setSaving(false);
      }
    };

    return (
      <div className="ccp-hello-view">
        <h1>{host.t("你好，插件", "Hello, plugin")}</h1>
        <p className="ccp-hello-view-hint">
          {host.t(
            "这一页来自 plugins/hello-view，内容存在 plugin-data/hello-view/note.json。",
            "This page comes from plugins/hello-view; the note lives in plugin-data/hello-view/note.json.",
          )}
        </p>
        <Textarea
          aria-label={host.t("笔记", "Note")}
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          rows={8}
        />
        <div className="ccp-hello-view-actions">
          <Button variant="primary" loading={saving} disabled={draft === note.text} onClick={() => void save()}>
            {host.t("保存", "Save")}
          </Button>
          {note.savedAt && (
            <span className="ccp-hello-view-hint">
              {host.t("上次保存：", "Last saved: ")}
              {new Date(note.savedAt).toLocaleString()}
            </span>
          )}
        </div>
      </div>
    );
  }

  host.register("activitybar.view", {
    id: "main",
    icon: "Sparkles",
    title: { zh: "你好视图", en: "Hello view" },
    component: HelloView,
  });
}
