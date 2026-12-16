use super::*;
use std::cell::Cell;

#[test]
fn repeated_lower_priority_does_not_accumulate_and_failures_are_reported() {
    let policy = SessionResourcePolicy {
        lower_priority: true,
        ..SessionResourcePolicy::disabled()
    };
    let current = Cell::new(3);
    let writes = Cell::new(0);
    for _ in 0..10 {
        assert_eq!(
            apply_with(
                Some(3),
                &policy,
                || Ok(current.get()),
                |n| {
                    writes.set(writes.get() + 1);
                    current.set(n);
                    Ok(())
                }
            ),
            PolicyOutcome::Applied
        );
    }
    assert_eq!((current.get(), writes.get()), (8, 1));
    assert!(matches!(
        apply_with(
            Some(3),
            &policy,
            || Err("gone".into()),
            |_| panic!("must not set")
        ),
        PolicyOutcome::Degraded { .. }
    ));
    assert!(matches!(
        apply_with(Some(3), &policy, || Ok(3), |_| Err("denied".into())),
        PolicyOutcome::Degraded { .. }
    ));
}

#[test]
fn neutral_policy_is_noop_at_baseline_and_reports_a_failed_restore() {
    let policy = SessionResourcePolicy::disabled();
    assert_eq!(
        apply_with(Some(3), &policy, || Ok(3), |_| panic!("already normal")),
        PolicyOutcome::Applied
    );
    let outcome = apply_with(
        Some(3),
        &policy,
        || Ok(8),
        |target| {
            assert_eq!(target, 3);
            Err("permission denied restoring priority".into())
        },
    );
    assert!(matches!(outcome, PolicyOutcome::Degraded { .. }));
}

#[test]
fn unsupported_fields_never_report_fully_applied() {
    for policy in [
        SessionResourcePolicy {
            eco_qos: true,
            ..SessionResourcePolicy::disabled()
        },
        SessionResourcePolicy {
            cpu_weight: Some(1),
            ..SessionResourcePolicy::disabled()
        },
        SessionResourcePolicy {
            memory_notify_bytes: Some(1024),
            ..SessionResourcePolicy::disabled()
        },
    ] {
        assert!(matches!(
            apply_with(Some(0), &policy, || Ok(0), |_| Ok(())),
            PolicyOutcome::Degraded { .. }
        ));
    }
    assert!(read(0).is_err());
    assert!(matches!(
        apply(0, None, &SessionResourcePolicy::default()),
        PolicyOutcome::Degraded { .. }
    ));
}

#[test]
fn native_child_priority_remains_stable_after_reapplication() {
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let child = Child(
        std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id();
    let base = read(pid).unwrap();
    let policy = SessionResourcePolicy {
        lower_priority: true,
        ..SessionResourcePolicy::disabled()
    };
    for _ in 0..3 {
        assert_eq!(apply(pid, Some(base), &policy), PolicyOutcome::Applied);
        assert_eq!(read(pid).unwrap(), super::super::unix_nice_target(base, 5));
    }
}
