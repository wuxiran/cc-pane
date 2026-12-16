use super::*;

#[tokio::test]
async fn closed_gate_refuses_and_open_gate_counts() {
    let gate = InflightGate::new();
    assert!(gate.enter().is_none(), "a new gate starts closed");
    gate.open();
    let first = gate.enter().expect("open gate admits");
    let second = gate.enter().expect("open gate admits");
    assert_eq!(gate.inflight(), 2);
    gate.close();
    assert!(gate.enter().is_none(), "closing stops new work");
    assert_eq!(gate.inflight(), 2, "closing does not cancel in-flight work");
    assert!(
        !gate.retired(),
        "draining still allows admitted publication"
    );
    gate.retire();
    assert!(gate.retired());
    drop(first);
    drop(second);
    assert_eq!(gate.inflight(), 0);
}

#[tokio::test]
async fn drain_waits_for_in_flight_work_and_is_bounded() {
    let gate = InflightGate::new();
    gate.open();
    let guard = gate.enter().expect("admitted");
    gate.close();
    assert!(
        !gate.drain(Duration::from_millis(50)).await,
        "drain must not report success while work is in flight"
    );
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let holder = tokio::spawn(async move {
        let _ = release_rx.await;
        drop(guard);
    });
    let draining = {
        let gate = gate.clone();
        tokio::spawn(async move { gate.drain(Duration::from_secs(5)).await })
    };
    release_tx.send(()).expect("holder alive");
    assert!(draining.await.expect("drain task"));
    holder.await.expect("holder task");
}

#[tokio::test]
async fn admitted_work_continues_while_draining_until_retired() {
    let gate = InflightGate::new();
    assert!(gate.enter_admitted().is_none(), "a new gate starts closed");
    gate.open();
    let outer = gate.enter().expect("admitted");
    gate.close();
    assert!(gate.enter().is_none(), "no new work while draining");
    let inner = gate
        .enter_admitted()
        .expect("already admitted work may finish during drain");
    assert_eq!(gate.inflight(), 2, "the continuation is counted in drain");
    drop(inner);
    gate.retire();
    assert!(gate.enter_admitted().is_none(), "retired: roll back");
    drop(outer);
    gate.open();
    gate.close();
    assert!(
        gate.enter_admitted().is_none(),
        "nothing in flight: no outer admission to continue"
    );
}

#[tokio::test]
async fn drain_of_an_idle_gate_returns_at_once() {
    let gate = InflightGate::new();
    assert!(gate.drain(Duration::from_millis(1)).await);
}
