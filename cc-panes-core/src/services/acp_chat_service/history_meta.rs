//! 会话历史元数据（按 acpSessionId 落盘）：标题、时间戳、改名、删除与列表。
use super::*;

/// 历史 meta 的 `titleSource`：auto = 首条 prompt 截取；agent = 引擎经
/// `session_info_update` 给的标题；user = 用户手改（agent 不得覆盖）。
const TITLE_SOURCE_AUTO: &str = "auto";
const TITLE_SOURCE_AGENT: &str = "agent";
const TITLE_SOURCE_USER: &str = "user";

/// acpSessionId 只允许 `[A-Za-z0-9_-]`（≤128）——它直接拼进文件名。
pub(super) fn meta_path_in(chats_dir: &Path, acp_session_id: &str) -> Option<PathBuf> {
    let id = acp_session_id.trim();
    let safe = !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    safe.then(|| chats_dir.join(format!("{id}.json")))
}

pub(super) fn read_meta(path: &Path) -> Option<Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
}

/// agent 标题是否应写入 meta：用户手改的不动，其余（无 title / auto / agent）
/// 都让 agent 的更好标题覆盖。旧 meta 没有 titleSource 视为 auto。
pub fn agent_title_should_apply(meta: &Value) -> bool {
    meta.get("titleSource").and_then(Value::as_str) != Some(TITLE_SOURCE_USER)
}

/// `session_info_update.title` → 历史 meta（Claude / Codex / Copilot / Cursor
/// 实测都会在首轮后发一次 agent 生成的标题）。
pub(super) fn apply_agent_title(chats_dir: &Path, acp_session_id: &str, title: &str) {
    let title: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        return;
    }
    let Some(path) = meta_path_in(chats_dir, acp_session_id) else {
        return;
    };
    let Some(mut meta) = read_meta(&path) else {
        return;
    };
    if !agent_title_should_apply(&meta) {
        return;
    }
    meta["title"] = json!(title.chars().take(120).collect::<String>());
    meta["titleSource"] = json!(TITLE_SOURCE_AGENT);
    meta["updatedAt"] = json!(unix_millis());
    if let Err(error) = std::fs::write(&path, meta.to_string()) {
        warn!(error = %error, "failed to write agent title into ACP chat meta");
    }
}

/// `session_info_update` → 把 agent 生成的标题写进历史 meta。文件 IO 极小
/// （一个 JSON），且每会话只来一两次，直接在读线程做。
pub(super) async fn sync_agent_title_into_meta(session: &Arc<AcpChatSession>, params: &Value) {
    let Some(update) = params.get("update") else {
        return;
    };
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("session_info_update") {
        return;
    }
    let Some(title) = update.get("title").and_then(Value::as_str) else {
        return;
    };
    let acp_session_id = session.snapshot.read().await.acp_session_id.clone();
    if let Some(acp_session_id) = acp_session_id {
        apply_agent_title(&session.chats_dir, &acp_session_id, title);
    }
}

impl AcpChatService {
    /// 正在运行的对话当前的历史标题（用户改名 / agent 起的 / 首条 prompt 截取）。
    /// 派发归属用它给「由哪个对话派发」起名；对话不在或还没标题时为 None。
    pub async fn chat_title(&self, chat_id: &str) -> Option<String> {
        let acp_session_id = self.snapshot(chat_id).await?.acp_session_id?;
        let meta = read_meta(&self.meta_path(&acp_session_id)?)?;
        meta.get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_string)
    }

    // ---- 会话历史元数据（按 acpSessionId 落盘） ----

    pub(super) fn meta_path(&self, acp_session_id: &str) -> Option<PathBuf> {
        meta_path_in(&self.chats_dir, acp_session_id)
    }

    pub(super) fn write_chat_meta(
        &self,
        acp_session_id: &str,
        engine_id: &str,
        cwd: &str,
        title: Option<&str>,
    ) {
        let Some(path) = self.meta_path(acp_session_id) else {
            return;
        };
        let now = unix_millis();
        // Resume refreshes identity/timestamps, while preserving user title
        // ownership and other metadata written by newer versions of the app.
        let mut meta = read_meta(&path)
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        let created_at = meta.get("createdAt").and_then(Value::as_i64).unwrap_or(now);
        let kept_title = title
            .map(str::to_string)
            .or_else(|| {
                meta.get("title")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default();
        meta["acpSessionId"] = json!(acp_session_id);
        meta["engineId"] = json!(engine_id);
        handoff::note_engine(&mut meta, engine_id);
        meta["cwd"] = json!(cwd);
        meta["title"] = json!(kept_title);
        meta["createdAt"] = json!(created_at);
        meta["updatedAt"] = json!(now);
        if std::fs::create_dir_all(&self.chats_dir).is_ok() {
            if let Err(error) = std::fs::write(&path, meta.to_string()) {
                warn!(error = %error, "failed to write ACP chat meta");
            }
        }
    }

    pub(super) fn note_chat_title(&self, acp_session_id: &str, text: &str) {
        let Some(path) = self.meta_path(acp_session_id) else {
            return;
        };
        let Some(mut meta) = read_meta(&path) else {
            return;
        };
        let has_title = meta
            .get("title")
            .and_then(Value::as_str)
            .is_some_and(|title| !title.trim().is_empty());
        if !has_title {
            // 压掉换行/连续空白再截断，避免多行 prompt 的首行断句难读。
            let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let title: String = cleaned.chars().take(60).collect();
            meta["title"] = json!(title);
            meta["titleSource"] = json!(TITLE_SOURCE_AUTO);
        }
        meta["updatedAt"] = json!(unix_millis());
        if let Err(error) = std::fs::write(&path, meta.to_string()) {
            warn!(error = %error, "failed to update ACP chat meta");
        }
    }

    /// 重命名历史会话（写 meta 的 title；空标题恢复自动抓取行为）。
    pub fn rename_chat_history(&self, acp_session_id: &str, title: &str) -> AppResult<()> {
        let path = self
            .meta_path(acp_session_id)
            .ok_or_else(|| AppError::coded("ACP_BAD_SESSION_ID", "ACP session id is invalid"))?;
        let raw = std::fs::read_to_string(&path)
            .map_err(|error| AppError::from(format!("Unable to read ACP chat meta: {error}")))?;
        let mut meta: Value = serde_json::from_str(&raw)
            .map_err(|error| AppError::from(format!("Invalid ACP chat meta: {error}")))?;
        let trimmed: String = title.trim().chars().take(120).collect();
        // 清空 = 放弃手改，回到自动/agent 标题；非空 = 用户手改，之后 agent 不再覆盖。
        meta["titleSource"] = json!(if trimmed.is_empty() {
            TITLE_SOURCE_AUTO
        } else {
            TITLE_SOURCE_USER
        });
        meta["title"] = json!(trimmed);
        meta["updatedAt"] = json!(unix_millis());
        std::fs::write(&path, meta.to_string())
            .map_err(|error| AppError::from(format!("Unable to write ACP chat meta: {error}")))
    }

    /// 删除历史会话记录（meta + 本地转写；agent 侧对话数据不动，仍可凭 id 手动续接）。
    pub fn delete_chat_history(&self, acp_session_id: &str) -> AppResult<()> {
        let path = self
            .meta_path(acp_session_id)
            .ok_or_else(|| AppError::coded("ACP_BAD_SESSION_ID", "ACP session id is invalid"))?;
        transcript::delete(&self.chats_dir, acp_session_id)?;
        if path.exists() {
            std::fs::remove_file(&path).map_err(|error| {
                AppError::from(format!("Unable to delete ACP chat meta: {error}"))
            })?;
        }
        Ok(())
    }

    /// 保存会话的渲染层转写（前端回合结束/退出时整段替换）。只给有 meta 的
    /// 会话落盘：没有历史条目就无从续接，也无从随删除一起回收。
    pub fn save_chat_transcript(&self, acp_session_id: &str, items: Vec<Value>) -> AppResult<()> {
        self.save_chat_transcript_with(acp_session_id, items, None, None)
    }

    /// 历史会话元数据（updatedAt 倒序，最多 100 条）。
    pub fn list_chat_history(&self) -> Vec<Value> {
        let Ok(entries) = std::fs::read_dir(&self.chats_dir) else {
            return Vec::new();
        };
        let mut metas: Vec<Value> = entries
            .flatten()
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "json")
            })
            .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
            .filter_map(|raw| serde_json::from_str::<Value>(&raw).ok())
            .collect();
        metas.sort_by_key(|meta| {
            std::cmp::Reverse(meta.get("updatedAt").and_then(Value::as_i64).unwrap_or(0))
        });
        metas.truncate(100);
        metas
    }
}
