//! MCP operations shared by the desktop dispatcher and the optional daemon bot host.
use crate::service::bot_tools::{McpCreateBotParams, McpGetBotParams, McpUpdateBotParams};
use crate::service::mesh_tools::{McpListContactsParams, McpMessageContactParams};
use cc_panes_core::services::bot_mesh::{
    outbound::{SendRequest, Sender},
    RemotePolicy,
};
use cc_panes_core::services::{bot_service::bot_chat_id, Bot, BotMeshService, BotService};
use cc_panes_core::utils::AppError;
use std::sync::Arc;
use tracing::info;

const AVATAR_MAX_CHARS: usize = 16;
const COLOR_MAX_CHARS: usize = 32;
const PET_ID_MAX_CHARS: usize = 64;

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
pub fn create_draft(params: McpCreateBotParams) -> std::result::Result<Bot, String> {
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
pub fn apply_update(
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
pub fn resets_own_thread(caller_bot: Option<&str>, existing: &Bot, draft: &Bot) -> bool {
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

/// `create_bot` 的函数体。
pub async fn create_bot(
    service: Option<Arc<BotService>>,
    params: McpCreateBotParams,
    changed: impl FnOnce(),
) -> String {
    let Some(service) = service else {
        return error_json("BOT_SERVICE_UNAVAILABLE", "Bot service is not ready");
    };
    let draft = match create_draft(params) {
        Ok(draft) => draft,
        Err(message) => return error_json("BOT_INVALID_PARAMS", &message),
    };
    match service.save_from_tool(draft).await {
        Ok(bot) => {
            info!(bot = %bot.id, engine = %bot.engine_id, "mcp::create_bot");
            changed();
            let mut view = bot_view(&service, &bot);
            view["note"] = serde_json::Value::String(
                "新建 Bot 默认不共享给其他设备、不自动放行工具；远程权限只能在桌面 UI 调整".into(),
            );
            view.to_string()
        }
        Err(error) => save_error_json(&service, &error),
    }
}

/// `update_bot` 的函数体；`caller_bot` 取自 MCP URL 的 `acpChatId`。
pub async fn update_bot(
    service: Option<Arc<BotService>>,
    params: McpUpdateBotParams,
    changed: impl FnOnce(),
    caller_bot: Option<&str>,
) -> String {
    let Some(service) = service else {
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
    if resets_own_thread(caller_bot, &existing, &draft) {
        return error_json(
            "BOT_SELF_RESET",
            "不能在自己的会话里改自己的引擎或工作目录（会结束当前会话）；请让用户或其他会话来改",
        );
    }
    match service.save_from_tool(draft).await {
        Ok(bot) => {
            info!(bot = %bot.id, "mcp::update_bot");
            changed();
            bot_view(&service, &bot).to_string()
        }
        Err(error) => save_error_json(&service, &error),
    }
}

/// `get_bot` 的函数体。
pub fn get_bot(service: Option<Arc<BotService>>, params: McpGetBotParams) -> String {
    let Some(service) = service else {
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

const DEFAULT_WAIT_SECS: u64 = 300;
const MAX_WAIT_SECS: u64 = 1800;

fn error_text(code: &str, message: &str) -> String {
    serde_json::json!({"error": {"code": code, "message": message}}).to_string()
}

/// `list_contacts` 的函数体（`LocalDesktopTools` 调用）。
pub async fn list_contacts(
    mesh: Option<Arc<BotMeshService>>,
    params: McpListContactsParams,
) -> String {
    let Some(mesh) = mesh else {
        return error_text("ACP_HOST_UNAVAILABLE", "Bot mesh is not ready");
    };
    let view = mesh.contacts(params.refresh, true).await;
    serde_json::to_string(&view).unwrap_or_default()
}

/// `message_contact` 的函数体；`caller_bot` 取自 MCP URL 的 `acpChatId`。
pub async fn message_contact(
    mesh: Option<Arc<BotMeshService>>,
    params: McpMessageContactParams,
    caller_bot: Option<String>,
) -> String {
    let Some(mesh) = mesh else {
        return error_text("ACP_HOST_UNAVAILABLE", "Bot mesh is not ready");
    };
    // A forwarded call can reach a new primary desktop after a handover.
    // Only the caller's own process knows the original relay restrictions.
    if let Some(caller) = &caller_bot {
        if !mesh.bots().is_running_here(caller).await {
            return error_text(
                "BOT_CALLER_UNAVAILABLE",
                "Calling bot is not running on this host",
            );
        }
    }
    // Sending to a local bot never needs to resolve an unrelated paired device.
    let local = params
        .device
        .as_deref()
        .is_none_or(|s| matches!(s.trim(), "" | "local"));
    let contacts = if local {
        mesh.local_contacts(true).await
    } else {
        mesh.contacts(false, true).await
    };
    let (device_id, bot_id) =
        match resolve_contact(&contacts, params.device.as_deref(), &params.bot) {
            Ok(found) => found,
            Err(message) => return error_text("BOT_NOT_FOUND", &message),
        };
    info!(device = %device_id, bot = %bot_id, caller = ?caller_bot, "mcp::message_contact");
    let sender = Sender {
        label: caller_bot
            .as_ref()
            .map(|id| format!("bot:{id}"))
            .unwrap_or_else(|| "mcp".to_string()),
        caller_bot,
        agent: true,
    };
    let request = SendRequest {
        device_id: Some(device_id),
        bot_id,
        text: params.text,
        prompt_id: None,
    };
    let entry = match mesh.send(request, sender).await {
        Ok(entry) => entry,
        Err(error) => {
            return error_text(error.code().unwrap_or("MESH_ERROR"), error.message());
        }
    };
    if !params.wait_reply.unwrap_or(true) {
        return serde_json::to_string(&entry).unwrap_or_default();
    }
    let wait = params
        .timeout_secs
        .unwrap_or(DEFAULT_WAIT_SECS)
        .clamp(1, MAX_WAIT_SECS);
    match mesh
        .wait(&entry.id, std::time::Duration::from_secs(wait))
        .await
    {
        Ok(result) => serde_json::to_string(&result).unwrap_or_default(),
        Err(error) => error_text(error.code().unwrap_or("MESH_ERROR"), error.message()),
    }
}

/// 在联系人里按 (电脑, Bot) 找目标：电脑按 deviceId / 名字（不分大小写），Bot 按 id / 名字。
pub fn resolve_contact(
    contacts: &cc_panes_core::services::bot_mesh::ContactsView,
    device: Option<&str>,
    bot: &str,
) -> std::result::Result<(String, String), String> {
    let device = device.map(str::trim).filter(|d| !d.is_empty());
    let bot = bot.trim();
    let groups: Vec<_> = contacts
        .groups
        .iter()
        .filter(|group| match device {
            None => group.local,
            Some("local") => group.local,
            Some(device) => group.device_id == device || group.name.eq_ignore_ascii_case(device),
        })
        .collect();
    if groups.is_empty() {
        return Err(format!(
            "找不到电脑 '{}'（先用 list_contacts 查 deviceId）",
            device.unwrap_or("local")
        ));
    }
    for group in groups {
        if let Some(found) = group.bots.iter().find(|b| b.id == bot).or_else(|| {
            group
                .bots
                .iter()
                .find(|b| b.name.trim().eq_ignore_ascii_case(bot))
        }) {
            return Ok((group.device_id.clone(), found.id.clone()));
        }
    }
    Err(format!("找不到 Bot '{bot}'（先用 list_contacts 查）"))
}
