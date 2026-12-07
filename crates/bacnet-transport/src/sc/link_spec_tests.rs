//! [`ScSocketLink`](crate::link::ScSocketLink) and `ScHubLink` build the
//! transport the SC endpoint builder builds, and refuse what it refuses
//! (#2928): the link's own settings in its order, then an identity that
//! states another device UUID or another BACnet/SC port VMAC.

use std::time::Duration;

use bacnet_types::MacAddr;
use bacnet_types::enums::NetworkType;

use super::super::*;
use crate::link::{LinkNode, LinkSpec, ScSocketLink};

const VMAC: Vmac = [0x02, 0, 0, 0, 0, 0x01];
const UUID: [u8; 16] = [0x42; 16];

fn socket() -> LoopbackWebSocket {
    LoopbackWebSocket::pair().0
}

fn link() -> ScSocketLink<LoopbackWebSocket> {
    ScSocketLink::new(socket(), VMAC, UUID)
}

fn admission(per_origin_limit: usize, control_rate: ScControlRateLimit) -> ScNpduAdmissionPolicy {
    ScNpduAdmissionPolicy {
        per_origin_limit,
        control_rate,
    }
}

/// What the endpoint builder's composition sets on a transport.
fn configuration<W: WebSocketPort>(transport: &ScTransport<W>) -> String {
    format!(
        "{:?} {:?} {:?} {:?} {} {} {} {:?} {:?} {} {}",
        transport.local_vmac,
        transport.device_uuid,
        transport.npdu_admission_policy,
        transport.advertised_uris,
        transport.connect_timeout_ms,
        transport.heartbeat_interval_ms,
        transport.heartbeat_timeout_ms,
        transport.reconnect_config,
        transport.initial_hub,
        transport.primary_connector.is_some(),
        transport.failover_connector.is_some(),
    )
}

#[test]
fn the_socket_link_builds_the_transport_a_builder_builds() {
    // The defaults: 30 s and 60 s, no reconnect.
    let by_hand = ScTransport::new(socket(), VMAC)
        .with_device_uuid(UUID)
        .with_heartbeat_interval_ms(30_000)
        .with_heartbeat_timeout_ms(60_000);
    let open = link().open_now(LinkNode::silent()).unwrap();
    assert_eq!(configuration(&open.transport), configuration(&by_hand));
    assert!(open.handles.sc.is_some());
    assert!(open.handles.bip.is_none());
    let tap = open.handles.frame_tap.expect("an SC link has a tap");
    let _frames = tap.subscribe();
    assert!(open.transport.frame_tap().is_active());

    // Every setting, as `ScClientBuilder::sc_settings` applies them.
    let reconnect = ScReconnectConfig {
        initial_delay_ms: 2_000,
        ..ScReconnectConfig::default()
    };
    let policy = admission(7, ScControlRateLimit::new(11, 5));
    let by_hand = ScTransport::new(socket(), VMAC)
        .with_device_uuid(UUID)
        .with_npdu_per_origin_limit(policy.per_origin_limit)
        .with_control_rate_limit(policy.control_rate)
        .with_heartbeat_interval_ms(5_000)
        .with_heartbeat_timeout_ms(9_000)
        .with_connect_timeout_ms(2_500)
        .with_reconnect(reconnect.clone());
    assert_ne!(policy, ScNpduAdmissionPolicy::default());
    let open = link()
        .heartbeat(Duration::from_secs(5), Duration::from_secs(9))
        .connect_timeout(Duration::from_millis(2_500))
        .npdu_admission_policy(policy)
        .reconnect(reconnect)
        .open_now(LinkNode::silent())
        .unwrap();
    assert_eq!(configuration(&open.transport), configuration(&by_hand));
}

/// One wrong setting at a time is removed from a link with all of them
/// wrong, and each refusal is the next in the endpoint builder's order:
/// VMAC, UUID, reconnect, heartbeat interval, heartbeat timeout, then the
/// identity's UUID and its port VMAC.
#[test]
fn the_refusals_come_in_the_builder_s_order() {
    let bad_reconnect = ScReconnectConfig {
        initial_delay_ms: 0,
        ..ScReconnectConfig::default()
    };
    let other_port = [(NetworkType::VIRTUAL, MacAddr::from_slice(&[9; 6]))];
    let wrong_node = LinkNode::device(7)
        .with_device_uuid([0x43; 16])
        .with_port_macs(&other_port);
    let refusal = |vmac, uuid, reconnect: Option<ScReconnectConfig>, heartbeat: (u64, u64)| {
        let mut link = ScSocketLink::new(socket(), vmac, uuid).heartbeat(
            Duration::from_millis(heartbeat.0),
            Duration::from_millis(heartbeat.1),
        );
        if let Some(config) = reconnect {
            link = link.reconnect(config);
        }
        link.validate(wrong_node)
            .expect_err("the node alone is refused")
            .to_string()
    };
    let bad = Some(bad_reconnect.clone());

    let first = refusal([0; 6], [0; 16], bad.clone(), (1, 1));
    assert!(
        first.contains("VMAC must not be zero or broadcast"),
        "{first}"
    );
    let broadcast = refusal([0xFF; 6], [0; 16], bad.clone(), (1, 1));
    assert_eq!(broadcast, first);
    let second = refusal(VMAC, [0; 16], bad.clone(), (1, 1));
    assert!(
        second.contains("device UUID must not be all zero"),
        "{second}"
    );
    let third = refusal(VMAC, UUID, bad, (1, 1));
    assert_eq!(third, bad_reconnect.validate().unwrap_err().to_string());
    // The heartbeat refusals are the transport's own, with its text.
    let fourth = refusal(VMAC, UUID, None, (1, 1));
    assert_eq!(
        fourth,
        heartbeat::validate_heartbeat_timing_ms(1, 1)
            .unwrap_err()
            .to_string()
    );
    let fifth = refusal(VMAC, UUID, None, (30_000, 30_000));
    assert_eq!(
        fifth,
        heartbeat::validate_heartbeat_timing_ms(30_000, 30_000)
            .unwrap_err()
            .to_string()
    );
    let sixth = refusal(VMAC, UUID, None, (30_000, 60_000));
    assert!(sixth.contains("device UUID must equal"), "{sixth}");
    let same_uuid = LinkNode::device(7)
        .with_device_uuid(UUID)
        .with_port_macs(&other_port);
    let seventh = link().validate(same_uuid).unwrap_err().to_string();
    assert!(seventh.contains("port VMAC must equal"), "{seventh}");
}

/// The two identity refusals of the endpoint builder's `check_identity`,
/// case by case: a UUID counts only when the identity states one, and a
/// VMAC only when the identity declares BACnet/SC ports.
#[test]
fn the_identity_checks_are_the_endpoint_builder_s() {
    let port = |network_type, mac: &[u8]| (network_type, MacAddr::from_slice(mac));
    let ours = port(NetworkType::VIRTUAL, &VMAC);
    let another = port(NetworkType::VIRTUAL, &[9; 6]);
    let ipv4 = port(NetworkType::IPV4, &[9; 6]);
    let short_virtual = port(NetworkType::VIRTUAL, &[9; 3]);
    let cases = [
        ("no identity facts", None, vec![], true),
        ("an unstated (zero) UUID", Some([0; 16]), vec![], true),
        ("the link's UUID", Some(UUID), vec![], true),
        ("another UUID", Some([0x43; 16]), vec![], false),
        (
            "the link's VMAC on an SC port",
            Some(UUID),
            vec![ours.clone()],
            true,
        ),
        (
            "another VMAC on the SC port",
            Some(UUID),
            vec![another.clone()],
            false,
        ),
        (
            "two SC ports, one the link's",
            None,
            vec![another.clone(), ours.clone()],
            true,
        ),
        (
            "a port of another link type",
            None,
            vec![ipv4.clone()],
            true,
        ),
        (
            "a virtual port whose MAC is no VMAC",
            None,
            vec![short_virtual],
            true,
        ),
        (
            "another SC port beside another link's",
            None,
            vec![ipv4, another],
            false,
        ),
    ];
    for (name, uuid, ports, accepted) in cases {
        let mut node = LinkNode::device(7).with_port_macs(&ports);
        if let Some(uuid) = uuid {
            node = node.with_device_uuid(uuid);
        }
        assert_eq!(link().validate(node).is_ok(), accepted, "{name}");
        assert_eq!(link().open_now(node).is_ok(), accepted, "{name}");
    }
    // A silent node has nothing to disagree with.
    assert!(link().validate(LinkNode::silent()).is_ok());
}

/// A policy the transport's start would refuse is refused by `validate`,
/// with the policy's own text, after the heartbeat and before the identity.
#[test]
fn the_admission_policy_s_own_check_is_made() {
    let zero = admission(0, ScControlRateLimit::default());
    let expected = zero.validate().unwrap_err().to_string();
    let wrong_node = LinkNode::device(7).with_device_uuid([0x43; 16]);
    let refused = link()
        .npdu_admission_policy(zero)
        .validate(wrong_node)
        .unwrap_err();
    assert_eq!(refused.to_string(), expected);
    let opened = link()
        .npdu_admission_policy(zero)
        .open_now(LinkNode::silent())
        .expect_err("a zero quota is refused");
    assert_eq!(opened.to_string(), expected);
    // The heartbeat still comes first.
    let heartbeat = link()
        .npdu_admission_policy(zero)
        .heartbeat(Duration::from_millis(1), Duration::from_millis(1))
        .validate(wrong_node)
        .unwrap_err();
    assert_eq!(
        heartbeat.to_string(),
        heartbeat::validate_heartbeat_timing_ms(1, 1)
            .unwrap_err()
            .to_string()
    );
}

#[test]
fn a_connect_timeout_of_part_of_a_millisecond_is_refused_not_rounded() {
    let odd = link().connect_timeout(Duration::from_micros(2_500));
    let refused = odd.validate(LinkNode::silent()).unwrap_err();
    assert_eq!(
        refused.to_string(),
        "BACnet/SC link: the connect timeout must be whole milliseconds"
    );
    let opened = odd
        .open_now(LinkNode::silent())
        .expect_err("part of a millisecond");
    assert_eq!(opened.to_string(), refused.to_string());
}

#[test]
fn a_heartbeat_of_part_of_a_millisecond_is_refused_not_rounded() {
    let refused = link()
        .heartbeat(Duration::from_micros(30_000_500), Duration::from_secs(60))
        .validate(LinkNode::silent())
        .unwrap_err();
    assert!(
        refused.to_string().contains("whole milliseconds"),
        "{refused}"
    );
}

#[test]
fn a_binding_is_checked_against_this_vmac() {
    assert_eq!(link().binding_reference(), Some(VMAC));
    assert_eq!(
        ScSocketLink::<LoopbackWebSocket>::peer_mac(&[1, 2, 3, 4, 5, 6]).as_slice(),
        [1, 2, 3, 4, 5, 6]
    );
}

#[tokio::test]
async fn open_gives_what_open_now_gives() {
    let open = link().open(LinkNode::silent()).await.unwrap();
    let now = link().open_now(LinkNode::silent()).unwrap();
    assert_eq!(
        configuration(&open.transport),
        configuration(&now.transport)
    );
}

#[cfg(feature = "sc-tls")]
mod hub {
    use bacnet_test_pki::KeyAlg;

    use super::*;
    use crate::link::ScHubLink;
    use crate::sc_hub::ScHub;
    use crate::sc_tls::authentication_test_support::Site;

    async fn bounded<T>(future: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(10), future)
            .await
            .expect("a loopback step took more than 10 seconds")
    }

    fn dialer(url: &str, site: &Site) -> ScHubDialer {
        ScHubDialer::new(url, site.node())
    }

    /// The dialer's own checks run in `validate`, with its text, after the
    /// link's: a failover hub without reconnect, and a URL it cannot parse.
    #[test]
    fn the_dialer_s_checks_are_made_before_any_dial() {
        let site = Site::new(KeyAlg::P256);
        let failover = dialer("wss://hub.example/", &site).failover_url("wss://other.example/");
        let expected = failover.validate(None).unwrap_err().to_string();
        let refused = ScHubLink::new(failover.clone(), VMAC, UUID)
            .validate(LinkNode::silent())
            .unwrap_err();
        assert_eq!(refused.to_string(), expected);
        // With reconnect the failover hub is taken.
        assert!(
            ScHubLink::new(failover.clone(), VMAC, UUID)
                .reconnect(ScReconnectConfig::default())
                .validate(LinkNode::silent())
                .is_ok()
        );
        let bad_url = dialer("http://hub.example/", &site);
        let expected = bad_url.validate(None).unwrap_err().to_string();
        let refused = ScHubLink::new(bad_url, VMAC, UUID)
            .validate(LinkNode::silent())
            .unwrap_err();
        assert_eq!(refused.to_string(), expected);
        // The link's own settings and the identity come first.
        let first = ScHubLink::new(failover.clone(), [0; 6], UUID)
            .validate(LinkNode::silent())
            .unwrap_err();
        assert!(first.to_string().contains("VMAC"), "{first}");
        let identity = ScHubLink::new(failover, VMAC, UUID)
            .validate(LinkNode::device(7).with_device_uuid([0x43; 16]))
            .unwrap_err();
        assert!(identity.to_string().contains("device UUID"), "{identity}");
    }

    /// A refused link dials nothing: its `open` fails with the refusal
    /// though the hub URL names a port nothing listens on.
    #[tokio::test]
    async fn a_refused_link_does_not_dial() {
        let site = Site::new(KeyAlg::P256);
        let refused = bounded(
            ScHubLink::new(dialer("wss://127.0.0.1:1/", &site), VMAC, UUID)
                .open(LinkNode::device(7).with_device_uuid([0x43; 16])),
        )
        .await
        .err()
        .unwrap();
        assert!(refused.to_string().contains("device UUID"), "{refused}");
    }

    /// Against a real hub over mutual TLS on loopback: the link's transport
    /// is the one the endpoint builder composed from the dialer's.
    #[tokio::test]
    async fn the_hub_link_builds_the_transport_a_builder_builds() {
        let site = Site::new(KeyAlg::P256);
        let mut hub = bounded(ScHub::start(
            "127.0.0.1:0",
            site.hub(),
            [0x10; 6],
            [0x10; 16],
        ))
        .await
        .unwrap();
        let url = format!("wss://127.0.0.1:{}", hub.local_addr().unwrap().port());
        let policy = admission(7, ScControlRateLimit::default());
        for reconnect in [None, Some(ScReconnectConfig::default())] {
            let hubs = dialer(&url, &site).connect_timeout_ms(4_000);
            // `ScEndpointBuilder::compose` over `ScHubDialer::connect`.
            let by_hand = bounded(hubs.clone().connect(VMAC, reconnect.clone()))
                .await
                .unwrap()
                .with_device_uuid(UUID)
                .with_npdu_per_origin_limit(policy.per_origin_limit)
                .with_control_rate_limit(policy.control_rate)
                .with_heartbeat_interval_ms(5_000)
                .with_heartbeat_timeout_ms(9_000);
            let mut link = ScHubLink::new(hubs, VMAC, UUID)
                .npdu_admission_policy(policy)
                .heartbeat(Duration::from_secs(5), Duration::from_secs(9));
            if let Some(config) = reconnect {
                link = link.reconnect(config);
            }
            assert_eq!(link.binding_reference(), Some(VMAC));
            let open = bounded(link.open(LinkNode::device(7).with_device_uuid(UUID)))
                .await
                .unwrap();
            assert_eq!(configuration(&open.transport), configuration(&by_hand));
            assert!(open.handles.sc.is_some());
        }
        hub.stop().await;
    }
}
