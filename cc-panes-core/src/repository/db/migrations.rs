//! 版本化迁移列表。SQL 按版本段放在子模块里，[`MIGRATIONS`] 按版本顺序拼起来。

mod v01_v20;
mod v21_v36;
mod v37_onward;

use v01_v20::V01_V20;
use v21_v36::V21_V36;
use v37_onward::V37_ONWARD;

/// 单条迁移定义
#[derive(Clone, Copy)]
pub(super) struct Migration {
    pub(super) version: i64,
    pub(super) description: &'static str,
    pub(super) up_sql: &'static str,
}

/// 版本化迁移列表（仅追加，不可修改已有项）
///
/// V1 = 初始表结构（projects + launch_history + todos + todo_subtasks）
/// V2 = launch_history 添加 claude_session_id / last_prompt / workspace_name / workspace_path / launch_cwd
/// V3 = todos 添加 my_day / my_day_date / reminder_at / recurrence
/// V4 = todos 添加 todo_type
/// V9 = launch_history/session_restore 统一 resume session 字段和运行环境
/// V10 = launch_history 添加 pty_session_id
/// V11 = launch_history 添加 wsl_distro
/// V12 = workspace snapshot identity on launch/restore records
/// V14 = LaunchProfile identity on launch/restore records
/// V15 = Provider selection mode on launch/restore records
/// V16 = task_bindings plan collaboration leader/worker fields
/// V17 = plans + plan_recall_dedup (plan-as-memory with recall stats)
/// V18 = usage_stats + usage_scan_state
/// V19 = usage_stats per-source-path schema
/// V20 = runner registry (runner_profiles + runner_instances + port_claims)
/// V21 = launch_history 添加 resume_source（resume id 来源：issued/osc-title/backfill/rescue/manual）
/// V22 = layout_snapshots shared desktop/Web pane layout state
/// V23 = 洗掉 launch_history 里被 CLI hook 回填污染的 `\\?\` 路径（数据迁移，非 schema）
/// V24 = Claude/Codex 本地会话索引与增量扫描状态
/// V29 = launch_history 清理重复 launch id 并增加 project_id 唯一索引
/// V45 = session_index.title（CLI 自带标题）+ session_learned_roots（hook 学到的转录根目录）
/// V47 = todos 添加 issue_url / issue_number（GitHub Issue 导入去重）
/// V48 = workflows / workflow_stages / workflow_tasks（多阶段持久工作流，docs/114）
/// V49 = mesh_peers（Bot 组网对端地址候选，docs/112 §5）
/// V50 = usage 活跃度：usage_stats.turn_count + usage_model_stats + usage_sessions
/// V51 = workflow_tasks.claim_generation / claimed_at / receipt_binding_id（claim 世代 CAS、陈旧判定、持久回执，docs/121 3.1b）
/// V52 = workbench_tasks / workbench_task_sessions / workbench_task_events / workbench_digests（工作台，docs/118）
/// V53 = orchestration_leases（编排宿主租约与 fencing epoch，docs/123 §5.2 / S1）
/// V54 = workflow_tasks.launch_epoch / launch_started_at（在途启动 fencing，docs/123 §5.6 / S4）
/// V55 = workbench_task_links（画布任务卡之间的流程 / 关联连线）
/// V56 = workbench_schedules / workbench_schedule_runs（工作台卡片定时）
/// V57 = launch_history.launcher_command / transcript_root（本机恢复绑定）
/// V58 = orchestration_deliveries（指令、汇报和静默通知）
/// V59 = launch_history.launch_snapshot（会话启动快照）
/// V60 = code_reviews（评审结论对应的提交与树）
pub(super) const MIGRATIONS: &[Migration] = &concat_groups();

/// 各版本段，按版本升序；新迁移追加到最后一段的末尾。
const GROUPS: &[&[Migration]] = &[V01_V20, V21_V36, V37_ONWARD];

const MIGRATION_COUNT: usize = V01_V20.len() + V21_V36.len() + V37_ONWARD.len();

const fn concat_groups() -> [Migration; MIGRATION_COUNT] {
    let mut all = [V01_V20[0]; MIGRATION_COUNT];
    let mut next = 0;
    let mut group = 0;
    while group < GROUPS.len() {
        let mut index = 0;
        while index < GROUPS[group].len() {
            all[next] = GROUPS[group][index];
            next += 1;
            index += 1;
        }
        group += 1;
    }
    assert!(next == MIGRATION_COUNT);
    all
}
