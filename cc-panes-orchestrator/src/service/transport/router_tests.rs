use super::*;

#[test]
fn task_queue_permission_request_route_path_is_stable() {
    assert_eq!(
        TASK_QUEUE_PERMISSION_REQUEST_PATH,
        "/api/task-queue/permission-request"
    );
}
