//! dsh 的 loopback HTTP RPC 客户端：工作区推送 + 会话消息注入
//!
//! dsh 的会话必须先选一个工作区才能开始（它的输入框在没选之前是禁用的，
//! 占位文案就是「选择一个工作区开始」）。用户在 CC-Panes 里已经维护了一份
//! 项目清单，没有理由让他在 dsh 里再手动添加一遍。
//!
//! 所有调用都走它的 `/api/<method>` RPC。认证分两层：browser-trust fence 靠
//! loopback Host + Origin 同源判定（reqwest 从本机直连、不带 Origin 即放行）；
//! 另外 **0.2.x 起每个 API 方法都要会话 cookie**——启动行打印的 URL 带一次性
//! 进程 token（`dsh web: http://127.0.0.1:<port>/?token=…`），GET 它换一个签名
//! cookie，之后的 RPC 带上 cookie。不换 cookie 的旧写法实测一律 `401 unauthorized`
//! （工作区推送、leader 识别、worker 回报全部静默失效）。`workspace/create`
//! 对同一路径**幂等**（重复调用返回既有记录），每次实例启动推一遍是安全的。
//! `session/prompt` 与 dsh UI 输入框走同一条代码路径（`createUserMessage`），
//! 官方注释明说「the method stays callable regardless」——输入框禁用只是
//! UI 表象，这是受支持的注入口，不是私有 API 盗洞。
//!
//! 放在命令层而非 `DshService`：service 只管「怎么起一个进程」，
//! 「推什么内容进去」属于装配，且 HTTP 客户端（reqwest）只在这一层有。

use serde_json::json;
use tracing::{debug, info, warn};

/// dsh 的 RPC 信封。字段名由它的 schema 定死，缺任何一个都会被判为
/// `invalid client-request message`。
///
/// 0.2.x 的端点走 Typert Gateway：方法名是斜杠式（`session/list`，旧版是
/// `session.list`，旧名实测 404），URL 是 `/api/<method>`，`payload` 必须恰好是
/// `{"args": {<参数名>: <值>}}`——参数名来自端点描述符（多数是 `request`，
/// 无参端点是 `_request`），直接摆字段会被拒（`args fields do not match the descriptor`）。
fn envelope(method: &str, arg: &str, value: serde_json::Value) -> serde_json::Value {
    json!({
        "type": "client-request",
        "rpcId": format!("ccpanes-{}", uuid::Uuid::new_v4()),
        "method": method,
        "payload": { "args": { arg: value } },
    })
}

/// 回环专用 HTTP 客户端。`.no_proxy()` 必须有——系统代理会把 127.0.0.1 也拦下来。
/// 不跟随重定向：token 交换的 303 里带着 cookie，跟过去就只剩落地页了。
fn loopback_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
}

/// 已认证的 dsh web 端点：API 根 + 会话 cookie。
struct DshEndpoint {
    base: String,
    cookie: Option<String>,
}

/// `http://127.0.0.1:53943/?token=x` → `http://127.0.0.1:53943`。
fn endpoint_base(launch_url: &str) -> String {
    let trimmed = launch_url.trim();
    let (scheme, rest) = trimmed.split_once("://").unwrap_or(("http", trimmed));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    format!("{scheme}://{authority}")
}

/// `Set-Cookie` 头 → `Cookie` 请求头的值（只取 `name=value`，丢掉属性）。
fn cookie_header<'a>(set_cookies: impl Iterator<Item = &'a str>) -> Option<String> {
    let pairs: Vec<&str> = set_cookies
        .filter_map(|raw| raw.split(';').next())
        .map(str::trim)
        .filter(|pair| pair.contains('='))
        .collect();
    (!pairs.is_empty()).then(|| pairs.join("; "))
}

/// 用启动 URL 里的进程 token 换会话 cookie。URL 不带 token（旧版 dsh）就不换。
async fn connect(client: &reqwest::Client, launch_url: &str) -> Result<DshEndpoint, String> {
    let base = endpoint_base(launch_url);
    if !launch_url.contains("token=") {
        return Ok(DshEndpoint { base, cookie: None });
    }
    let response = client
        .get(launch_url)
        .send()
        .await
        .map_err(|e| format!("failed to reach dsh for the token exchange: {e}"))?;
    let cookie = cookie_header(
        response
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok()),
    );
    if cookie.is_none() {
        return Err(format!(
            "dsh token exchange returned no session cookie (HTTP {})",
            response.status()
        ));
    }
    Ok(DshEndpoint { base, cookie })
}

impl DshEndpoint {
    fn post(&self, client: &reqwest::Client, method: &str) -> reqwest::RequestBuilder {
        let request = client.post(format!("{}/api/{method}", self.base));
        match &self.cookie {
            Some(cookie) => request.header(reqwest::header::COOKIE, cookie),
            None => request,
        }
    }
}

/// 调一次 dsh RPC，返回 `/result/value`。`ok != true` 与网络失败都归为 Err(描述)。
async fn call_dsh(
    client: &reqwest::Client,
    endpoint: &DshEndpoint,
    method: &str,
    arg: &str,
    value: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let body = envelope(method, arg, value);
    let response = endpoint
        .post(client, method)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("failed to reach dsh {method}: {e}"))?;
    let value: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("unreadable dsh {method} reply: {e}"))?;
    if value.pointer("/result/ok").and_then(|v| v.as_bool()) != Some(true) {
        return Err(format!("dsh rejected {method}: {value}"));
    }
    Ok(value
        .pointer("/result/value")
        .cloned()
        .unwrap_or(serde_json::Value::Null))
}

/// dsh 会话清单里我们关心的字段。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DshSessionInfo {
    pub session_id: String,
    #[serde(default)]
    pub running: bool,
    /// 排序键。0.1.x 给 RFC3339 字符串，0.2.x 给毫秒数；两种都折成可按字典序
    /// 比较的字符串（数字补零到定宽）。同一实例只会出现一种形态。
    #[serde(default, deserialize_with = "updated_at_key")]
    pub updated_at: Option<String>,
}

fn updated_at_key<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize;
    Ok(
        match Option::<serde_json::Value>::deserialize(deserializer)? {
            Some(serde_json::Value::String(text)) => Some(text),
            Some(serde_json::Value::Number(number)) => number
                .as_f64()
                .map(|millis| format!("{:020}", millis.max(0.0) as u64)),
            _ => None,
        },
    )
}

/// 列出某个 dsh 实例的全部会话。
/// `launch_url` 是实例启动行打印的带 token 地址（`DshInstance::url`）。
pub async fn list_sessions(launch_url: &str) -> Result<Vec<DshSessionInfo>, String> {
    let client = loopback_client().map_err(|e| format!("http client build failed: {e}"))?;
    let endpoint = connect(&client, launch_url).await?;
    let value = call_dsh(&client, &endpoint, "session/list", "_request", json!({})).await?;
    let items = value
        .get("items")
        .cloned()
        .unwrap_or(serde_json::Value::Array(Vec::new()));
    serde_json::from_value(items).map_err(|e| format!("unexpected session.list shape: {e}"))
}

/// 从会话清单里挑出「此刻正在跑 agent 轮次」的那一个。
///
/// 这是 dsh leader 身份识别的核心：MCP 调用不携带 dsh 会话身份（mcp-client
/// 是实例级的），但 agent 只有在**跑轮次**时才可能调工具——调用发生的那一刻，
/// 调用者的会话必然 `running: true`。多个同时 running（罕见）时取 `updatedAt`
/// 最新的；一个都没有说明调用不是从 dsh 会话里发起的。
pub fn pick_running_session(sessions: &[DshSessionInfo]) -> Option<&DshSessionInfo> {
    let mut running: Vec<&DshSessionInfo> = sessions.iter().filter(|s| s.running).collect();
    match running.len() {
        0 => None,
        1 => Some(running[0]),
        n => {
            // updatedAt 是 RFC3339，字典序即时间序；缺失的排最前（最不可能是调用者）。
            running.sort_by(|a, b| a.updated_at.cmp(&b.updated_at));
            let chosen = running[n - 1];
            warn!(
                candidates = n,
                chosen = %chosen.session_id,
                "multiple dsh sessions are running; picking the most recently updated as leader"
            );
            Some(chosen)
        }
    }
}

/// 往某个 dsh 会话注入一条用户消息（`mode: "queue"`——它忙时在 dsh 侧排队，
/// 空闲时触发新一轮对话）。消息会出现在它的聊天界面里，与用户手打的一样。
pub async fn prompt_session(launch_url: &str, session_id: &str, text: &str) -> Result<(), String> {
    let client = loopback_client().map_err(|e| format!("http client build failed: {e}"))?;
    let endpoint = connect(&client, launch_url).await?;
    let value = call_dsh(
        &client,
        &endpoint,
        "session/prompt",
        "request",
        json!({
            // 客户端生成的提交身份（0.2.x 必填，用于对账乐观消息与落盘消息）。
            "requestId": uuid::Uuid::new_v4().to_string(),
            "sessionId": session_id,
            "mode": "queue",
            "content": [{ "type": "text", "text": text }],
        }),
    )
    .await?;
    if value.get("accepted").and_then(|v| v.as_bool()) == Some(true) {
        Ok(())
    } else {
        Err(format!("dsh did not accept session/prompt: {value}"))
    }
}

/// dsh 工作区标题里「工作空间」与「项目」之间的分隔符。
pub const TITLE_SEPARATOR: &str = " · ";

/// 要推进 dsh 的一条工作区：目录 + CC-Panes 给它起的标题。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DshWorkspaceEntry {
    pub path: String,
    /// 项目是「工作空间 · 项目」，工作空间根目录就是工作空间名。
    pub title: String,
}

fn final_segment(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

/// 这个 dsh 标题是不是 CC-Panes 可以改写的。
///
/// 只改两类：dsh 自己起的默认标题（目录最后一段），以及我们早先写进去、
/// 后来因为工作空间或项目改名而过时的「X · Y」。用户在 dsh 里手动起的
/// 名字一律不碰——否则每次启动都会把它冲掉。
fn title_is_managed(current: &str, dsh_path: &str, entry: &DshWorkspaceEntry) -> bool {
    if current == final_segment(dsh_path) || current == final_segment(&entry.path) {
        return true;
    }
    let (Some((old_group, old_name)), Some((group, name))) = (
        current.split_once(TITLE_SEPARATOR),
        entry.title.split_once(TITLE_SEPARATOR),
    ) else {
        return false;
    };
    // 同一项目、工作空间改了名；或同一工作空间、项目改了别名。
    old_name == name || old_group == group
}

/// `workspace/create` 返回里我们用到的字段。
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DshWorkspaceView {
    workspace_id: String,
    path: String,
    title: String,
}

#[derive(Debug, serde::Deserialize)]
struct DshCreateValue {
    workspace: DshWorkspaceView,
    #[serde(default)]
    created: bool,
}

/// 把 CC-Panes 的工作空间 / 项目注册进某个 dsh 实例的工作区列表，
/// 并让它们在 dsh 的下拉里按工作空间分组显示。
///
/// 三步：`workspace/create`（对同一路径幂等）→ 标题不对且归我们管时
/// `workspace/rename` → 这一轮有任何新增或改名时，按 CC-Panes 的顺序逐个
/// `workspace/insertBefore`（不带锚点即移到末尾），于是同一工作空间的条目
/// 挨在一起、顺序与侧栏一致；用户在 dsh 里自建的工作区留在前面不动。
/// 什么都没变时不重排，用户在 dsh 里手动拖过的顺序得以保留。
///
/// **尽力而为**：任何一步失败都只记日志，不影响标签可用——推送失败的后果
/// 是用户自己点一下「选择工作区」，而把它做成硬失败会让整个标签打不开。
pub async fn push_workspaces(launch_url: String, entries: Vec<DshWorkspaceEntry>) {
    if entries.is_empty() {
        return;
    }
    let client = match loopback_client() {
        Ok(client) => client,
        Err(error) => {
            warn!(%error, "failed to build http client for dsh workspace sync");
            return;
        }
    };
    let endpoint = match connect(&client, &launch_url).await {
        Ok(endpoint) => endpoint,
        Err(error) => {
            warn!(%error, "dsh workspace sync could not authenticate");
            return;
        }
    };

    let mut ordered_ids = Vec::with_capacity(entries.len());
    let mut created = 0usize;
    let mut renamed = 0usize;
    for entry in &entries {
        // dsh 会对路径做 realpath 规范化并拒绝不存在的目录，所以这里
        // 先过一道存在性检查——否则每个失效项目都会换回一条无用的错误日志。
        if !std::path::Path::new(&entry.path).is_dir() {
            debug!(path = %entry.path, "skipping dsh workspace push for a missing directory");
            continue;
        }
        let value = match call_dsh(
            &client,
            &endpoint,
            "workspace/create",
            "request",
            json!({ "path": entry.path }),
        )
        .await
        {
            Ok(value) => value,
            Err(error) if error.starts_with("failed to reach") => {
                warn!(path = %entry.path, %error, "dsh workspace sync aborted");
                // 一条都发不出去通常意味着实例已经没了，继续重试没有意义。
                return;
            }
            Err(error) => {
                warn!(path = %entry.path, %error, "dsh workspace/create failed");
                continue;
            }
        };
        let Ok(DshCreateValue {
            workspace,
            created: is_new,
        }) = serde_json::from_value(value)
        else {
            warn!(path = %entry.path, "unexpected dsh workspace/create reply shape");
            continue;
        };
        // `created: false` 表示这个路径已经注册过——幂等命中，不是失败。
        if is_new {
            created += 1;
        }
        if workspace.title != entry.title
            && title_is_managed(&workspace.title, &workspace.path, entry)
        {
            match call_dsh(
                &client,
                &endpoint,
                "workspace/rename",
                "request",
                json!({ "workspaceId": workspace.workspace_id, "title": entry.title }),
            )
            .await
            {
                Ok(_) => renamed += 1,
                // 典型是 `workspace/name-conflict`：别处已经有同名工作区。保留原名即可。
                Err(error) => debug!(path = %entry.path, %error, "dsh workspace/rename skipped"),
            }
        }
        ordered_ids.push(workspace.workspace_id);
    }

    if created + renamed > 0 {
        for workspace_id in &ordered_ids {
            if let Err(error) = call_dsh(
                &client,
                &endpoint,
                "workspace/insertBefore",
                "request",
                json!({ "workspaceId": workspace_id }),
            )
            .await
            {
                debug!(%error, "dsh workspace/insertBefore failed; leaving the order as is");
                break;
            }
        }
        info!(
            base = %endpoint.base,
            created, renamed, "synced CC-Panes workspaces into dsh"
        );
    }
}

#[cfg(test)]
#[path = "dsh_workspace_sync_tests.rs"]
mod tests;
