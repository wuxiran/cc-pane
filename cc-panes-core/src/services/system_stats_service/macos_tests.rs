use super::*;

#[test]
fn topology_contains_current_process_and_parent_without_reading_arguments() {
    let processes = capture_topology().unwrap();
    let current = processes
        .iter()
        .find(|p| p.pid == std::process::id())
        .unwrap();
    assert_eq!(current.parent_pid, Some(unsafe { libc::getppid() } as u32));
    assert!(!current.name.is_empty());
    assert!(current.started_at.is_some_and(|time| time > 0));
    assert!(processes.iter().all(|p| p.command.is_empty()));
}

#[test]
fn selected_process_cpu_remains_bounded_with_topology_sampling() {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let child = Child(
        std::process::Command::new("/bin/sh")
            .args(["-c", "while :; do :; done"])
            .spawn()
            .unwrap(),
    );
    let ids = [Pid::from_u32(child.0.id())];
    let mut system = System::new();
    for _ in 0..2 {
        super::super::capture_process_topology(&mut system);
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&ids),
            true,
            ProcessRefreshKind::nothing().with_cpu(),
        );
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    super::super::capture_process_topology(&mut system);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&ids),
        true,
        ProcessRefreshKind::nothing().with_cpu(),
    );
    let cpu = system.process(ids[0]).unwrap().cpu_usage();
    // The optimization must preserve the one-core = 100% CPU convention.
    // One single-threaded child cannot consume many cores.
    assert!(cpu.is_finite() && (0.0..=150.0).contains(&cpu), "cpu={cpu}");
}
