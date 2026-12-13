//! Bot 管理的 MCP 面：`create_bot` / `update_bot` / `get_bot`（只在 `/mcp-full`，走 ctl）。
//!
//! 权限边界：
//! - 远程设置（`remoteShared` / `remotePolicy` / `remoteAllowKinds`）与本地自动放行
//!   （`autoApproveKinds`）**不经 MCP 设置**：新建时固定为最保守值（不共享、ask_origin、
//!   空放行），更新时一律以磁盘为准。放宽只能在桌面 UI 做——否则 agent 可以造一个
//!   全放行的 Bot 再给它发消息，绕过人工审批。参数结构 `deny_unknown_fields`，
//!   传了这些字段直接报错而不是静默忽略。
//! - 不开放删除：Bot 没有可逆的归档，删除会连家目录一起清掉（CLAUDE.md「给 MCP 开放
//!   删除前先问能不能换成可逆操作」），继续只留在 UI。
use super::*;
use crate::services::bot_mesh::RemotePolicy;
use crate::services::bot_service::bot_chat_id;
use crate::services::{Bot, BotService};
use crate::utils::AppError;

const AVATAR_MAX_CHARS: usize = 16;
const COLOR_MAX_CHARS: usize = 32;
const PET_ID_MAX_CHARS: usize = 64;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct McpCreateBotParams {
    /// Bot 名字（必填，≤40 字）
    pub(super) name: String,
    /// ACP 引擎 id（如 claude / codex / gemini，或 engines.json 自定义的）
    pub(super) engine_id: String,
    /// 人设 / 系统提示（≤20000 字）
    #[serde(default)]
    pub(super) persona: Option<String>,
    /// 绑定的项目目录（须已存在）；省略 = 住在 Bot 自己的家目录
    #[serde(default)]
    pub(super) cwd: Option<String>,
    /// 头像：单个 emoji；省略 = 用名字首字
    #[serde(default)]
    pub(super) avatar: Option<String>,
    /// 头像底色（CSS 颜色）
    #[serde(default)]
    pub(super) color: Option<String>,
    /// 桌宠形象 id（ccchan 皮肤）；省略 = 默认角色
    #[serde(default)]
    pub(super) pet_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct McpUpdateBotParams {
    /// 目标 Bot：id 或名字
    pub(super) bot: String,
    #[serde(default)]
    pub(super) name: Option<String>,
    /// 改引擎会结束当前线程，下次对话是新会话
    #[serde(default)]
    pub(super) engine_id: Option<String>,
    #[serde(default)]
    pub(super) persona: Option<String>,
    /// 改目录会结束当前线程；空串 = 改回 Bot 家目录
    #[serde(default)]
    pub(super) cwd: Option<String>,
    #[serde(default)]
    pub(super) avatar: Option<String>,
    #[serde(default)]
    pub(super) color: Option<String>,
    /// 空串 = 恢复默认角色
    #[serde(default)]
    pub(super) pet_id: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(super) struct McpGetBotParams {
    /// 目标 Bot：id 或名字
    pub(super) bot: String,
}

fn bot_service(handler: &McpToolHandler) -> Option<Arc<BotService>> {
    handler
        .state
        .app_handle
        .try_state::<Arc<BotService>>()
        .map(|s| s.inner().clone())
}

fn error_json(code: &str, message: &str) -> String {
    serde_json::json!({"error": {"code": code, "message": message}}).to_string()
}

fn app_error_json(error: &AppError) -> String {
    error_json(error.code().unwrap_or("BOT_ERROR"), error.message())
}

fn check_len(field: &str, value: Option<&str>, max: usize) -> std::result::Result<(), String> {
    match value {
        Some(value) if value.trim().chars().count() > max => {
            Err(format!("{field} 过长（上限 {max} 字）"))
        }
        _ => Ok(()),
    }
}

fn check_cosmetics(
    avatar: Option<&str>,
    color: Option<&str>,
    pet_id: Option<&str>,
) -> std::result::Result<(), String> {
    check_len("avatar", avatar, AVATAR_MAX_CHARS)?;
    check_len("color", color, COLOR_MAX_CHARS)?;
    check_len("petId", pet_id, PET_ID_MAX_CHARS)
}

fn trimmed(value: Option<String>) -> String {
    value.map(|v| v.trim().to_string()).unwrap_or_default()
}

/// 新建草稿：权限相关字段固定为最保守值（与「@引擎」自动建 Bot 同口径：不共享）。
pub(super) fn create_draft(params: McpCreateBotParams) -> std::result::Result<Bot, String> {
    check_cosmetics(
        params.avatar.as_deref(),
        params.color.as_deref(),
        params.pet_id.as_deref(),
    )?;
    Ok(Bot {
        id: String::new(),
        name: params.name,
        avatar: trimmed(params.avatar),
        color: trimmed(params.color),
        persona: params.persona.unwrap_or_default(),
        engine_id: params.engine_id.trim().to_string(),
        cwd: params.cwd,
        auto_approve_kinds: Vec::new(),
        acp_session_id: None,
        remote_shared: false,
        remote_policy: RemotePolicy::AskOrigin,
        remote_allow_kinds: Vec::new(),
        created_at: 0,
        updated_at: 0,
        auto_created: false,
        pet_id: params.pet_id,
    })
}

/// 更新草稿：只覆盖传了的展示 / 人设字段；权限相关字段原样取磁盘值
/// （`BotService::save` 对远程设置也以磁盘为准，这里再守一层，自动放行同理）。
pub(super) fn apply_update(
    existing: &Bot,
    params: McpUpdateBotParams,
) -> std::result::Result<Bot, String> {
    check_cosmetics(
        params.avatar.as_deref(),
        params.color.as_deref(),
        params.pet_id.as_deref(),
    )?;
    let mut bot = existing.clone();
    if let Some(name) = params.name {
        bot.name = name;
    }
    if let Some(engine_id) = params.engine_id {
        bot.engine_id = engine_id.trim().to_string();
    }
    if let Some(persona) = params.persona {
        bot.persona = persona;
    }
    if let Some(cwd) = params.cwd {
        bot.cwd = Some(cwd.trim().to_string()).filter(|cwd| !cwd.is_empty());
    }
    if let Some(avatar) = params.avatar {
        bot.avatar = avatar.trim().to_string();
    }
    if let Some(color) = params.color {
        bot.color = color.trim().to_string();
    }
    if let Some(pet_id) = params.pet_id {
        bot.pet_id = Some(pet_id);
    }
    bot.auto_approve_kinds = existing.auto_approve_kinds.clone();
    bot.remote_shared = existing.remote_shared;
    bot.remote_policy = existing.remote_policy;
    bot.remote_allow_kinds = existing.remote_allow_kinds.clone();
    Ok(bot)
}

/// 改引擎 / 目录会停掉 Bot 正在跑的会话——调用方就是这个 Bot 时等于把自己杀掉。
pub(super) fn resets_own_thread(caller_bot: Option<&str>, existing: &Bot, draft: &Bot) -> bool {
    fn normalized(cwd: Option<&str>) -> Option<&str> {
        cwd.map(str::trim).filter(|c| !c.is_empty())
    }
    caller_bot == Some(existing.id.as_str())
        && (existing.engine_id.trim() != draft.engine_id.trim()
            || normalized(existing.cwd.as_deref()) != normalized(draft.cwd.as_deref()))
}

/// 返回给调用方的摘要（不含线程 id 等内部字段）。
fn bot_view(service: &BotService, bot: &Bot) -> serde_json::Value {
    let effective_cwd = bot
        .cwd
        .clone()
        .or_else(|| {
            service
                .home_dir(&bot.id)
                .ok()
                .map(|p| p.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    serde_json::json!({
        "botId": bot.id,
        "chatId": bot_chat_id(&bot.id),
        "name": bot.name,
        "engineId": bot.engine_id,
        "persona": bot.persona,
        "cwd": bot.cwd,
        "effectiveCwd": effective_cwd,
        "avatar": bot.avatar,
        "color": bot.color,
        "petId": bot.pet_id,
        "remoteShared": bot.remote_shared,
        "remotePolicy": bot.remote_policy.as_str(),
        "autoApproveKinds": bot.auto_approve_kinds,
    })
}

fn save_error_json(service: &BotService, error: &AppError) -> String {
    if error.code() == Some("ACP_ENGINE_UNKNOWN") {
        let ids = service.engine_ids().join(", ");
        return error_json(
            "ACP_ENGINE_UNKNOWN",
            &format!("{}（可用引擎：{ids}）", error.message()),
        );
    }
    app_error_json(error)
}

impl McpToolHandler {
    pub(super) async fn create_bot_impl(&self, params: McpCreateBotParams) -> String {
        let Some(service) = bot_service(self) else {
            return error_json("BOT_SERVICE_UNAVAILABLE", "Bot service is not ready");
        };
        let draft = match create_draft(params) {
            Ok(draft) => draft,
            Err(message) => return error_json("BOT_INVALID_PARAMS", &message),
        };
        match service.save(draft).await {
            Ok(bot) => {
                info!(bot = %bot.id, engine = %bot.engine_id, "mcp::create_bot");
                emit_bots_changed(self.state.ui.as_ref());
                let mut view = bot_view(&service, &bot);
                view["note"] = serde_json::Value::String(
                    "新建 Bot 默认不共享给其他设备、不自动放行工具；远程权限只能在桌面 UI 调整"
                        .into(),
                );
                view.to_string()
            }
            Err(error) => save_error_json(&service, &error),
        }
    }

    pub(super) async fn update_bot_impl(
        &self,
        params: McpUpdateBotParams,
        extensions: Extensions,
    ) -> String {
        let Some(service) = bot_service(self) else {
            return error_json("BOT_SERVICE_UNAVAILABLE", "Bot service is not ready");
        };
        let Some(existing) = service.find(&params.bot) else {
            return error_json(
                "BOT_NOT_FOUND",
                &format!(
                    "找不到 Bot '{}'（先用 list_contacts 查）",
                    params.bot.trim()
                ),
            );
        };
        let draft = match apply_update(&existing, params) {
            Ok(draft) => draft,
            Err(message) => return error_json("BOT_INVALID_PARAMS", &message),
        };
        let caller_bot = super::mesh_tools::caller_bot_from_extensions(&extensions);
        if resets_own_thread(caller_bot.as_deref(), &existing, &draft) {
            return error_json(
                "BOT_SELF_RESET",
                "不能在自己的会话里改自己的引擎或工作目录（会结束当前会话）；请让用户或其他会话来改",
            );
        }
        match service.save(draft).await {
            Ok(bot) => {
                info!(bot = %bot.id, "mcp::update_bot");
                emit_bots_changed(self.state.ui.as_ref());
                bot_view(&service, &bot).to_string()
            }
            Err(error) => save_error_json(&service, &error),
        }
    }

    pub(super) fn get_bot_impl(&self, params: McpGetBotParams) -> String {
        let Some(service) = bot_service(self) else {
            return error_json("BOT_SERVICE_UNAVAILABLE", "Bot service is not ready");
        };
        match service.find(&params.bot) {
            Some(bot) => bot_view(&service, &bot).to_string(),
            None => error_json(
                "BOT_NOT_FOUND",
                &format!(
                    "找不到 Bot '{}'（先用 list_contacts 查）",
                    params.bot.trim()
                ),
            ),
        }
    }
}

#[tool_router(router = bot_tool_router, vis = "pub(super)")]
impl McpToolHandler {
    /// 新建本机 Bot（常驻 ACP 对话：名字 + 引擎 + 人设 + 可选工作目录）。返回 botId / chatId。
    /// 新建的 Bot 不共享给其他设备、不自动放行工具；远程权限 / 自动放行只能在桌面 UI 改。
    #[tool]
    async fn create_bot(&self, Parameters(params): Parameters<McpCreateBotParams>) -> String {
        self.create_bot_impl(params).await
    }

    /// 修改本机 Bot 的名字 / 人设 / 引擎 / 工作目录 / 头像，只改传了的字段。
    /// 改引擎或目录会结束当前线程；远程权限与自动放行不能经此修改，也没有删除工具（删除只在 UI）。
    #[tool]
    async fn update_bot(
        &self,
        Parameters(params): Parameters<McpUpdateBotParams>,
        extensions: Extensions,
    ) -> String {
        self.update_bot_impl(params, extensions).await
    }

    /// 读本机某个 Bot 的完整设置（人设、引擎、目录、远程权限档），按 id 或名字查。
    #[tool]
    async fn get_bot(&self, Parameters(params): Parameters<McpGetBotParams>) -> String {
        self.get_bot_impl(params)
    }
}

/// 与 `bot_service::emit_changed` 相同：webview 允许时广播 `bots-changed`（payload `null`）。
pub(super) fn emit_bots_changed(ui: &dyn ports::OrchestratorUi) {
    if crate::webview_reliability::webview_emits_allowed() {
        let _ = ui.emit(events::BOTS_CHANGED, &serde_json::Value::Null);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn existing() -> Bot {
        let mut bot = create_draft(
            serde_json::from_value(serde_json::json!({"name": "Alice", "engineId": "claude"}))
                .unwrap(),
        )
        .unwrap();
        bot.id = "b1".into();
        // 用户在桌面 UI 里放宽过的权限。
        bot.remote_shared = true;
        bot.remote_policy = RemotePolicy::Full;
        bot.remote_allow_kinds = vec!["execute".into()];
        bot.auto_approve_kinds = vec!["*".into()];
        bot
    }

    #[test]
    fn create_locks_permission_fields_to_most_conservative() {
        let params: McpCreateBotParams = serde_json::from_value(serde_json::json!({
            "name": "Helper", "engineId": " codex ", "persona": "be nice", "avatar": " 🤖 "
        }))
        .unwrap();
        let bot = create_draft(params).unwrap();
        assert!(bot.id.is_empty(), "id is assigned by BotService::save");
        assert_eq!(bot.engine_id, "codex");
        assert_eq!(bot.avatar, "🤖");
        assert!(!bot.remote_shared);
        assert_eq!(bot.remote_policy, RemotePolicy::AskOrigin);
        assert!(bot.remote_allow_kinds.is_empty());
        assert!(bot.auto_approve_kinds.is_empty());
        assert!(!bot.auto_created);
    }

    #[test]
    fn params_reject_permission_fields_instead_of_ignoring_them() {
        for field in [
            "remotePolicy",
            "remoteShared",
            "remoteAllowKinds",
            "autoApproveKinds",
        ] {
            let mut create = serde_json::json!({"name": "x", "engineId": "claude"});
            create[field] = serde_json::json!("full");
            assert!(
                serde_json::from_value::<McpCreateBotParams>(create).is_err(),
                "create_bot must reject {field}"
            );
            let mut update = serde_json::json!({"bot": "b1"});
            update[field] = serde_json::json!(true);
            assert!(
                serde_json::from_value::<McpUpdateBotParams>(update).is_err(),
                "update_bot must reject {field}"
            );
        }
    }

    #[test]
    fn update_keeps_permission_fields_from_disk() {
        let existing = existing();
        let params: McpUpdateBotParams = serde_json::from_value(serde_json::json!({
            "bot": "b1", "name": "Alice 2", "persona": "new", "cwd": "  ", "petId": ""
        }))
        .unwrap();
        let bot = apply_update(&existing, params).unwrap();
        assert_eq!(bot.name, "Alice 2");
        assert_eq!(bot.persona, "new");
        assert_eq!(bot.cwd, None, "blank cwd moves the bot back home");
        assert!(bot.remote_shared);
        assert_eq!(bot.remote_policy, RemotePolicy::Full);
        assert_eq!(bot.remote_allow_kinds, vec!["execute".to_string()]);
        assert_eq!(bot.auto_approve_kinds, vec!["*".to_string()]);
    }

    #[test]
    fn cosmetic_fields_are_bounded() {
        let params: McpCreateBotParams = serde_json::from_value(serde_json::json!({
            "name": "x", "engineId": "claude", "avatar": "a".repeat(AVATAR_MAX_CHARS + 1)
        }))
        .unwrap();
        assert!(create_draft(params).is_err());
        let params: McpUpdateBotParams = serde_json::from_value(serde_json::json!({
            "bot": "b1", "color": "c".repeat(COLOR_MAX_CHARS + 1)
        }))
        .unwrap();
        assert!(apply_update(&existing(), params).is_err());
    }

    #[test]
    fn bot_cannot_reset_its_own_thread() {
        let existing = existing();
        let mut draft = existing.clone();
        draft.engine_id = "codex".into();
        assert!(resets_own_thread(Some("b1"), &existing, &draft));
        assert!(!resets_own_thread(Some("other"), &existing, &draft));
        assert!(!resets_own_thread(None, &existing, &draft));
        let mut persona_only = existing.clone();
        persona_only.persona = "changed".into();
        assert!(!resets_own_thread(Some("b1"), &existing, &persona_only));
    }

    #[tokio::test]
    async fn saved_bot_from_mcp_draft_stays_private_and_update_cannot_widen() {
        use crate::services::AcpChatService;
        use cc_panes_core::utils::AppPaths;

        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().to_string_lossy().into_owned();
        let acp = Arc::new(AcpChatService::new(temp.path().join("agent-chats")));
        let service = BotService::new(
            temp.path().join("bots"),
            acp,
            Arc::new(AppPaths::new(Some(data))),
        );

        let bad_cwd: McpCreateBotParams = serde_json::from_value(serde_json::json!({
            "name": "x", "engineId": "claude", "cwd": temp.path().join("missing")
        }))
        .unwrap();
        let error = service
            .save(create_draft(bad_cwd).unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some("BOT_CWD_INVALID"));

        let bad_engine: McpCreateBotParams =
            serde_json::from_value(serde_json::json!({"name": "x", "engineId": "nope"})).unwrap();
        let error = service
            .save(create_draft(bad_engine).unwrap())
            .await
            .unwrap_err();
        assert_eq!(error.code(), Some("ACP_ENGINE_UNKNOWN"));
        assert!(service.engine_ids().iter().any(|id| id == "claude"));

        let params: McpCreateBotParams =
            serde_json::from_value(serde_json::json!({"name": "Helper", "engineId": "claude"}))
                .unwrap();
        let created = service.save(create_draft(params).unwrap()).await.unwrap();
        assert!(!created.id.is_empty());
        assert!(!created.remote_shared);
        assert_eq!(created.remote_policy, RemotePolicy::AskOrigin);

        let found = service.find("helper").unwrap();
        let params: McpUpdateBotParams =
            serde_json::from_value(serde_json::json!({"bot": "helper", "persona": "p"})).unwrap();
        let updated = service
            .save(apply_update(&found, params).unwrap())
            .await
            .unwrap();
        assert_eq!(updated.persona, "p");
        assert!(!updated.remote_shared);
        assert_eq!(updated.remote_policy, RemotePolicy::AskOrigin);
        assert!(updated.auto_approve_kinds.is_empty());
    }
}
