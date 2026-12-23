//! Reapplying a policy must target the inherited priority, never add another +5.
use crate::resource_policy::{PolicyOutcome, SessionResourcePolicy};

pub(super) fn read(pid: u32) -> Result<i32, String> {
    if pid == 0 {
        return Err("PTY has no process id".into());
    }
    errno::set_errno(errno::Errno(0));
    // SAFETY: getpriority reads a numeric PID; -1 is valid when errno remains zero.
    let current = unsafe { libc::getpriority(libc::PRIO_PROCESS, pid) };
    let error = errno::errno();
    if current == -1 && error.0 != 0 {
        Err(format!(
            "getpriority: {}",
            std::io::Error::from_raw_os_error(error.0)
        ))
    } else {
        Ok(current)
    }
}

pub(super) fn apply(
    pid: u32,
    inherited: Option<i32>,
    policy: &SessionResourcePolicy,
) -> PolicyOutcome {
    apply_with(
        inherited,
        policy,
        || read(pid),
        |target| {
            // SAFETY: only the PTY's nonzero PID is passed, and no pointer is dereferenced.
            if unsafe { libc::setpriority(libc::PRIO_PROCESS, pid, target) } == 0 {
                Ok(())
            } else {
                Err(format!("setpriority: {}", std::io::Error::last_os_error()))
            }
        },
    )
}

fn apply_with(
    inherited: Option<i32>,
    policy: &SessionResourcePolicy,
    read: impl FnOnce() -> Result<i32, String>,
    set: impl FnOnce(i32) -> Result<(), String>,
) -> PolicyOutcome {
    let Some(inherited) = inherited else {
        return PolicyOutcome::degraded("could not read the PTY's inherited priority");
    };
    let target = super::unix_nice_target(inherited, policy.nice_increment().unwrap_or(0));
    let result = read().and_then(|current| {
        if current == target {
            Ok(())
        } else {
            set(target)
        }
    });
    if let Err(error) = result {
        return PolicyOutcome::degraded(error);
    }
    if policy.eco_qos
        || policy.effective_cpu_weight().is_some()
        || policy.memory_notify_bytes.is_some()
    {
        return PolicyOutcome::degraded("Unix applies nice only; CPU weight, EcoQoS and Job memory notifications require Windows");
    }
    PolicyOutcome::Applied
}

#[cfg(test)]
#[path = "unix_priority_tests.rs"]
mod tests;
