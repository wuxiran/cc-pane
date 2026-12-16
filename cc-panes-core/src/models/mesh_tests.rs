use super::*;

#[test]
fn merge_dedupes_and_upgrades_source() {
    let mut peer = MeshPeerRecord::default();
    assert!(peer.merge_address("http://10.0.0.2:18080/", MeshAddressSource::Lan));
    assert!(!peer.merge_address("http://10.0.0.2:18080", MeshAddressSource::Lan));
    assert!(peer.merge_address("http://10.0.0.2:18080", MeshAddressSource::Manual));
    assert_eq!(peer.addresses.len(), 1);
    assert_eq!(peer.addresses[0].source, MeshAddressSource::Manual);
    // 手填之后再被「发现」不会降级成需要证明的来源。
    assert!(!peer.merge_address("http://10.0.0.2:18080", MeshAddressSource::Tailscale));
    assert_eq!(
        peer.source_of("http://10.0.0.2:18080/"),
        Some(MeshAddressSource::Manual)
    );
    assert!(!peer.merge_address("ftp://x", MeshAddressSource::Lan));
}

#[test]
fn manual_addresses_are_trusted_and_probed_first() {
    assert!(!MeshAddressSource::Manual.requires_proof());
    assert!(MeshAddressSource::Lan.requires_proof());
    assert!(MeshAddressSource::Tailscale.requires_proof());
    assert!(MeshAddressSource::Manual.priority() < MeshAddressSource::Lan.priority());
}

#[test]
fn probe_order_prefers_last_success_then_priority() {
    let mut peer = MeshPeerRecord::default();
    peer.merge_address("http://manual:1", MeshAddressSource::Manual);
    peer.merge_address("http://100.64.0.2:1", MeshAddressSource::Tailscale);
    peer.merge_address("http://192.168.1.2:1", MeshAddressSource::Lan);
    assert_eq!(
        peer.probe_order(),
        vec![
            "http://manual:1",
            "http://192.168.1.2:1",
            "http://100.64.0.2:1"
        ]
    );
    peer.preferred_url = Some("http://100.64.0.2:1".into());
    assert_eq!(peer.probe_order()[0], "http://100.64.0.2:1");
    assert_eq!(peer.probe_order().len(), 3);
}
