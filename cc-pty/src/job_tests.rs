use super::*;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[test]
fn create_for_invalid_pid_errors() {
    assert!(ProcessJob::create_for_with_policy(
        0xFFFF_FFFE,
        &SessionResourcePolicy::disabled(),
        None
    )
    .is_err());
}

/// 查回 Job 的 LimitFlags。
///
/// 注意：**不能**用 `QueryInformationJobObject(None, ..)` 去查"当前进程所在的
/// Job"来做断言——MSIX 打包的进程自带一层容器 Job，嵌套 Job 下该调用只报最内层，
/// 实测会看到 `0x800`(BREAKAWAY_OK) 而不是我们设的值（docs/71 第 2.7 节）。
/// 这里显式传入自己创建的句柄，绕开该陷阱。
fn query_limit_flags(job: &ProcessJob) -> u32 {
    use windows::Win32::System::JobObjects::QueryInformationJobObject;
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    unsafe {
        QueryInformationJobObject(
            Some(job.handle),
            JobObjectExtendedLimitInformation,
            &mut info as *mut _ as *mut _,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            None,
        )
        .expect("QueryInformationJobObject");
    }
    info.BasicLimitInformation.LimitFlags.0
}

fn spawn_sleeper() -> std::process::Child {
    Command::new("cmd.exe")
        .args(["/C", "ping -n 30 127.0.0.1 > nul"])
        .spawn()
        .expect("spawn cmd.exe")
}

#[test]
fn policy_applies_priority_class_to_job() {
    let mut child = spawn_sleeper();
    let policy = SessionResourcePolicy {
        lower_priority: true,
        cpu_weight: None,
        eco_qos: false,
        memory_notify_bytes: None,
    };
    let (job, outcome) =
        ProcessJob::create_for_with_policy(child.id(), &policy, None).expect("create job");

    assert_eq!(
        outcome,
        PolicyOutcome::Applied,
        "priority class should apply"
    );
    let flags = query_limit_flags(&job);
    assert_ne!(
        flags & JOB_OBJECT_LIMIT_PRIORITY_CLASS.0,
        0,
        "PRIORITY_CLASS missing from LimitFlags: 0x{flags:08X}"
    );

    drop(job);
    let _ = child.kill();
    let _ = child.wait();
}

/// 回归护栏：应用资源策略**绝不能**赔掉孤儿防护。
///
/// 两段式下发之前，策略与 KILL_ON_JOB_CLOSE 挤在同一次 SetInformationJobObject
/// 里，任何一项被拒就整次失败 → 调用方丢弃整个 Job → 宿主暴毙时进程树变孤儿。
#[test]
fn policy_never_drops_kill_on_job_close() {
    let mut child = spawn_sleeper();
    let policy = SessionResourcePolicy {
        lower_priority: true,
        cpu_weight: Some(2),
        eco_qos: false,
        memory_notify_bytes: None,
    };
    let (job, _) =
        ProcessJob::create_for_with_policy(child.id(), &policy, None).expect("create job");

    let flags = query_limit_flags(&job);
    assert_ne!(
        flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.0,
        0,
        "KILL_ON_JOB_CLOSE lost after applying policy: 0x{flags:08X}"
    );

    drop(job);
    let _ = child.kill();
    let _ = child.wait();
}

/// 回读某进程的 EcoQoS 状态位。
fn query_eco_qos(pid: u32) -> u32 {
    use windows::Win32::System::Threading::{
        GetProcessInformation, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let mut state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ..Default::default()
    };
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).unwrap();
        GetProcessInformation(
            process,
            ProcessPowerThrottling,
            (&mut state as *mut PROCESS_POWER_THROTTLING_STATE).cast(),
            std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
        )
        .expect("GetProcessInformation");
        let _ = CloseHandle(process);
    }
    state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED
}

/// EcoQoS 开 → 任务管理器会给叶子图标；关 → 位清零。两次都必须 Applied。
#[test]
fn eco_qos_applies_per_process_and_can_be_cleared() {
    let mut child = spawn_sleeper();
    let eco = SessionResourcePolicy {
        lower_priority: false,
        cpu_weight: None,
        eco_qos: true,
        memory_notify_bytes: None,
    };
    let (job, outcome) =
        ProcessJob::create_for_with_policy(child.id(), &eco, None).expect("create job");
    assert_eq!(outcome, PolicyOutcome::Applied, "eco qos should apply");
    assert!(job.process_ids().unwrap().contains(&child.id()));
    assert_ne!(query_eco_qos(child.id()), 0, "EXECUTION_SPEED bit not set");

    let normal = SessionResourcePolicy::disabled();
    let outcome = job.reapply_policy(&normal).expect("reapply");
    assert_eq!(outcome, PolicyOutcome::Applied);
    assert_eq!(
        query_eco_qos(child.id()),
        0,
        "EXECUTION_SPEED bit not cleared"
    );

    let flags = query_limit_flags(&job);
    assert_ne!(flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.0, 0);

    drop(job);
    let _ = child.kill();
    let _ = child.wait();
}

/// 策略生效后 Drop 仍须清树——孤儿防护的端到端验证。
#[test]
fn policy_job_still_kills_tree_on_drop() {
    let mut child = spawn_sleeper();
    let (job, _) =
        ProcessJob::create_for_with_policy(child.id(), &SessionResourcePolicy::default(), None)
            .expect("create job");
    drop(job);

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait().expect("try_wait") {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                panic!("child survived 3s after policy-applied ProcessJob drop");
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[test]
fn drop_kills_assigned_process_tree() {
    let mut child = Command::new("cmd.exe")
        .args(["/C", "ping -n 30 127.0.0.1 > nul"])
        .spawn()
        .expect("spawn cmd.exe");

    let (job, _) =
        ProcessJob::create_for_with_policy(child.id(), &SessionResourcePolicy::disabled(), None)
            .expect("create job");
    drop(job);

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match child.try_wait().expect("try_wait") {
            Some(_) => break,
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                panic!("child survived 3s after ProcessJob drop");
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

include!("job_memory_tests.rs");

/// 回归护栏：通知水位走 NotificationLimit，不得把 JOB_MEMORY 混进 ExtendedLimit 变成硬限。
#[test]
fn memory_notify_never_sets_hard_job_memory_limit() {
    use windows::Win32::System::JobObjects::JOB_OBJECT_LIMIT_JOB_MEMORY;
    let mut child = spawn_sleeper();
    let policy = SessionResourcePolicy {
        lower_priority: true,
        cpu_weight: None,
        eco_qos: false,
        memory_notify_bytes: Some(1024 * 1024),
    };
    let (job, _) =
        ProcessJob::create_for_with_policy(child.id(), &policy, None).expect("create job");
    let flags = query_limit_flags(&job);
    assert_eq!(
        flags & JOB_OBJECT_LIMIT_JOB_MEMORY.0,
        0,
        "hard JOB_MEMORY limit must never be set: 0x{flags:08X}"
    );
    assert_ne!(flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.0, 0);
    drop(job);
    let _ = child.kill();
    let _ = child.wait();
}
