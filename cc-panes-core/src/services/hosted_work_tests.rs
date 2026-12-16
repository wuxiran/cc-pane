use super::*;
use std::sync::{mpsc, Barrier};
use std::time::Duration;

fn spawn_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    std::thread::Builder::new().spawn(work).unwrap()
}

#[test]
fn admitted_work_holds_off_stopping_until_its_ticket_drops() {
    let work = HostedWork::default();
    let ticket = work.admit().unwrap();
    assert!(!work.stop_if_idle(|| true));
    drop(ticket);
    assert!(work.stop_if_idle(|| true));
    assert_eq!(work.admit().err().unwrap().code(), Some(HOST_STOPPING));
}

#[test]
fn admission_waits_for_a_shutdown_decision_in_progress() {
    let work = HostedWork::default();
    let deciding = Arc::new(Barrier::new(2));
    let (go, wait) = mpsc::channel::<()>();
    let stopper = {
        let (work, deciding) = (work.clone(), deciding.clone());
        spawn_thread(move || {
            work.stop_if_idle(|| {
                deciding.wait();
                wait.recv().unwrap();
                true
            })
        })
    };
    deciding.wait();
    let admitter = {
        let work = work.clone();
        spawn_thread(move || work.admit().map(drop))
    };
    std::thread::sleep(Duration::from_millis(100));
    go.send(()).unwrap();
    assert!(stopper.join().unwrap());
    let refused = admitter.join().unwrap().unwrap_err();
    assert_eq!(refused.code(), Some(HOST_STOPPING));
    assert_eq!(work.inflight(), 0);
}
