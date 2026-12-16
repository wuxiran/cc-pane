//! 存储视图 → 契约视图（`ccpanes.task-thread/1`）。纯函数：输入一份库快照 + 此刻的终端状态。
use super::state::{
    aggregate_parent, derive_own_state, DerivedState, LiveSessionStatus, SessionView,
};
use super::title::display_title;
use crate::models::workbench::{
    TaskThread, ThreadArtifacts, ThreadChildSummary, ThreadDigest, ThreadProgress, ThreadProject,
    ThreadRange, ThreadRelations, ThreadSession, ThreadTimelineEntry, WorkbenchDigest,
    WorkbenchEvent, WorkbenchLifecycle, WorkbenchSessionRole, WorkbenchState, WorkbenchTask,
    WorkbenchTaskSession, TASK_THREAD_SCHEMA,
};
use chrono::{DateTime, Utc};
use std::collections::HashMap;

/// 契约只给最近这么多条脉络节点，更早的压进 `earlier`（docs/119 §2）。
pub const TIMELINE_LIMIT: usize = 20;

/// 一次构建用的库快照。
#[derive(Debug, Default)]
pub struct Snapshot {
    pub tasks: Vec<WorkbenchTask>,
    pub sessions: Vec<WorkbenchTaskSession>,
    pub events: Vec<WorkbenchEvent>,
    pub digests: Vec<WorkbenchDigest>,
}

fn group<T>(items: &[T], key: impl Fn(&T) -> &str) -> HashMap<&str, Vec<&T>> {
    let mut map: HashMap<&str, Vec<&T>> = HashMap::new();
    for item in items {
        map.entry(key(item)).or_default().push(item);
    }
    map
}

/// 任务级摘要：优先当前段 main 会话最新的一份，否则任务里最新的一份。
fn pick_digest<'a>(
    digests: &[&'a WorkbenchDigest],
    sessions: &[&WorkbenchTaskSession],
) -> Option<&'a WorkbenchDigest> {
    let current_main: Vec<&str> = sessions
        .iter()
        .filter(|row| row.is_current() && row.role == WorkbenchSessionRole::Main)
        .map(|row| row.session_id.as_str())
        .collect();
    let latest = |candidates: Vec<&'a WorkbenchDigest>| {
        candidates
            .into_iter()
            .max_by(|a, b| a.generated_at.cmp(&b.generated_at))
    };
    latest(
        digests
            .iter()
            .copied()
            .filter(|digest| current_main.contains(&digest.session_id.as_str()))
            .collect(),
    )
    .or_else(|| latest(digests.to_vec()))
}

fn status_name(live: &LiveSessionStatus) -> Option<String> {
    serde_json::to_value(live.status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
}

fn thread_session(row: &WorkbenchTaskSession, live: Option<&LiveSessionStatus>) -> ThreadSession {
    let alive = live.is_some_and(|live| {
        live.status != crate::services::terminal_service::SessionStatus::Exited
    });
    ThreadSession {
        session_id: row.session_id.clone(),
        cli: row.cli_tool.clone(),
        role: row.role,
        binding_id: row.binding_id.clone(),
        pane: None,
        range: ThreadRange {
            from: format!("turn:{}", row.range_from),
            to: row.range_to.map(|to| format!("turn:{to}")),
        },
        // 已定格的段不再「活着」——会话也许还在，但已经在做别的任务了。
        alive: alive && row.is_current() && row.ended_at.is_none(),
        resume_id: row.resume_id.clone(),
        status: if row.is_current() {
            live.and_then(status_name)
        } else {
            None
        },
        joined_at: row.joined_at.clone(),
        ended_at: row.ended_at.clone(),
        exit_code: row
            .exit_code
            .or_else(|| live.and_then(|live| live.exit_code)),
        last_turn_end_at: row.last_turn_end_at.clone(),
        last_seen_at: row.last_seen_at.clone(),
        turns: row.turns,
        last_prompt: row.last_prompt.clone(),
    }
}

fn timeline(events: &[&WorkbenchEvent]) -> (Vec<ThreadTimelineEntry>, Option<String>) {
    let skip = events.len().saturating_sub(TIMELINE_LIMIT);
    let entries = events
        .iter()
        .skip(skip)
        .map(|event| ThreadTimelineEntry {
            at: event.at.clone(),
            kind: event.kind.clone(),
            text: event.text.clone(),
            by: event.by.clone(),
            refs: Vec::new(),
            code: event.code.clone(),
            session_id: event.session_id.clone(),
        })
        .collect();
    let earlier = (skip > 0).then(|| format!("{skip} earlier events omitted"));
    (entries, earlier)
}

/// 构建全部任务的脉络（含已归档；过滤交给调用方）。
pub fn build_threads(
    snapshot: &Snapshot,
    live: &HashMap<String, LiveSessionStatus>,
    now: DateTime<Utc>,
) -> Vec<TaskThread> {
    let sessions_by_task = group(&snapshot.sessions, |row| row.task_id.as_str());
    let events_by_task = group(&snapshot.events, |event| event.task_id.as_str());
    let digests_by_task = group(&snapshot.digests, |digest| digest.task_id.as_str());
    let empty_sessions: Vec<&WorkbenchTaskSession> = Vec::new();
    let empty_events: Vec<&WorkbenchEvent> = Vec::new();
    let empty_digests: Vec<&WorkbenchDigest> = Vec::new();

    // 第一遍：每个任务自身的状态。
    let mut own: HashMap<&str, DerivedState> = HashMap::new();
    for task in &snapshot.tasks {
        let rows = sessions_by_task
            .get(task.id.as_str())
            .unwrap_or(&empty_sessions);
        let digests = digests_by_task
            .get(task.id.as_str())
            .unwrap_or(&empty_digests);
        let views: Vec<SessionView<'_>> = rows
            .iter()
            .map(|row| SessionView {
                row,
                live: live.get(&row.session_id),
            })
            .collect();
        let question = pick_digest(digests, rows)
            .and_then(|digest| digest.needs_you.clone())
            .unwrap_or_default();
        own.insert(
            task.id.as_str(),
            derive_own_state(task, &views, &question, now),
        );
    }

    let mut children_of: HashMap<&str, Vec<&WorkbenchTask>> = HashMap::new();
    let mut followed_by: HashMap<&str, &str> = HashMap::new();
    for task in &snapshot.tasks {
        if let Some(parent) = task.parent_id.as_deref() {
            children_of.entry(parent).or_default().push(task);
        }
        if let Some(prev) = task.follows_id.as_deref() {
            followed_by.entry(prev).or_insert(task.id.as_str());
        }
    }

    snapshot
        .tasks
        .iter()
        .map(|task| {
            let rows = sessions_by_task
                .get(task.id.as_str())
                .unwrap_or(&empty_sessions);
            let events = events_by_task
                .get(task.id.as_str())
                .unwrap_or(&empty_events);
            let digests = digests_by_task
                .get(task.id.as_str())
                .unwrap_or(&empty_digests);
            let children = children_of
                .get(task.id.as_str())
                .cloned()
                .unwrap_or_default();
            let own_state = own.get(task.id.as_str()).cloned().unwrap_or(DerivedState {
                state: WorkbenchState::Parked,
                needs_you: None,
            });
            let child_states: Vec<(&str, &DerivedState)> = children
                .iter()
                .filter_map(|child| {
                    own.get(child.id.as_str())
                        .map(|state| (child.id.as_str(), state))
                })
                .collect();
            let derived = aggregate_parent(own_state, task, &child_states, now);
            let digest = pick_digest(digests, rows);
            let (timeline, earlier) = timeline(events);
            let child_summary = (!children.is_empty()).then(|| ThreadChildSummary {
                total: children.len(),
                done: children
                    .iter()
                    .filter(|child| child.lifecycle != WorkbenchLifecycle::Active)
                    .count(),
                needs_you: child_states
                    .iter()
                    .filter(|(_, state)| state.state == WorkbenchState::NeedsYou)
                    .map(|(id, _)| id.to_string())
                    .collect(),
            });
            let suggest_done = task.lifecycle == WorkbenchLifecycle::Active
                && child_summary
                    .as_ref()
                    .is_some_and(|summary| summary.total > 0 && summary.done == summary.total);
            let mut needs_you = derived.needs_you.clone();
            if let (Some(need), Some(digest)) = (needs_you.as_mut(), digest) {
                if need.question.is_empty() && need.from_child.is_none() {
                    if let Some(question) = digest.needs_you.clone() {
                        need.question = question;
                    }
                }
            }
            TaskThread {
                schema: TASK_THREAD_SCHEMA.to_string(),
                id: task.id.clone(),
                title: if task.title_locked {
                    task.title.clone()
                } else {
                    display_title(
                        &task.title,
                        rows.iter()
                            .filter_map(|row| row.first_prompt.as_deref())
                            .chain(rows.iter().filter_map(|row| row.last_prompt.as_deref())),
                    )
                },
                goal: task
                    .goal
                    .clone()
                    .or_else(|| digest.and_then(|digest| digest.goal.clone())),
                state: derived.state,
                needs_you,
                project: ThreadProject {
                    path: task.project_path.clone(),
                    workspace: task.workspace_name.clone(),
                },
                relations: ThreadRelations {
                    parent: task.parent_id.clone(),
                    children: children.iter().map(|child| child.id.clone()).collect(),
                    follows: task.follows_id.clone(),
                    split: task.split.clone(),
                    followed_by: followed_by.get(task.id.as_str()).map(|id| id.to_string()),
                },
                sessions: rows
                    .iter()
                    .map(|row| thread_session(row, live.get(&row.session_id)))
                    .collect(),
                progress: ThreadProgress {
                    done: digest
                        .and_then(|digest| digest.done.clone())
                        .into_iter()
                        .collect(),
                    now: digest.and_then(|digest| digest.stopped_at.clone()),
                    next: digest
                        .and_then(|digest| digest.next_step.clone())
                        .into_iter()
                        .collect(),
                    percent: None,
                },
                timeline,
                earlier,
                artifacts: ThreadArtifacts::default(),
                digest: digest.map(|digest| ThreadDigest {
                    source: digest.source.clone(),
                    model: None,
                    generated_at: digest.generated_at.clone(),
                    cursor: digest.input_cursor.clone(),
                    confidence: None,
                    done: digest.done.clone(),
                    stopped_at: digest.stopped_at.clone(),
                    needs_you: digest.needs_you.clone(),
                    next_step: digest.next_step.clone(),
                }),
                schedules: Vec::new(),
                locks: if task.title_locked {
                    vec!["title".to_string()]
                } else {
                    Vec::new()
                },
                created_at: task.created_at.clone(),
                updated_at: task.updated_at.clone(),
                lifecycle: task.lifecycle,
                origin: task.origin.clone(),
                last_touched_at: task.last_touched_at.clone(),
                snooze_until: task.snooze_until.clone(),
                done_at: task.done_at.clone(),
                suggest_done,
                child_summary,
                pending_cli: task.pending_cli.clone(),
            }
        })
        .collect()
}
