//! Bot 联系人：常驻的 ACP 对话主体（人设 + 固定工作目录 + 一条长期线程）。
//!
//! 一个 Bot = 引擎 + 人设 + cwd + 记住的 `acpSessionId`。对话本身仍是普通的
//! ACP chat，chatId 固定为 `bot-{id}`——界面标签与 IM 入站共用同一个活进程，
//! 谁先到谁拉起，另一方直接附着。
//!
//! 人设注入（ACP 没有 system prompt 字段）：
//! - 不指定 cwd：Bot 住在自己的家目录 `<data>/bots/<id>/home/`，人设写成
//!   `CLAUDE.md` + `AGENTS.md`，claude / codex 原生读取，压缩上下文也不丢；
//! - 绑定项目 cwd：不往用户仓库写文件，新线程的第一条消息带隐藏前言。
//!
//! 存储与 Automations 同一先例（文件，免 DB migration）：
//! `<data>/bots/<id>/bot.json`。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::events::EventEmitter;
use crate::services::AcpLaunchSpec;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;
use tracing::info;
use uuid::Uuid;

use crate::services::acp_engine::{ccpanes_mcp_servers, engine_spec, resolve_engine_launch};
use crate::services::bot_mesh::RemotePolicy;
use crate::services::{AcpChatEvent, AcpChatPhase, AcpChatService, AcpChatSnapshot};
use crate::utils::AppPaths;
use crate::utils::{AppError, AppResult};

mod ask;
mod engine_bot;

pub use ask::{BotAskRegistry, BotAskReply, ExternalTurn};

pub const BOTS_CHANGED_EVENT: &str = "bots-changed";
pub use crate::services::acp_chat_service::bridge::BOT_CHAT_PREFIX;
/// 界面据此在用户气泡上标出「来自 IM」。
pub const EXTERNAL_PROMPT_EVENT_KIND: &str = "external_prompt";

const NAME_MAX: usize = 40;
const PERSONA_MAX: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bot {
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// 单个 emoji（空 = 用名字首字）。
    #[serde(default)]
    pub avatar: String,
    /// 头像底色（CSS 颜色）。
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub persona: String,
    /// ACP 引擎 id（内置或 engines.json 自定义）。
    pub engine_id: String,
    /// 绑定的项目目录；None = 住在 Bot 自己的家目录。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub auto_approve_kinds: Vec<String>,
    /// 当前长期线程。None = 下次启动开新线程。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    /// 是否对已配对的其他设备可见、可收远程消息（Bot 组网，docs/112 §5）。
    #[serde(default = "default_true")]
    pub remote_shared: bool,
    /// 远程消息开启的回合用哪一档权限（默认 ask_origin）。
    #[serde(default)]
    pub remote_policy: RemotePolicy,
    /// `allowlist` 档自动放行的 ACP ToolKind。
    #[serde(default)]
    pub remote_allow_kinds: Vec<String>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    /// 由 Agent Chat 的「@引擎」自动创建的默认 Bot（同引擎同 cwd 复用一个）。
    /// 旧 bot.json 缺字段 = false；为 false 时不写盘，保持旧文件形状。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_created: bool,
    /// 桌宠形象（ccchan 皮肤 id）；None = 用桌宠设置里的默认角色。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pet_id: Option<String>,
}

fn default_true() -> bool {
    true
}

/// 列表视图：Bot 本体 + 运行态。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BotSummary {
    #[serde(flatten)]
    pub bot: Bot,
    pub chat_id: String,
    pub effective_cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<AcpChatPhase>,
    /// 引擎不弹权限请求（`grok` / `claudeBypass`）：非 full 的远程策略执行不了，
    /// 远程消息会被拒绝。策略对话框据此明示。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_policy_unenforceable: Option<&'static str>,
}

/// 外部消息的来源，进 `external_prompt` 事件载荷：IM 入站，或另一个
/// Agent Chat 里的 `@Bot`（带来源 chatId，界面据此标注并回跳）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotMessageOrigin {
    Im,
    Chat {
        from_chat_id: String,
    },
    /// 其他设备 / 其他 Bot 经组网送来（docs/112 §5）。界面靠 `user_prompt` 画气泡。
    Remote,
}

impl BotMessageOrigin {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Im => "im",
            Self::Chat { .. } => "chat",
            Self::Remote => "remote",
        }
    }

    /// `user_prompt` 事件里的 origin（docs/112 §3.2）。`chat`（界面 `@Bot`）
    /// 不是移动端来源，桌面的 `user_prompt` 处理器忽略它，气泡由 `external_prompt` 画。
    pub fn as_prompt_origin(&self) -> &'static str {
        match self {
            Self::Im => "im",
            Self::Chat { .. } => "chat",
            Self::Remote => "device:unknown",
        }
    }

    /// `external_prompt` 公告的载荷（`origin` 保持字符串，旧前端照常识别 "im"）。
    pub fn announce_payload(&self, text: &str, prompt_id: &str) -> Value {
        let mut payload = serde_json::json!({
            "text": text,
            "origin": self.kind(),
            "promptId": prompt_id,
        });
        if let Self::Chat { from_chat_id } = self {
            payload["fromChatId"] = Value::String(from_chat_id.clone());
        }
        payload
    }
}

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

struct BotFileLock(std::fs::File);
impl Drop for BotFileLock {
    fn drop(&mut self) {
        // Closing the handle alone may be delayed by a concurrent fork.
        let _ = self.0.unlock();
    }
}

/// 外部回合的附加选项（组网投递用）。
#[derive(Debug, Clone, Default)]
pub struct ExternalTurnOptions {
    pub(crate) admission: Option<RemoteAdmission>,
    /// `user_prompt.origin`；None = 按 `BotMessageOrigin` 的默认值。
    pub prompt_origin: Option<String>,
    /// 本回合专用的自动放行集合（远程权限策略）：挂在被接纳的回合上，随回合结束
    /// 失效（`AcpChatService::prompt_and_wait_with`），会话级设置不动。
    pub auto_approve_override: Option<Vec<String>>,
    /// 本条公告的额外字段（来源设备 / Bot、traceId 等），进 `external_prompt` 载荷。
    pub announce_extra: Option<Value>,
}

/// 桌宠形象 id：去空白，空串视为未设置。
fn normalized_pet_id(pet_id: Option<String>) -> Option<String> {
    pet_id
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
}

pub fn bot_chat_id(bot_id: &str) -> String {
    format!("{BOT_CHAT_PREFIX}{bot_id}")
}

fn valid_bot_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn persona_markdown(bot: &Bot) -> String {
    let persona = bot.persona.trim();
    let mut out = format!(
        "# {}\n\n<!-- 由 CC-Panes 管理：在 Bot 设置里修改人设，此文件会被覆盖。 -->\n\n",
        bot.name.trim()
    );
    if persona.is_empty() {
        out.push_str(&format!(
            "你是「{}」，一个乐于助人的助手。\n",
            bot.name.trim()
        ));
    } else {
        out.push_str(persona);
        out.push('\n');
    }
    out
}

/// 项目 cwd 模式下新线程首条消息的隐藏前言。
fn persona_preamble(bot: &Bot) -> Option<String> {
    let persona = bot.persona.trim();
    if persona.is_empty() {
        return None;
    }
    Some(format!(
        "[Bot 设定：以下是你在本对话中的身份与工作方式，请始终遵守，不必复述]\n名字：{}\n\n{}",
        bot.name.trim(),
        persona
    ))
}

/// 本条外部消息的公告事件（`external_prompt` 且 `promptId` 相同）。
pub fn is_own_external_prompt(event: &AcpChatEvent, chat_id: &str, prompt_id: &str) -> bool {
    event.chat_id == chat_id
        && event.kind == EXTERNAL_PROMPT_EVENT_KIND
        && event.payload["promptId"].as_str() == Some(prompt_id)
}

/// 从事件流里拼出一轮的助手文本（只取主 agent 的 `agent_message_chunk`，
/// 子 agent 的输出不发回 IM）。从本条消息的 `external_prompt` 开始（之前的
/// 是排队期间界面里那一轮的输出），遇到 `turn_ended` 即止。
pub fn collect_reply_text<'a>(
    chat_id: &str,
    prompt_id: &str,
    events: impl IntoIterator<Item = &'a AcpChatEvent>,
) -> String {
    let mut text = String::new();
    let mut started = false;
    for event in events {
        if event.chat_id != chat_id {
            continue;
        }
        if !started {
            started = is_own_external_prompt(event, chat_id, prompt_id);
            continue;
        }
        if event.kind == "turn_ended" {
            break;
        }
        if event.kind != "update" {
            continue;
        }
        let update = &event.payload["update"];
        if update["sessionUpdate"].as_str() != Some("agent_message_chunk") {
            continue;
        }
        let is_subagent = update["_meta"]["claudeCode"]["parentToolUseId"]
            .as_str()
            .is_some_and(|parent| !parent.is_empty());
        if is_subagent {
            continue;
        }
        let content = &update["content"];
        if content["type"].as_str().unwrap_or("text") == "text" {
            if let Some(chunk) = content["text"].as_str() {
                text.push_str(chunk);
            }
        }
    }
    text.trim().to_string()
}

/// Host-specific launch preparation. The daemon has no access to native DSH account selection.
pub type PrepareLaunch = Arc<
    dyn Fn(AcpLaunchSpec) -> futures_util::future::BoxFuture<'static, AppResult<AcpLaunchSpec>>
        + Send
        + Sync,
>;

pub struct BotRuntime {
    pub runtime: tokio::runtime::Handle,
    pub events: Arc<dyn EventEmitter>,
    pub prepare_dsh: Option<PrepareLaunch>,
}

impl BotRuntime {
    pub fn emit_changed(&self) {
        let _ = self.events.emit(BOTS_CHANGED_EVENT, Value::Null);
    }
}

pub struct BotService {
    dir: PathBuf,
    acp: Arc<AcpChatService>,
    app_paths: Arc<AppPaths>,
    /// 生命周期锁（每个 Bot 一把）：启动 / 换线程 / 改配置 / 删除互斥，
    /// 只在这些短动作期间持有，**不**跨回合。
    lifecycle_locks: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// IM 提交队列锁（每个 Bot 一把）：外部消息按到达顺序串行，持有整轮；
    /// 与生命周期锁分开，长回合不挡开新话题 / 删除 / 界面启动。
    queue_locks: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// 界面 `@Bot` 发起的在途请求（取消用）。
    asks: BotAskRegistry,
    /// 「@引擎」自动建 Bot 的串行锁：同引擎同 cwd 只建一个。
    auto_create_lock: Mutex<()>,
}

impl BotService {
    pub fn new(dir: PathBuf, acp: Arc<AcpChatService>, app_paths: Arc<AppPaths>) -> Self {
        Self {
            dir,
            acp,
            app_paths,
            lifecycle_locks: std::sync::Mutex::new(HashMap::new()),
            queue_locks: std::sync::Mutex::new(HashMap::new()),
            asks: BotAskRegistry::default(),
            auto_create_lock: Mutex::new(()),
        }
    }

    fn bot_dir(&self, bot_id: &str) -> AppResult<PathBuf> {
        let id = bot_id.trim();
        if !valid_bot_id(id) {
            return Err(AppError::coded("BOT_BAD_ID", "Bot id is invalid"));
        }
        Ok(self.dir.join(id))
    }

    pub fn home_dir(&self, bot_id: &str) -> AppResult<PathBuf> {
        Ok(self.bot_dir(bot_id)?.join("home"))
    }

    fn effective_cwd(&self, bot: &Bot) -> AppResult<String> {
        match bot
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty())
        {
            Some(cwd) => Ok(cwd.to_string()),
            None => Ok(self.home_dir(&bot.id)?.to_string_lossy().into_owned()),
        }
    }

    // Lock a stable sibling, never the JSON file that is replaced by rename.
    // Locks also cover asynchronous thread resets and persistence after ACP startup.
    fn file_lock(&self, bot_id: &str) -> AppResult<BotFileLock> {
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

    fn lifecycle_lock(&self, bot_id: &str) -> Arc<Mutex<()>> {
        lock_in(&self.lifecycle_locks, bot_id)
    }

    fn queue_lock(&self, bot_id: &str) -> Arc<Mutex<()>> {
        lock_in(&self.queue_locks, bot_id)
    }

    async fn chat_phase(&self, chat_id: &str) -> Option<AcpChatPhase> {
        self.acp
            .snapshot(chat_id)
            .await
            .map(|snapshot| snapshot.phase)
    }

    /// Called under the per-bot file lock. A new owner must acquire this lock
    /// before starting the engine, and owns the ACP chat lock until the child exits.
    async fn require_local_owner(&self, bot_id: &str) -> AppResult<()> {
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

    /// 停掉 Bot 的会话：先取消进行中的回合（IM 那边会收到「已取消」），再停进程。
    async fn stop_chat(&self, chat_id: &str) {
        let _ = self.acp.cancel(chat_id).await;
        let _ = self.acp.stop(chat_id).await;
    }

    pub fn list_bots(&self) -> Vec<Bot> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut bots: Vec<Bot> = entries
            .flatten()
            .filter_map(|entry| std::fs::read_to_string(entry.path().join("bot.json")).ok())
            .filter_map(|raw| serde_json::from_str::<Bot>(&raw).ok())
            .filter(|bot| valid_bot_id(&bot.id))
            .collect();
        bots.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.name.cmp(&b.name)));
        bots
    }

    pub async fn list(&self) -> Vec<BotSummary> {
        let mut out = Vec::new();
        for bot in self.list_bots() {
            let chat_id = bot_chat_id(&bot.id);
            let phase = self
                .acp
                .snapshot(&chat_id)
                .await
                .map(|snapshot| snapshot.phase);
            let effective_cwd = self.effective_cwd(&bot).unwrap_or_default();
            let remote_policy_unenforceable =
                crate::services::bot_mesh::policy::unenforceable_reason(&bot.engine_id);
            out.push(BotSummary {
                bot,
                chat_id,
                effective_cwd,
                phase,
                remote_policy_unenforceable,
            });
        }
        out
    }

    /// 可用的 ACP 引擎 id（内置 + engines.json），MCP 报「引擎不存在」时列给调用方。
    pub fn engine_ids(&self) -> Vec<String> {
        crate::services::acp_engine::resolved_engines(&self.app_paths)
            .into_iter()
            .map(|engine| engine.id)
            .collect()
    }

    pub fn get(&self, bot_id: &str) -> AppResult<Bot> {
        let path = self.bot_dir(bot_id)?.join("bot.json");
        let raw = std::fs::read_to_string(&path)
            .map_err(|_| AppError::coded("BOT_NOT_FOUND", format!("Bot not found: {bot_id}")))?;
        serde_json::from_str(&raw)
            .map_err(|error| AppError::from(format!("Corrupt bot file: {error}")))
    }

    /// 按名字（不分大小写）或 id 查找，IM 的 `/to <name>` 用。
    pub fn find(&self, name_or_id: &str) -> Option<Bot> {
        let needle = name_or_id.trim();
        if needle.is_empty() {
            return None;
        }
        let bots = self.list_bots();
        bots.iter()
            .find(|bot| bot.id == needle)
            .or_else(|| {
                bots.iter()
                    .find(|bot| bot.name.trim().eq_ignore_ascii_case(needle))
            })
            .cloned()
    }

    fn write(&self, bot: &Bot) -> AppResult<()> {
        let dir = self.bot_dir(&bot.id)?;
        std::fs::create_dir_all(&dir)
            .map_err(|error| AppError::from(format!("Unable to create bot dir: {error}")))?;
        let raw =
            serde_json::to_string_pretty(bot).map_err(|error| AppError::from(error.to_string()))?;
        let tmp = dir.join("bot.json.tmp");
        std::fs::write(&tmp, raw)
            .and_then(|_| std::fs::rename(&tmp, dir.join("bot.json")))
            .map_err(|error| AppError::from(format!("Unable to write bot: {error}")))
    }

    fn write_home(&self, bot: &Bot) -> AppResult<()> {
        let home = self.home_dir(&bot.id)?;
        std::fs::create_dir_all(&home)
            .map_err(|error| AppError::from(format!("Unable to create bot home: {error}")))?;
        let content = persona_markdown(bot);
        for name in ["CLAUDE.md", "AGENTS.md"] {
            std::fs::write(home.join(name), &content)
                .map_err(|error| AppError::from(format!("Unable to write {name}: {error}")))?;
        }
        Ok(())
    }

    /// 新建（id 为空）或更新。只接受用户可编辑字段；线程 id 与时间戳以磁盘为准。
    /// 改了引擎或工作目录时，旧线程属于别的引擎 / 目录，不能再续接：忘掉线程 id
    /// 并停掉正在跑的会话，下次启动是全新会话。
    ///
    /// 远程设置（`remoteShared` / `remotePolicy` / `remoteAllowKinds`）也以磁盘为准：
    /// 只能经 [`Self::save_remote_settings`]（`update_remote_settings`，带 full 二次确认）
    /// 修改，编辑器整体回写或旧客户端带来的值不生效。新建时 full 降为 ask_origin。
    pub async fn save(&self, draft: Bot) -> AppResult<Bot> {
        self.save_with(draft, RemoteFields::FromDisk).await
    }

    /// Agent updates may never inherit an old, more permissive policy from a stale edit.
    pub async fn save_from_tool(&self, draft: Bot) -> AppResult<Bot> {
        self.save_with(draft, RemoteFields::Agent).await
    }

    /// 只给 `BotMeshService::update_remote_settings` 用：远程设置取 `bot` 里的值。
    pub(crate) async fn save_remote_settings(&self, bot: Bot) -> AppResult<Bot> {
        self.save_with(bot, RemoteFields::FromDraft).await
    }

    async fn save_with(&self, draft: Bot, remote: RemoteFields) -> AppResult<Bot> {
        let name = draft.name.trim();
        if name.is_empty() {
            return Err(AppError::coded(
                "BOT_NAME_REQUIRED",
                "Bot name cannot be empty",
            ));
        }
        if name.chars().count() > NAME_MAX {
            return Err(AppError::coded("BOT_NAME_TOO_LONG", "Bot name is too long"));
        }
        if draft.persona.chars().count() > PERSONA_MAX {
            return Err(AppError::coded(
                "BOT_PERSONA_TOO_LONG",
                "Bot persona is too long",
            ));
        }
        if let Some(cwd) = draft
            .cwd
            .as_deref()
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty())
        {
            if !Path::new(cwd).is_dir() {
                return Err(AppError::coded_with_params(
                    "BOT_CWD_INVALID",
                    format!("Bot cwd does not exist: {cwd}"),
                    HashMap::from([("cwd".to_string(), cwd.to_string())]),
                ));
            }
        }
        engine_spec(&self.app_paths, &draft.engine_id)?;
        let is_new = draft.id.trim().is_empty();
        let lock = (!is_new).then(|| self.lifecycle_lock(draft.id.trim()));
        let _guard = match &lock {
            Some(lock) => Some(lock.lock().await),
            None => None,
        };
        let _file = (!is_new)
            .then(|| self.file_lock(draft.id.trim()))
            .transpose()?;
        let now = Utc::now().timestamp_millis();
        let mut reset_thread = false;
        let mut bot = if is_new {
            // 新建时 auto_created 取草稿（只有 ensure_engine_bot 会置 true）。
            Bot {
                id: Uuid::new_v4().to_string(),
                created_at: now,
                acp_session_id: None,
                ..draft.clone()
            }
        } else {
            let existing = self.get(&draft.id)?;
            if draft.updated_at != existing.updated_at && remote != RemoteFields::FromDisk {
                return Err(AppError::coded(
                    "BOT_CHANGED",
                    "Bot changed during this edit; refresh and retry",
                ));
            }
            reset_thread =
                remote != RemoteFields::FromDraft && thread_identity_changed(&existing, &draft);
            merge_existing(&existing, &draft, remote)
        };
        if is_new && remote == RemoteFields::Agent {
            bot.remote_shared = false;
            bot.auto_approve_kinds.clear();
            bot.remote_allow_kinds.clear();
            bot.remote_policy = RemotePolicy::AskOrigin;
        }
        if is_new && remote == RemoteFields::FromDisk {
            bot.remote_policy = downgrade_unconfirmed_full(bot.remote_policy);
        }
        bot.name = name.to_string();
        bot.cwd = bot
            .cwd
            .map(|cwd| cwd.trim().to_string())
            .filter(|cwd| !cwd.is_empty());
        bot.pet_id = normalized_pet_id(bot.pet_id.take());
        bot.updated_at = now.max(bot.updated_at.saturating_add(1));
        if reset_thread {
            self.require_local_owner(&bot.id).await?;
            bot.acp_session_id = None;
            self.stop_chat(&bot_chat_id(&bot.id)).await;
            info!(bot = %bot.id, "bot engine or cwd changed; thread reset");
        }
        self.write(&bot)?;
        // 家目录总是建好（换回家目录模式时人设立刻生效）。
        self.write_home(&bot)?;
        Ok(bot)
    }

    pub async fn delete(&self, bot_id: &str) -> AppResult<()> {
        let dir = self.bot_dir(bot_id)?;
        let chat_id = bot_chat_id(bot_id);
        // 先取消进行中的回合，再拿生命周期锁（锁不跨回合，不会被长回合挡住）。
        let _ = self.acp.cancel(&chat_id).await;
        let lock = self.lifecycle_lock(bot_id);
        let _guard = lock.lock().await;
        let _file = self.file_lock(bot_id)?;
        self.require_local_owner(bot_id).await?;
        self.stop_chat(&chat_id).await;
        if dir.exists() {
            std::fs::remove_dir_all(&dir)
                .map_err(|error| AppError::from(format!("Unable to delete bot: {error}")))?;
        }
        Ok(())
    }

    /// 开新话题：停掉当前进程并忘掉线程 id，下次启动是全新会话。
    pub async fn new_thread(&self, bot_id: &str) -> AppResult<Bot> {
        let chat_id = bot_chat_id(bot_id);
        self.get(bot_id)?;
        let _ = self.acp.cancel(&chat_id).await;
        let lock = self.lifecycle_lock(bot_id);
        let _guard = lock.lock().await;
        let _file = self.file_lock(bot_id)?;
        self.require_local_owner(bot_id).await?;
        let mut bot = self.get(bot_id)?;
        self.stop_chat(&chat_id).await;
        bot.acp_session_id = None;
        bot.updated_at = Utc::now()
            .timestamp_millis()
            .max(bot.updated_at.saturating_add(1));
        self.write(&bot)?;
        Ok(bot)
    }

    /// 确保 Bot 的会话在跑：已在跑就直接返回快照，否则按记住的线程续接。
    pub async fn ensure_started(
        &self,
        app: &BotRuntime,
        bot_id: &str,
    ) -> AppResult<AcpChatSnapshot> {
        // 已在跑（含回合进行中）直接返回，不排任何锁。
        if let Some(snapshot) = self.live_snapshot(bot_id).await {
            return Ok(snapshot);
        }
        let lock = self.lifecycle_lock(bot_id);
        let _guard = lock.lock().await;
        self.ensure_started_locked(app, bot_id).await
    }

    pub async fn is_running_here(&self, bot_id: &str) -> bool {
        self.live_snapshot(bot_id).await.is_some()
    }

    async fn live_snapshot(&self, bot_id: &str) -> Option<AcpChatSnapshot> {
        self.acp
            .snapshot(&bot_chat_id(bot_id))
            .await
            .filter(|snapshot| {
                !matches!(snapshot.phase, AcpChatPhase::Exited | AcpChatPhase::Failed)
            })
    }

    async fn ensure_started_locked(
        &self,
        app: &BotRuntime,
        bot_id: &str,
    ) -> AppResult<AcpChatSnapshot> {
        let chat_id = bot_chat_id(bot_id);
        if let Some(snapshot) = self.live_snapshot(bot_id).await {
            return Ok(snapshot);
        }
        let _file = self.file_lock(bot_id)?;
        self.require_local_owner(bot_id).await?;
        let mut bot = self.get(bot_id)?;
        let cwd = self.effective_cwd(&bot)?;
        if bot.cwd.is_none() {
            self.write_home(&bot)?;
        }
        if app.prepare_dsh.is_none()
            && crate::services::acp_engine::desktop_required(&bot.engine_id)
        {
            return Err(AppError::coded(
                "DESKTOP_REQUIRED",
                "This bot requires desktop authentication or launch preparation",
            ));
        }
        let engine = engine_spec(&self.app_paths, &bot.engine_id)?;
        let mut spec = tokio::task::spawn_blocking({
            let cwd = cwd.clone();
            move || resolve_engine_launch(&engine, &cwd)
        })
        .await
        .map_err(|error| AppError::from(error.to_string()))??;
        spec.mcp_servers = ccpanes_mcp_servers(&self.app_paths, &chat_id);
        if spec.engine_id == "dsh" {
            let prepare = app.prepare_dsh.as_ref().ok_or_else(|| {
                AppError::coded(
                    "DESKTOP_REQUIRED",
                    "This bot requires desktop DSH launch preparation",
                )
            })?;
            spec = prepare(spec).await?;
        }
        spec.resume_acp_session_id = bot.acp_session_id.clone();
        spec.auto_approve_kinds = bot.auto_approve_kinds.clone();
        let requested = bot.acp_session_id.clone();
        let snapshot = self
            .acp
            .start(app.events.clone(), chat_id.clone(), spec)
            .await?;

        let fresh = requested.is_none() || snapshot.acp_session_id != requested;
        if fresh {
            if bot.cwd.is_some() {
                self.acp
                    .set_next_prompt_preamble(&chat_id, persona_preamble(&bot));
            }
            if let Some(id) = snapshot.acp_session_id.clone() {
                // 历史列表里显示 Bot 名（user 来源，agent 标题不会覆盖）。
                let _ = self.acp.rename_chat_history(&id, &bot.name);
                bot.acp_session_id = Some(id);
                bot.updated_at = Utc::now()
                    .timestamp_millis()
                    .max(bot.updated_at.saturating_add(1));
                self.write(&bot)?;
                app.emit_changed();
            }
        }
        info!(bot = %bot.id, fresh, "bot chat started");
        Ok(snapshot)
    }

    pub async fn cancel(&self, bot_id: &str) -> AppResult<()> {
        self.acp.cancel(&bot_chat_id(bot_id)).await
    }
}

fn lock_in(
    locks: &std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    bot_id: &str,
) -> Arc<Mutex<()>> {
    locks
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entry(bot_id.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

fn normalized_cwd(cwd: Option<&str>) -> Option<&str> {
    cwd.map(str::trim).filter(|cwd| !cwd.is_empty())
}

/// 引擎或工作目录变了 = 线程身份变了（旧线程不能在新引擎 / 新目录下续接）。
fn thread_identity_changed(existing: &Bot, draft: &Bot) -> bool {
    existing.engine_id.trim() != draft.engine_id.trim()
        || normalized_cwd(existing.cwd.as_deref()) != normalized_cwd(draft.cwd.as_deref())
}

/// 保存时远程设置取哪一份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteFields {
    /// 编辑器 / IM 等普通保存：以磁盘为准。
    FromDisk,
    /// `update_remote_settings`：取草稿里的。
    FromDraft,
    Agent,
}

/// 更新已有 Bot：身份、线程、时间戳以磁盘为准；远程设置按 `remote` 取。
fn merge_existing(existing: &Bot, draft: &Bot, remote: RemoteFields) -> Bot {
    let mut bot = Bot {
        id: existing.id.clone(),
        created_at: existing.created_at,
        acp_session_id: existing.acp_session_id.clone(),
        // 自动 / 手建身份以磁盘为准，编辑器改不了。
        auto_created: existing.auto_created,
        ..draft.clone()
    };
    if remote == RemoteFields::FromDraft {
        return Bot {
            remote_shared: draft.remote_shared,
            remote_policy: draft.remote_policy,
            remote_allow_kinds: draft.remote_allow_kinds.clone(),
            ..existing.clone()
        };
    }
    if remote == RemoteFields::Agent {
        bot.auto_approve_kinds = existing.auto_approve_kinds.clone();
    }
    bot.remote_shared = existing.remote_shared;
    bot.remote_policy = existing.remote_policy;
    bot.remote_allow_kinds = existing.remote_allow_kinds.clone();
    bot
}

/// 新建时没有经过 full 二次确认：降为默认档。
fn downgrade_unconfirmed_full(policy: RemotePolicy) -> RemotePolicy {
    if policy == RemotePolicy::Full {
        RemotePolicy::AskOrigin
    } else {
        policy
    }
}

#[cfg(test)]
#[path = "bot_service_tests.rs"]
mod tests;
