use super::*;

#[test]
fn step_trace_is_bounded_and_keeps_the_latest_steps() {
    take_launch_step_trace();
    for _ in 0..LAUNCH_STEP_TRACE_CAP {
        trace_step("old");
    }
    trace_step("a");
    trace_step("b");
    let trace = take_launch_step_trace();
    assert_eq!(trace.len(), LAUNCH_STEP_TRACE_CAP);
    assert_eq!(&trace[trace.len() - 2..], ["a", "b"]);
    assert!(take_launch_step_trace().is_empty());
}
