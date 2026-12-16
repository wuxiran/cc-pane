use super::*;

fn inputs() -> ElectionInputs {
    ElectionInputs {
        eligibility: Ok(()),
        desktops: DesktopView::default(),
        own_protocol: 1,
        foreign_host: false,
        handover_requested: false,
        hosting: false,
    }
}

#[test]
fn no_desktop_and_eligible_contends() {
    assert_eq!(decide(&inputs()), Verdict::Contend);
}

#[test]
fn ineligible_never_contends_even_when_hosting() {
    for reason in [
        Ineligible::HardOff,
        Ineligible::SwitchDesktop,
        Ineligible::SchemaNewer { found: 99 },
        Ineligible::Database("DB_FOLLOWER_MISSING".into()),
    ] {
        for hosting in [false, true] {
            let verdict = decide(&ElectionInputs {
                eligibility: Err(reason.clone()),
                hosting,
                ..inputs()
            });
            assert_eq!(
                verdict,
                Verdict::Stand(StandReason::Ineligible(reason.clone()))
            );
        }
    }
}

#[test]
fn legacy_desktop_makes_the_daemon_yield_even_when_hosting() {
    for hosting in [false, true] {
        let verdict = decide(&ElectionInputs {
            desktops: DesktopView {
                legacy: 1,
                ..Default::default()
            },
            hosting,
            ..inputs()
        });
        assert_eq!(verdict, Verdict::Stand(StandReason::LegacyDesktop));
    }
}

#[test]
fn protocol_tie_goes_to_the_daemon_and_a_newer_desktop_wins() {
    let with_protocol = |protocol, hosting| ElectionInputs {
        desktops: DesktopView {
            newest_protocol: Some(protocol),
            ..Default::default()
        },
        hosting,
        ..inputs()
    };
    assert_eq!(decide(&with_protocol(1, false)), Verdict::Contend);
    assert_eq!(decide(&with_protocol(0, true)), Verdict::Contend);
    assert_eq!(
        decide(&with_protocol(2, true)),
        Verdict::Stand(StandReason::NewerDesktop { protocol: 2 })
    );
}

#[test]
fn unclassified_desktops_and_foreign_hosts_only_block_acquiring() {
    let awaiting = ElectionInputs {
        desktops: DesktopView {
            awaiting_hello: 1,
            ..Default::default()
        },
        ..inputs()
    };
    assert_eq!(
        decide(&awaiting),
        Verdict::Stand(StandReason::AwaitingHello)
    );
    assert_eq!(
        decide(&ElectionInputs {
            hosting: true,
            ..awaiting
        }),
        Verdict::Contend
    );
    let foreign = ElectionInputs {
        foreign_host: true,
        ..inputs()
    };
    assert_eq!(decide(&foreign), Verdict::Stand(StandReason::ForeignHost));
}

#[test]
fn handover_request_yields() {
    let verdict = decide(&ElectionInputs {
        handover_requested: true,
        hosting: true,
        ..inputs()
    });
    assert_eq!(verdict, Verdict::Stand(StandReason::HandoverRequested));
}
