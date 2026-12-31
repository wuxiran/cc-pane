use super::*;
use crate::routes::launch_profiles::launch_profiles_tests::test_state;
use axum::body::to_bytes;
use serde_json::Value;

async fn read(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

fn body(value: Value) -> Bytes {
    Bytes::from(value.to_string())
}

fn daily() -> Value {
    json!({"tabId": "t1", "sessionId": "s1", "prompt": "看 CI",
        "rule": {"kind": "daily", "times": ["09:00"]}})
}

#[tokio::test]
async fn phone_can_manage_schedules_end_to_end() {
    let (state, _dir) = test_state("tab-schedules-crud");
    let (status, made) = read(create(State(state.clone()), body(daily())).await).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["createdBy"], "phone");
    assert_eq!(made["active"], true);
    let id = made["id"].as_str().unwrap().to_string();

    let query = |tab: &str| {
        Query(ListQuery {
            tab_id: Some(tab.into()),
            session_id: None,
        })
    };
    let (_, listed) = read(list(State(state.clone()), query("t1")).await).await;
    assert_eq!(listed.as_array().unwrap().len(), 1);
    let (_, other) = read(list(State(state.clone()), query("t2")).await).await;
    assert!(other.as_array().unwrap().is_empty());

    let mut changed = daily();
    changed["prompt"] = json!("换一句");
    let (_, updated) =
        read(update(State(state.clone()), Path(id.clone()), body(changed)).await).await;
    assert_eq!(updated["prompt"], "换一句");
    let (_, paused) = read(
        set_enabled(
            State(state.clone()),
            Path(id.clone()),
            body(json!({"enabled": false})),
        )
        .await,
    )
    .await;
    assert_eq!(paused["active"], false);
    let (_, requested) = read(run_now(State(state.clone()), Path(id.clone())).await).await;
    assert!(requested["runRequestedAt"].is_string());
    let (_, history) = read(runs(State(state.clone()), Path(id.clone())).await).await;
    assert!(history.as_array().unwrap().is_empty());
    let (status, gone) = read(remove(State(state.clone()), Path(id.clone())).await).await;
    assert_eq!((status, gone), (StatusCode::OK, json!({"ok": true})));
    let (status, missing) = read(run_now(State(state), Path(id)).await).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["code"], "TAB_SCHEDULE_NOT_FOUND");
}

#[tokio::test]
async fn errors_carry_codes() {
    let (state, _dir) = test_state("tab-schedules-errors");
    let (status, bad) = read(create(State(state.clone()), Bytes::from("{")).await).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(bad["code"], "TAB_SCHEDULE_INVALID");
    let mut no_tab = daily();
    no_tab["tabId"] = Value::Null;
    no_tab["sessionId"] = Value::Null;
    let (status, bad) = read(create(State(state), body(no_tab)).await).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(bad["code"], "TAB_NOT_FOUND");
    for (rule, code) in [
        (
            json!({"kind": "daily", "times": ["25:00"]}),
            "WORKBENCH_SCHEDULE_INVALID",
        ),
        (
            json!({"kind": "cron", "expr": "not a cron"}),
            "WORKBENCH_SCHEDULE_INVALID",
        ),
    ] {
        let (status, bad) = read(preview(body(json!({"rule": rule}))).await).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(bad["code"], code);
    }
}

#[tokio::test]
async fn preview_returns_the_next_times() {
    let rule = json!({"rule": {"kind": "interval", "every": 30, "unit": "minutes"}, "count": 2});
    let (status, value) = read(preview(body(rule)).await).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(value["next"].as_array().unwrap().len(), 2);
}
