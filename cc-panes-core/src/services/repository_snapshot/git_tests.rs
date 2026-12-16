use super::*;
use std::os::unix::process::CommandExt;

#[test]
fn timeout_also_covers_descendants_holding_output_pipes() {
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 5 & exit 0"]).process_group(0);
    let started = Instant::now();
    assert!(run_with_timeout(command, vec![], Duration::from_millis(100)).is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
}
