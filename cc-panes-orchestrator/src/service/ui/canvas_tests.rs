use super::*;

fn params(op: &str) -> McpCanvasEditParams {
    McpCanvasEditParams {
        op: op.to_string(),
        ..Default::default()
    }
}

#[test]
fn unknown_op_is_rejected_with_the_op_list() {
    let error = build_canvas_edit_command(&params("explode")).unwrap_err();
    assert!(error.contains("explode"));
    assert!(error.contains("move_cards"));
}

#[test]
fn required_fields_are_checked_per_op() {
    assert!(build_canvas_edit_command(&params("switch_sheet")).is_err());
    assert!(build_canvas_edit_command(&params("create_sheet")).is_err());
    assert!(build_canvas_edit_command(&params("add_tasks")).is_err());
    assert!(build_canvas_edit_command(&params("move_cards")).is_err());
    assert!(build_canvas_edit_command(&params("set_auto_tidy")).is_err());
    assert!(build_canvas_edit_command(&params("create_zone")).is_err());
    assert!(build_canvas_edit_command(&params("bind")).is_err());
    assert!(build_canvas_edit_command(&params("focus")).is_err());
    // 空白 id 不算
    let blank = McpCanvasEditParams {
        task_ids: Some(vec!["  ".into()]),
        ..params("remove_tasks")
    };
    assert!(build_canvas_edit_command(&blank).is_err());
    assert_eq!(
        build_canvas_edit_command(&params("tidy")).unwrap(),
        serde_json::json!({ "op": "tidy" })
    );
}

#[test]
fn commands_are_normalised_to_camel_case() {
    let add = McpCanvasEditParams {
        sheet_id: Some(" cv1 ".into()),
        task_ids: Some(vec![" a ".into(), "".into(), "b".into()]),
        ..params("add_tasks")
    };
    assert_eq!(
        build_canvas_edit_command(&add).unwrap(),
        serde_json::json!({ "op": "add_tasks", "sheetId": "cv1", "taskIds": ["a", "b"] })
    );

    let moves = McpCanvasEditParams {
        moves: Some(vec![CanvasCardMove {
            task_id: "a".into(),
            x: 10.0,
            y: -4.5,
        }]),
        ..params("move_cards")
    };
    assert_eq!(
        build_canvas_edit_command(&moves).unwrap(),
        serde_json::json!({ "op": "move_cards", "moves": [{ "taskId": "a", "x": 10.0, "y": -4.5 }] })
    );

    let zone = McpCanvasEditParams {
        name: Some("后端".into()),
        task_ids: Some(vec!["a".into()]),
        ..params("create_zone")
    };
    assert_eq!(
        build_canvas_edit_command(&zone).unwrap(),
        serde_json::json!({ "op": "create_zone", "name": "后端", "taskIds": ["a"] })
    );

    let auto = McpCanvasEditParams {
        value: Some(false),
        ..params("set_auto_tidy")
    };
    assert_eq!(
        build_canvas_edit_command(&auto).unwrap(),
        serde_json::json!({ "op": "set_auto_tidy", "value": false })
    );
}

#[test]
fn non_finite_coordinates_are_rejected() {
    let moves = McpCanvasEditParams {
        moves: Some(vec![CanvasCardMove {
            task_id: "a".into(),
            x: f64::NAN,
            y: 0.0,
        }]),
        ..params("move_cards")
    };
    assert!(build_canvas_edit_command(&moves).is_err());
}

#[test]
fn every_op_has_a_branch() {
    // CANVAS_OPS 里每一项都能走到自己的分支（不会落进 unreachable!）。
    // 连线操作由后端处理，不发给前端。
    for op in CANVAS_OPS {
        if LINK_OPS.contains(op) {
            assert!(build_canvas_edit_command(&params(op)).is_err());
            continue;
        }
        let full = McpCanvasEditParams {
            op: op.to_string(),
            sheet_id: Some("s".into()),
            name: Some("n".into()),
            task_ids: Some(vec!["t".into()]),
            moves: Some(vec![CanvasCardMove {
                task_id: "t".into(),
                x: 0.0,
                y: 0.0,
            }]),
            zone_id: Some("z".into()),
            task_id: Some("t".into()),
            value: Some(true),
            ..Default::default()
        };
        let command = build_canvas_edit_command(&full).unwrap();
        assert_eq!(command["op"], *op);
    }
}
