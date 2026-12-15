//! Cross-process ownership and revalidation of queued remote messages.
use super::{bot_chat_id, Bot, BotService, RemotePolicy};
use crate::utils::{AppError, AppResult};

/// A request admitted before the user revokes sharing must not later run
/// over a different policy, engine or working directory.
#[derive(Debug, Clone)]
pub(crate) struct RemoteAdmission {
    id: String,
    engine: String,
    cwd: Option<String>,
    policy: RemotePolicy,
    kinds: Vec<String>,
}

impl RemoteAdmission {
    pub fn capture(bot: &Bot) -> Self {
        Self {
            id: bot.id.clone(),
            engine: bot.engine_id.clone(),
            cwd: bot.cwd.clone(),
            policy: bot.remote_policy,
            kinds: bot.remote_allow_kinds.clone(),
        }
    }
    pub fn check(&self, service: &BotService) -> AppResult<()> {
        let latest = service.get(&self.id)?;
        if !latest.remote_shared
            || latest.engine_id != self.engine
            || latest.cwd != self.cwd
            || latest.remote_policy != self.policy
            || latest.remote_allow_kinds != self.kinds
        {
            return Err(AppError::coded(
                "BOT_REMOTE_DENIED",
                "Bot sharing or execution policy changed during admission",
            ));
        }
        Ok(())
    }
}

pub(super) struct BotFileLock(std::fs::File);
impl Drop for BotFileLock {
    fn drop(&mut self) {
        // Closing the handle alone may be delayed by a concurrent fork.
        let _ = self.0.unlock();
    }
}

impl BotService {
    // Lock a stable sibling, never the JSON file that is replaced by rename.
    // Locks also cover asynchronous thread resets and persistence after ACP startup.
    pub(super) fn file_lock(&self, bot_id: &str) -> AppResult<BotFileLock> {
        self.bot_dir(bot_id)?;
        let path = self.dir.join(".locks");
        std::fs::create_dir_all(&path)?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.join(format!("{}.lock", bot_id.trim())))?;
        lock.try_lock().map_err(|e| {
            AppError::coded("BOT_BUSY", format!("Bot is in use by another host: {e}"))
        })?;
        Ok(BotFileLock(lock))
    }

    /// Called under the per-bot file lock. A new owner must acquire this lock
    /// before starting the engine, and owns the ACP chat lock until the child exits.
    pub(super) async fn require_local_owner(&self, bot_id: &str) -> AppResult<()> {
        if self.live_snapshot(bot_id).await.is_none()
            && crate::services::acp_chat_service::chat_is_owned(
                &self.app_paths.data_dir().join("agent-chats"),
                &bot_chat_id(bot_id),
            )?
        {
            return Err(AppError::coded(
                "BOT_BUSY",
                "Another host is running this bot",
            ));
        }
        Ok(())
    }
}
