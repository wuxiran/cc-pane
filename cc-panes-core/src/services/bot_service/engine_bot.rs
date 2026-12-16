//! 「@引擎」的默认 Bot：Agent Chat 输入框里 `@Codex` 这类引擎提及，背后是一个
//! 自动创建的 Bot（`auto_created = true`）。同引擎同 cwd 只建一个，之后复用，
//! 线程长期记住——与手建 Bot 走同一条 `ask` 通路。

use std::path::Path;

use super::{normalized_cwd, Bot, BotService, NAME_MAX};
use crate::services::acp_engine::engine_spec;
use crate::utils::AppResult;

/// 自动 Bot 的身份：同引擎 + 同 cwd（无 cwd = 家目录模式）。
fn is_engine_bot_for(bot: &Bot, engine_id: &str, cwd: Option<&str>) -> bool {
    bot.auto_created
        && bot.engine_id.trim() == engine_id
        && normalized_cwd(bot.cwd.as_deref()) == cwd
}

fn engine_bot_name(label: &str, engine_id: &str) -> String {
    let base = label.trim();
    let base = if base.is_empty() { engine_id } else { base };
    base.chars().take(NAME_MAX).collect()
}

impl BotService {
    /// 找到（或创建）该引擎在该 cwd 下的默认 Bot。cwd 不存在时退回家目录模式。
    pub async fn ensure_engine_bot(&self, engine_id: &str, cwd: Option<&str>) -> AppResult<Bot> {
        let engine_id = engine_id.trim();
        let cwd = normalized_cwd(cwd).filter(|cwd| Path::new(cwd).is_dir());
        let _guard = self.auto_create_lock.lock().await;
        let _file = self.file_lock("auto-create")?;
        if let Some(bot) = self
            .list_bots()
            .into_iter()
            .find(|bot| is_engine_bot_for(bot, engine_id, cwd))
        {
            return Ok(bot);
        }
        let engine = engine_spec(&self.app_paths, engine_id)?;
        let draft = Bot {
            id: String::new(),
            name: engine_bot_name(&engine.label, engine_id),
            avatar: String::new(),
            color: String::new(),
            persona: String::new(),
            engine_id: engine_id.to_string(),
            cwd: cwd.map(str::to_string),
            auto_approve_kinds: Vec::new(),
            acp_session_id: None,
            // 自动建的 Bot 默认不进其他设备的通讯录，需要时用户手动开共享。
            remote_shared: false,
            remote_policy: Default::default(),
            remote_allow_kinds: Vec::new(),
            created_at: 0,
            updated_at: 0,
            auto_created: true,
            pet_id: None,
        };
        self.save(draft).await
    }
}

#[cfg(test)]
#[path = "engine_bot_tests.rs"]
mod tests;
