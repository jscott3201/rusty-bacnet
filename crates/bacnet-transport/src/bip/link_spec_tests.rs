//! [`BipLink`](crate::link::BipLink) builds the transport a hand-written
//! builder builds (#2928): the same settings, applied in the same order,
//! with the same refusal.

use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::bbmd::NatTraversal;
use crate::bbmd_lookup::{BbmdResolver, SystemResolver};
use crate::link::{BipLink, LinkNode, LinkSpec};

/// What one builder call chain sets, as both ways of building take it.
#[derive(Clone)]
struct Settings {
    interface: Ipv4Addr,
    port: u16,
    broadcast: Ipv4Addr,
    share_port_by_address: bool,
    share_wildcard_port: bool,
    mode: BipMode,
    multicast: Option<BipMulticast>,
    release_previous_bbmd: bool,
    resolver: Option<Arc<dyn BbmdResolver>>,
}

impl Settings {
    fn new() -> Self {
        Self {
            interface: Ipv4Addr::new(192, 0, 2, 10),
            port: 47808,
            broadcast: Ipv4Addr::new(192, 0, 2, 255),
            share_port_by_address: false,
            share_wildcard_port: false,
            mode: BipMode::Normal,
            multicast: None,
            release_previous_bbmd: false,
            resolver: None,
        }
    }

    /// The body the B/IP endpoint builder's `build_transport` had before it
    /// went through the spec (that builder went in #2617): the reference
    /// the spec is held to.
    fn by_hand(self) -> Result<BipTransport, Error> {
        let mut transport = BipTransport::new(self.interface, self.port, self.broadcast);
        transport.set_share_port_by_address(self.share_port_by_address);
        transport.set_share_wildcard_port(self.share_wildcard_port);
        transport.set_mode(self.mode);
        if self.release_previous_bbmd {
            transport.set_release_previous_bbmd(true);
        }
        if let Some(resolver) = self.resolver {
            transport.set_bbmd_resolver(resolver);
        }
        transport.set_multicast(self.multicast)?;
        Ok(transport)
    }

    fn link(self) -> BipLink {
        let mut link = BipLink::new(self.interface, self.port, self.broadcast)
            .share_port_by_address(self.share_port_by_address)
            .share_wildcard_port(self.share_wildcard_port)
            .mode(self.mode)
            .multicast(self.multicast)
            .release_previous_bbmd(self.release_previous_bbmd);
        if let Some(resolver) = self.resolver {
            link = link.bbmd_resolver(resolver);
        }
        link
    }
}

/// Every setting a builder can change, read from the transport's own
/// fields.
fn configuration(transport: &BipTransport) -> String {
    let bbmd = transport.bbmd_config.as_ref().map(|config| {
        format!(
            "{:?} {:?} {:?} {} {:?}",
            config.initial_bdt,
            config.management_acl,
            config.foreign_device_policy,
            config.alone_on_subnet,
            config.nat.as_ref().map(|nat| nat.global_address),
        )
    });
    let release = transport
        .foreign_device
        .as_ref()
        .map(|target| target.releases_previous());
    format!(
        "{} {} {} {} {} {} {bbmd:?} {:?} {release:?} {:?} {:?} {:?} {:?}",
        transport.interface,
        transport.port,
        transport.requested_port,
        transport.share_wildcard_port,
        transport.share_port_by_address,
        transport.broadcast_address,
        transport.foreign_device_config(),
        transport.bdt_persist_path(),
        transport.fanout_policy,
        transport.multicast(),
        transport.local_mac,
    )
}

fn foreign() -> BipMode {
    BipMode::Foreign(ForeignDeviceConfig {
        bbmd: (Ipv4Addr::new(192, 0, 2, 1), 47808).into(),
        ttl: 60,
        renewal_interval: Some(Duration::from_secs(5)),
    })
}

fn bbmd() -> BipMode {
    BipMode::Bbmd(BbmdOptions {
        bdt: vec![BdtEntry {
            ip: [192, 0, 2, 10],
            port: 47808,
            broadcast_mask: [255; 4],
        }],
        foreign_device_policy: Some(ForeignDevicePolicy::default()),
        management_acl: vec![[192, 0, 2, 9]],
        bdt_persist_path: Some(PathBuf::from("bdt.bin")),
        fanout_policy: FanoutPolicy::default(),
        alone_on_subnet: true,
        nat: Some(NatTraversal::new(SocketAddrV4::new(
            Ipv4Addr::new(203, 0, 113, 1),
            47809,
        ))),
    })
}

fn cases() -> Vec<(&'static str, Settings)> {
    let base = Settings::new;
    let group = BipMulticast::new(Ipv4Addr::new(239, 1, 2, 3)).unwrap();
    vec![
        ("defaults", base()),
        (
            "an ephemeral port on the wildcard",
            Settings {
                interface: Ipv4Addr::UNSPECIFIED,
                port: 0,
                ..base()
            },
        ),
        (
            "both share flags",
            Settings {
                share_port_by_address: true,
                share_wildcard_port: true,
                ..base()
            },
        ),
        (
            "a foreign device",
            Settings {
                mode: foreign(),
                ..base()
            },
        ),
        (
            "a foreign device that releases",
            Settings {
                mode: foreign(),
                release_previous_bbmd: true,
                ..base()
            },
        ),
        (
            "release asked of a normal node",
            Settings {
                release_previous_bbmd: true,
                ..base()
            },
        ),
        (
            "a BBMD",
            Settings {
                mode: bbmd(),
                ..base()
            },
        ),
        (
            "a multicast group",
            Settings {
                multicast: Some(group),
                ..base()
            },
        ),
        (
            OWN_PORT_GROUP,
            Settings {
                mode: bbmd(),
                multicast: Some(group.with_port(47999).unwrap()),
                ..base()
            },
        ),
    ]
}

/// The one case a platform decides: Windows has no socket of the group's
/// own, so there `set_multicast` refuses a group port that is not the
/// transport's, and every other system takes it.
const OWN_PORT_GROUP: &str = "a BBMD serving a group with its own port";

#[test]
fn the_spec_builds_the_transport_a_builder_builds() {
    for (name, settings) in cases() {
        let by_hand = match settings.clone().by_hand() {
            Ok(transport) => transport,
            Err(by_hand) => {
                // What the setters refuse, the spec refuses, in `validate`
                // and in `open_now`, with the setter's own text.
                assert!(
                    cfg!(windows) && name == OWN_PORT_GROUP,
                    "{name}: the transport's setters refused it: {by_hand}"
                );
                let link = settings.link();
                let validated = link.validate(LinkNode::silent()).expect_err(name);
                let opened = link.open_now(LinkNode::silent()).expect_err(name);
                assert_eq!(validated.to_string(), by_hand.to_string(), "{name}");
                assert_eq!(opened.to_string(), by_hand.to_string(), "{name}");
                assert_eq!(
                    by_hand.to_string(),
                    "on Windows a B/IP multicast group's port must be the transport's own"
                );
                continue;
            }
        };
        // Windows must have taken the branch above for that case.
        assert!(
            !(cfg!(windows) && name == OWN_PORT_GROUP),
            "{name}: Windows took a group port that is not the transport's"
        );
        let open = settings
            .link()
            .open_now(LinkNode::silent())
            .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            configuration(&open.transport),
            configuration(&by_hand),
            "{name}"
        );
    }
}

#[test]
fn the_spec_keeps_the_resolver_it_is_given() {
    let resolver: Arc<dyn BbmdResolver> = Arc::new(SystemResolver);
    let settings = Settings {
        mode: foreign(),
        resolver: Some(Arc::clone(&resolver)),
        ..Settings::new()
    };
    let by_hand = settings.clone().by_hand().unwrap();
    let open = settings.link().open_now(LinkNode::silent()).unwrap();
    assert!(Arc::ptr_eq(&open.transport.bbmd_resolver, &resolver));
    assert!(Arc::ptr_eq(&by_hand.bbmd_resolver, &resolver));
    // Without one, both keep the system's.
    let plain = Settings::new().link().open_now(LinkNode::silent()).unwrap();
    assert!(!Arc::ptr_eq(&plain.transport.bbmd_resolver, &resolver));
}

/// The group `set_multicast` refuses is refused by `validate` and by
/// `open_now`, with `set_multicast`'s own text.
#[test]
fn the_spec_refuses_the_group_the_transport_refuses() {
    let group = BipMulticast::new(Ipv4Addr::new(239, 1, 2, 3)).unwrap();
    for (name, settings) in [
        (
            "the wildcard interface",
            Settings {
                interface: Ipv4Addr::UNSPECIFIED,
                multicast: Some(group),
                ..Settings::new()
            },
        ),
        (
            "no port for the group",
            Settings {
                port: 0,
                multicast: Some(group),
                ..Settings::new()
            },
        ),
    ] {
        let by_hand = settings
            .clone()
            .by_hand()
            .err()
            .unwrap_or_else(|| panic!("{name}: the transport takes the group"));
        let link = settings.link();
        let validated = link.validate(LinkNode::silent()).expect_err(name);
        let opened = link.open_now(LinkNode::silent()).expect_err(name);
        assert_eq!(validated.to_string(), by_hand.to_string(), "{name}");
        assert_eq!(opened.to_string(), by_hand.to_string(), "{name}");
    }
}

#[test]
fn the_handles_are_the_transport_s_own() {
    let open = Settings::new().link().open_now(LinkNode::silent()).unwrap();
    let handles = open.handles.bip.expect("a B/IP link has BVLC handles");
    assert!(Arc::ptr_eq(
        &handles.status.0,
        &open.transport.client_record
    ));
    // A subscriber on the handle's tap is one on the transport's.
    let tap = open.handles.frame_tap.expect("a B/IP link has a frame tap");
    assert!(!open.transport.frame_tap().is_active());
    let _frames = tap.subscribe();
    assert!(open.transport.frame_tap().is_active());
    assert!(open.handles.mstp.is_none());
    assert!(open.handles.sc.is_none());
}

#[test]
fn a_binding_is_checked_against_the_broadcast_address_and_port() {
    let link = Settings::new().link();
    assert_eq!(
        link.binding_reference(),
        Some(SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 255), 47808))
    );
    assert_eq!(
        BipLink::peer_mac(&SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 7), 0xBAC0)).as_slice(),
        [192, 0, 2, 7, 0xBA, 0xC0]
    );
}
