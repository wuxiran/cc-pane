//! 工作台（docs/118）数据模型。
//!
//! 两层：
//! - **存储视图**：[`WorkbenchTask`] / [`WorkbenchTaskSession`] / [`WorkbenchEvent`] / [`WorkbenchDigest`]，
//!   与 `workbench_*` 四张表一一对应。
//! - **契约视图**：[`TaskThread`]（`ccpanes.task-thread/1`，docs/119），对外（Tauri 命令、MCP）
//!   只交换这一种格式。契约里的状态 `state` / `needsYou` 不存，按会话实时推导（docs/118 §5）。
//!
//! 契约允许加字段不升版本（docs/119 §6），本文件在契约字段之外加的字段都标了「扩展」。
use serde::{Deserialize, Serialize};

/// `ccpanes.task-thread/1` 的 schema 值。
pub const TASK_THREAD_SCHEMA: &str = "ccpanes.task-thread/1";

/// 工作台数据变化后发给前端的事件（payload: `{ taskId?: string }`）。
pub const WORKBENCH_CHANGED_EVENT: &str = "workbench-changed";

/// 只有这三个生命周期是存的，其余状态都是推导出来的（docs/118 §3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkbenchLifecycle {
    Active,
    Done,
    Archived,
}

impl WorkbenchLifecycle {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Done => "done",
            Self::Archived => "archived",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "done" => Self::Done,
            "archived" => Self::Archived,
            _ => Self::Active,
        }
    }
}

/// 会话在任务里的角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkbenchSessionRole {
    Main,
    Worker,
}

impl WorkbenchSessionRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Worker => "worker",
        }
    }

    pub fn parse(value: &str) -> Self {
        if value == "worker" {
            Self::Worker
        } else {
            Self::Main
        }
    }
}

/// 推导出的显示状态（docs/119 `state`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkbenchState {
    NeedsYou,
    Running,
    Parked,
    Done,
    Archived,
}

/// 「需要你」的种类（docs/119 `needsYou.kind`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NeedsYouKind {
    /// 等回复
    Reply,
    /// 等授权
    Permission,
    /// 报错 / 非零退出
    Error,
    /// 一轮跑完但你还没看过（待验收）
    Review,
}

impl NeedsYouKind {
    /// 同为「需要你」时的优先级：数字越小越靠前（docs/118 §5 的表序）。
    pub fn rank(self) -> u8 {
        match self {
            Self::Permission | Self::Reply => 0,
            Self::Error => 1,
            Self::Review => 2,
        }
    }
}

/// 本任务是怎么从前一个任务切出来的（docs/119 `relations.split`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSplit {
    /// 会话记录里的分界点，`turn:<n>`
    pub at: String,
    /// `system`（/clear、新对话）| `model` | `user`
    pub how: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

// ============ 存储视图 ============

/// 一件事。只记会话，不拥有布局（docs/118 §2.1）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchTask {
    pub id: String,
    pub title: String,
    /// 用户改过标题后锁定，系统 / 模型不再覆盖
    pub title_locked: bool,
    /// 标题还只是占位（没拿到 prompt 原文时用 `<cli> · <项目名>` 顶上），拿到 prompt 后改写
    pub title_placeholder: bool,
    pub goal: Option<String>,
    pub project_path: String,
    pub workspace_name: Option<String>,
    pub lifecycle: WorkbenchLifecycle,
    pub snooze_until: Option<String>,
    pub todo_id: Option<String>,
    /// 父任务（最多两层）
    pub parent_id: Option<String>,
    /// 同一个窗口里紧接在哪个任务之后
    pub follows_id: Option<String>,
    pub split: Option<TaskSplit>,
    /// `auto`（会话自动建）| `user`（手动建）| `agent`（MCP 建）
    pub origin: String,
    /// 手动建的任务在等第一条会话认领时，记下期望的 CLI（认领后清空）
    pub pending_cli: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// 用户最后一次对它的会话有输入或聚焦
    pub last_touched_at: String,
    pub done_at: Option<String>,
}

/// 任务里的一段会话。同一会话同一时刻只属于一个任务（`range_to IS NULL` 的那一行），
/// 但可以先后属于多个（切段后旧行 `range_to` 定格）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchTaskSession {
    pub task_id: String,
    pub session_id: String,
    pub cli_tool: String,
    pub role: WorkbenchSessionRole,
    pub binding_id: Option<String>,
    pub resume_id: Option<String>,
    /// hook 带来的会话记录路径（Claude / Codex JSONL），fallback 摘要据此读最后一条回复
    pub transcript_path: Option<String>,
    pub joined_at: String,
    pub ended_at: Option<String>,
    pub exit_code: Option<i32>,
    /// 用户最后一次看到（聚焦）这个会话
    pub last_seen_at: Option<String>,
    /// 最近一轮从忙变闲的时间（待验收判据）
    pub last_turn_end_at: Option<String>,
    /// 进入等输入 / 报错的时间（「已等 N 分钟」）
    pub needs_since: Option<String>,
    /// 本段起点：会话里的第几轮（`turn:<n>`）
    pub range_from: i64,
    /// 本段终点；`None` = 仍是当前段
    pub range_to: Option<i64>,
    /// 本段内提交过的 prompt 数
    pub turns: i64,
    pub first_prompt: Option<String>,
    pub last_prompt: Option<String>,
}

impl WorkbenchTaskSession {
    pub fn is_current(&self) -> bool {
        self.range_to.is_none()
    }

    /// 会话级的轮序号（本段起点 + 本段轮数）。
    pub fn absolute_turn(&self) -> i64 {
        self.range_from + self.turns
    }
}

/// 脉络节点（docs/119 `timeline[]`）的存储形态。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchEvent {
    pub id: i64,
    pub task_id: String,
    pub at: String,
    /// goal | check | step | decision | blocker | handoff | done
    pub kind: String,
    pub text: String,
    /// user | system | model | agent | fallback
    pub by: String,
    /// 系统节点的机器可读代码（前端据此本地化）；`None` = `text` 就是原文
    pub code: Option<String>,
    pub session_id: Option<String>,
}

/// 摘要（docs/118 §3 `WorkbenchDigest`）。`session_id = ""` 表示任务级合并摘要。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchDigest {
    pub task_id: String,
    pub session_id: String,
    /// agent | model | fallback | user
    pub source: String,
    pub goal: Option<String>,
    pub done: Option<String>,
    pub stopped_at: Option<String>,
    pub needs_you: Option<String>,
    pub next_step: Option<String>,
    pub suggest_done: bool,
    pub generated_at: String,
    pub input_cursor: String,
}

// ============ 请求 ============

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateWorkbenchTaskRequest {
    pub title: String,
    #[serde(default)]
    pub goal: Option<String>,
    pub project_path: String,
    #[serde(default)]
    pub workspace_name: Option<String>,
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default)]
    pub follows: Option<String>,
    /// 期望由哪个 CLI 的会话来认领（随后启动的会话在同项目同 CLI 时自动挂进来）
    #[serde(default)]
    pub pending_cli: Option<String>,
    /// `user` | `agent`；缺省 `user`
    #[serde(default)]
    pub origin: Option<String>,
}

/// 局部更新。`Option<Option<T>>`：外层 `None` = 不改，`Some(None)` = 清空。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateWorkbenchTaskRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, with = "double_option")]
    pub goal: Option<Option<String>>,
    #[serde(default)]
    pub lifecycle: Option<WorkbenchLifecycle>,
    #[serde(default, with = "double_option")]
    pub parent: Option<Option<String>>,
    #[serde(default, with = "double_option")]
    pub snooze_until: Option<Option<String>>,
    /// 重新等这个 CLI 的会话来认领（「继续」一张还没开始的卡时用）。只对还没有会话的任务生效，
    /// 并重开认领窗口（窗口从 `updated_at` 起算）。
    #[serde(default)]
    pub pending_cli: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListWorkbenchTasksQuery {
    /// 带上已归档的任务（默认不带）
    #[serde(default)]
    pub include_archived: bool,
    /// 只要这个工作空间的
    #[serde(default)]
    pub workspace: Option<String>,
    /// 只要这些状态的
    #[serde(default)]
    pub states: Option<Vec<WorkbenchState>>,
}

/// 区分「字段缺省」与「显式 null」。
mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(
        value: &Option<Option<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(inner) => inner.serialize(serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(deserializer).map(Some)
    }
}

// ============ 契约视图：ccpanes.task-thread/1 ============

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskThread {
    pub schema: String,
    pub id: String,
    pub title: String,
    pub goal: Option<String>,
    pub state: WorkbenchState,
    /// state = needs_you 时必有，否则 null
    pub needs_you: Option<ThreadNeedsYou>,
    pub project: ThreadProject,
    pub relations: ThreadRelations,
    pub sessions: Vec<ThreadSession>,
    pub progress: ThreadProgress,
    pub timeline: Vec<ThreadTimelineEntry>,
    pub earlier: Option<String>,
    pub artifacts: ThreadArtifacts,
    pub digest: Option<ThreadDigest>,
    /// 卡上的定时（见 [`crate::models::workbench_schedule`]）
    pub schedules: Vec<crate::models::workbench_schedule::ThreadSchedule>,
    pub locks: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    // ---- 扩展 ----
    pub lifecycle: WorkbenchLifecycle,
    pub origin: String,
    pub last_touched_at: String,
    pub snooze_until: Option<String>,
    pub done_at: Option<String>,
    /// 模型 / agent / 子任务汇总认为已经做完（P1 只有「子任务全部完成」这一条来源）
    pub suggest_done: bool,
    /// 父任务的子任务汇总
    pub child_summary: Option<ThreadChildSummary>,
    /// 手动建、还在等会话认领的任务
    pub pending_cli: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadNeedsYou {
    pub kind: NeedsYouKind,
    /// 具体问题；拿不到原文时为空串，界面按 kind 给通用文案
    pub question: String,
    pub options: Vec<String>,
    pub since: String,
    // ---- 扩展 ----
    /// 在等你的是哪个会话（带我去优先跳它）
    pub session_id: Option<String>,
    /// 父任务亮起是因为哪个子任务
    pub from_child: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadProject {
    pub path: String,
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRelations {
    pub parent: Option<String>,
    pub children: Vec<String>,
    pub follows: Option<String>,
    pub split: Option<TaskSplit>,
    pub followed_by: Option<String>,
    // ---- 扩展 ----
    /// 用户 / agent 手动连的线（流程 / 关联），本任务在任一端的都在这里。
    /// 父子与接续仍由 `parent` / `follows` 表达，不重复列出。
    #[serde(default)]
    pub links: Vec<WorkbenchTaskLink>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadPane {
    pub layout_id: Option<String>,
    pub layout_name: Option<String>,
    pub pane_id: Option<String>,
    pub tab_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRange {
    pub from: String,
    pub to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSession {
    pub session_id: String,
    pub cli: String,
    pub role: WorkbenchSessionRole,
    pub binding_id: Option<String>,
    /// 系统只在知道时填（MCP 经前端查询补齐）；界面自己按 sessionId 反查布局
    pub pane: Option<ThreadPane>,
    pub range: ThreadRange,
    pub alive: bool,
    pub resume_id: Option<String>,
    // ---- 扩展 ----
    /// 终端状态（`SessionStatus` 的 camelCase 值）；会话不在了为 null
    pub status: Option<String>,
    pub joined_at: String,
    pub ended_at: Option<String>,
    pub exit_code: Option<i32>,
    pub last_turn_end_at: Option<String>,
    pub last_seen_at: Option<String>,
    pub turns: i64,
    pub last_prompt: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadProgress {
    pub done: Vec<String>,
    pub now: Option<String>,
    pub next: Vec<String>,
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTimelineEntry {
    pub at: String,
    pub kind: String,
    pub text: String,
    pub by: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<serde_json::Value>,
    // ---- 扩展 ----
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadArtifacts {
    pub files: Vec<String>,
    pub commits: Vec<String>,
    pub branches: Vec<String>,
    pub prs: Vec<String>,
    pub urls: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDigest {
    pub source: String,
    pub model: Option<String>,
    pub generated_at: String,
    pub cursor: String,
    pub confidence: Option<f64>,
    // ---- 扩展：四字段摘要原文 ----
    pub done: Option<String>,
    pub stopped_at: Option<String>,
    pub needs_you: Option<String>,
    pub next_step: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadChildSummary {
    pub total: usize,
    pub done: usize,
    /// 在等你的子任务
    pub needs_you: Vec<String>,
}

// ============ 任务连线 ============

/// 画布上两张卡之间的连线种类。
///
/// - `flow`：流程，「A 完成后做 B」，有向、不成环
/// - `parent`：父子，A 是 B 的父任务（存为 B 的 `parent_id`，规则同父子操作）
/// - `related`：关联，无向
/// - `follows`：接续，拆出的新任务紧接原任务（存为 `follows_id`，只读，不能手动连）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkbenchLinkKind {
    Flow,
    Parent,
    Related,
    Follows,
}

impl WorkbenchLinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Flow => "flow",
            Self::Parent => "parent",
            Self::Related => "related",
            Self::Follows => "follows",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "flow" => Some(Self::Flow),
            "parent" => Some(Self::Parent),
            "related" => Some(Self::Related),
            "follows" => Some(Self::Follows),
            _ => None,
        }
    }

    /// 无向：(a,b) 与 (b,a) 是同一条线。
    pub fn is_undirected(self) -> bool {
        self == Self::Related
    }
}

/// 一条连线。`flow` / `related` 存在 `workbench_task_links`；`parent` / `follows`
/// 由任务的 `parent_id` / `follows_id` 推导（id 为 `parent:<子任务>` / `follows:<后一个任务>`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchTaskLink {
    pub id: String,
    pub from: String,
    pub to: String,
    pub kind: WorkbenchLinkKind,
    pub created_at: String,
    /// `user` | `mcp`；推导出来的父子 / 接续为 `system`
    pub created_by: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateWorkbenchLinkRequest {
    pub from: String,
    pub to: String,
    pub kind: WorkbenchLinkKind,
}
