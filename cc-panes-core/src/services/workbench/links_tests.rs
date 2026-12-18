//! 任务连线：建 / 查重 / 成环 / 父子 / 删任务级联 / 合并改挂。
use super::links::{derived_links, FOLLOWS_LINK_PREFIX, PARENT_LINK_PREFIX};
use super::test_support::service;
use super::*;
use crate::models::workbench::{
    CreateWorkbenchLinkRequest, CreateWorkbenchTaskRequest, WorkbenchLinkKind,
};

fn task(svc: &WorkbenchService, title: &str) -> String {
    svc.create_task(CreateWorkbenchTaskRequest {
        title: title.into(),
        project_path: "/repo/a".into(),
        ..Default::default()
    })
    .unwrap()
    .id
}

fn link(
    svc: &WorkbenchService,
    from: &str,
    to: &str,
    kind: WorkbenchLinkKind,
) -> AppResult<crate::models::workbench::WorkbenchTaskLink> {
    svc.create_link(
        CreateWorkbenchLinkRequest {
            from: from.into(),
            to: to.into(),
            kind,
        },
        "user",
    )
}

fn code(error: AppError) -> String {
    error.code().unwrap_or("<no code>").to_string()
}

#[test]
fn flow_link_is_stored_and_shows_on_both_threads() {
    let (svc, _) = service();
    let a = task(&svc, "A");
    let b = task(&svc, "B");
    let created = link(&svc, &a, &b, WorkbenchLinkKind::Flow).unwrap();
    assert!(created.id.starts_with("wl-"));
    assert_eq!(created.created_by, "user");
    assert_eq!(svc.list_links().unwrap(), vec![created.clone()]);
    let thread_a = svc.get_thread(&a).unwrap().unwrap();
    let thread_b = svc.get_thread(&b).unwrap().unwrap();
    assert_eq!(thread_a.relations.links, vec![created.clone()]);
    assert_eq!(thread_b.relations.links, vec![created]);
}

#[test]
fn rejects_self_duplicate_and_flow_cycles() {
    let (svc, _) = service();
    let a = task(&svc, "A");
    let b = task(&svc, "B");
    let c = task(&svc, "C");
    assert_eq!(
        code(link(&svc, &a, &a, WorkbenchLinkKind::Flow).unwrap_err()),
        "WORKBENCH_LINK_SELF"
    );
    link(&svc, &a, &b, WorkbenchLinkKind::Flow).unwrap();
    link(&svc, &b, &c, WorkbenchLinkKind::Flow).unwrap();
    assert_eq!(
        code(link(&svc, &a, &b, WorkbenchLinkKind::Flow).unwrap_err()),
        "WORKBENCH_LINK_DUPLICATE"
    );
    assert_eq!(
        code(link(&svc, &c, &a, WorkbenchLinkKind::Flow).unwrap_err()),
        "WORKBENCH_LINK_CYCLE"
    );
    // 关联无向：反方向也算重复；同一对卡可以同时有流程和关联
    link(&svc, &a, &c, WorkbenchLinkKind::Related).unwrap();
    assert_eq!(
        code(link(&svc, &c, &a, WorkbenchLinkKind::Related).unwrap_err()),
        "WORKBENCH_LINK_DUPLICATE"
    );
    // 接续不能手动连
    assert_eq!(
        code(link(&svc, &a, &c, WorkbenchLinkKind::Follows).unwrap_err()),
        "WORKBENCH_LINK_READONLY"
    );
}

#[test]
fn parent_link_goes_through_parent_rules() {
    let (svc, _) = service();
    let a = task(&svc, "A");
    let b = task(&svc, "B");
    let c = task(&svc, "C");
    let created = link(&svc, &a, &b, WorkbenchLinkKind::Parent).unwrap();
    assert_eq!(created.id, format!("{PARENT_LINK_PREFIX}{b}"));
    assert_eq!(
        svc.get_thread(&b).unwrap().unwrap().relations.parent,
        Some(a.clone())
    );
    // 不进连线表，但 all_links 里有
    assert!(svc.list_links().unwrap().is_empty());
    assert!(svc.all_links().unwrap().iter().any(|l| l.id == created.id));
    // 反过来：A 有孩子，不能再当孩子（最多两层，也就不会成环）
    assert_eq!(
        code(link(&svc, &b, &a, WorkbenchLinkKind::Parent).unwrap_err()),
        "WORKBENCH_PARENT_DEPTH"
    );
    // B 已经是孩子，不能再当父
    assert_eq!(
        code(link(&svc, &b, &c, WorkbenchLinkKind::Parent).unwrap_err()),
        "WORKBENCH_PARENT_DEPTH"
    );
    // 删父子线 = 清 parent_id
    assert!(svc.delete_link(&created.id).unwrap());
    assert_eq!(svc.get_thread(&b).unwrap().unwrap().relations.parent, None);
}

#[test]
fn change_kind_and_unlink_between() {
    let (svc, _) = service();
    let a = task(&svc, "A");
    let b = task(&svc, "B");
    let flow = link(&svc, &a, &b, WorkbenchLinkKind::Flow).unwrap();
    let parent = svc
        .update_link_kind(&flow.id, WorkbenchLinkKind::Parent)
        .unwrap();
    assert_eq!(parent.kind, WorkbenchLinkKind::Parent);
    assert!(svc.list_links().unwrap().is_empty());
    let related = svc
        .update_link_kind(&parent.id, WorkbenchLinkKind::Related)
        .unwrap();
    assert_eq!(svc.get_thread(&b).unwrap().unwrap().relations.parent, None);
    assert_eq!(svc.list_links().unwrap(), vec![related]);
    assert!(svc
        .delete_link_between(&b, &a, WorkbenchLinkKind::Related)
        .unwrap());
    assert!(svc.list_links().unwrap().is_empty());
    assert!(!svc
        .delete_link_between(&a, &b, WorkbenchLinkKind::Flow)
        .unwrap());
}

#[test]
fn failed_kind_change_keeps_the_old_link() {
    let (svc, _) = service();
    let a = task(&svc, "A");
    let b = task(&svc, "B");
    let c = task(&svc, "C");
    link(&svc, &c, &a, WorkbenchLinkKind::Parent).unwrap();
    let flow = link(&svc, &a, &b, WorkbenchLinkKind::Flow).unwrap();
    // A 已经是孩子，不能当 B 的父
    assert!(svc
        .update_link_kind(&flow.id, WorkbenchLinkKind::Parent)
        .is_err());
    assert_eq!(svc.list_links().unwrap(), vec![flow]);
}

#[test]
fn deleting_a_task_removes_its_links() {
    let (svc, _) = service();
    let a = task(&svc, "A");
    let b = task(&svc, "B");
    let c = task(&svc, "C");
    link(&svc, &a, &b, WorkbenchLinkKind::Flow).unwrap();
    let kept = link(&svc, &b, &c, WorkbenchLinkKind::Related).unwrap();
    link(&svc, &c, &a, WorkbenchLinkKind::Related).unwrap();
    assert!(svc.delete_task(&a).unwrap());
    assert_eq!(svc.list_links().unwrap(), vec![kept]);
}

#[test]
fn merging_rewrites_and_dedupes_links() {
    let (svc, _) = service();
    let source = task(&svc, "S");
    let target = task(&svc, "T");
    let other = task(&svc, "O");
    // S→O 与 T→O 合并后重复，只留一条；S→T 合并后是自环，丢掉；O—S 改挂到 O—T
    link(&svc, &source, &other, WorkbenchLinkKind::Flow).unwrap();
    let existing = link(&svc, &target, &other, WorkbenchLinkKind::Flow).unwrap();
    link(&svc, &source, &target, WorkbenchLinkKind::Related).unwrap();
    link(&svc, &other, &source, WorkbenchLinkKind::Related).unwrap();
    svc.merge_tasks(&source, &target).unwrap();
    let links = svc.list_links().unwrap();
    assert_eq!(links.len(), 2, "{links:?}");
    assert!(links.contains(&existing));
    assert!(links
        .iter()
        .any(|l| l.kind == WorkbenchLinkKind::Related && l.from == other && l.to == target));
    assert!(links.iter().all(|l| l.from != source && l.to != source));
}

#[test]
fn derived_links_cover_parent_and_follows() {
    let (svc, _) = service();
    let a = task(&svc, "A");
    let b = svc
        .create_task(CreateWorkbenchTaskRequest {
            title: "B".into(),
            project_path: "/repo/a".into(),
            parent: Some(a.clone()),
            follows: Some(a.clone()),
            ..Default::default()
        })
        .unwrap()
        .id;
    let links = svc.all_links().unwrap();
    let ids: Vec<String> = links.iter().map(|l| l.id.clone()).collect();
    assert_eq!(
        ids,
        vec![
            format!("{PARENT_LINK_PREFIX}{b}"),
            format!("{FOLLOWS_LINK_PREFIX}{b}")
        ]
    );
    assert!(links.iter().all(|l| l.from == a && l.to == b));
    // 接续线只读
    assert!(svc
        .delete_link(&format!("{FOLLOWS_LINK_PREFIX}{b}"))
        .is_err());
    assert!(derived_links(&[]).is_empty());
}
