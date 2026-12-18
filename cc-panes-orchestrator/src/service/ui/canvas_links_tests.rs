use super::*;
use cc_panes_core::models::workbench::CreateWorkbenchTaskRequest;
use cc_panes_core::repository::{Database, WorkbenchRepository};
use cc_panes_core::services::workbench::state::LiveSessionStatus;
use cc_panes_core::services::{SessionContext, WorkbenchEnvironment};

struct NoSessions;

impl WorkbenchEnvironment for NoSessions {
    fn session_context(&self, _session_id: &str) -> Option<SessionContext> {
        None
    }

    fn live_statuses(&self) -> HashMap<String, LiveSessionStatus> {
        HashMap::new()
    }
}

fn service() -> WorkbenchService {
    let db = Arc::new(Database::new_fallback().expect("in-memory db"));
    WorkbenchService::new(WorkbenchRepository::new(db), Arc::new(NoSessions))
}

fn task(
    svc: &WorkbenchService,
    title: &str,
    parent: Option<&str>,
    follows: Option<&str>,
) -> String {
    svc.create_task(CreateWorkbenchTaskRequest {
        title: title.into(),
        project_path: "/repo/a".into(),
        parent: parent.map(str::to_string),
        follows: follows.map(str::to_string),
        ..Default::default()
    })
    .unwrap()
    .id
}

#[test]
fn link_params_are_validated() {
    assert_eq!(
        parse_link_edit("link", Some(" a "), Some("b"), None, None).unwrap(),
        LinkEdit::Link(CreateWorkbenchLinkRequest {
            from: "a".into(),
            to: "b".into(),
            kind: WorkbenchLinkKind::Flow,
        })
    );
    assert!(parse_link_edit("link", Some("a"), None, None, None).is_err());
    assert!(parse_link_edit("link", Some("a"), Some("b"), Some("weird"), None).is_err());
    assert!(parse_link_edit("link", Some("a"), Some("b"), Some("follows"), None).is_err());
    assert_eq!(
        parse_link_edit("unlink", None, None, None, Some("wl-1")).unwrap(),
        LinkEdit::UnlinkId("wl-1".into())
    );
    assert_eq!(
        parse_link_edit("unlink", Some("a"), Some("b"), Some("related"), None).unwrap(),
        LinkEdit::UnlinkBetween {
            from: "a".into(),
            to: "b".into(),
            kind: WorkbenchLinkKind::Related,
        }
    );
    // 按两端删必须给 kind
    assert!(parse_link_edit("unlink", Some("a"), Some("b"), None, None).is_err());
    assert!(parse_link_edit("unlink", None, None, None, None).is_err());
}

#[test]
fn canvas_get_reply_lists_stored_and_derived_links() {
    let svc = service();
    let a = task(&svc, "Design", None, None);
    let b = task(&svc, "Build", Some(&a), None);
    let c = task(&svc, "Ship", None, Some(&b));
    let off_sheet = task(&svc, "Elsewhere", None, None);
    let (field, created) = apply_link_edit(
        &svc,
        LinkEdit::Link(CreateWorkbenchLinkRequest {
            from: b.clone(),
            to: c.clone(),
            kind: WorkbenchLinkKind::Flow,
        }),
    )
    .unwrap();
    assert_eq!(field, "link");
    assert_eq!(created["createdBy"], "mcp");
    apply_link_edit(
        &svc,
        LinkEdit::Link(CreateWorkbenchLinkRequest {
            from: off_sheet.clone(),
            to: a.clone(),
            kind: WorkbenchLinkKind::Related,
        }),
    )
    .unwrap();

    let reply = json!({
        "ok": true,
        "sheet": { "cards": [
            { "taskId": a, "title": "Design" },
            { "taskId": b, "title": "Build" },
            { "taskId": c, "title": "Ship" },
        ] },
    })
    .to_string();
    let (links, titles) = load_links(&svc).unwrap();
    let out: Value = serde_json::from_str(&attach_links(&reply, &links, &titles)).unwrap();
    let listed = out["links"].as_array().unwrap();
    assert_eq!(listed.len(), 4, "{listed:?}");
    let by_kind = |kind: &str| {
        listed
            .iter()
            .find(|link| link["kind"] == kind)
            .unwrap_or_else(|| panic!("no {kind} link in {listed:?}"))
    };
    assert_eq!(
        by_kind("flow"),
        &json!({
            "id": created["id"],
            "from": { "id": b, "title": "Build" },
            "to": { "id": c, "title": "Ship" },
            "kind": "flow",
            "createdBy": "mcp",
        })
    );
    let parent = by_kind("parent");
    assert_eq!(parent["id"], format!("parent:{b}"));
    assert_eq!(parent["from"]["id"], a.as_str());
    assert_eq!(parent["createdBy"], "system");
    assert_eq!(by_kind("follows")["to"]["title"], "Ship");
    // 一端不在画布上的连线也列出，标题从任务表补
    assert_eq!(by_kind("related")["from"]["title"], "Elsewhere");

    // unlink 按 id
    let (field, _) = apply_link_edit(
        &svc,
        LinkEdit::UnlinkId(created["id"].as_str().unwrap().into()),
    )
    .unwrap();
    assert_eq!(field, "unlinked");
    assert!(apply_link_edit(&svc, LinkEdit::UnlinkId("wl-missing".into())).is_err());
}

#[test]
fn error_replies_pass_through_untouched() {
    let links = Vec::new();
    let titles = HashMap::new();
    assert_eq!(attach_links("错误: 超时", &links, &titles), "错误: 超时");
    let failed = json!({ "ok": false, "error": "x" }).to_string();
    assert_eq!(attach_links(&failed, &links, &titles), failed);
}
